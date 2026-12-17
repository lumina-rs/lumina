//! Where the time and the memory go in the raster image path.
//!
//! `View::raster_image` hashes its bytes on every rebuild, decodes them at
//! native resolution, and builds a mip chain by halving that buffer with CPU
//! Lanczos3 — all inside the frame that first sees the image. This bench
//! measures each of those stages against the alternative
//! `docs/implementation_plans/RASTER_IMAGE_PIPELINE_PLAN.md` proposes:
//! decoding once and downscaling to the ladder step the layout box needs.
//!
//! Run with `cargo bench --bench raster_image`. Fixtures are generated once
//! into the target directory and reused.
//!
//! What this does not measure: `queue.write_texture` upload cost, which needs
//! a device and is a staging-buffer memcpy either way. The question this bench
//! exists to answer is which half of the CPU work dominates.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::hash::{Hash, Hasher};
use std::hint::black_box;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};

/// Fixture dimensions, chosen to bracket what an image viewer meets: a screen
/// grab, a phone photo, a full-frame camera export.
const SIZES: &[(&str, u32, u32)] = &[
    ("1MP", 1280, 800),
    ("12MP", 4032, 3024),
    ("50MP", 8192, 6144),
];

/// Decode ladder from the plan: the longest edge of the decoded texture.
const LADDER: &[u32] = &[256, 512, 1024, 2048];

fn main() {
    let dir = fixture_dir();
    std::fs::create_dir_all(&dir).expect("create fixture dir");

    println!("\nraster image pipeline — CPU cost by stage");
    println!("fixtures in {}\n", dir.display());

    for &(name, w, h) in SIZES {
        // A 50 MP PNG is ~100 MB on disk and minutes to encode; JPEG alone
        // carries the large end, where the interesting costs live anyway.
        let formats: &[ImageFormat] = if w * h > 20_000_000 {
            &[ImageFormat::Jpeg]
        } else {
            &[ImageFormat::Jpeg, ImageFormat::Png]
        };
        for &format in formats {
            let bytes = fixture(&dir, name, w, h, format);
            report(name, format, &bytes, w, h);
        }
    }
}

// =============================================================================
// Measurement
// =============================================================================

fn report(name: &str, format: ImageFormat, bytes: &[u8], w: u32, h: u32) {
    let px = w as u64 * h as u64;
    let iters = if px < 2_000_000 { 7 } else { 3 };
    let ext = format_name(format);

    println!(
        "── {name} {ext}  {w}×{h}  {:.1} MB encoded ──",
        bytes.len() as f64 / 1e6
    );

    let hash = bench(iters, || content_hash(bytes));
    let decode_time = bench(iters, || decode(bytes));
    let oriented = bench(iters, || decode_oriented(bytes));

    let native = decode(bytes);
    let mips_native = bench(iters.min(3), || mip_chain(&native));
    let mips_native_box = bench(iters.min(3), || mip_chain_box(&native));

    let today = decode_time + mips_native;

    println!("  content hash (every rebuild)   {}", ms(hash));
    println!("  decode → RGBA                  {}", ms(decode_time));
    println!(
        "  decode + EXIF orientation      {}   ({} over plain decode)",
        ms(oriented),
        ms_signed(oriented, decode_time)
    );
    println!("  mip chain (Lanczos3, native)   {}", ms(mips_native));
    println!("  mip chain (box avg, native)    {}", ms(mips_native_box));
    println!(
        "  ── today, in frame             {}   {:.1} MB resident",
        ms(today),
        resident_bytes(w, h) as f64 / 1e6
    );

    println!("\n  step   box-average    Lanczos3       mips    sized total    resident");
    for &step in LADDER {
        let (tw, th) = step_dims(w, h, step);
        if tw >= w {
            continue; // Ladder step is not a downscale for this fixture.
        }
        let boxed = bench(iters, || image::imageops::thumbnail(&native, tw, th));
        let lanczos = bench(iters.min(3), || {
            image::imageops::resize(&native, tw, th, FilterType::Lanczos3)
        });
        let scaled = image::imageops::thumbnail(&native, tw, th);
        let mips = bench(iters, || mip_chain(&scaled));

        let sized = decode_time + boxed + mips;
        println!(
            "  {step:>4}   {:>11}   {:>9}   {:>8}   {:>12}   {:>8.2} MB",
            ms(boxed),
            ms(lanczos),
            ms(mips),
            ms(sized),
            resident_bytes(tw, th) as f64 / 1e6,
        );
    }
    println!();
}

fn bench<T>(iters: usize, mut f: impl FnMut() -> T) -> Duration {
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let start = Instant::now();
        black_box(f());
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    samples[samples.len() / 2]
}

// =============================================================================
// The stages, as the engine performs them
// =============================================================================

