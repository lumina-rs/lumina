//! Visual palette, `GlassTheme`-aligned `DesignTokens`, procedural wallpaper
//! recipes, measured glass surfaces, and focus-interpolated elevation shadows
//! for `desktop_shell`.

use std::time::Duration;

use lumina::api::design::{DesignTokens, MotionProfile, RadiusScale, TypeRamp, TypeScale};
use lumina::api::{Filter, FilterChain};
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::{Color, ColorScheme, GlassVariant, Material, TextTier};

use crate::state::{EntryAccent, GlassPreset, SpringFeel, WallpaperPreset};

/// Builds `lumina-ui`'s `GlassTheme` desktop [`DesignTokens`]: compact 13pt
/// desktop type ramp, `RadiusScale` (`sm=4, md=6, lg=10, xl=14`), and ambient
/// spring profile synced with the active [`SpringFeel`].
pub fn desktop_design_tokens(spring_feel: SpringFeel) -> DesignTokens {
    let type_scale = TypeScale::build(|t| {
        t.ramp = TypeRamp::neutral()
            .with_size(TextTier::Display, 26.0)
            .with_size(TextTier::Title, 22.0)
            .with_size(TextTier::Subtitle, 17.0)
            .with_size(TextTier::Heading, 15.0)
            .with_size(TextTier::Subheading, 13.0)
            .with_size(TextTier::Body, 13.0)
            .with_size(TextTier::Control, 13.0)
            .with_size(TextTier::Callout, 12.0)
            .with_size(TextTier::Caption, 12.0)
            .with_size(TextTier::Footnote, 10.0);
    });
    let radii = RadiusScale::build(|r| {
        r.none = 0.0;
        r.sm = 4.0;
        r.md = 6.0;
        r.lg = 10.0;
        r.xl = 14.0;
        r.full = 9999.0;
    });
    let motion = match spring_feel {
        SpringFeel::Crisp => MotionProfile::build(|m| {
            m.spring_duration = Duration::from_millis(240);
            m.spring_bounce = 0.12;
        }),
        SpringFeel::Bouncy => MotionProfile::build(|m| {
            m.spring_duration = Duration::from_millis(360);
            m.spring_bounce = 0.28;
        }),
        SpringFeel::ReducedMotion => MotionProfile::build(|m| {
            m.spring_duration = Duration::from_millis(1);
            m.spring_bounce = 0.0;
        }),
    };
    DesignTokens::build(|d| {
        d.type_scale = type_scale;
        d.radii = radii;
        d.motion = motion;
    })
}

/// Complete resolved color and material palette matching `lumina-ui`'s
/// `GlassTheme` Light and Dark WCAG AA tokens.
#[derive(Debug, Clone)]
pub struct DesktopTheme {
    /// Active light or dark scheme.
    pub scheme: ColorScheme,
    /// Whether reduced transparency / solid fallback is active.
    pub solid_fallback: bool,
    /// Active glass preset.
    pub glass_preset: GlassPreset,
    /// Solid window body fill for opaque content windows (Live GPU, Activity).
    pub window_surface: Color,
    /// Recessed non-blurring nested surface (list headers, inactive toggle wells).
    pub surface_subtle: Color,
    /// Recessed control-track fill for segmented controls (`GlassTheme::input_surface`).
    pub input_surface: Color,
    /// Window border hairline when focused (`GlassTheme::border_strong`).
    pub border_active: Color,
    /// Window border hairline when unfocused (`GlassTheme::border`).
    pub border_inactive: Color,
    /// Subtle internal divider line (`GlassTheme::divider`).
    pub divider: Color,
    /// Primary legible ink (`GlassTheme::text`).
    pub text_primary: Color,
    /// Secondary descriptive ink (`GlassTheme::text_secondary`).
    pub text_secondary: Color,
    /// Tertiary caption / metadata ink (`GlassTheme::text_tertiary`).
    pub text_tertiary: Color,
    /// Single system blue accent per polarity (`GlassTheme::primary`).
    pub accent: Color,
    /// Translucent accent fill for active segments, toggles, and switcher selection (`GlassTheme::selection`).
    pub selection: Color,
    /// Subtle accent hairline rim around active segmented/toggle pills (`accent @ 55%`).
    pub selection_border: Color,
    /// Keyboard focus outline color (`GlassTheme::focus_ring`).
    pub focus_ring: Color,
    /// Composited hover tint (`StyleOverride::background_overlay`).
    pub hover_overlay: Color,
    /// Composited press tint (`StyleOverride::background_overlay`).
    pub press_overlay: Color,
    /// Traffic-light close dot.
    pub traffic_close: Color,
    /// Traffic-light minimize dot.
    pub traffic_min: Color,
    /// Traffic-light maximize dot.
    pub traffic_max: Color,
    /// Muted traffic-light fill for unfocused windows.
    pub traffic_unfocused: Color,
    /// Semantic success green (`GlassTheme::success`) for active pacing / live GPU.
    pub status_active: Color,
    /// Neutral idle indicator ink.
    pub status_idle: Color,
    /// Fallback solid surface for chrome when reduced transparency is active.
    pub chrome_solid: Color,
}

