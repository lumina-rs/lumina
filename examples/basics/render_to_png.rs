//! Example: Render quads to PNG files using headless GPU rendering.
//!
//! This example demonstrates the headless testing infrastructure by
//! rendering various quad configurations and saving them as PNG images.
//!
//! It showcases both basic rendering and the material system for effects
//! like shadows, borders, and gradients.
//!
//! Run with: cargo run --example render_to_png
//!
//! Output files will be created in the current directory:
//! - simple_quad.png
//! - rounded_rect.png
//! - shadow_demo.png
//! - border_demo.png
//! - multiple_quads.png
//! - colorful_grid.png

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::{Color, HeadlessConfig, HeadlessContext, Quad};

fn main() {
    println!("Lumina Headless Rendering Demo");
    println!("==============================\n");

    // Run the async rendering
    pollster::block_on(render_all());
}

async fn render_all() {
    // Create headless context (400x300 for reasonable file sizes)
    let config = HeadlessConfig::new(400, 300);
    let mut ctx = HeadlessContext::new(config)
        .await
        .expect("Failed to create headless context");

    println!("GPU Context created successfully!");
    println!("Rendering to 400x300 pixels\n");

    // 1. Simple red quad
    render_simple_quad(&mut ctx);

    // 2. Rounded rectangle
    render_rounded_rect(&mut ctx);

    // 3. Shadow demo
    render_shadow(&mut ctx);

    // 4. Border demo
    render_border(&mut ctx);

    // 5. Multiple quads
    render_multiple_quads(&mut ctx);

    // 6. Colorful grid with shadows
    render_colorful_grid(&mut ctx);

    println!("\nAll images rendered successfully!");
}

fn save_png(ctx: &HeadlessContext, filename: &str) {
    ctx.save_png(filename).expect("Failed to save PNG");
    println!("  Saved: {}", filename);
}

fn render_simple_quad(ctx: &mut HeadlessContext) {
    println!("1. Simple red quad...");

    let instances = vec![
        Quad::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::srgba(1.0, 0.2, 0.2, 1.0))
            .to_instance(ctx.compositor_mut()),
    ];

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("Failed to render");
    save_png(ctx, "simple_quad.png");
}

fn render_rounded_rect(ctx: &mut HeadlessContext) {
    println!("2. Rounded rectangle...");

    let instances = vec![
        Quad::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::srgba(0.2, 0.6, 1.0, 1.0))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .to_instance(ctx.compositor_mut()),
    ];

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("Failed to render");
    save_png(ctx, "rounded_rect.png");
}

fn render_shadow(ctx: &mut HeadlessContext) {
    println!("3. Shadow demo...");

    // Materials are automatically registered by the compositor
    let instances = vec![
        Quad::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::srgba(0.98, 0.98, 0.98, 1.0))
            .corner_radii([12.0, 12.0, 12.0, 12.0])
            .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [4.0, 4.0])
            .to_instance(ctx.compositor_mut()),
    ];

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("Failed to render");
    save_png(ctx, "shadow_demo.png");
}

fn render_border(ctx: &mut HeadlessContext) {
    println!("4. Border demo...");

    let instances = vec![
        Quad::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::srgba(1.0, 1.0, 1.0, 1.0))
            .corner_radii([16.0, 16.0, 16.0, 16.0])
            .border(3.0, Color::srgba(0.2, 0.5, 0.9, 1.0))
            .to_instance(ctx.compositor_mut()),
    ];

    ctx.render(
        &instances,
        wgpu::Color {
            r: 0.95,
            g: 0.95,
            b: 0.95,
            a: 1.0,
        },
    )
    .expect("Failed to render");
    save_png(ctx, "border_demo.png");
}

fn render_multiple_quads(ctx: &mut HeadlessContext) {
    println!("5. Multiple quads with materials...");

    let compositor = ctx.compositor_mut();

    let instances = vec![
        // Background card with shadow
        Quad::new()
            .at(50.0, 50.0)
            .size(300.0, 200.0)
            .color(Color::srgba(0.98, 0.98, 0.98, 1.0))
            .corner_radii([16.0, 16.0, 16.0, 16.0])
            .shadow(16.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [0.0, 4.0])
            .to_instance(compositor),
        // Red button
        Quad::new()
            .at(70.0, 180.0)
            .size(80.0, 40.0)
            .color(Color::srgba(0.9, 0.3, 0.3, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [0.0, 2.0])
            .to_instance(compositor),
        // Green button
        Quad::new()
            .at(160.0, 180.0)
            .size(80.0, 40.0)
            .color(Color::srgba(0.3, 0.8, 0.4, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [0.0, 2.0])
            .to_instance(compositor),
        // Blue button
        Quad::new()
            .at(250.0, 180.0)
            .size(80.0, 40.0)
            .color(Color::srgba(0.3, 0.5, 0.9, 1.0))
            .corner_radii([8.0, 8.0, 8.0, 8.0])
            .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.2), [0.0, 2.0])
            .to_instance(compositor),
    ];

    ctx.render(
        &instances,
        wgpu::Color {
            r: 0.9,
            g: 0.9,
            b: 0.92,
            a: 1.0,
        },
    )
    .expect("Failed to render");
    save_png(ctx, "multiple_quads.png");
}

fn render_colorful_grid(ctx: &mut HeadlessContext) {
    println!("6. Colorful grid with shadows...");

    let compositor = ctx.compositor_mut();

    let mut instances = Vec::new();
    let colors = [
        [0.9, 0.3, 0.3, 1.0], // Red
        [0.3, 0.8, 0.4, 1.0], // Green
        [0.3, 0.5, 0.9, 1.0], // Blue
        [0.9, 0.7, 0.2, 1.0], // Yellow
        [0.7, 0.3, 0.8, 1.0], // Purple
        [0.2, 0.8, 0.8, 1.0], // Cyan
    ];

    for row in 0..3 {
        for col in 0..4 {
            let idx = (row * 4 + col) % colors.len();
            let c = colors[idx];
            instances.push(
                Quad::new()
                    .at(20.0 + col as f32 * 95.0, 20.0 + row as f32 * 90.0)
                    .size(85.0, 80.0)
                    .color(Color::srgba(c[0], c[1], c[2], c[3]))
                    .corner_radii([12.0, 12.0, 12.0, 12.0])
                    .shadow(8.0, Color::srgba(0.0, 0.0, 0.0, 0.15), [3.0, 3.0])
                    .to_instance(compositor),
            );
        }
    }

    ctx.render(&instances, wgpu::Color::WHITE)
        .expect("Failed to render");
    save_png(ctx, "colorful_grid.png");
}
