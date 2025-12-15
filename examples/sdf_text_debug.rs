//! Debug tool for SDF text positioning.
//!
//! Renders both raster and SDF text to PNG for visual comparison, enabling:
//! - Automated visual debugging without manual screenshots
//! - Golden image tests for text rendering
//! - CI pipeline validation of text output
//!
//! Run with: cargo run --example sdf_text_debug --features text-sdf
//!
//! Output files:
//! - debug_raster_text.png    - Raster text at various sizes
//! - debug_sdf_text.png       - SDF text at various sizes
//! - debug_text_comparison.png - Side-by-side comparison
//! - debug_styled_text.png    - Styled text with outlines/shadows

use lumina::{HeadlessTextRenderer, TextStyle};

fn main() {
    println!("Lumina Headless Text Rendering Debug");
    println!("====================================\n");

    pollster::block_on(run_debug());
}

async fn run_debug() {
    // Create headless text renderer (800x600 for good visibility)
    let mut renderer = HeadlessTextRenderer::new(800, 600)
        .await
        .expect("Failed to create headless text renderer");

    println!("Headless text renderer created successfully!");
    println!("Rendering to 800x600 pixels\n");

    // Test strings at various sizes
    let test_strings = [
        "Hello, Lumina!",
        "Resolution Independent",
        "ABCDEFGHIJ",
        "The quick brown fox",
    ];

    // 1. Render raster text at various sizes
    render_raster_text(&mut renderer, &test_strings);

    // 2. Render SDF text at various sizes (requires text-sdf feature)
    #[cfg(feature = "text-sdf")]
    render_sdf_text(&mut renderer, &test_strings);

    // 3. Side-by-side comparison
    #[cfg(feature = "text-sdf")]
    render_comparison(&mut renderer);

    // 4. Styled text demo
    render_styled_text(&mut renderer);

    println!("\nAll debug images rendered successfully!");
    println!("Check the current directory for PNG files.");
}

fn render_raster_text(renderer: &mut HeadlessTextRenderer, strings: &[&str]) {
    println!("1. Rendering raster text...");

    // Dark background for light text
    renderer.clear([0.1, 0.1, 0.15, 1.0]);

    // Title
    renderer.render_text("Raster Text Demo", 32.0, [20.0, 30.0], [1.0, 1.0, 1.0, 1.0]);

    // Render each test string at different sizes
    let sizes = [14.0, 18.0, 24.0, 32.0];

    for (i, (text, size)) in strings.iter().zip(sizes.iter()).enumerate() {
        let y = 100.0 + i as f32 * 80.0;

        // Size label
        renderer.render_text(
            &format!("{}px:", *size as i32),
            14.0,
            [20.0, y],
            [0.6, 0.6, 0.6, 1.0],
        );

        // The text
        renderer.render_text(text, *size, [100.0, y], [1.0, 1.0, 1.0, 1.0]);
    }

    // Footer
    renderer.render_text(
        "Standard raster rendering - may blur when scaled",
        12.0,
        [20.0, 560.0],
        [0.5, 0.5, 0.5, 1.0],
    );

    save_png(renderer, "debug_raster_text.png");
}

#[cfg(feature = "text-sdf")]
fn render_sdf_text(renderer: &mut HeadlessTextRenderer, strings: &[&str]) {
    println!("2. Rendering SDF text...");

    renderer.clear([0.1, 0.1, 0.15, 1.0]);

    // Title (using raster for now since it's simpler)
    renderer.render_text("SDF Text Demo", 32.0, [20.0, 30.0], [1.0, 1.0, 1.0, 1.0]);

    // Render each test string at different target sizes
    // Note: font_size is for layout, target_size is render size
    let sizes = [14.0, 18.0, 24.0, 32.0];

    for (i, (text, size)) in strings.iter().zip(sizes.iter()).enumerate() {
        let y = 100.0 + i as f32 * 80.0;

        // Size label (raster)
        renderer.render_text(
            &format!("{}px:", *size as i32),
            14.0,
            [20.0, y],
            [0.6, 0.6, 0.6, 1.0],
        );

        // The SDF text
        renderer.render_sdf_text(
            text,
            24.0,   // base font size (for layout)
            *size,  // target render size
            [100.0, y],
            [1.0, 1.0, 1.0, 1.0],
        );
    }

    // Footer
    renderer.render_text(
        "SDF rendering - sharp at any scale, resolution independent",
        12.0,
        [20.0, 560.0],
        [0.5, 0.5, 0.5, 1.0],
    );

    save_png(renderer, "debug_sdf_text.png");
}

