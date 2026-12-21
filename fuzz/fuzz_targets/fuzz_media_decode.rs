#![no_main]

use std::io::Cursor;
use std::sync::Arc;

use image::{ImageReader, Limits};
use libfuzzer_sys::fuzz_target;
use lumina::backend::fuzz_downsample_rgba8_half;
use lumina::{View, rasterize_svg_to_straight_alpha};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > 128 * 1024 {
        return;
    }

    // 1. SVG view attachment + CPU rasterization through `resvg` / `usvg`.
    let arc: Arc<[u8]> = Arc::from(data);
    let _ = View::new().svg_image(Arc::clone(&arc), false);
    let _ = View::new().raster_image(arc);
    let _ = rasterize_svg_to_straight_alpha(data, 64, 64, 1.0);

    // 2. Bounded raster decode matching Lumina's memory-safe decode posture.
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    if let Ok(mut reader) = ImageReader::new(Cursor::new(data)).with_guessed_format() {
        reader.limits(limits);
        if let Ok(img) = reader.decode() {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            if w > 0 && h > 0 && w <= 512 && h <= 512 {
                let (down, dw, dh) = fuzz_downsample_rgba8_half(rgba.as_raw(), w, h);
                assert_eq!(down.len(), (dw as usize) * (dh as usize) * 4);
            }
        }
    }

    // 3. Direct downsampler edge-case fuzzing on raw dimensions + truncated buffers.
    if data.len() >= 2 {
        let w = u32::from(data[0]).clamp(1, 64);
        let h = u32::from(data[1]).clamp(1, 64);
        let (down, dw, dh) = fuzz_downsample_rgba8_half(&data[2..], w, h);
        assert_eq!(down.len(), (dw as usize) * (dh as usize) * 4);
    }
});
