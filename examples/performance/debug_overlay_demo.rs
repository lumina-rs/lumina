//! Debug overlay demo — showcases all three rendering diagnostics features.
//!
//! This example renders a variety of shapes at different z-indices and materials,
//! then lets you cycle through debug overlay modes to visualize GPU-side state.
//!
//! # Controls
//!
//! - **0**: Normal rendering (no overlay)
//! - **1**: Z-index heatmap (blue=back, red=front)
//! - **2**: Render layer view (color by layer)
//! - **3**: Material ID view (unique color per material)
//! - **4**: Wireframe (SDF edge visualization)
//! - **F**: Toggle frame capture logging
//! - **Q/Escape**: Quit
//!
//! # Tracing
//!
//! Run with `RUST_LOG=lumina::compositor::diagnostics=trace` to see buffer upload tracing.
//!
//! # Features
//!
//! Requires: `debug-overlay`, `text`

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{DebugOverlayMode, Quad, RenderLayer};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

/// Creates a scene with diverse shapes for diagnostic visualization.
fn create_scene(width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut quads = Vec::new();

    // --- Background layer shapes (z = 0..20) ---

    // Large backdrop panel
    quads.push(
        Quad::new()
            .at(40.0, 80.0)
            .z(1.0)
            .size(width - 80.0, height - 120.0)
            .color(Color::srgba(0.12, 0.12, 0.18, 1.0))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .shadow(25.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 8.0]),
    );

    // Grid of cards at different z-indices with different materials
    let card_colors = [
        Color::srgba(0.9, 0.3, 0.3, 1.0), // Red
        Color::srgba(0.3, 0.8, 0.4, 1.0), // Green
        Color::srgba(0.3, 0.5, 0.9, 1.0), // Blue
        Color::srgba(0.9, 0.7, 0.2, 1.0), // Gold
        Color::srgba(0.7, 0.3, 0.9, 1.0), // Purple
        Color::srgba(0.2, 0.8, 0.8, 1.0), // Cyan
    ];

    for (i, color) in card_colors.iter().enumerate() {
        let col = i % 3;
        let row = i / 3;
        let x = 80.0 + col as f32 * 220.0;
        let y = 120.0 + row as f32 * 180.0;
        let z = 2.0 + i as f32 * 3.0; // z = 2, 5, 8, 11, 14, 17

        // Subtle animation per card
        let phase = i as f32 * 0.5;
        let bob = (time * 1.5 + phase).sin() * 4.0;

        quads.push(
            Quad::new()
                .at(x, y + bob)
                .z(z)
                .size(190.0, 140.0)
                .color(*color)
                .corner_radii([12.0, 12.0, 12.0, 12.0])
                .border(1.5, Color::srgba(1.0, 1.0, 1.0, 0.2))
                .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [3.0, 5.0])
                .material(i as u32 + 1), // Different material per card
        );

        // Inner accent strip (different z, same material group)
        quads.push(
            Quad::new()
                .at(x + 10.0, y + bob + 100.0)
                .z(z + 0.5)
                .size(170.0, 30.0)
                .color(Color::srgba(
                    color.r * 0.7,
                    color.g * 0.7,
                    color.b * 0.7,
                    0.8,
                ))
                .corner_radii([6.0, 6.0, 6.0, 6.0])
                .material(i as u32 + 1),
        );
    }

    // --- Foreground layer shapes (z = 30..50) ---

    // Floating toolbar
    let toolbar_y = height - 100.0;
    quads.push(
        Quad::new()
            .at(width / 2.0 - 200.0, toolbar_y)
            .z(35.0)
            .size(400.0, 50.0)
            .color(Color::srgba(0.2, 0.2, 0.25, 0.95))
            .corner_radii([25.0, 25.0, 25.0, 25.0])
            .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.15))
            .shadow(15.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [0.0, 5.0])
            .layer(RenderLayer::Foreground)
            .material(10),
    );

    // Toolbar buttons
    for i in 0..5 {
        let bx = width / 2.0 - 170.0 + i as f32 * 75.0;
        let pulse = ((time * 2.0 + i as f32 * 0.3).sin() * 0.5 + 0.5) * 0.3;
        quads.push(
            Quad::new()
                .at(bx, toolbar_y + 10.0)
                .z(36.0 + i as f32 * 0.5)
                .size(55.0, 30.0)
                .color(Color::srgba(0.4 + pulse, 0.4 + pulse, 0.5 + pulse, 1.0))
                .corner_radii([8.0, 8.0, 8.0, 8.0])
                .layer(RenderLayer::Foreground)
                .material(11 + i as u32),
        );
    }

    // --- Overlay layer (z = 80+) ---

    // Floating badge
    let badge_x = width - 120.0;
    let badge_bob = (time * 3.0).sin() * 3.0;
    quads.push(
        Quad::new()
            .at(badge_x, 90.0 + badge_bob)
            .z(80.0)
            .size(80.0, 30.0)
            .color(Color::srgba(1.0, 0.3, 0.3, 1.0))
            .corner_radii([15.0, 15.0, 15.0, 15.0])
            .layer(RenderLayer::Overlay)
            .material(20),
    );

    quads
}

