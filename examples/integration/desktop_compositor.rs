//! Desktop compositor example demonstrating automatic occlusion culling.
//!
//! This example simulates a desktop compositor with:
//! - Wallpaper layer (z=0)
//! - Application windows (z=10-20)
//! - Dock panel (z=100)
//!
//! **Key insight:** Occlusion culling is AUTOMATIC with Lumina's Renderer API.
//! Opaque quads (alpha = 1.0) automatically block quads behind them.
//! No manual tracking required - just call `renderer.frame().quads().present()`.
//!
//! The demo shows:
//! - Automatic culling when fullscreen window covers wallpaper
//! - Terminal window behind browser is also culled when occluded
//! - Toggle to disable culling and see all layers rendered
//!
//! Controls:
//! - Space: Toggle fullscreen window
//! - D: Toggle dock visibility
//! - O: Toggle occlusion culling (to see performance difference)
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(feature = "text")]
use lumina::RenderLayer;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::compositor::OcclusionTracker;
use lumina::layout::Rect;
use lumina::{Color, Quad};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// ============================================================================
// Layer System
// ============================================================================

/// Z-index constants for layer ordering
mod z_order {
    pub const WALLPAPER: f32 = 0.0;
    pub const TERMINAL: f32 = 10.0;
    pub const BROWSER: f32 = 11.0;
    pub const DOCK: f32 = 100.0;
}

// ============================================================================
// Desktop State
// ============================================================================

struct DesktopState {
    /// Whether fullscreen mode is active
    fullscreen: bool,
    /// Whether dock is visible
    dock_visible: bool,
    /// Whether occlusion culling is enabled (for comparison)
    culling_enabled: bool,
    /// Last computed stats for stdout reporting on toggle
    last_total_quads: usize,
    last_occluded_quads: usize,
}

impl DesktopState {
    fn new() -> Self {
        Self {
            fullscreen: false,
            dock_visible: true,
            culling_enabled: true,
            last_total_quads: 0,
            last_occluded_quads: 0,
        }
    }

    fn count_occluded_quads(
        quads: &[Quad],
        width: f32,
        height: f32,
        compositor: &mut lumina::Compositor,
    ) -> usize {
        let instances: Vec<_> = quads.iter().map(|q| q.to_instance(compositor)).collect();
        let mut tracker = OcclusionTracker::new(width, height);
        tracker.populate_from_instances(&instances);
        instances
            .iter()
            .filter(|q| {
                let rect = Rect::new(q.position[0], q.position[1], q.size[0], q.size[1]);
                tracker.is_fully_occluded(&rect, q.position[2] as i32)
            })
            .count()
    }

    fn print_summary(&self) {
        let culled = if self.culling_enabled {
            self.last_occluded_quads
        } else {
            0
        };
        let drawn = self.last_total_quads.saturating_sub(culled);
        println!(
            "Culling: {} | Fullscreen: {} | Dock: {} | Quads: {} total, {} drawn, {} culled",
            if self.culling_enabled { "ON" } else { "OFF" },
            if self.fullscreen { "ON" } else { "OFF" },
            if self.dock_visible { "ON" } else { "OFF" },
            self.last_total_quads,
            drawn,
            culled,
        );
        if self.culling_enabled && self.fullscreen && culled > 0 {
            println!("  -> Wallpaper and Terminal occluded behind fullscreen Browser");
        }
    }

    /// Build the scene quads based on current state
    fn build_scene(&self, width: f32, height: f32) -> Vec<Quad> {
        let mut quads = Vec::new();

        // Wallpaper - full screen gradient (opaque, z=0)
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .z(z_order::WALLPAPER)
                .size(width, height)
                .gradient(Color::srgb(0.05, 0.1, 0.25), Color::srgb(0.15, 0.25, 0.45)),
        );

