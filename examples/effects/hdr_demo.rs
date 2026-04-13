//! HDR Rendering Demo
//!
//! Demonstrates Lumina's HDR rendering pipeline with super-white colors,
//! tone mapping operators, and exposure control.
//!
//! **Drag this window between your HDR and non-HDR monitors** to see the difference:
//! - HDR monitor: super-white elements appear significantly brighter than UI chrome
//! - Non-HDR monitor: values > 1.0 are clamped, everything looks the same as white
//!
//! Controls:
//! - **1/2/3**: Switch tone mapping (ACES / Reinhard / Passthrough)
//! - **Up/Down**: Adjust exposure (+/- 0.25 EV)
//! - **0**: Reset exposure to 0.0
//! - **Q/Escape**: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::{
    AlignItems, Color, HdrConfig, JustifyContent, Renderer, ToneMapOperator, View, ViewTree,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 950;
const WINDOW_HEIGHT: u32 = 700;

// ============================================================================
// Theme
// ============================================================================

struct Theme {
    bg: Color,
    card_bg: Color,
    text: Color,
    text_dim: Color,
    accent: Color,
}

impl Theme {
    fn dark() -> Self {
        Self {
            bg: Color::srgba(0.04, 0.04, 0.06, 1.0),
            card_bg: Color::srgba(0.08, 0.08, 0.11, 1.0),
            text: Color::srgba(0.95, 0.95, 0.97, 1.0),
            text_dim: Color::srgba(0.50, 0.53, 0.60, 1.0),
            accent: Color::srgba(0.4, 0.7, 1.0, 1.0),
        }
    }
}

// ============================================================================
// Swatch Data
// ============================================================================

struct Swatch {
    label: &'static str,
    color: Color,
    brightness: f32,
}

fn swatches() -> Vec<Swatch> {
    vec![
        Swatch {
            label: "1x White",
            color: Color::WHITE,
            brightness: 1.0,
        },
        Swatch {
            label: "2x White",
            color: Color::WHITE,
            brightness: 2.0,
        },
        Swatch {
            label: "4x White",
            color: Color::WHITE,
            brightness: 4.0,
        },
        Swatch {
            label: "8x White",
            color: Color::WHITE,
            brightness: 8.0,
        },
        Swatch {
            label: "SDR Red",
            color: Color::srgba(1.0, 0.15, 0.15, 1.0),
            brightness: 1.0,
        },
        Swatch {
            label: "3x Red",
            color: Color::srgba(1.0, 0.15, 0.15, 1.0),
            brightness: 3.0,
        },
        Swatch {
            label: "SDR Cyan",
            color: Color::srgba(0.1, 0.9, 0.9, 1.0),
            brightness: 1.0,
        },
        Swatch {
            label: "3x Cyan",
            color: Color::srgba(0.1, 0.9, 0.9, 1.0),
            brightness: 3.0,
        },
        Swatch {
            label: "SDR Gold",
            color: Color::srgba(1.0, 0.85, 0.3, 1.0),
            brightness: 1.0,
        },
        Swatch {
            label: "5x Gold",
            color: Color::srgba(1.0, 0.85, 0.3, 1.0),
            brightness: 5.0,
        },
    ]
}

fn operator_name(op: ToneMapOperator) -> &'static str {
    match op {
        ToneMapOperator::AcesFilmic => "ACES Filmic",
        ToneMapOperator::Reinhard => "Reinhard",
        ToneMapOperator::Passthrough => "Passthrough",
    }
}

// ============================================================================
// View Builders
// ============================================================================

fn build_swatch_card(swatch: &Swatch, theme: &Theme) -> View {
    let hdr_color = Color::srgba(
        swatch.color.r * swatch.brightness,
        swatch.color.g * swatch.brightness,
        swatch.color.b * swatch.brightness,
        1.0,
    );

    View::new()
        .with_style(|s| {
            s.column()
                .background(theme.card_bg)
                .corner_radius(10.0)
                .padding(8.0)
                .gap(6.0)
                .flex_grow(1.0)
        })
        // Color swatch
        .child(View::new().with_style(|s| s.height(60.0).background(hdr_color).corner_radius(6.0)))
        // Label
        .child(
            View::new()
                .text(swatch.label)
                .font_size(11.0)
                .text_color(theme.text_dim),
        )
}

