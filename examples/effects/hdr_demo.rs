//! HDR Rendering Demo
//!
//! Demonstrates Lumina's HDR rendering pipeline with super-white colors,
//! bloom, tone mapping operators, and exposure control.
//!
//! **Drag this window between your HDR and non-HDR monitors** to see the difference:
//! - HDR monitor: super-white elements appear significantly brighter than UI chrome
//! - Non-HDR monitor: values > 1.0 are clamped, everything looks the same as white
//!
//! Controls:
//! - **1/2/3**: Switch tone mapping (ACES / Reinhard / Passthrough)
//! - **Up/Down**: Adjust exposure (+/- 0.25 EV)
//! - **0**: Reset exposure to 0.0
//! - **B**: Toggle bloom
//! - **Left/Right**: Adjust bloom intensity (+/- 0.05)
//! - **PageUp/PageDown**: Adjust bloom threshold (+/- 0.25)
//! - **Q/Escape**: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    AlignItems, BloomConfig, Color, DisplayEncoding, HdrConfig, JustifyContent, Radius, Space,
    TextTier, ToneMapOperator, View, ViewTree,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

const WINDOW_WIDTH: u32 = 980;
const WINDOW_HEIGHT: u32 = 760;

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
        _ => "Other",
    }
}

// ============================================================================
// View Builders
// ============================================================================

fn build_swatch_card(swatch: &Swatch, theme: &Theme) -> View {
    let hdr_color = Color::srgba(
        swatch.color.linear_r() * swatch.brightness,
        swatch.color.linear_g() * swatch.brightness,
        swatch.color.linear_b() * swatch.brightness,
        1.0,
    );

    View::new()
        .with_style(|s| {
            s.column()
                .background(theme.card_bg)
                .corner_radius(Radius::Xl)
                .padding(Space::Md)
                .gap(Space::Lg)
                .flex_grow(1.0)
        })
        // Color swatch
        .child(View::new().with_style(|s| {
            s.height(58.0)
                .background(hdr_color)
                .corner_radius(Radius::Md)
        }))
        // Label
        .child(
            View::new()
                .text(swatch.label)
                .text_tier(TextTier::Footnote)
                .text_color(theme.text),
        )
}

fn build_gradient_bar(theme: &Theme, width: f32) -> View {
    // Build a row of narrow strips forming an SDR → HDR gradient
    let steps = 24;
    let mut row = View::new().with_style(|s| s.row().gap(Space::None).corner_radius(Radius::Md));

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
                .corner_radius(Radius::Xl)
                .padding(Space::Lg)
                .gap(Space::Md)
        })
        .child(
            View::new()
                .text("Brightness ramp: 0.1x → 10x (SDR → HDR)")
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_dim),
        )
        .child(row)
}

fn build_animated_ring(theme: &Theme, time: f64) -> View {
    let pulse = (time * 1.5).sin() as f32 * 0.5 + 0.5;
    let brightness = 2.0 + pulse * 6.0;

    let glow_color = Color::srgba(0.3 * brightness, 0.6 * brightness, 1.0 * brightness, 1.0);

    View::new()
        .with_style(|s| {
            s.column()
                .background(theme.card_bg)
                .corner_radius(Radius::Xl)
                .padding(Space::Lg)
                .gap(Space::Md)
                .align(AlignItems::Center)
        })
        .child(
            View::new()
                .text("Animated HDR Glow")
                .text_tier(TextTier::Subheading)
                .text_color(theme.text),
        )
        .child(
            // Outer glow ring
            View::new()
                .with_style(move |s| {
                    s.width(100.0)
                        .height(100.0)
                        .background(glow_color)
                        .corner_radius(Radius::Full)
                        .align(AlignItems::Center)
                        .justify(JustifyContent::Center)
                })
                .child(
                    // Inner dark center
                    View::new().with_style(|s| {
                        s.width(60.0)
                            .height(60.0)
                            .background(Color::srgba(0.04, 0.04, 0.06, 1.0))
                            .corner_radius(Radius::Full)
                    }),
                ),
        )
        .child(
            View::new()
                .text(format!("{:.0}x brightness", brightness))
                .text_tier(TextTier::Footnote)
                .text_color(theme.accent),
        )
}

fn bloom_status(enabled: bool, tuning: &BloomConfig) -> String {
    if enabled {
        format!(
            "Bloom: {:.2} above {:.2} [B, Left/Right, PgUp/PgDn]",
            tuning.intensity, tuning.threshold
        )
    } else {
        format!(
            "Bloom: off [B] ({:.2} above {:.2})",
            tuning.intensity, tuning.threshold
        )
    }
}