        // Terminal window (opaque, z=10)
        // When browser is fullscreen, this gets culled automatically
        quads.push(
            Quad::new()
                .at(50.0, 50.0)
                .z(z_order::TERMINAL)
                .size(400.0, 300.0)
                .color(Color::srgb(0.12, 0.12, 0.12))
                .corner_radius(8.0)
                .border(1.0, Color::srgb(0.3, 0.3, 0.3)),
        );

        // Terminal title bar
        quads.push(
            Quad::new()
                .at(50.0, 50.0)
                .z(z_order::TERMINAL + 0.1)
                .size(400.0, 28.0)
                .color(Color::srgb(0.18, 0.18, 0.18))
                .corner_radii([8.0, 8.0, 0.0, 0.0]),
        );

        // Browser window (opaque, z=11)
        let (browser_x, browser_y, browser_w, browser_h) = if self.fullscreen {
            (0.0, 0.0, width, height)
        } else {
            (200.0, 100.0, 600.0, 450.0)
        };

        quads.push(
            Quad::new()
                .at(browser_x, browser_y)
                .z(z_order::BROWSER)
                .size(browser_w, browser_h)
                .color(Color::srgb(0.96, 0.96, 0.96))
                .corner_radius(if self.fullscreen { 0.0 } else { 8.0 }),
        );

        // Browser address bar
        if !self.fullscreen {
            quads.push(
                Quad::new()
                    .at(browser_x, browser_y)
                    .z(z_order::BROWSER + 0.1)
                    .size(browser_w, 40.0)
                    .color(Color::srgb(0.88, 0.88, 0.88))
                    .corner_radii([8.0, 8.0, 0.0, 0.0]),
            );
        }

        // Dock panel (opaque, z=100)
        if self.dock_visible {
            let dock_width = 600.0;
            let dock_height = 60.0;
            let dock_x = (width - dock_width) / 2.0;
            let dock_y = height - dock_height - 15.0;

            quads.push(
                Quad::new()
                    .at(dock_x, dock_y)
                    .z(z_order::DOCK)
                    .size(dock_width, dock_height)
                    .color(Color::srgba(0.15, 0.15, 0.18, 1.0))
                    .corner_radius(16.0)
                    .shadow(20.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 4.0]),
            );

            // Dock icons (simple colored squares)
            let icon_size = 40.0;
            let icon_spacing = 55.0;
            let icons_start = dock_x + (dock_width - icon_spacing * 6.0) / 2.0 + 10.0;
            let icon_y = dock_y + (dock_height - icon_size) / 2.0;

            let icon_colors = [
                Color::srgb(0.2, 0.6, 0.95),  // Blue
                Color::srgb(0.95, 0.4, 0.3),  // Red
                Color::srgb(0.3, 0.8, 0.4),   // Green
                Color::srgb(0.95, 0.75, 0.2), // Yellow
                Color::srgb(0.7, 0.4, 0.9),   // Purple
                Color::srgb(0.95, 0.5, 0.1),  // Orange
            ];

            for (i, color) in icon_colors.iter().enumerate() {
                quads.push(
                    Quad::new()
                        .at(icons_start + i as f32 * icon_spacing, icon_y)
                        .z(z_order::DOCK + 0.1)
                        .size(icon_size, icon_size)
                        .color(*color)
                        .corner_radius(10.0),
                );
            }
        }

        quads
    }
}

// ============================================================================
// Application
// ============================================================================

struct DesktopCompositorApp {
    desktop: DesktopState,
}

impl DesktopCompositorApp {
    fn new() -> Self {
        Self {
            desktop: DesktopState::new(),
        }
    }
}