fn build_gradient_bar(theme: &Theme, width: f32) -> View {
    // Build a row of narrow strips forming an SDR → HDR gradient
    let steps = 24;
    let mut row = View::new().with_style(|s| s.row().corner_radius(6.0));

    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        let brightness = 0.1 * (10.0_f32 / 0.1).powf(t); // 0.1 → 10.0 exponential
        let strip_w = (width - 48.0) / steps as f32;
        row = row.child(View::new().with_style(move |s| {
            s.width(strip_w)
                .height(36.0)
                .background(Color::srgba(brightness, brightness, brightness, 1.0))
        }));
    }

    View::new()
        .with_style(|s| {
            s.column()
                .background(theme.card_bg)
                .corner_radius(10.0)
                .padding(12.0)
                .gap(8.0)
        })
        .child(
            View::new()
                .text("Brightness ramp: 0.1x → 10x (SDR → HDR)")
                .font_size(11.0)
                .text_color(theme.text_dim),
        )
        .child(row)
}

fn build_animated_ring(theme: &Theme, time: f32) -> View {
    let pulse = (time * 1.5).sin() * 0.5 + 0.5;
    let brightness = 2.0 + pulse * 6.0;

    let glow_color = Color::srgba(0.3 * brightness, 0.6 * brightness, 1.0 * brightness, 1.0);

    View::new()
        .with_style(|s| {
            s.column()
                .background(theme.card_bg)
                .corner_radius(10.0)
                .padding(16.0)
                .gap(8.0)
                .align(AlignItems::Center)
        })
        .child(
            View::new()
                .text("Animated HDR Glow")
                .font_size(13.0)
                .text_color(theme.text),
        )
        .child(
            // Outer glow ring
            View::new()
                .with_style(move |s| {
                    s.width(100.0)
                        .height(100.0)
                        .background(glow_color)
                        .corner_radius(50.0)
                        .align(AlignItems::Center)
                        .justify(JustifyContent::Center)
                })
                .child(
                    // Inner dark center
                    View::new().with_style(|s| {
                        s.width(60.0)
                            .height(60.0)
                            .background(Color::srgba(0.04, 0.04, 0.06, 1.0))
                            .corner_radius(30.0)
                    }),
                ),
        )
        .child(
            View::new()
                .text(format!("{:.0}x brightness", brightness))
                .font_size(11.0)
                .text_color(theme.accent),
        )
}

fn build_ui(
    theme: &Theme,
    config: &HdrConfig,
    supports_hdr: bool,
    surface_format: &str,
    width: f32,
    height: f32,
    time: f32,
) -> View {
    let swatches = swatches();

    // Swatch grid — 2 rows of 5
    let row1 = {
        let mut row = View::new().with_style(|s| s.row().gap(8.0));
        for swatch in &swatches[..5] {
            row = row.child(build_swatch_card(swatch, theme));
        }
        row
    };
    let row2 = {
        let mut row = View::new().with_style(|s| s.row().gap(8.0));
        for swatch in &swatches[5..] {
            row = row.child(build_swatch_card(swatch, theme));
        }
        row
    };

    let hdr_status = if supports_hdr {
        format!("HDR Active — {}", surface_format)
    } else {
        format!("SDR — {}", surface_format)
    };

    let status_color = if supports_hdr {
        Color::srgba(0.3, 0.95, 0.5, 1.0)
    } else {
        Color::srgba(0.95, 0.6, 0.2, 1.0)
    };

    // Main layout
    View::new()
        .with_style(|s| {
            s.width(width)
                .height(height)
                .background(theme.bg)
                .column()
                .padding(24.0)
                .gap(16.0)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.row().justify(JustifyContent::SpaceBetween).align(AlignItems::Center))
                .child(
                    View::new()
                        .with_style(|s| s.column().gap(4.0))
                        .child(
                            View::new()
                                .text("HDR Rendering")
                                .font_size(26.0)
                                .text_bold()
                                .text_color(theme.text),
                        )
                        .child(
                            View::new()
                                .text("Drag between monitors to see HDR vs SDR")
                                .font_size(13.0)
                                .text_color(theme.text_dim),
                        ),
                )
                .child(
                    View::new()
                        .with_style(move |s| {
                            s.background(status_color.with_alpha(0.12))
                                .corner_radius(6.0)
                                .padding_left(12.0)
                                .padding_right(12.0)
                                .padding_top(6.0)
                                .padding_bottom(6.0)
                        })
                        .child(
                            View::new()
                                .text(hdr_status)
                                .font_size(12.0)
                                .text_color(status_color),
                        ),
                ),
        )
        // Controls bar
        .child(
            View::new()
                .with_style(|s| {
                    s.row()
                        .background(theme.card_bg)
                        .corner_radius(8.0)
                        .padding_left(16.0)
                        .padding_right(16.0)
                        .padding_top(10.0)
                        .padding_bottom(10.0)
                        .gap(24.0)
                        .align(AlignItems::Center)
                })
                .child(
                    View::new()
                        .text(format!("Operator: {} [1/2/3]", operator_name(config.operator)))
                        .font_size(12.0)
                        .text_color(theme.accent),
                )
                .child(
                    View::new()
                        .text(format!("Exposure: {:+.2} EV [Up/Down]", config.exposure_ev))
                        .font_size(12.0)
                        .text_color(theme.accent),
                )
                .child(
                    View::new()
                        .text(format!("Peak: {:.0} nits", config.max_nits))
                        .font_size(12.0)
                        .text_color(theme.text_dim),
                ),
        )
        // Swatch grid
        .child(row1)
        .child(row2)
        // Bottom row: gradient bar + animated ring
        .child(
            View::new()
                .with_style(|s| s.row().gap(12.0))
                .child(
                    View::new()
                        .with_style(|s| s.flex_grow(1.0))
                        .child(build_gradient_bar(theme, width * 0.65)),
                )
                .child(build_animated_ring(theme, time)),
        )
        // Footer
        .child(
            View::new()
                .text("[1] ACES  [2] Reinhard  [3] Passthrough  |  [Up/Down] Exposure  [0] Reset  |  [Q] Quit")
                .font_size(11.0)
                .text_color(theme.text_dim),
        )
}