impl DesktopTheme {
    /// Resolves `GlassTheme`'s calibrated Light or Dark palette.
    pub fn resolve(scheme: ColorScheme, solid_fallback: bool, glass_preset: GlassPreset) -> Self {
        match scheme {
            ColorScheme::Dark => {
                let accent = Color::hex(0x0A74E6);
                Self {
                    scheme,
                    solid_fallback,
                    glass_preset,
                    window_surface: Color::hex(0x1C1C24).with_alpha(0.95),
                    surface_subtle: Color::WHITE.with_alpha(0.055),
                    input_surface: Color::hex(0x14141C).with_alpha(0.60),
                    border_active: Color::WHITE.with_alpha(0.18),
                    border_inactive: Color::WHITE.with_alpha(0.12),
                    divider: Color::WHITE.with_alpha(0.08),
                    text_primary: Color::WHITE,
                    text_secondary: Color::WHITE.with_alpha(0.65),
                    text_tertiary: Color::WHITE.with_alpha(0.42),
                    accent,
                    selection: accent.with_alpha(0.30),
                    selection_border: accent.with_alpha(0.55),
                    focus_ring: accent.with_alpha(0.85),
                    hover_overlay: Color::WHITE.with_alpha(0.10),
                    press_overlay: Color::WHITE.with_alpha(0.16),
                    traffic_close: Color::hex(0xFF5F57),
                    traffic_min: Color::hex(0xFEBC2E),
                    traffic_max: Color::hex(0x28C840),
                    traffic_unfocused: Color::WHITE.with_alpha(0.18),
                    status_active: Color::hex(0x30D158),
                    status_idle: Color::WHITE.with_alpha(0.42),
                    chrome_solid: Color::hex(0x1C1C24).with_alpha(0.96),
                }
            }
            ColorScheme::Light => {
                let accent = Color::hex(0x0066CC);
                Self {
                    scheme,
                    solid_fallback,
                    glass_preset,
                    window_surface: Color::hex(0xF7F8FA).with_alpha(0.96),
                    surface_subtle: Color::BLACK.with_alpha(0.065),
                    input_surface: Color::BLACK.with_alpha(0.07),
                    border_active: Color::BLACK.with_alpha(0.28),
                    border_inactive: Color::BLACK.with_alpha(0.20),
                    divider: Color::BLACK.with_alpha(0.12),
                    text_primary: Color::hex(0x14141A),
                    text_secondary: Color::hex(0x454552),
                    text_tertiary: Color::hex(0x636370),
                    accent,
                    selection: accent.with_alpha(0.20),
                    selection_border: accent.with_alpha(0.55),
                    focus_ring: accent.with_alpha(0.85),
                    hover_overlay: Color::BLACK.with_alpha(0.06),
                    press_overlay: Color::BLACK.with_alpha(0.11),
                    traffic_close: Color::hex(0xFF5F57),
                    traffic_min: Color::hex(0xFEBC2E),
                    traffic_max: Color::hex(0x28C840),
                    traffic_unfocused: Color::BLACK.with_alpha(0.15),
                    status_active: Color::hex(0x147A38),
                    status_idle: Color::hex(0x636370),
                    chrome_solid: Color::hex(0xF2F2F7).with_alpha(0.96),
                }
            }
        }
    }

    /// Semantic subsystem accent colors aligned with `GlassTheme`.
    pub fn entry_accent(&self, accent: EntryAccent) -> Color {
        match (self.scheme, accent) {
            (ColorScheme::Dark, EntryAccent::Compositor) => Color::hex(0x64D2FF),
            (ColorScheme::Dark, EntryAccent::Window) => Color::hex(0xA78BFA),
            (ColorScheme::Dark, EntryAccent::Gpu) => Color::hex(0x30D158),
            (ColorScheme::Dark, EntryAccent::Theme) => Color::hex(0xFF9F0A),
            (ColorScheme::Light, EntryAccent::Compositor) => Color::hex(0x0066CC),
            (ColorScheme::Light, EntryAccent::Window) => Color::hex(0x6D28D9),
            (ColorScheme::Light, EntryAccent::Gpu) => Color::hex(0x147A38),
            (ColorScheme::Light, EntryAccent::Theme) => Color::hex(0x9A5B00),
        }
    }