fn build_ui(
    theme: &Theme,
    config: &HdrConfig,
    (bloom_enabled, bloom_tuning): (bool, &BloomConfig),
    supports_hdr: bool,
    surface_format: &str,
    (width, height): (f32, f32),
    time: f64,
) -> View {
    let swatches = swatches();

    // Swatch grid — 2 rows of 5
    let row1 = {
        let mut row = View::new().with_style(|s| s.row().gap(Space::Md));
        for swatch in &swatches[..5] {
            row = row.child(build_swatch_card(swatch, theme));
        }
        row
    };
    let row2 = {
        let mut row = View::new().with_style(|s| s.row().gap(Space::Md));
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
                .padding(Space::Xxl)
                .gap(Space::Xl)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.row().justify(JustifyContent::SpaceBetween).align(AlignItems::Center))
                .child(
                    View::new()
                        .with_style(|s| s.column().gap(Space::Sm))
                        .child(
                            View::new()
                                .text("HDR Rendering")
                                .text_tier(TextTier::Title)
                                .text_color(theme.text),
                        )
                        .child(
                            View::new()
                                .text("Drag between monitors to see HDR vs SDR")
                                .text_tier(TextTier::Caption)
                                .text_color(theme.text_dim),
                        ),
                )
                .child(
                    View::new()
                        .with_style(move |s| {
                            s.background(status_color.with_alpha(0.12))
                                .corner_radius(Radius::Md)
                                .padding_left(Space::Lg)
                                .padding_right(Space::Lg)
                                .padding_top(Space::Md)
                                .padding_bottom(Space::Md)
                        })
                        .child(
                            View::new()
                                .text(hdr_status)
                                .text_tier(TextTier::Caption)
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
                        .corner_radius(Radius::Lg)
                        .padding_left(Space::Lg)
                        .padding_right(Space::Lg)
                        .padding_top(Space::Md)
                        .padding_bottom(Space::Md)
                        .gap(Space::Xl)
                        .align(AlignItems::Center)
                })
                .child(
                    View::new()
                        .text(format!("Operator: {} [1/2/3]", operator_name(config.operator)))
                        .text_tier(TextTier::Caption)
                        .text_color(theme.accent),
                )
                .child(
                    View::new()
                        .text(format!("Exposure: {:+.2} EV [Up/Down]", config.exposure_ev))
                        .text_tier(TextTier::Caption)
                        .text_color(theme.accent),
                )
                .child(
                    View::new()
                        .text(bloom_status(bloom_enabled, bloom_tuning))
                        .text_tier(TextTier::Caption)
                        .text_color(if bloom_enabled {
                            theme.accent
                        } else {
                            theme.text_dim
                        }),
                )
                .child(
                    View::new()
                        .text(format!("Peak: {:.0} nits", config.max_nits))
                        .text_tier(TextTier::Caption)
                        .text_color(theme.text_dim),
                ),
        )
        // Swatch grid
        .child(row1)
        .child(row2)
        // Bottom row: gradient bar + animated ring
        .child(
            View::new()
                .with_style(|s| s.row().gap(Space::Lg))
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
                .text("[1] ACES  [2] Reinhard  [3] Passthrough  |  [Up/Down] Exposure  [0] Reset  |  [B] Bloom  [Left/Right] Intensity  [PgUp/PgDn] Threshold  |  [Q] Quit")
                .text_tier(TextTier::Footnote)
                .text_color(theme.text_dim),
        )
}

// ============================================================================
// Application
// ============================================================================

struct HdrApp {
    hdr_config: HdrConfig,
    /// `None` while bloom is toggled off; the last tuning survives the toggle.
    bloom: Option<BloomConfig>,
    bloom_tuning: BloomConfig,
    supports_hdr: bool,
    surface_format_name: String,
    tree: Option<ViewTree>,
}

fn format_display_encoding(enc: DisplayEncoding) -> &'static str {
    match enc {
        DisplayEncoding::ScRgbLinear => "16-bit Linear Extended sRGB",
        DisplayEncoding::Bt2100Pq => "10-bit HDR10 PQ",
        DisplayEncoding::DisplayP3 => "Wide-Gamut Display P3",
        DisplayEncoding::Srgb => "8-bit Standard sRGB",
        _ => "Extended Color Space",
    }
}

impl HdrApp {
    fn new() -> Self {
        let tuning = BloomConfig {
            threshold: 1.85,
            intensity: 0.08,
            max_mip_levels: 3,
            ..BloomConfig::default()
        };
        Self {
            hdr_config: HdrConfig::default(),
            bloom: Some(tuning),
            bloom_tuning: tuning,
            supports_hdr: false,
            surface_format_name: String::new(),
            tree: None,
        }
    }

    fn print_status(&self) {
        println!(
            "  Operator: {}  |  Exposure: {:+.2} EV  |  {}",
            operator_name(self.hdr_config.operator),
            self.hdr_config.exposure_ev,
            bloom_status(self.bloom.is_some(), &self.bloom_tuning),
        );
    }

    fn apply_bloom(&self, renderer: &mut lumina::Renderer) {
        match self.bloom {
            Some(bloom) => renderer.set_bloom_config(bloom),
            None => renderer.clear_bloom_config(),
        }
    }

