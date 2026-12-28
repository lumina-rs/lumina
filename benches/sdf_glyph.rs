//! Per-glyph cost, face-data resolution cost, and multi-threaded scaling curve
//! for MTSDF glyph generation (`SdfGenerator`).
//!
//! Run with:
//! ```sh
//! cargo bench --bench sdf_glyph --features text-sdf,parallel
//! ```
//!
//! Prints a table rather than asserting; used to calibrate worker caps and the
//! parallel batch-size crossover on the host machine.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumina::text::SdfGenerator;

const INTER_REGULAR_WOFF2: &[u8] = include_bytes!("../fonts/Inter-Regular.woff2");
const NOTO_SC_SUBSET_WOFF2: &[u8] =
    include_bytes!("../tests/fixtures/fonts/noto-sans-sc-subset.woff2");

fn main() {
    let inter_ttf = wuff::decompress_woff2(INTER_REGULAR_WOFF2).expect("decompress Inter");
    let noto_ttf = wuff::decompress_woff2(NOTO_SC_SUBSET_WOFF2).expect("decompress Noto SC subset");

    let inter_glyphs = ascii_glyph_ids(&inter_ttf, 0);
    let noto_glyphs = sample_glyph_ids(&noto_ttf, 0, 100);
    let max_threads = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);

    println!("\nSDF glyph generation — CPU cost and thread scaling");
    println!(
        "available_parallelism = {max_threads}, Inter ASCII = {} glyphs, Noto SC subset = {} glyphs\n",
        inter_glyphs.len(),
        noto_glyphs.len()
    );

    let generator = SdfGenerator::new();

    // 1. Face-data resolution cost: Arc clone vs Vec copy vs parsing FontRef
    let arc_data: Arc<Vec<u8>> = Arc::new(inter_ttf.clone());
    let arc_clone = bench(10_000, || black_box(Arc::clone(&arc_data)));
    let vec_clone = bench(500, || black_box(inter_ttf.clone()));
    let parse_ref = bench(10_000, || {
        use skrifa::MetadataProvider;
        let f = skrifa::FontRef::from_index(&inter_ttf, 0).expect("font");
        black_box(f.metrics(
            skrifa::instance::Size::unscaled(),
            skrifa::instance::LocationRef::default(),
        ));
    });
    println!(
        "── face resolution ({:.2} MB Inter Regular) ──",
        inter_ttf.len() as f64 / 1e6
    );
    println!(
        "  Arc::clone             {:.3} µs",
        arc_clone.as_secs_f64() * 1e6
    );
    println!(
        "  Vec::clone (old path)  {:.3} µs",
        vec_clone.as_secs_f64() * 1e6
    );
    println!(
        "  skrifa::FontRef parse  {:.3} µs\n",
        parse_ref.as_secs_f64() * 1e6
    );

    // 2. Serial per-glyph and full-set cost
    let serial_inter = bench(3, || {
        for &gid in &inter_glyphs {
            black_box(generator.generate_glyph(&inter_ttf, 0, gid));
        }
    });
    let mut worst_inter = Duration::ZERO;
    let mut worst_gid = 0u16;
    let mut total_bytes = 0usize;
    let mut max_bytes = 0usize;
    for &gid in &inter_glyphs {
        let t0 = Instant::now();
        let g = generator.generate_glyph(&inter_ttf, 0, gid);
        let dt = t0.elapsed();
        if dt > worst_inter {
            worst_inter = dt;
            worst_gid = gid;
        }
        if let Some(g) = g {
            total_bytes += g.data.len();
            max_bytes = max_bytes.max(g.data.len());
        }
    }
    println!("── Inter ASCII ({} glyphs, serial) ──", inter_glyphs.len());
    println!(
        "  total: {:.2} ms  (mean {:.3} ms/glyph, worst {:.3} ms gid={worst_gid})",
        serial_inter.as_secs_f64() * 1e3,
        serial_inter.as_secs_f64() * 1e3 / inter_glyphs.len().max(1) as f64,
        worst_inter.as_secs_f64() * 1e3,
    );
    println!(
        "  bitmap bytes: {:.1} KB total, {:.1} KB mean, {:.1} KB max\n",
        total_bytes as f64 / 1024.0,
        total_bytes as f64 / inter_glyphs.len().max(1) as f64 / 1024.0,
        max_bytes as f64 / 1024.0,
    );

    if !noto_glyphs.is_empty() {
        let serial_noto = bench(3, || {
            for &gid in &noto_glyphs {
                black_box(generator.generate_glyph(&noto_ttf, 0, gid));
            }
        });
        println!(
            "── Noto SC subset ({} glyphs, serial) ──",
            noto_glyphs.len()
        );
        println!(
            "  total: {:.2} ms  (mean {:.3} ms/glyph)\n",
            serial_noto.as_secs_f64() * 1e3,
            serial_noto.as_secs_f64() * 1e3 / noto_glyphs.len() as f64,
        );
    }

    // 3. Parallel scaling curve (when compiled with `parallel`)
    #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
    {
        use rayon::prelude::*;

        let mut thread_counts: Vec<usize> = vec![1, 2, 4, 6, 8, 10, 12, 16, 24, 32]
            .into_iter()
            .filter(|&n| n <= max_threads)
            .collect();
        if !thread_counts.contains(&max_threads) {
            thread_counts.push(max_threads);
        }

        println!(
            "── Inter ASCII scaling curve ({} glyphs) ──",
            inter_glyphs.len()
        );
        println!("  threads   wall (ms)   speedup");
        let base_ms = serial_inter.as_secs_f64() * 1e3;
        for &n in &thread_counts {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(n)
                .build()
                .expect("build pool");
            let dt = bench(5, || {
                let out: Vec<_> = pool.install(|| {
                    inter_glyphs
                        .par_iter()
                        .map(|&gid| generator.generate_glyph(&inter_ttf, 0, gid))
                        .collect()
                });
                black_box(out);
            });
            let ms = dt.as_secs_f64() * 1e3;
            println!("  {n:>7}   {ms:>9.2}   {:>6.2}x", base_ms / ms);
        }

        println!(
            "\n── Batch-size crossover (Inter, {} threads vs serial) ──",
            (max_threads.saturating_sub(1)).max(1)
        );
        println!("  batch   serial (ms)   parallel (ms)   speedup");
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads((max_threads.saturating_sub(1)).max(1))
            .build()
            .expect("build pool");
        for &k in &[1usize, 2, 3, 4, 8, 16, 32, inter_glyphs.len()] {
            let slice = &inter_glyphs[..k.min(inter_glyphs.len())];
            let s_dt = bench(5, || {
                let out: Vec<_> = slice
                    .iter()
                    .map(|&gid| generator.generate_glyph(&inter_ttf, 0, gid))
                    .collect();
                black_box(out);
            });
            let p_dt = bench(5, || {
                let out: Vec<_> = pool.install(|| {
                    slice
                        .par_iter()
                        .map(|&gid| generator.generate_glyph(&inter_ttf, 0, gid))
                        .collect()
                });
                black_box(out);
            });
            let s_ms = s_dt.as_secs_f64() * 1e3;
            let p_ms = p_dt.as_secs_f64() * 1e3;
            println!(
                "  {k:>5}   {s_ms:>11.3}   {p_ms:>13.3}   {:>6.2}x",
                s_ms / p_ms
            );
        }
    }
}

fn ascii_glyph_ids(ttf: &[u8], index: u32) -> Vec<u16> {
    use skrifa::MetadataProvider;
    let font = skrifa::FontRef::from_index(ttf, index).expect("font");
    let charmap = font.charmap();
    let mut ids = Vec::new();
    for ch in '\u{0021}'..='\u{007E}' {
        if let Some(gid) = charmap.map(ch) {
            let id = gid.to_u32() as u16;
            if id != 0 && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

fn sample_glyph_ids(ttf: &[u8], index: u32, limit: usize) -> Vec<u16> {
    use skrifa::MetadataProvider;
    let font = skrifa::FontRef::from_index(ttf, index).expect("font");
    let mut ids = Vec::new();
    for (_cp, gid) in font.charmap().mappings() {
        let id = gid.to_u32() as u16;
        if ids.len() < limit && id != 0 && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn bench<R>(iters: usize, mut f: impl FnMut() -> R) -> Duration {
    // Warm one iteration
    black_box(f());
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        black_box(f());
        samples.push(t0.elapsed());
    }
    samples.sort();
    samples[samples.len() / 2]
}
