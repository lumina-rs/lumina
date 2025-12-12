//! Example: Render quads to PNG files using headless GPU rendering.
//!
//! This example demonstrates the headless testing infrastructure by
//! rendering various quad configurations and saving them as PNG images.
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

use lumina::backend::buffers::QuadInstance;
use lumina::{HeadlessConfig, HeadlessContext};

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

    // 6. Colorful grid
    render_colorful_grid(&mut ctx);

    println!("\nAll images rendered successfully!");
}

fn save_png(ctx: &HeadlessContext, filename: &str) {
    let pixels = ctx.read_pixels();
    let (width, height) = ctx.dimensions();

    let img = image::RgbaImage::from_raw(width, height, pixels)
        .expect("Failed to create image buffer");

    img.save(filename).expect("Failed to save PNG");
    println!("  Saved: {}", filename);
}

fn render_simple_quad(ctx: &mut HeadlessContext) {
    println!("1. Simple red quad...");

    let instances = vec![QuadInstance {
        position: [100.0, 75.0],
        size: [200.0, 150.0],
        color: [1.0, 0.2, 0.2, 1.0], // Red
        radii: [0.0; 4],
        border_width: 0.0,
        border_color: [0.0; 4],
        shadow_softness: 0.0,
        shadow_color: [0.0; 4],
        shadow_offset: [0.0; 2],
        transform_style: [0.0; 4],
        texture_params: [0.0; 4],
    }];

    ctx.render(&instances, wgpu::Color::WHITE);
    save_png(ctx, "simple_quad.png");
}

fn render_rounded_rect(ctx: &mut HeadlessContext) {
    println!("2. Rounded rectangle...");

    let instances = vec![QuadInstance {
        position: [100.0, 75.0],
        size: [200.0, 150.0],
        color: [0.2, 0.6, 1.0, 1.0], // Blue
        radii: [20.0, 20.0, 20.0, 20.0], // Uniform radius
        border_width: 0.0,
        border_color: [0.0; 4],
        shadow_softness: 0.0,
        shadow_color: [0.0; 4],
        shadow_offset: [0.0; 2],
        transform_style: [0.0; 4],
        texture_params: [0.0; 4],
    }];

    ctx.render(&instances, wgpu::Color::WHITE);
    save_png(ctx, "rounded_rect.png");
}

fn render_shadow(ctx: &mut HeadlessContext) {
    println!("3. Shadow demo...");

    let instances = vec![QuadInstance {
        position: [100.0, 75.0],
        size: [200.0, 150.0],
        color: [0.95, 0.95, 0.95, 1.0], // Light gray card
        radii: [12.0; 4],
        border_width: 0.0,
        border_color: [0.0; 4],
        shadow_softness: 20.0,
        shadow_color: [0.0, 0.0, 0.0, 0.4], // Semi-transparent black
        shadow_offset: [8.0, 8.0],
        transform_style: [0.0; 4],
        texture_params: [0.0; 4],
    }];

    ctx.render(&instances, wgpu::Color::WHITE);
    save_png(ctx, "shadow_demo.png");
}

fn render_border(ctx: &mut HeadlessContext) {
    println!("4. Border demo...");

    let instances = vec![QuadInstance {
        position: [100.0, 75.0],
        size: [200.0, 150.0],
        color: [1.0, 1.0, 1.0, 1.0], // White fill
        radii: [16.0; 4],
        border_width: 4.0,
        border_color: [0.2, 0.7, 0.4, 1.0], // Green border
        shadow_softness: 0.0,
        shadow_color: [0.0; 4],
        shadow_offset: [0.0; 2],
        transform_style: [0.0; 4],
        texture_params: [0.0; 4],
    }];

    ctx.render(&instances, wgpu::Color {
        r: 0.95,
        g: 0.95,
        b: 0.95,
        a: 1.0,
    });
    save_png(ctx, "border_demo.png");
}

fn render_multiple_quads(ctx: &mut HeadlessContext) {
    println!("5. Multiple quads...");

    let instances = vec![
        // Background card with shadow
        QuadInstance {
            position: [50.0, 50.0],
            size: [300.0, 200.0],
            color: [0.98, 0.98, 0.98, 1.0],
            radii: [16.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 15.0,
            shadow_color: [0.0, 0.0, 0.0, 0.2],
            shadow_offset: [4.0, 4.0],
            transform_style: [0.0; 4],
            texture_params: [0.0; 4],
        },
        // Red button
        QuadInstance {
            position: [70.0, 180.0],
            size: [80.0, 40.0],
            color: [0.9, 0.3, 0.3, 1.0],
            radii: [8.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0; 4],
        },
        // Green button
        QuadInstance {
            position: [160.0, 180.0],
            size: [80.0, 40.0],
            color: [0.3, 0.8, 0.4, 1.0],
            radii: [8.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0; 4],
        },
        // Blue button
        QuadInstance {
            position: [250.0, 180.0],
            size: [80.0, 40.0],
            color: [0.3, 0.5, 0.9, 1.0],
            radii: [8.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0; 4],
        },
    ];

    ctx.render(&instances, wgpu::Color {
        r: 0.9,
        g: 0.9,
        b: 0.92,
        a: 1.0,
    });
    save_png(ctx, "multiple_quads.png");
}

fn render_colorful_grid(ctx: &mut HeadlessContext) {
    println!("6. Colorful grid...");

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
            instances.push(QuadInstance {
                position: [20.0 + col as f32 * 95.0, 20.0 + row as f32 * 90.0],
                size: [85.0, 80.0],
                color: colors[idx],
                radii: [12.0; 4],
                border_width: 0.0,
                border_color: [0.0; 4],
                shadow_softness: 8.0,
                shadow_color: [0.0, 0.0, 0.0, 0.15],
                shadow_offset: [3.0, 3.0],
                transform_style: [0.0; 4],
                texture_params: [0.0; 4],
            });
        }
    }

    ctx.render(&instances, wgpu::Color::WHITE);
    save_png(ctx, "colorful_grid.png");
}
