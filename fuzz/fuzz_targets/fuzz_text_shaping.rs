#![no_main]

use libfuzzer_sys::fuzz_target;
use lumina::text::TextRenderer;

fuzz_target!(|data: &[u8]| {
    if data.len() < 12 || data.len() > 8192 {
        return;
    }

    let raw_size = f32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let raw_lh = f32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let raw_width = f32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    let text = String::from_utf8_lossy(&data[12..]);

    let font_size = if raw_size.is_finite() {
        raw_size.clamp(1.0, 256.0)
    } else {
        16.0
    };
    let line_height = if raw_lh.is_finite() {
        raw_lh.clamp(1.0, 512.0)
    } else {
        24.0
    };
    let max_width = if raw_width.is_finite() && raw_width > 0.0 {
        Some(raw_width.clamp(1.0, 4096.0))
    } else {
        None
    };

    let mut renderer = TextRenderer::new_bundled();
    let buffer = match max_width {
        Some(w) => renderer.create_buffer_with_width(text.as_ref(), font_size, line_height, w),
        None => renderer.create_buffer(text.as_ref(), font_size, line_height),
    };
    let _ = renderer.get_cursor_pos(&buffer, 0);
    let _ = renderer.get_cursor_pos(&buffer, text.len());
    let _ = renderer.hit_test(&buffer, 10.0, 10.0);
});
