//! Visual palette, procedural wallpaper recipes, measured glass surfaces,
//! and focus-interpolated elevation shadows for `desktop_shell`.

use lumina::api::{Filter, FilterChain};
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::{Color, ColorScheme, GlassVariant, Material};

use crate::state::{EntryAccent, GlassPreset, WallpaperPreset};

/// Complete resolved color and material palette for the current scheme and
/// glass preference.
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
    /// Slightly recessed surface for list headers, wells, and inset cards.
    pub surface_subtle: Color,
    /// Window border hairline when focused.
    pub border_active: Color,
    /// Window border hairline when unfocused.
    pub border_inactive: Color,
    /// Subtle internal divider line.
    pub divider: Color,
    /// Primary legible ink.
    pub text_primary: Color,
    /// Secondary descriptive ink.
    pub text_secondary: Color,
    /// Muted caption / metadata ink.
    pub text_muted: Color,
    /// Brand accent color (active pills, selection rings, focus indicators).
    pub accent: Color,
    /// Subtle tinted fill behind active segmented controls / pills.
    pub accent_soft: Color,
    /// Ink painted over a solid `accent` button fill.
    pub on_accent: Color,
    /// Neutral chip/button resting fill.
    pub chip_bg: Color,
    /// Neutral chip/button hover fill.
    pub chip_hover: Color,
    /// Neutral chip/button pressed fill.
    pub chip_pressed: Color,
    /// Traffic-light close dot.
    pub traffic_close: Color,
    /// Traffic-light minimize dot.
    pub traffic_min: Color,
    /// Traffic-light maximize dot.
    pub traffic_max: Color,
    /// Muted traffic-light fill for unfocused windows.
    pub traffic_unfocused: Color,
    /// Status green (Live GPU running / active pacing).
    pub status_active: Color,
    /// Status neutral (idle zero-redraw sleep).
    pub status_idle: Color,
    /// Fallback solid surface for chrome when reduced transparency is active.
    pub chrome_solid: Color,
}

impl DesktopTheme {
    /// Resolves a balanced Light or Dark studio palette.
    pub fn resolve(scheme: ColorScheme, solid_fallback: bool, glass_preset: GlassPreset) -> Self {
        match scheme {
            ColorScheme::Dark => Self {
                scheme,
                solid_fallback,
                glass_preset,
                window_surface: Color::srgba(0.085, 0.098, 0.135, 0.96),
                surface_subtle: Color::srgba(0.125, 0.145, 0.195, 0.85),
                border_active: Color::WHITE.with_alpha(0.20),
                border_inactive: Color::WHITE.with_alpha(0.09),
                divider: Color::WHITE.with_alpha(0.08),
                text_primary: Color::srgb(0.95, 0.96, 0.98),
                text_secondary: Color::srgb(0.74, 0.78, 0.86),
                text_muted: Color::srgb(0.54, 0.59, 0.69),
                accent: Color::hex(0x66A8FF),
                accent_soft: Color::hex(0x66A8FF).with_alpha(0.22),
                on_accent: Color::hex(0x091120),
                chip_bg: Color::WHITE.with_alpha(0.07),
                chip_hover: Color::WHITE.with_alpha(0.14),
                chip_pressed: Color::WHITE.with_alpha(0.20),
                traffic_close: Color::hex(0xFF5F57),
                traffic_min: Color::hex(0xFEBC2E),
                traffic_max: Color::hex(0x28C840),
                traffic_unfocused: Color::WHITE.with_alpha(0.18),
                status_active: Color::hex(0x34D399),
                status_idle: Color::srgb(0.48, 0.54, 0.64),
                chrome_solid: Color::srgba(0.11, 0.13, 0.18, 0.97),
            },
            ColorScheme::Light => Self {
                scheme,
                solid_fallback,
                glass_preset,
                window_surface: Color::srgba(0.97, 0.975, 0.99, 0.96),
                surface_subtle: Color::srgba(0.91, 0.925, 0.955, 0.86),
                border_active: Color::BLACK.with_alpha(0.16),
                border_inactive: Color::BLACK.with_alpha(0.08),
                divider: Color::BLACK.with_alpha(0.07),
                text_primary: Color::srgb(0.09, 0.11, 0.16),
                text_secondary: Color::srgb(0.27, 0.31, 0.40),
                text_muted: Color::srgb(0.45, 0.49, 0.58),
                accent: Color::hex(0x2563EB),
                accent_soft: Color::hex(0x2563EB).with_alpha(0.15),
                on_accent: Color::WHITE,
                chip_bg: Color::BLACK.with_alpha(0.055),
                chip_hover: Color::BLACK.with_alpha(0.11),
                chip_pressed: Color::BLACK.with_alpha(0.16),
                traffic_close: Color::hex(0xFF5F57),
                traffic_min: Color::hex(0xFEBC2E),
                traffic_max: Color::hex(0x28C840),
                traffic_unfocused: Color::BLACK.with_alpha(0.15),
                status_active: Color::hex(0x10B981),
                status_idle: Color::srgb(0.55, 0.60, 0.68),
                chrome_solid: Color::srgba(0.95, 0.96, 0.985, 0.97),
            },
        }
    }

    /// Accent color for Activity stream subsystem tags.
    pub fn entry_accent(&self, accent: EntryAccent) -> Color {
        match (self.scheme, accent) {
            (ColorScheme::Dark, EntryAccent::Compositor) => Color::hex(0x7CC4FA),
            (ColorScheme::Dark, EntryAccent::Window) => Color::hex(0xA78BFA),
            (ColorScheme::Dark, EntryAccent::Gpu) => Color::hex(0x34D399),
            (ColorScheme::Dark, EntryAccent::Theme) => Color::hex(0xFBBF24),
            (ColorScheme::Light, EntryAccent::Compositor) => Color::hex(0x0369A1),
            (ColorScheme::Light, EntryAccent::Window) => Color::hex(0x6D28D9),
            (ColorScheme::Light, EntryAccent::Gpu) => Color::hex(0x047857),
            (ColorScheme::Light, EntryAccent::Theme) => Color::hex(0xB45309),
        }
    }

    /// Analytical SDF drop-shadow parameters `(softness, color, offset)` for
    /// desktop windows — rendered directly in the SDF quad pass with zero
    /// offscreen `FilterLayer` RTT or Gaussian blur passes.
    pub fn window_shadow_params(&self, focus_t: f32) -> (f32, Color, [f32; 2]) {
        let t = focus_t.clamp(0.0, 1.0);
        let y_off = 6.0 + t * 10.0;
        let blur = 16.0 + t * 18.0;
        let alpha = match self.scheme {
            ColorScheme::Dark => 0.34 + t * 0.24,
            ColorScheme::Light => 0.14 + t * 0.14,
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
