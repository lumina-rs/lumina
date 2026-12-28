//! Adaptive Vibrancy Demo - Game HUD
//!
//! Demonstrates Lumina's adaptive vibrancy system with a simulated game scene:
//! - Animated background simulating camera pan, explosions, lighting changes
//! - HUD elements with adaptive vibrancy (health bar, minimap, notifications)
//! - A/B comparison between standard and adaptive modes
//! - Runtime quality switching
//!
//! Controls:
//!   A          - Toggle adaptive vibrancy (vs standard)
//!   1-4        - Quality preset (Performance/Balanced/Quality/Ultra)
//!   Up/Down    - Adjust temporal blend
//!   Left/Right - Adjust sample radius
//!   B          - Cycle vibrancy blend mode
//!   Space      - Pause/resume animation
//!   S          - Print status
//!   Q/Escape   - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;

use web_time::Instant;

#[cfg(feature = "text")]
use lumina::RenderLayer;
use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::{RenderError, Renderer};
use lumina::compositor::{
    AdaptiveVibrancyConfig, BackdropConfig, BlurAlgorithm, MaterialQuality, VibrancyBlendMode,
};
use lumina::{Material, Quad};

use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 1600;
const WINDOW_HEIGHT: u32 = 900;
const FPS_SAMPLE_COUNT: usize = 120;

struct GameHudApp {
    /// Background-scene clock in visible seconds. Advanced by the paced
    /// frame delta and held still while `paused`.
    scene_time: f64,
    frame_times: VecDeque<f64>,
    frame_count: u64,
    paused: bool,

    // Adaptive vibrancy settings
    adaptive_enabled: bool,
    quality: MaterialQuality,
    temporal_blend: f32,
    sample_radius: f32,
    blend_mode: VibrancyBlendMode,

    // Notification animation state
    notification_visible: bool,
    notification_timer: f32,
}

impl GameHudApp {
    fn new() -> Self {
        Self {
            scene_time: 0.0,
            frame_times: VecDeque::with_capacity(FPS_SAMPLE_COUNT),
            frame_count: 0,
            paused: false,

            adaptive_enabled: true,
            quality: MaterialQuality::Balanced,
            temporal_blend: 0.25,
            sample_radius: 1.5,
            blend_mode: VibrancyBlendMode::Auto,

            notification_visible: true,
            notification_timer: 0.0,
        }
    }

    fn adaptive_config(&self) -> AdaptiveVibrancyConfig {
        AdaptiveVibrancyConfig::build(|c| {
            c.sample_radius = self.sample_radius;
            c.vibrancy_boost = 0.0;
            c.border_blend = 0.0;
            c.temporal_blend = self.temporal_blend;
            c.blend_mode = self.blend_mode;
        })
        .scaled_for_quality(self.quality)
    }

    fn avg_fps(&self) -> f64 {
        if self.frame_times.is_empty() {
            return 0.0;
        }
        let avg_frame_time: f64 =
            self.frame_times.iter().sum::<f64>() / self.frame_times.len() as f64;
        if avg_frame_time > 0.0 {
            1.0 / avg_frame_time
        } else {
            0.0
        }
    }