    /// Focus-interpolated analytical SDF drop-shadow parameters
    /// `(softness, color, offset)` matching `GlassTheme::shadow_preset`
    /// (`Md` unfocused → `Xl` focused), rendered directly in the SDF quad pass
    /// with zero offscreen `FilterLayer` RTT or Gaussian blur passes.
    pub fn window_shadow_params(&self, focus_t: f32) -> (f32, Color, [f32; 2]) {
        let t = focus_t.clamp(0.0, 1.0);
        let y_off = 3.0 + t * 7.0;
        let blur = 12.0 + t * 20.0;
        let alpha = match self.scheme {
            ColorScheme::Dark => 0.36 + t * 0.19,
            ColorScheme::Light => 0.15 + t * 0.11,
        };
        (blur, Color::BLACK.with_alpha(alpha), [0.0, y_off])
    }

    /// Measured glass material for the Inspector window with its focus-interpolated
    /// analytical SDF shadow attached directly (zero extra offscreen RTT passes).
    pub fn inspector_material_with_shadow(&self, focus_t: f32) -> Option<Material> {
        if self.solid_fallback {
            return None;
        }
        let mat = match self.glass_preset {
            GlassPreset::Regular => Material::glass(GlassVariant::Regular, self.scheme),
            GlassPreset::Clear => Material::glass(GlassVariant::Clear, self.scheme),
            GlassPreset::Subtle => Material::glass_subtle(),
            GlassPreset::Solid => return None,
        };
        let (blur, color, offset) = self.window_shadow_params(focus_t);
        Some(mat.shadow(blur, color, offset))
    }

    /// Measured glass material for the top Menu Bar and Switcher/Compositor overlays.
    pub fn menu_material(&self) -> Option<Material> {
        if self.solid_fallback {
            return None;
        }
        Some(Material::glass(GlassVariant::Menu, self.scheme))
    }

    /// Measured glass material for the floating Dock pill.
    pub fn dock_material(&self) -> Option<Material> {
        if self.solid_fallback {
            return None;
        }
        let variant = self
            .glass_preset
            .glass_variant()
            .unwrap_or(GlassVariant::Regular);
        Some(Material::glass(variant, self.scheme))
    }

    /// Measured glass material for floating dock hover tooltips.
    pub fn tooltip_material(&self) -> Option<Material> {
        if self.solid_fallback {
            return None;
        }
        Some(Material::glass(GlassVariant::Tooltip, self.scheme))
    }

    /// Elevation shadow for the compact Floating Dock and modal HUDs
    /// (exercises `Filter::DropShadow` with cross-frame `LayerFilterCache` hits).
    pub fn chrome_shadow(&self) -> FilterChain {
        let alpha = match self.scheme {
            ColorScheme::Dark => 0.46,
            ColorScheme::Light => 0.20,
        };
        FilterChain::new(Filter::DropShadow {
            offset: [0.0, 10.0],
            blur: 24.0,
            color: Color::BLACK.with_alpha(alpha),
        })
    }

    /// Translucent tint for the edge-snap ghost preview frame.
    pub fn snap_fill(&self) -> Color {
        match self.scheme {
            ColorScheme::Dark => self.accent.with_alpha(0.16),
            ColorScheme::Light => self.accent.with_alpha(0.12),
        }
    }
}

/// Three stacked procedural gradients forming one atmospheric wallpaper:
/// base linear wash and two off-center focal radial glows. The periodic
/// architectural ribbon is built separately by [`wallpaper_periodic_gradient`]
/// so `ambient_drift` can patch only `"wp-periodic"`.
pub struct WallpaperLayers {
    /// Base backdrop wash.
    pub base: GradientDefinition,
    /// Off-center radial highlight with shifted focal point.
    pub glow_primary: GradientDefinition,
    /// Secondary counter-glow for color contrast behind moving glass.
    pub glow_secondary: GradientDefinition,
}