    fn retune_bloom(&mut self, renderer: &mut lumina::Renderer, f: impl FnOnce(&mut BloomConfig)) {
        f(&mut self.bloom_tuning);
        if self.bloom.is_some() {
            self.bloom = Some(self.bloom_tuning);
        }
        self.apply_bloom(renderer);
        self.print_status();
    }
}

impl App for HdrApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        self.supports_hdr = renderer.supports_hdr();
        let display = renderer.display_target();
        self.surface_format_name = format_display_encoding(display.encoding).to_string();
        self.hdr_config = *renderer.hdr_config();
        self.apply_bloom(renderer);

        let (w, h) = renderer.size();
        let theme = Theme::dark();
        let ui = build_ui(
            &theme,
            &self.hdr_config,
            (self.bloom.is_some(), &self.bloom_tuning),
            self.supports_hdr,
            &self.surface_format_name,
            (w, h),
            0.0,
        );
        let mut tree = ViewTree::new(ui).expect("failed to create view tree");
        renderer
            .layout_view_tree(&mut tree, w, h, 0.0)
            .expect("layout failed");
        self.tree = Some(tree);

        println!("Lumina HDR Demo v{}", lumina::VERSION);
        println!(
            "  Output: {} (HDR: {})",
            self.surface_format_name, self.supports_hdr
        );
        println!("  Peak luminance: {} nits", renderer.peak_luminance_nits());
        println!("  SDR white: {} nits", display.sdr_white_nits);
        println!();
        self.print_status();

        Ok(())
    }

    fn is_animating(&self) -> bool {
        true
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event, .. } = event {
            if !event.state.is_pressed() {
                return;
            }
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                PhysicalKey::Code(KeyCode::Digit1) => {
                    self.hdr_config.operator = ToneMapOperator::AcesFilmic;
                    cx.renderer.set_hdr_config(self.hdr_config);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::Digit2) => {
                    self.hdr_config.operator = ToneMapOperator::Reinhard;
                    cx.renderer.set_hdr_config(self.hdr_config);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::Digit3) => {
                    self.hdr_config.operator = ToneMapOperator::Passthrough;
                    cx.renderer.set_hdr_config(self.hdr_config);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::ArrowUp) => {
                    self.hdr_config.exposure_ev = (self.hdr_config.exposure_ev + 0.25).min(4.0);
                    cx.renderer.set_hdr_config(self.hdr_config);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::ArrowDown) => {
                    self.hdr_config.exposure_ev = (self.hdr_config.exposure_ev - 0.25).max(-4.0);
                    cx.renderer.set_hdr_config(self.hdr_config);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::Digit0) => {
                    self.hdr_config.exposure_ev = 0.0;
                    cx.renderer.set_hdr_config(self.hdr_config);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::KeyB) => {
                    self.bloom = match self.bloom {
                        Some(_) => None,
                        None => Some(self.bloom_tuning),
                    };
                    self.apply_bloom(cx.renderer);
                    self.print_status();
                }
                PhysicalKey::Code(KeyCode::ArrowRight) => self.retune_bloom(cx.renderer, |b| {
                    b.intensity = (b.intensity + 0.05).min(1.0);
                }),
                PhysicalKey::Code(KeyCode::ArrowLeft) => self.retune_bloom(cx.renderer, |b| {
                    b.intensity = (b.intensity - 0.05).max(0.0);
                }),
                PhysicalKey::Code(KeyCode::PageUp) => self.retune_bloom(cx.renderer, |b| {
                    b.threshold = (b.threshold + 0.25).min(8.0);
                }),
                PhysicalKey::Code(KeyCode::PageDown) => self.retune_bloom(cx.renderer, |b| {
                    b.threshold = (b.threshold - 0.25).max(0.0);
                }),
                _ => {}
            }
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let time = frame.time;
        let (w, h) = (frame.width, frame.height);
        let theme = Theme::dark();

        let ui = build_ui(
            &theme,
            &self.hdr_config,
            (self.bloom.is_some(), &self.bloom_tuning),
            self.supports_hdr,
            &self.surface_format_name,
            (w, h),
            time,
        );
        let tree = self.tree.get_or_insert_with(|| {
            ViewTree::new(build_ui(
                &theme,
                &self.hdr_config,
                (self.bloom.is_some(), &self.bloom_tuning),
                self.supports_hdr,
                &self.surface_format_name,
                (w, h),
                0.0,
            ))
            .expect("tree")
        });
        let _ = tree.set_root(ui);
        frame
            .renderer
            .layout_view_tree(tree, w, h, frame.dt)
            .expect("layout failed");

        let clear_color = wgpu::Color {
            r: theme.bg.linear_r() as f64,
            g: theme.bg.linear_g() as f64,
            b: theme.bg.linear_b() as f64,
            a: 1.0,
        };

        frame
            .renderer
            .frame(clear_color, time)?
            .animated_view_tree(tree)
            .present()?;

        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina - HDR Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(HdrApp::new())
        .expect("event loop failed");
}