// ============================================================================
// Application
// ============================================================================

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    hdr_config: HdrConfig,
    supports_hdr: bool,
    surface_format_name: String,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            hdr_config: HdrConfig::default(),
            supports_hdr: false,
            surface_format_name: String::new(),
        }
    }

    fn update_config(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.set_hdr_config(self.hdr_config);
        }
    }

    fn print_status(&self) {
        println!(
            "  Operator: {}  |  Exposure: {:+.2} EV",
            operator_name(self.hdr_config.operator),
            self.hdr_config.exposure_ev,
        );
    }

    fn render(&mut self) {
        let time = self.start_time.elapsed().as_secs_f32();
        let hdr_config = self.hdr_config;
        let supports_hdr = self.supports_hdr;
        let surface_format_name = self.surface_format_name.clone();

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        let (w, h) = renderer.size();
        let theme = Theme::dark();

        let ui = build_ui(
            &theme,
            &hdr_config,
            supports_hdr,
            &surface_format_name,
            w,
            h,
            time,
        );
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");

        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("compositor should have text support");
        tree.compute_layout_with_text(w, h, text_renderer)
            .expect("layout failed");

        let quads = tree.generate_quads();
        let positioned_text = tree.generate_positioned_text(None);

        renderer
            .compositor_mut()
            .queue_positioned_text(&positioned_text);

        let clear_color = wgpu::Color {
            r: theme.bg.r as f64,
            g: theme.bg.g as f64,
            b: theme.bg.b as f64,
            a: 1.0,
        };

        let frame = match renderer.frame(clear_color, time) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("Frame error: {e:?}");
                return;
            }
        };

        if let Err(e) = frame.quads(&quads).present() {
            eprintln!("Present error: {e:?}");
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina - HDR Demo")
                        .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT)),
                )
                .unwrap(),
        );
        let size = window.inner_size();

        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("Failed to create renderer");

        self.supports_hdr = renderer.supports_hdr();
        self.surface_format_name = format!("{:?}", renderer.surface_format());
        self.hdr_config = *renderer.hdr_config();

        println!("Lumina HDR Demo v{}", lumina::VERSION);
        println!(
            "  Surface: {} (HDR: {})",
            self.surface_format_name, self.supports_hdr
        );
        println!("  Peak luminance: {} nits", renderer.peak_luminance_nits());
        println!();
        self.print_status();

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.hdr_config.operator = ToneMapOperator::AcesFilmic;
                        self.update_config();
                        self.print_status();
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.hdr_config.operator = ToneMapOperator::Reinhard;
                        self.update_config();
                        self.print_status();
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.hdr_config.operator = ToneMapOperator::Passthrough;
                        self.update_config();
                        self.print_status();
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.hdr_config.exposure_ev = (self.hdr_config.exposure_ev + 0.25).min(4.0);
                        self.update_config();
                        self.print_status();
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.hdr_config.exposure_ev =
                            (self.hdr_config.exposure_ev - 0.25).max(-4.0);
                        self.update_config();
                        self.print_status();
                    }
                    PhysicalKey::Code(KeyCode::Digit0) => {
                        self.hdr_config.exposure_ev = 0.0;
                        self.update_config();
                        self.print_status();
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