/// Builds only the periodic architectural band gradient (`Gradient::period_px`
/// + `phase_px`) for fast surgical `patch_subtree("wp-periodic", ...)` frames.
pub fn wallpaper_periodic_gradient(
    preset: WallpaperPreset,
    scheme: ColorScheme,
    phase_px: f32,
) -> GradientDefinition {
    match (preset, scheme) {
        (WallpaperPreset::Solstice, ColorScheme::Dark) => Gradient::conic()
            .center(0.46, 0.52)
            .period_px(360.0)
            .phase_px(phase_px)
            .stop(Color::WHITE.with_alpha(0.00), 0.0)
            .stop(Color::hex(0x93C5FD).with_alpha(0.08), 0.25)
            .stop(Color::WHITE.with_alpha(0.00), 0.52)
            .stop(Color::hex(0xC4B5FD).with_alpha(0.06), 0.78)
            .stop(Color::WHITE.with_alpha(0.00), 1.0)
            .build(),
        (WallpaperPreset::Solstice, ColorScheme::Light) => Gradient::conic()
            .center(0.46, 0.52)
            .period_px(360.0)
            .phase_px(phase_px)
            .stop(Color::WHITE.with_alpha(0.0), 0.0)
            .stop(Color::WHITE.with_alpha(0.32), 0.25)
            .stop(Color::WHITE.with_alpha(0.0), 0.55)
            .stop(Color::hex(0x3B82F6).with_alpha(0.16), 0.80)
            .stop(Color::WHITE.with_alpha(0.0), 1.0)
            .build(),
        (WallpaperPreset::Meridian, ColorScheme::Dark) => Gradient::linear(32.0)
            .period_px(210.0)
            .phase_px(phase_px)
            .stop(Color::TRANSPARENT, 0.0)
            .stop(Color::hex(0x5EEAD4).with_alpha(0.075), 0.45)
            .stop(Color::hex(0x38BDF8).with_alpha(0.045), 0.55)
            .stop(Color::TRANSPARENT, 1.0)
            .build(),
        (WallpaperPreset::Meridian, ColorScheme::Light) => Gradient::linear(32.0)
            .period_px(210.0)
            .phase_px(phase_px)
            .stop(Color::TRANSPARENT, 0.0)
            .stop(Color::WHITE.with_alpha(0.24), 0.48)
            .stop(Color::hex(0x0EA5E9).with_alpha(0.10), 0.56)
            .stop(Color::TRANSPARENT, 1.0)
            .build(),
        (WallpaperPreset::DuskStudio, ColorScheme::Dark) => Gradient::conic()
            .center(0.52, 0.48)
            .period_px(300.0)
            .phase_px(phase_px)
            .stop(Color::TRANSPARENT, 0.0)
            .stop(Color::hex(0xFDBA74).with_alpha(0.085), 0.30)
            .stop(Color::TRANSPARENT, 0.62)
            .stop(Color::hex(0xF472B6).with_alpha(0.06), 0.85)
            .stop(Color::TRANSPARENT, 1.0)
            .build(),
        (WallpaperPreset::DuskStudio, ColorScheme::Light) => Gradient::conic()
            .center(0.52, 0.48)
            .period_px(300.0)
            .phase_px(phase_px)
            .stop(Color::TRANSPARENT, 0.0)
            .stop(Color::WHITE.with_alpha(0.26), 0.30)
            .stop(Color::TRANSPARENT, 0.62)
            .stop(Color::hex(0xFB7185).with_alpha(0.12), 0.85)
            .stop(Color::TRANSPARENT, 1.0)
            .build(),
    }
}

