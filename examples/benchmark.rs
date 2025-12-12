//! Stress test rendering 10,000 quads.

use lumina::api::{Color, Style, View};
use std::time::Instant;

fn main() {
    env_logger::init();

    println!("Lumina Benchmark - 10,000 Quads");
    println!("================================");

    let start = Instant::now();

    // Create 10,000 views with varied styles
    let views: Vec<View> = (0..10_000)
        .map(|i| {
            let hue = (i as f32 / 10_000.0) * 360.0;
            let color = hsl_to_rgb(hue, 0.7, 0.5);

            View::new().style(
                Style::new()
                    .background(color)
                    .corner_radius((i % 20) as f32)
                    .shadow(
                        if i % 10 == 0 { 8.0 } else { 0.0 },
                        Color::BLACK.with_alpha(0.2),
                        [2.0, 4.0],
                    ),
            )
        })
        .collect();

    let creation_time = start.elapsed();
    println!("View creation: {:?}", creation_time);
    println!("Views created: {}", views.len());
    println!();
    println!("GPU rendering benchmark coming in Phase 1");
}

/// Simple HSL to RGB conversion for benchmark variety
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    Color::new(r + m, g + m, b + m, 1.0)
}