#[cfg(feature = "text-sdf")]
fn render_comparison(renderer: &mut HeadlessTextRenderer) {
    println!("3. Rendering side-by-side comparison...");

    renderer.clear([0.1, 0.1, 0.15, 1.0]);

    // Title
    renderer.render_text(
        "Raster vs SDF Text Comparison",
        28.0,
        [20.0, 30.0],
        [1.0, 1.0, 1.0, 1.0],
    );

    // Column headers
    renderer.render_text("Raster", 18.0, [150.0, 80.0], [0.8, 0.8, 0.4, 1.0]);
    renderer.render_text("SDF", 18.0, [500.0, 80.0], [0.4, 0.8, 0.8, 1.0]);

    // Divider line (using a small text character as a hack)
    renderer.render_text(
        "-----------------------------------------------------------------------------------------------------------",
        10.0,
        [20.0, 105.0],
        [0.3, 0.3, 0.3, 1.0],
    );

    let test_text = "Lumina";
    let sizes = [16.0, 24.0, 36.0, 48.0];

    for (i, size) in sizes.iter().enumerate() {
        let y = 140.0 + i as f32 * 100.0;

        // Size label
        renderer.render_text(
            &format!("{}px", *size as i32),
            14.0,
            [20.0, y + 10.0],
            [0.6, 0.6, 0.6, 1.0],
        );

        // Raster text (left side)
        renderer.render_text(test_text, *size, [100.0, y], [1.0, 1.0, 1.0, 1.0]);

        // SDF text (right side)
        renderer.render_sdf_text(test_text, 24.0, *size, [450.0, y], [1.0, 1.0, 1.0, 1.0]);
    }

    save_png(renderer, "debug_text_comparison.png");
}

fn render_styled_text(renderer: &mut HeadlessTextRenderer) {
    println!("4. Rendering styled text...");

    renderer.clear([0.15, 0.15, 0.2, 1.0]);

    // Title
    renderer.render_text(
        "Styled Text Effects",
        28.0,
        [20.0, 30.0],
        [1.0, 1.0, 1.0, 1.0],
    );

    // Plain white text
    renderer.render_text("Plain Text", 24.0, [50.0, 100.0], [1.0, 1.0, 1.0, 1.0]);

    // Text with outline
    let outline_style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0])
        .outline([0.2, 0.4, 0.8, 1.0], 2.0);
    renderer.render_styled_text("Text with Outline", 24.0, [50.0, 180.0], outline_style);

    // Text with shadow
    let shadow_style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0])
        .shadow([0.0, 0.0, 0.0, 0.7], [3.0, 3.0]);
    renderer.render_styled_text("Text with Shadow", 24.0, [50.0, 260.0], shadow_style);

    // Text with outline and shadow
    let combined_style = TextStyle::new()
        .fill([1.0, 0.9, 0.3, 1.0])  // Gold fill
        .outline([0.4, 0.2, 0.0, 1.0], 2.0)  // Dark outline
        .shadow([0.0, 0.0, 0.0, 0.6], [4.0, 4.0]);
    renderer.render_styled_text("Gold with Effects", 28.0, [50.0, 340.0], combined_style);

    // Italic style
    let italic_style = TextStyle::new()
        .fill([0.8, 0.9, 1.0, 1.0])
        .italic(-0.25);
    renderer.render_styled_text("Synthetic Italic", 24.0, [50.0, 420.0], italic_style);

    // Game-style title
    let game_style = TextStyle::new()
        .fill([1.0, 0.2, 0.2, 1.0])  // Red
        .outline([0.0, 0.0, 0.0, 1.0], 3.0)  // Black outline
        .shadow([0.0, 0.0, 0.0, 0.8], [5.0, 5.0]);
    renderer.render_styled_text("GAME OVER", 36.0, [50.0, 500.0], game_style);

    save_png(renderer, "debug_styled_text.png");
}

fn save_png(renderer: &HeadlessTextRenderer, filename: &str) {
    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    let img = image::RgbaImage::from_raw(width, height, pixels)
        .expect("Failed to create image buffer");

    img.save(filename).expect("Failed to save PNG");
    println!("  Saved: {}", filename);
}