#[derive(Default)]
struct DebugOverlayApp {
    /// Animation clock in visible seconds, advanced by the paced frame
    /// delta — frozen while the window is hidden.
    anim_time: f32,
    current_mode: DebugOverlayMode,
    frame_capture_active: Arc<AtomicBool>,
}

impl DebugOverlayApp {
    fn mode_name(&self) -> &'static str {
        match self.current_mode {
            DebugOverlayMode::None => "Normal",
            DebugOverlayMode::ZIndexHeatmap => "Z-Index Heatmap",
            DebugOverlayMode::RenderLayerView => "Render Layer View",
            DebugOverlayMode::MaterialIdView => "Material ID View",
            DebugOverlayMode::Wireframe => "Wireframe",
        }
    }

    fn set_mode(&mut self, mode: DebugOverlayMode, renderer: &mut lumina::Renderer) {
        self.current_mode = mode;
        renderer.compositor_mut().set_debug_overlay(mode);
        println!("[debug overlay] Mode: {}", self.mode_name());
    }
}

impl App for DebugOverlayApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // Register frame capture callback (Feature 3)
        let capture_active = self.frame_capture_active.clone();
        renderer.compositor_mut().on_frame_capture(move |capture| {
            if capture_active.load(Ordering::Relaxed) {
                println!(
                    "[frame {}] {} phases, {} quads, {} text regions, {} draw calls",
                    capture.frame_number,
                    capture.phases.len(),
                    capture.quad_count,
                    capture.text_region_count,
                    capture.phases.iter().map(|p| p.draw_calls).sum::<u32>(),
                );
            }
        });

        println!("Lumina Debug Overlay Demo");
        println!("========================");
        println!("Press 0-4 to change overlay mode:");
        println!("  0: Normal rendering");
        println!("  1: Z-index heatmap (blue=back, red=front)");
        println!("  2: Render layer view");
        println!("  3: Material ID view");
        println!("  4: Wireframe (SDF edges)");
        println!("  F: Toggle frame capture logging");
        println!("  Q/Escape: Quit");
        println!();
        println!("For buffer upload tracing, run with:");
        println!("  RUST_LOG=lumina::compositor::diagnostics=trace");
        Ok(())
    }

    // Cards bob and buttons pulse continuously; redraw every visible frame.
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        let WindowEvent::KeyboardInput { event, .. } = event else {
            return;
        };
        if !event.state.is_pressed() {
            return;
        }
        match event.physical_key {
            PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => {
                cx.exit();
            }
            PhysicalKey::Code(KeyCode::Digit0) => {
                self.set_mode(DebugOverlayMode::None, cx.renderer);
            }
            PhysicalKey::Code(KeyCode::Digit1) => {
                self.set_mode(DebugOverlayMode::ZIndexHeatmap, cx.renderer);
            }
            PhysicalKey::Code(KeyCode::Digit2) => {
                self.set_mode(DebugOverlayMode::RenderLayerView, cx.renderer);
            }
            PhysicalKey::Code(KeyCode::Digit3) => {
                self.set_mode(DebugOverlayMode::MaterialIdView, cx.renderer);
            }
            PhysicalKey::Code(KeyCode::Digit4) => {
                self.set_mode(DebugOverlayMode::Wireframe, cx.renderer);
            }
            PhysicalKey::Code(KeyCode::KeyF) => {
                let was = self.frame_capture_active.load(Ordering::Relaxed);
                self.frame_capture_active.store(!was, Ordering::Relaxed);
                println!("[frame capture] {}", if !was { "ON" } else { "OFF" });
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        self.anim_time += frame.dt;
        let quads = create_scene(frame.width, frame.height, self.anim_time);

        // Queue HUD text showing current mode
        #[cfg(feature = "text")]
        {
            let mode_text = format!(
                "Mode: {} [0-4]  |  Frame Capture: {} [F]",
                match self.current_mode {
                    DebugOverlayMode::None => "Normal",
                    DebugOverlayMode::ZIndexHeatmap => "Z-Heatmap",
                    DebugOverlayMode::RenderLayerView => "Layers",
                    DebugOverlayMode::MaterialIdView => "Materials",
                    DebugOverlayMode::Wireframe => "Wireframe",
                },
                if self.frame_capture_active.load(Ordering::Relaxed) {
                    "ON"
                } else {
                    "OFF"
                },
            );
            frame
                .renderer
                .text(&mode_text)
                .at(20.0, 20.0)
                .size(14.0)
                .color(Color::WHITE)
                .queue();

            frame
                .renderer
                .text("Debug Overlay Demo")
                .at(20.0, 44.0)
                .size(11.0)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.5))
                .queue();
        }

        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.05,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
                self.anim_time,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    // Initialize tracing — use RUST_LOG to control verbosity:
    // RUST_LOG=lumina::compositor::diagnostics=trace  (buffer upload tracing)
    // RUST_LOG=lumina::compositor::frame_capture=debug (frame capture summaries)
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina - Debug Overlay Demo")
        .size(800, 600)
        .run(DebugOverlayApp::default())
        .expect("event loop failed");
}