    fn quality_name(&self) -> &'static str {
        match self.quality {
            MaterialQuality::Performance => "Performance",
            MaterialQuality::Balanced => "Balanced",
            MaterialQuality::Quality => "Quality",
            MaterialQuality::Ultra => "Ultra",
            _ => "Custom",
        }
    }

    fn hud_backdrop_config(&self, adaptive: Option<AdaptiveVibrancyConfig>) -> BackdropConfig {
        let (blur_radius, capture_scale, vibrancy, noise_intensity) = match self.quality {
            MaterialQuality::Performance => (10.0, 0.5, 1.15, 0.0),
            MaterialQuality::Balanced => (18.0, 0.75, 1.35, 0.015),
            MaterialQuality::Quality => (26.0, 1.0, 1.5, 0.02),
            MaterialQuality::Ultra => (36.0, 1.0, 1.65, 0.03),
            _ => (18.0, 0.75, 1.35, 0.015),
        };
        let mut config = BackdropConfig::default()
            .blur_radius(blur_radius)
            .capture_scale(capture_scale)
            .algorithm(BlurAlgorithm::Kawase)
            .vibrancy(vibrancy)
            .brightness(0.05)
            .noise_intensity(noise_intensity)
            .filter_space(lumina::BlendSpace::Linear);
        config.adaptive = adaptive;
        config
    }

    fn cycle_blend_mode(mode: VibrancyBlendMode) -> VibrancyBlendMode {
        match mode {
            VibrancyBlendMode::Auto => VibrancyBlendMode::Lighten,
            VibrancyBlendMode::Lighten => VibrancyBlendMode::Darken,
            VibrancyBlendMode::Darken => VibrancyBlendMode::Overlay,
            VibrancyBlendMode::Overlay => VibrancyBlendMode::SoftLight,
            VibrancyBlendMode::SoftLight | _ => VibrancyBlendMode::Auto,
        }
    }

    fn effective_sample_radius(&self) -> f32 {
        self.adaptive_config().sample_radius
    }

    fn radius_summary(&self) -> String {
        let eff = self.effective_sample_radius();
        if (eff - self.sample_radius).abs() > 0.01 {
            format!("{:.1} (eff {:.1})", self.sample_radius, eff)
        } else {
            format!("{:.1}", self.sample_radius)
        }
    }

    fn print_status(&self) {
        println!("\n--- Adaptive Vibrancy Status ---");
        println!(
            "Mode: {}",
            if self.adaptive_enabled {
                "ADAPTIVE"
            } else {
                "STANDARD"
            }
        );
        println!("Quality: {}", self.quality_name());
        println!("Temporal Blend: {:.2}", self.temporal_blend);
        println!("Sample Radius: {}", self.radius_summary());
        println!("Blend Mode: {:?}", self.blend_mode);
        println!("Paused: {}", if self.paused { "YES" } else { "NO" });
        println!("FPS: {:.1}", self.avg_fps());
        println!("--------------------------------\n");
    }
}

/// Creates an animated game scene background.
fn create_game_background(width: f32, height: f32, time: f64) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(150);

    // The time-driven terms are taken in f64 and narrowed after: an f32 sum
    // of hours of seconds moves in visible steps.

    // Moving gradient background (camera pan simulation)
    let pan_offset = ((time * 0.3).sin() * 100.0) as f32;
    let strip_count = 16;
    let strip_height = height / strip_count as f32 + 10.0;
    for i in 0..strip_count {
        let base_y = i as f32 * (height / strip_count as f32) + pan_offset;
        let y = base_y.rem_euclid(height + strip_height) - strip_height;

        // Color cycling (lighting changes)
        let hue = ((f64::from(i) / f64::from(strip_count) + time * 0.08) % 1.0) as f32;
        let intensity = 0.3 + ((time * 0.5 + f64::from(i) * 0.2).sin().abs() * 0.2) as f32;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.6, intensity);

        instances.push(
            Quad::new()
                .at(0.0, y)
                .size(width, strip_height)
                .color(Color::srgba(r, g, b, 1.0)),
        );
    }

    // Explosion flashes (random bright spots)
    for i in 0..5 {
        let flash_phase = (time * 3.0 + f64::from(i) * 1.7).sin() as f32;
        if flash_phase > 0.7 {
            let flash_intensity = (flash_phase - 0.7) / 0.3;
            let x = (i as f32 * 0.19 + 0.1).fract() * width;
            let y = (i as f32 * 0.37 + 0.2).fract() * height;
            let size = 150.0 + flash_intensity * 100.0;

            instances.push(
                Quad::new()
                    .at(x - size / 2.0, y - size / 2.0)
                    .size(size, size)
                    .color(Color::srgba(1.0, 0.9, 0.7, flash_intensity * 0.8))
                    .corner_radii([size / 2.0; 4]),
            );
        }
    }

    // Floating game elements (enemies, items, etc.)
    for i in 0..30 {
        let phase = f64::from(i) * 0.33 + time * 0.6;
        let x = (phase.sin() * 0.45 + 0.5) as f32 * width;
        let y = ((phase * 0.7).cos() * 0.4 + 0.5) as f32 * height;

        let hue = ((f64::from(i) / 30.0 + time * 0.1) % 1.0) as f32;
        let (r, g, b) = hsl_to_rgb(hue * 360.0, 0.8, 0.5);

        instances.push(
            Quad::new()
                .at(x - 25.0, y - 25.0)
                .size(50.0, 50.0)
                .color(Color::srgba(r, g, b, 0.9))
                .corner_radii([8.0; 4]),
        );
    }

    // High contrast elements (tests linear color space), kept above the bottom HUD bar
    for i in 0..4 {
        let x = 200.0 + i as f32 * 300.0;
        let y = (height - 170.0).max(200.0) + ((time * 2.5 + f64::from(i)).sin() * 20.0) as f32;
        let brightness = if i % 2 == 0 { 1.0 } else { 0.02 };

        instances.push(
            Quad::new()
                .at(x, y)
                .size(80.0, 50.0)
                .color(Color::srgba(brightness, brightness, brightness, 1.0))
                .corner_radii([10.0; 4]),
        );
    }

    instances
}