impl App for DesktopCompositorApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        // Occlusion culling is enabled by default!
        // But we provide a toggle to demonstrate the difference
        if !self.desktop.culling_enabled {
            renderer.compositor_mut().disable_occlusion_culling();
        }

        println!("Desktop Compositor - Automatic Occlusion Culling Demo");
        println!("=====================================================");
        println!();
        println!("Occlusion culling is AUTOMATIC with Lumina's Renderer API.");
        println!("Opaque quads automatically block quads behind them.");
        println!();
        println!("Controls:");
        println!("  Space  - Toggle fullscreen window");
        println!("  D      - Toggle dock visibility");
        println!("  O      - Toggle occlusion culling (compare performance)");
        println!("  Q/Esc  - Quit");
        println!();
        println!("Try: Press Space to go fullscreen, then toggle O to see culling effect.");
        Ok(())
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::KeyQ) | PhysicalKey::Code(KeyCode::Escape) => {
                    cx.exit();
                }
                PhysicalKey::Code(KeyCode::Space) => {
                    self.desktop.fullscreen = !self.desktop.fullscreen;
                    let (w, h) = cx.renderer.size();
                    let scene = self.desktop.build_scene(w, h);
                    self.desktop.last_total_quads = scene.len();
                    self.desktop.last_occluded_quads = DesktopState::count_occluded_quads(
                        &scene,
                        w,
                        h,
                        cx.renderer.compositor_mut(),
                    );
                    self.desktop.print_summary();
                }
                PhysicalKey::Code(KeyCode::KeyD) => {
                    self.desktop.dock_visible = !self.desktop.dock_visible;
                    let (w, h) = cx.renderer.size();
                    let scene = self.desktop.build_scene(w, h);
                    self.desktop.last_total_quads = scene.len();
                    self.desktop.last_occluded_quads = DesktopState::count_occluded_quads(
                        &scene,
                        w,
                        h,
                        cx.renderer.compositor_mut(),
                    );
                    self.desktop.print_summary();
                }
                PhysicalKey::Code(KeyCode::KeyO) => {
                    self.desktop.culling_enabled = !self.desktop.culling_enabled;
                    if self.desktop.culling_enabled {
                        cx.renderer.compositor_mut().enable_occlusion_culling();
                    } else {
                        cx.renderer.compositor_mut().disable_occlusion_culling();
                    }
                    let (w, h) = cx.renderer.size();
                    let scene = self.desktop.build_scene(w, h);
                    self.desktop.last_total_quads = scene.len();
                    self.desktop.last_occluded_quads = DesktopState::count_occluded_quads(
                        &scene,
                        w,
                        h,
                        cx.renderer.compositor_mut(),
                    );
                    self.desktop.print_summary();
                }
                _ => {}
            }
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let width = frame.width;
        let height = frame.height;

        // Build scene - all the occlusion culling happens automatically!
        #[cfg_attr(not(feature = "text"), allow(unused_mut))]
        let mut quads = self.desktop.build_scene(width, height);
        let total_quads = quads.len();
        let occluded_quads = DesktopState::count_occluded_quads(
            &quads,
            width,
            height,
            frame.renderer.compositor_mut(),
        );
        self.desktop.last_total_quads = total_quads;
        self.desktop.last_occluded_quads = occluded_quads;

        #[cfg(feature = "text")]
        {
            let culled = if self.desktop.culling_enabled {
                occluded_quads
            } else {
                0
            };
            let drawn = total_quads.saturating_sub(culled);

            // Window labels
            if !self.desktop.fullscreen {
                frame
                    .renderer
                    .text("Terminal (z=10)")
                    .at(62.0, 56.0)
                    .size(13.0)
                    .color(Color::srgb(0.85, 0.88, 0.92))
                    .z(z_order::TERMINAL + 0.2)
                    .queue();
                frame
                    .renderer
                    .text("$ lumina-compositor --occlusion")
                    .at(66.0, 92.0)
                    .size(13.0)
                    .color(Color::srgb(0.45, 0.9, 0.55))
                    .z(z_order::TERMINAL + 0.2)
                    .queue();
                frame
                    .renderer
                    .text("Browser (z=11) — lumina://desktop")
                    .at(216.0, 112.0)
                    .size(14.0)
                    .color(Color::srgb(0.18, 0.2, 0.24))
                    .z(z_order::BROWSER + 0.2)
                    .queue();
            } else {
                frame
                    .renderer
                    .text("Browser — Fullscreen Mode (z=11)")
                    .at(24.0, 24.0)
                    .size(16.0)
                    .color(Color::srgb(0.18, 0.2, 0.24))
                    .z(z_order::BROWSER + 0.2)
                    .queue();
                let body_note = if self.desktop.culling_enabled {
                    "Wallpaper and Terminal behind this window are occluded and skipped."
                } else {
                    "Occlusion culling is OFF: Wallpaper and Terminal are still rendered behind."
                };
                frame
                    .renderer
                    .text(body_note)
                    .at(24.0, 52.0)
                    .size(14.0)
                    .color(Color::srgb(0.32, 0.36, 0.42))
                    .z(z_order::BROWSER + 0.2)
                    .queue();
            }

            if self.desktop.dock_visible {
                let dock_width = 600.0;
                let dock_height = 60.0;
                let dock_x = (width - dock_width) / 2.0;
                let dock_y = height - dock_height - 15.0;
                frame
                    .renderer
                    .text("Dock")
                    .at(dock_x + 22.0, dock_y + 21.0)
                    .size(14.0)
                    .color(Color::srgb(0.82, 0.85, 0.9))
                    .z(z_order::DOCK + 0.2)
                    .queue();
            }

            // Floating HUD card (top-right, above all windows)
            let hud_w = 470.0;
            let hud_h = 84.0;
            let hud_x = (width - hud_w - 16.0).max(16.0);
            let hud_y = 16.0;
            quads.push(
                Quad::new()
                    .at(hud_x, hud_y)
                    .size(hud_w, hud_h)
                    .color(Color::srgba(0.07, 0.09, 0.14, 0.9))
                    .corner_radius(10.0)
                    .border(
                        1.0,
                        if self.desktop.culling_enabled {
                            Color::srgba(0.35, 0.85, 0.55, 0.6)
                        } else {
                            Color::srgba(0.95, 0.55, 0.3, 0.6)
                        },
                    )
                    .layer(RenderLayer::Overlay),
            );

            let line1 = format!(
                "Occlusion Culling: {} | Fullscreen: {} | Dock: {}",
                if self.desktop.culling_enabled {
                    "ON"
                } else {
                    "OFF"
                },
                if self.desktop.fullscreen { "ON" } else { "OFF" },
                if self.desktop.dock_visible {
                    "ON"
                } else {
                    "OFF"
                },
            );
            let line2 = if self.desktop.culling_enabled {
                format!("Scene Quads: {total_quads} | Drawn: {drawn} | Culled: {culled}")
            } else {
                format!(
                    "Scene Quads: {total_quads} | Drawn: {drawn} | Culled: 0 ({occluded_quads} cullable)"
                )
            };
            frame
                .renderer
                .text(&line1)
                .at(hud_x + 14.0, hud_y + 11.0)
                .size(13.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text(&line2)
                .at(hud_x + 14.0, hud_y + 34.0)
                .size(13.0)
                .color(if culled > 0 {
                    Color::srgb(0.45, 0.95, 0.65)
                } else {
                    Color::srgb(0.95, 0.82, 0.45)
                })
                .layer(RenderLayer::Overlay)
                .queue();
            frame
                .renderer
                .text("Space: Fullscreen | D: Dock | O: Occlusion | Q/Esc: Quit")
                .at(hud_x + 14.0, hud_y + 57.0)
                .size(12.0)
                .color(Color::srgb(0.72, 0.78, 0.88))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        let clear_color = wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, 0.0)?
            .quads(&quads)
            .present()?;

        Ok(())
    }
}

fn main() {
    AppLoop::new("Desktop Compositor - Automatic Occlusion Culling")
        .size(1280, 720)
        .run(DesktopCompositorApp::new())
        .expect("event loop failed");
}