/// `View::raster_image`'s cache key, recomputed on every rebuild
/// (`api/view.rs:622`).
fn content_hash(data: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

/// What `TextureManager::load_image_with_options` does today.
fn decode(bytes: &[u8]) -> RgbaImage {
    image::load_from_memory(bytes)
        .expect("decode fixture")
        .to_rgba8()
}

/// The same decode, honouring EXIF orientation as the plan proposes.
fn decode_oriented(bytes: &[u8]) -> RgbaImage {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .expect("guess format")
        .into_decoder()
        .expect("build decoder");
    let orientation = decoder.orientation().expect("read orientation");
    let mut img = DynamicImage::from_decoder(decoder).expect("decode fixture");
    img.apply_orientation(orientation);
    img.to_rgba8()
}

/// The CPU half of `generate_mipmaps` (`backend/textures.rs:1349`): halve with
/// Lanczos3 down to 1×1. The per-level uploads are left out.
fn mip_chain(base: &RgbaImage) -> u32 {
    halve_to_1x1(base, |img, w, h| {
        image::imageops::resize(img, w, h, FilterType::Lanczos3)
    })
}

/// The same chain built by box-averaging instead. Every level here is exactly
/// a halving, where a box average is a 2×2 mean — the textbook mip filter, and
/// what a GPU does when it generates its own.
fn mip_chain_box(base: &RgbaImage) -> u32 {
    halve_to_1x1(base, image::imageops::thumbnail)
}

fn halve_to_1x1(base: &RgbaImage, mut step: impl FnMut(&RgbaImage, u32, u32) -> RgbaImage) -> u32 {
    let mut current = base.clone();
    let mut levels = 1;
    while current.width() > 1 || current.height() > 1 {
        let w = (current.width() / 2).max(1);
        let h = (current.height() / 2).max(1);
        current = step(&current, w, h);
        levels += 1;
    }
    levels
}

/// RGBA8 plus its full mip chain, which converges on 4/3 of the base.
fn resident_bytes(w: u32, h: u32) -> u64 {
    let (mut w, mut h) = (w, h);
    let mut total = 0u64;
    loop {
        total += w as u64 * h as u64 * 4;
        if w == 1 && h == 1 {
            return total;
        }
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
}

/// Target dimensions for a ladder step, which sizes the longest edge.
fn step_dims(w: u32, h: u32, step: u32) -> (u32, u32) {
    let longest = w.max(h) as f32;
    let factor = (step as f32 / longest).min(1.0);
    (
        ((w as f32 * factor).round() as u32).max(1),
        ((h as f32 * factor).round() as u32).max(1),
    )
}

// =============================================================================
// Fixtures
// =============================================================================

fn fixture_dir() -> PathBuf {
    // CARGO_TARGET_TMPDIR is inside the target directory, already git-ignored.
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bench-fixtures")
}

fn fixture(dir: &Path, name: &str, w: u32, h: u32, format: ImageFormat) -> Vec<u8> {
    let path = dir.join(format!("{name}.{}", format_name(format)));
    if let Ok(bytes) = std::fs::read(&path) {
        return bytes;
    }
    eprintln!("generating {}…", path.display());
    let img = DynamicImage::ImageRgba8(photo_like(w, h));
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), format)
        .expect("encode fixture");
    std::fs::write(&path, &bytes).expect("write fixture");
    bytes
}

/// A deterministic stand-in for a photograph: wide smooth gradients, mid-scale
/// structure, fine grain, and hard edges. Entropy matters — a flat field
/// decodes far faster than a real photo and would flatter the current path.
fn photo_like(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    let (fw, fh) = (w as f32, h as f32);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / fw, y as f32 / fh);

            // Wide gradients: the low-frequency content JPEG compresses well.
            let mut r = 0.30 + 0.45 * u;
            let mut g = 0.35 + 0.40 * v;
            let mut b = 0.55 - 0.25 * (u + v) * 0.5;

            // Mid-scale structure, bilinear over a coarse noise lattice.
            r += 0.18 * (smooth_noise(x, y, 32) - 0.5);
            g += 0.18 * (smooth_noise(x + 977, y + 311, 32) - 0.5);
            b += 0.18 * (smooth_noise(x + 131, y + 787, 32) - 0.5);

            // Fine grain: the high-frequency content that costs entropy coding.
            let grain = (noise(x, y) as f32 / u32::MAX as f32) - 0.5;
            r += 0.05 * grain;
            g += 0.05 * grain;
            b += 0.05 * grain;

            // Hard edges, so the resamplers meet something to alias on.
            if ((x / 97) + (y / 89)) % 7 == 0 {
                r *= 0.45;
                g *= 0.45;
                b *= 0.55;
            }

            img.put_pixel(x, y, image::Rgba([byte(r), byte(g), byte(b), 255]));
        }
    }
    img
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn noise(x: u32, y: u32) -> u32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2545_F491);
    h ^= h >> 13;
    h
}

/// Value noise on a `cell`-pixel lattice, bilinearly interpolated to [0, 1].
fn smooth_noise(x: u32, y: u32, cell: u32) -> f32 {
    let (cx, cy) = (x / cell, y / cell);
    let fx = (x % cell) as f32 / cell as f32;
    let fy = (y % cell) as f32 / cell as f32;
    let at = |ix: u32, iy: u32| noise(ix, iy) as f32 / u32::MAX as f32;
    let (a, b) = (at(cx, cy), at(cx + 1, cy));
    let (c, d) = (at(cx, cy + 1), at(cx + 1, cy + 1));
    let top = a + (b - a) * fx;
    let bottom = c + (d - c) * fx;
    top + (bottom - top) * fy
}

// =============================================================================
// Formatting
// =============================================================================

fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Png => "png",
        other => panic!("no fixture extension for {other:?}"),
    }
}

fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1e3)
}

fn ms_signed(a: Duration, b: Duration) -> String {
    let delta = a.as_secs_f64() * 1e3 - b.as_secs_f64() * 1e3;
    format!("{delta:+.2} ms")
}