/// Builds the three curated procedural wallpapers in Light or Dark polarity.
pub fn wallpaper_layers(preset: WallpaperPreset, scheme: ColorScheme) -> WallpaperLayers {
    match (preset, scheme) {
        (WallpaperPreset::Solstice, ColorScheme::Dark) => WallpaperLayers {
            base: Gradient::linear(138.0)
                .stop(Color::hex(0x0B1020), 0.0)
                .stop(Color::hex(0x141B34), 0.52)
                .stop(Color::hex(0x1D1A33), 1.0)
                .build(),
            glow_primary: Gradient::radial()
                .center(0.24, 0.26)
                .focal(0.19, 0.21)
                .radius(0.62, 0.58)
                .stop(Color::hex(0x3B82F6).with_alpha(0.42), 0.0)
                .stop(Color::hex(0x6366F1).with_alpha(0.16), 0.48)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
            glow_secondary: Gradient::radial()
                .center(0.80, 0.74)
                .focal(0.85, 0.78)
                .radius(0.56, 0.54)
                .stop(Color::hex(0xEC4899).with_alpha(0.28), 0.0)
                .stop(Color::hex(0xF59E0B).with_alpha(0.11), 0.52)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
        },
        (WallpaperPreset::Solstice, ColorScheme::Light) => WallpaperLayers {
            base: Gradient::linear(138.0)
                .stop(Color::hex(0xC9DDF6), 0.0)
                .stop(Color::hex(0xE0E8F6), 0.50)
                .stop(Color::hex(0xEDD7E6), 1.0)
                .build(),
            glow_primary: Gradient::radial()
                .center(0.24, 0.24)
                .focal(0.18, 0.19)
                .radius(0.62, 0.56)
                .stop(Color::hex(0x2563EB).with_alpha(0.40), 0.0)
                .stop(Color::hex(0x6366F1).with_alpha(0.18), 0.50)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
            glow_secondary: Gradient::radial()
                .center(0.80, 0.74)
                .focal(0.84, 0.78)
                .radius(0.54, 0.52)
                .stop(Color::hex(0xEC4899).with_alpha(0.34), 0.0)
                .stop(Color::hex(0xF59E0B).with_alpha(0.18), 0.55)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
        },
        (WallpaperPreset::Meridian, ColorScheme::Dark) => WallpaperLayers {
            base: Gradient::linear(145.0)
                .stop(Color::hex(0x07141C), 0.0)
                .stop(Color::hex(0x0D2432), 0.55)
                .stop(Color::hex(0x102A3A), 1.0)
                .build(),
            glow_primary: Gradient::radial()
                .center(0.30, 0.30)
                .focal(0.25, 0.24)
                .radius(0.60, 0.55)
                .stop(Color::hex(0x14B8A6).with_alpha(0.38), 0.0)
                .stop(Color::hex(0x0EA5E9).with_alpha(0.15), 0.52)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
            glow_secondary: Gradient::radial()
                .center(0.76, 0.68)
                .focal(0.82, 0.72)
                .radius(0.50, 0.50)
                .stop(Color::hex(0x38BDF8).with_alpha(0.25), 0.0)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
        },
        (WallpaperPreset::Meridian, ColorScheme::Light) => WallpaperLayers {
            base: Gradient::linear(145.0)
                .stop(Color::hex(0xD8EEF2), 0.0)
                .stop(Color::hex(0xE6F2F6), 0.55)
                .stop(Color::hex(0xDCE8F4), 1.0)
                .build(),
            glow_primary: Gradient::radial()
                .center(0.30, 0.30)
                .focal(0.24, 0.24)
                .radius(0.60, 0.55)
                .stop(Color::hex(0x0D9488).with_alpha(0.26), 0.0)
                .stop(Color::hex(0x0284C7).with_alpha(0.12), 0.52)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
            glow_secondary: Gradient::radial()
                .center(0.76, 0.68)
                .focal(0.82, 0.72)
                .radius(0.50, 0.50)
                .stop(Color::hex(0x38BDF8).with_alpha(0.24), 0.0)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
        },
        (WallpaperPreset::DuskStudio, ColorScheme::Dark) => WallpaperLayers {
            base: Gradient::linear(130.0)
                .stop(Color::hex(0x17111A), 0.0)
                .stop(Color::hex(0x261823), 0.52)
                .stop(Color::hex(0x1C1626), 1.0)
                .build(),
            glow_primary: Gradient::radial()
                .center(0.26, 0.28)
                .focal(0.22, 0.24)
                .radius(0.64, 0.58)
                .stop(Color::hex(0xF97316).with_alpha(0.36), 0.0)
                .stop(Color::hex(0xE11D48).with_alpha(0.16), 0.50)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
            glow_secondary: Gradient::radial()
                .center(0.78, 0.74)
                .focal(0.82, 0.78)
                .radius(0.56, 0.52)
                .stop(Color::hex(0xA855F7).with_alpha(0.30), 0.0)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
        },
        (WallpaperPreset::DuskStudio, ColorScheme::Light) => WallpaperLayers {
            base: Gradient::linear(130.0)
                .stop(Color::hex(0xF6E5DA), 0.0)
                .stop(Color::hex(0xF3E6EE), 0.54)
                .stop(Color::hex(0xE6E4F5), 1.0)
                .build(),
            glow_primary: Gradient::radial()
                .center(0.26, 0.28)
                .focal(0.20, 0.22)
                .radius(0.62, 0.56)
                .stop(Color::hex(0xFB923C).with_alpha(0.32), 0.0)
                .stop(Color::hex(0xF43F5E).with_alpha(0.14), 0.52)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
            glow_secondary: Gradient::radial()
                .center(0.78, 0.74)
                .focal(0.84, 0.78)
                .radius(0.55, 0.52)
                .stop(Color::hex(0x8B5CF6).with_alpha(0.24), 0.0)
                .stop(Color::TRANSPARENT, 1.0)
                .build(),
        },
    }
}