/// Creates HUD elements (health bar, minimap, notifications) with adaptive
/// backdrop blur materials on the glass panels and foreground indicators above.
fn create_hud_foreground(
    width: f32,
    height: f32,
    notification_visible: bool,
    notification_slide: f32,
    hud_config: BackdropConfig,
    renderer: &mut Renderer,
) -> Vec<Quad> {
    let mut instances = Vec::with_capacity(20);
    let materials = renderer
        .compositor_mut()
        .materials_mut()
        .expect("compositor initialized");

    let health_mat = materials.get_or_insert(
        Material::new()
            .backdrop_blur(hud_config)
            .border(2.0, Color::srgba(0.3, 0.3, 0.3, 0.8))
            .build()
            .expect("health material valid"),
    );
    let minimap_mat = materials.get_or_insert(
        Material::new()
            .backdrop_blur(hud_config)
            .border(2.0, Color::srgba(0.4, 0.4, 0.5, 0.6))
            .build()
            .expect("minimap material valid"),
    );
    let notif_mat = materials.get_or_insert(
        Material::new()
            .backdrop_blur(hud_config)
            .border(1.0, Color::srgba(0.6, 0.4, 0.8, 0.5))
            .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.4), [0.0, 4.0]),
    );

    // Health bar background
    let health_width = 300.0;
    let health_height = 40.0;
    let health_x = 30.0;
    let health_y = 30.0;

    instances.push(
        Quad::new()
            .at(health_x, health_y)
            .z(1.0)
            .size(health_width, health_height)
            .color(Color::srgba(0.1, 0.1, 0.1, 0.7))
            .corner_radii([8.0; 4])
            .material(health_mat),
    );

    // Health bar fill (75%)
    instances.push(
        Quad::new()
            .at(health_x + 5.0, health_y + 5.0)
            .z(2.0)
            .size((health_width - 10.0) * 0.75, health_height - 10.0)
            .color(Color::srgba(0.2, 0.8, 0.3, 0.9))
            .corner_radii([5.0; 4]),
    );

    // Minimap
    let minimap_size = 180.0;
    let minimap_x = width - minimap_size - 30.0;
    let minimap_y = 30.0;

    instances.push(
        Quad::new()
            .at(minimap_x, minimap_y)
            .z(1.0)
            .size(minimap_size, minimap_size)
            .color(Color::srgba(0.05, 0.05, 0.1, 0.8))
            .corner_radii([12.0; 4])
            .material(minimap_mat),
    );

    // Minimap player dot
    instances.push(
        Quad::new()
            .at(
                minimap_x + minimap_size / 2.0 - 6.0,
                minimap_y + minimap_size / 2.0 - 6.0,
            )
            .z(2.0)
            .size(12.0, 12.0)
            .color(Color::srgba(0.2, 0.6, 1.0, 1.0))
            .corner_radii([6.0; 4]),
    );

    // Notification panel (slides in/out)
    if notification_visible {
        let notif_width = 350.0;
        let notif_height = 80.0;
        let notif_x =
            width - notif_width - 30.0 + (1.0 - notification_slide) * (notif_width + 50.0);
        let notif_y = height - notif_height - 30.0;

        let mut panel = Quad::new()
            .at(notif_x, notif_y)
            .z(1.0)
            .size(notif_width, notif_height)
            .color(Color::srgba(0.15, 0.1, 0.2, 0.85))
            .corner_radii([16.0; 4]);
        if notification_slide > 0.5 {
            panel = panel.material(notif_mat);
        } else {
            panel = panel.border(1.0, Color::srgba(0.6, 0.4, 0.8, 0.5)).shadow(
                12.0,
                Color::srgba(0.0, 0.0, 0.0, 0.4),
                [0.0, 4.0],
            );
        }
        instances.push(panel);

        // Icon placeholder
        instances.push(
            Quad::new()
                .at(notif_x + 15.0, notif_y + 15.0)
                .z(2.0)
                .size(50.0, 50.0)
                .color(Color::srgba(0.8, 0.6, 1.0, 0.3))
                .corner_radii([8.0; 4]),
        );
    }

    // Crosshair (center of screen)
    let crosshair_size = 4.0;
    let cx = width / 2.0;
    let cy = height / 2.0;

    // Horizontal line
    instances.push(
        Quad::new()
            .at(cx - 15.0, cy - crosshair_size / 2.0)
            .z(2.0)
            .size(30.0, crosshair_size)
            .color(Color::srgba(1.0, 1.0, 1.0, 0.8)),
    );
    // Vertical line
    instances.push(
        Quad::new()
            .at(cx - crosshair_size / 2.0, cy - 15.0)
            .z(2.0)
            .size(crosshair_size, 30.0)
            .color(Color::srgba(1.0, 1.0, 1.0, 0.8)),
    );

    #[cfg(feature = "text")]
    {
        let available_w = if notification_visible {
            (width - 428.0).max(240.0)
        } else {
            (width - 60.0).max(240.0)
        };
        let bar_w = available_w.min(920.0);
        let bar_h = if bar_w < 680.0 { 72.0 } else { 56.0 };
        instances.push(
            Quad::new()
                .at(30.0, height - bar_h - 30.0)
                .size(bar_w, bar_h)
                .color(Color::srgba(0.05, 0.06, 0.11, 0.82))
                .corner_radii([10.0; 4])
                .border(1.0, Color::srgba(0.55, 0.65, 0.85, 0.35))
                .layer(RenderLayer::Overlay),
        );
    }

    instances
}

/// HSL to RGB conversion.
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

impl App for GameHudApp {
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        println!("\n========================================");
        println!("  Lumina Adaptive Vibrancy Demo");
        println!("  Game HUD Example");
        println!("========================================\n");
        println!("Demonstrates adaptive vibrancy:\n");
        println!("  - Temporal blending reduces flicker on dynamic backdrops");
        println!("  - Multi-scale sampling for smoother gradients");
        println!("  - Quality presets for performance tuning\n");
        println!("Controls:");
        println!("  A           - Toggle adaptive mode (vs standard)");
        println!("  1/2/3/4     - Quality (Performance/Balanced/Quality/Ultra)");
        println!("  Up/Down     - Temporal blend (+/-)");
        println!("  Left/Right  - Sample radius (+/-)");
        println!("  B           - Cycle vibrancy blend mode");
        println!("  Space       - Pause animation");
        println!("  S           - Print status");
        println!("  Q/Escape    - Quit\n");

        self.print_status();
        Ok(())
    }

    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state.is_pressed()
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                PhysicalKey::Code(KeyCode::Space) => {
                    self.paused = !self.paused;
                    println!(
                        "Animation: {}",
                        if self.paused { "PAUSED" } else { "RUNNING" }
                    );
                }
                PhysicalKey::Code(KeyCode::KeyA) => {
                    self.adaptive_enabled = !self.adaptive_enabled;
                    println!(
                        "Mode: {}",
                        if self.adaptive_enabled {
                            "ADAPTIVE"
                        } else {
                            "STANDARD"
                        }
                    );
                }
                PhysicalKey::Code(KeyCode::Digit1) => {
                    self.quality = MaterialQuality::Performance;
                    println!("Quality: Performance (fast, lower quality)");
                }
                PhysicalKey::Code(KeyCode::Digit2) => {
                    self.quality = MaterialQuality::Balanced;
                    println!("Quality: Balanced (default)");
                }
                PhysicalKey::Code(KeyCode::Digit3) => {
                    self.quality = MaterialQuality::Quality;
                    println!("Quality: Quality (higher fidelity)");
                }
                PhysicalKey::Code(KeyCode::Digit4) => {
                    self.quality = MaterialQuality::Ultra;
                    println!("Quality: Ultra (maximum quality)");
                }
                PhysicalKey::Code(KeyCode::ArrowUp) => {
                    self.temporal_blend = (self.temporal_blend + 0.05).min(0.5);
                    println!("Temporal blend: {:.2}", self.temporal_blend);
                }
                PhysicalKey::Code(KeyCode::ArrowDown) => {
                    self.temporal_blend = (self.temporal_blend - 0.05).max(0.0);
                    println!("Temporal blend: {:.2}", self.temporal_blend);
                }
                PhysicalKey::Code(KeyCode::ArrowRight) => {
                    self.sample_radius = (self.sample_radius + 0.5).min(3.0);
                    println!("Sample radius: {}", self.radius_summary());
                }
                PhysicalKey::Code(KeyCode::ArrowLeft) => {
                    self.sample_radius = (self.sample_radius - 0.5).max(1.0);
                    println!("Sample radius: {}", self.radius_summary());
                }
                PhysicalKey::Code(KeyCode::KeyB) => {
                    self.blend_mode = Self::cycle_blend_mode(self.blend_mode);
                    println!("Blend mode: {:?}", self.blend_mode);
                }
                PhysicalKey::Code(KeyCode::KeyS) => {
                    self.print_status();
                }
                _ => {}
            }
            cx.request_frame();
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let frame_start = Instant::now();

        if !self.paused {
            self.scene_time += f64::from(frame.dt);
            self.notification_timer += frame.dt;
            if self.notification_timer > 5.0 {
                self.notification_visible = !self.notification_visible;
                self.notification_timer = 0.0;
            }
        }
        let time = self.scene_time;
        let notification_slide = if self.notification_visible {
            (self.notification_timer * 3.0).min(1.0)
        } else {
            0.0
        };

        let adaptive = if self.adaptive_enabled {
            Some(self.adaptive_config())
        } else {
            None
        };
        let hud_config = self.hud_backdrop_config(adaptive);
        let notification_visible = self.notification_visible;
        #[cfg(feature = "text")]
        let blend_label = match self.blend_mode {
            VibrancyBlendMode::Auto => "Auto",
            VibrancyBlendMode::Lighten => "Lighten",
            VibrancyBlendMode::Darken => "Darken",
            _ => "Custom",
        };
        #[cfg(feature = "text")]
        let status_text = format!(
            "Mode: {} | Quality: {} (blur {:.0} px) | Temporal: {:.2} | Radius: {} | Blend: {}{}",
            if self.adaptive_enabled {
                "Adaptive"
            } else {
                "Standard"
            },
            self.quality_name(),
            hud_config.blur_radius,
            self.temporal_blend,
            self.radius_summary(),
            blend_label,
            if self.paused { " | Paused" } else { "" },
        );

        let (width, height) = (frame.width, frame.height);

        // Create game scene + HUD
        let mut quads = create_game_background(width, height, time);
        let foreground = create_hud_foreground(
            width,
            height,
            notification_visible,
            notification_slide,
            hud_config,
            frame.renderer,
        );
        quads.extend(foreground);

        #[cfg(feature = "text")]
        {
            let compositor = frame.renderer.compositor_mut();
            // Health bar label
            compositor
                .text("HP  75%")
                .at(44.0, 41.0)
                .size(15.0)
                .color(Color::WHITE)
                .layer(RenderLayer::Overlay)
                .queue();

            // Minimap label
            let minimap_x = width - 180.0 - 30.0;
            compositor
                .text("MINIMAP")
                .at(minimap_x + 12.0, 40.0)
                .size(12.0)
                .color(Color::srgba(0.8, 0.86, 1.0, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();

            // Notification text
            if notification_visible {
                let notif_x = width - 350.0 - 30.0 + (1.0 - notification_slide) * 400.0;
                let notif_y = height - 80.0 - 30.0;
                compositor
                    .text("Achievement Unlocked")
                    .at(notif_x + 78.0, notif_y + 18.0)
                    .size(15.0)
                    .color(Color::WHITE)
                    .layer(RenderLayer::Overlay)
                    .queue();
                compositor
                    .text("Adaptive Vibrancy HUD Active")
                    .at(notif_x + 78.0, notif_y + 42.0)
                    .size(12.0)
                    .color(Color::srgba(0.82, 0.78, 0.94, 0.9))
                    .layer(RenderLayer::Overlay)
                    .queue();
            }

            // Bottom-left settings & controls bar (bounded clear of notification panel)
            let available_w = if notification_visible {
                (width - 428.0).max(240.0)
            } else {
                (width - 60.0).max(240.0)
            };
            let bar_w = available_w.min(920.0);
            let bar_h = if bar_w < 680.0 { 72.0 } else { 56.0 };
            let bar_y = height - bar_h - 30.0;
            let text_max_w = (bar_w - 28.0).max(160.0);
            compositor
                .text(&status_text)
                .at(44.0, bar_y + 10.0)
                .size(13.0)
                .max_width(text_max_w)
                .color(Color::srgba(0.95, 0.97, 1.0, 0.96))
                .layer(RenderLayer::Overlay)
                .queue();
            compositor
                .text("A: Adaptive | 1-4: Quality | Up/Down: Temporal | Left/Right: Radius | B: Blend | Space: Pause | Q/Esc: Quit")
                .at(44.0, bar_y + 32.0)
                .size(12.0)
                .line_height(15.0)
                .max_width(text_max_w)
                .color(Color::srgba(0.72, 0.78, 0.9, 0.9))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        let clear_color = wgpu::Color {
            r: 0.02,
            g: 0.02,
            b: 0.05,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .quads(&quads)
            .present()?;

        // Track frame time
        let frame_time = frame_start.elapsed().as_secs_f64();
        if self.frame_times.len() >= FPS_SAMPLE_COUNT {
            self.frame_times.pop_front();
        }
        self.frame_times.push_back(frame_time);
        self.frame_count += 1;

        if self.frame_count.is_multiple_of(180) {
            println!(
                "FPS: {:.1} | {} | {} | Temporal: {:.2}",
                self.avg_fps(),
                if self.adaptive_enabled {
                    "ADAPTIVE"
                } else {
                    "STANDARD"
                },
                self.quality_name(),
                self.temporal_blend
            );
        }

        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina Adaptive Vibrancy - Game HUD Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(GameHudApp::new())
        .expect("Event loop failed");
}
