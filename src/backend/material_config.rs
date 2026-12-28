//! Canonical serializable configuration for [`Material`].
//!
//! [`QuadMaterial`](super::materials::QuadMaterial) is a GPU storage-buffer layout carrying padding, bit-packed
//! flags, runtime buffer IDs (`texture_id`, `gradient_id`, `shadow_offset`),
//! and transient interaction state (`ripple_*`, `reveal`). [`MaterialConfig`]
//! captures only the authorable surface properties — backdrop blur, refraction,
//! optical lighting, bevel, surface effects, corner smoothing, borders, and
//! shadows — and converts losslessly to and from [`Material`].

use crate::api::Color;
use crate::compositor::BackdropConfig;

use super::materials::{LightingMode, Material, Shadow, ShadowMode, SurfaceEffect};

/// Direction mode for a two-stop [`MaterialGradient`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum MaterialGradientKind {
    /// Linear sweep along `angle_degrees` (`0` = left-to-right, `90` = top-to-bottom).
    #[default]
    Linear,
    /// Angular/conic sweep around the element center starting at `angle_degrees`.
    Conic,
}

/// Two-stop fill gradient for a [`MaterialConfig`].
///
/// Mirrors [`Material::gradient`] and [`Material::conic_gradient`], compositing
/// over the element's base background color (replacing it when opaque, tinting
/// it when translucent). Express a flat solid surface fill with
/// [`MaterialGradient::solid`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaterialGradient {
    /// Start color at `t = 0.0`.
    pub start: Color,
    /// End color at `t = 1.0`.
    pub end: Color,
    /// Sweep angle in degrees (`0.0` = right for linear / top for conic, `90.0` = down / right).
    pub angle_degrees: f32,
    /// Linear or conic sweep direction.
    pub kind: MaterialGradientKind,
}

impl Default for MaterialGradient {
    fn default() -> Self {
        Self {
            start: Color::TRANSPARENT,
            end: Color::TRANSPARENT,
            angle_degrees: 90.0,
            kind: MaterialGradientKind::Linear,
        }
    }
}

impl MaterialGradient {
    /// Creates a linear two-stop gradient (`0` = left-to-right, `90` = top-to-bottom).
    pub const fn linear(start: Color, end: Color, angle_degrees: f32) -> Self {
        Self {
            start,
            end,
            angle_degrees,
            kind: MaterialGradientKind::Linear,
        }
    }

    /// Creates a conic (angular) two-stop gradient starting at `start_angle_degrees`.
    pub const fn conic(start: Color, end: Color, start_angle_degrees: f32) -> Self {
        Self {
            start,
            end,
            angle_degrees: start_angle_degrees,
            kind: MaterialGradientKind::Conic,
        }
    }

    /// Creates a flat solid surface fill (identical start and end colors).
    pub const fn solid(color: Color) -> Self {
        Self::linear(color, color, 90.0)
    }

    /// Builds a gradient by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this gradient by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Returns `true` when both endpoints are fully transparent.
    pub fn is_empty(&self) -> bool {
        self.start.alpha() <= 0.0 && self.end.alpha() <= 0.0
    }
}

/// Per-edge border widths and colors for a [`MaterialConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaterialBorder {
    /// Per-edge border thicknesses `[top, right, bottom, left]` in logical px.
    pub widths: [f32; 4],
    /// Per-edge border colors `[top, right, bottom, left]`.
    pub colors: [Color; 4],
}

impl Default for MaterialBorder {
    fn default() -> Self {
        Self {
            widths: [0.0; 4],
            colors: [Color::TRANSPARENT; 4],
        }
    }
}

impl MaterialBorder {
    /// Creates a uniform border with the same width and color on all four edges.
    pub const fn uniform(width: f32, color: Color) -> Self {
        Self {
            widths: [width; 4],
            colors: [color; 4],
        }
    }

    /// Builds a border configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this border configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Returns `true` when every edge width is zero or negative.
    pub fn is_empty(&self) -> bool {
        self.widths.iter().all(|&w| w <= 0.0)
    }
}

/// Canonical, serializable configuration for a composable [`Material`].
///
/// Enable the `serde` feature to serialize and deserialize this type directly
/// (e.g. in project files or theme assets). Convert to and from a live
/// [`Material`] via [`Material::from_config`] and [`Material::to_config`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaterialConfig {
    /// Backdrop blur, vibrancy, tint, glass fill, and UV displacement settings.
    /// `None` disables backdrop capture (opaque surface).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub backdrop: Option<BackdropConfig>,

    /// Optional two-stop linear or conic surface fill gradient composited over
    /// the element's base background color. `None` leaves the base fill untouched.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub fill_gradient: Option<MaterialGradient>,

    /// Specular highlight intensity (`0.0` = disabled).
    pub specular_intensity: f32,
    /// Specular highlight sharpness (`1.0` = diffuse glow, `64.0` = mirror-like).
    pub specular_power: f32,
    /// Explicit Fresnel rim weight (`0.0` = default 0.3/0.7 balance).
    pub fresnel_intensity: f32,
    /// Light source position `[x, y]` in normalized coordinates (`0.0..=1.0`).
    pub light_position: [f32; 2],
    /// Dynamic lighting response mode (`Static`, `Cursor`, or `Animated`).
    pub lighting_mode: LightingMode,
    /// Dynamic lighting strength (`0.0..=1.0`).
    pub lighting_strength: f32,

    /// Animated procedural surface effect (`Static`, `Shimmer`, `Pulse`, `Ripple`).
    pub surface_effect: SurfaceEffect,
    /// Surface effect intensity (`0.0` = disabled).
    pub surface_effect_intensity: f32,
    /// Surface effect chromatic aberration (`1.0` = none, `1.5` = moderate).
    pub surface_effect_chromatic: f32,
    /// Surface effect animation speed multiplier.
    pub surface_effect_speed: f32,

    /// Directional light-driven edge bevel intensity (`0.0` = disabled).
    pub bevel_intensity: f32,
    /// Bevel shading reach from the edge in logical pixels.
    pub bevel_spread: f32,
    /// Shadow-side bevel color.
    pub bevel_color: Color,

    /// Corner smoothing toward a superellipse (`0.0` = circular, `0.6` = squircle, `1.0` = superellipse).
    pub corner_smoothing: f32,

    /// Optional per-edge border widths and colors.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub border: Option<MaterialBorder>,

    /// Stacked outer and inset box shadows.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub shadows: Vec<Shadow>,
    /// How outer shadows are colored (`Solid` or `Caustic`).
    pub shadow_mode: ShadowMode,
}

impl Default for MaterialConfig {
    fn default() -> Self {
        Self {
            backdrop: None,
            fill_gradient: None,
            specular_intensity: 0.0,
            specular_power: 8.0,
            fresnel_intensity: 0.0,
            light_position: [0.5, 0.0],
            lighting_mode: LightingMode::Static,
            lighting_strength: 0.0,
            surface_effect: SurfaceEffect::Static,
            surface_effect_intensity: 0.0,
            surface_effect_chromatic: 1.5,
            surface_effect_speed: 1.0,
            bevel_intensity: 0.0,
            bevel_spread: 16.0,
            bevel_color: Color::BLACK,
            corner_smoothing: 0.0,
            border: None,
            shadows: Vec::new(),
            shadow_mode: ShadowMode::Solid,
        }
    }
}

impl MaterialConfig {
    /// Builds a material configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this material configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Builds a live [`Material`] from this configuration.
    pub fn to_material(&self) -> Material {
        Material::from_config(self)
    }
}

impl Material {
    /// Extracts the authorable [`MaterialConfig`] from this material.
    ///
    /// Runtime buffer IDs (`texture_id`, `gradient_id`, `border_gradient_id`)
    /// and transient interaction state (`ripple_*`, `reveal`) are omitted.
    pub fn to_config(&self) -> MaterialConfig {
        let q = &self.inner;
        let backdrop = (q.backdrop_blur_enabled != 0).then(|| BackdropConfig::from_material(q));
        let fill_gradient = (q.gradient_id == 0
            && (q.gradient_start[3] > 0.0 || q.gradient_end[3] > 0.0))
            .then(|| MaterialGradient {
                start: color_from_array(q.gradient_start),
                end: color_from_array(q.gradient_end),
                angle_degrees: q.gradient_angle.to_degrees(),
                kind: if q.gradient_type > 0.5 {
                    MaterialGradientKind::Conic
                } else {
                    MaterialGradientKind::Linear
                },
            });
        let border = q.has_border().then(|| MaterialBorder {
            widths: q.border_widths,
            colors: [
                color_from_array(q.border_color_top),
                color_from_array(q.border_color_right),
                color_from_array(q.border_color_bottom),
                color_from_array(q.border_color_left),
            ],
        });
        let shadow_mode = if q.shadow_mode == 1 {
            ShadowMode::Caustic {
                saturation_boost: q.shadow_saturation_boost,
                brightness_boost: q.shadow_brightness_boost,
            }
        } else {
            ShadowMode::Solid
        };

        MaterialConfig {
            backdrop,
            fill_gradient,
            specular_intensity: q.specular_intensity,
            specular_power: q.specular_power,
            fresnel_intensity: q.fresnel_intensity,
            light_position: [q.light_position_x, q.light_position_y],
            lighting_mode: LightingMode::from_u32(q.lighting_mode),
            lighting_strength: q.lighting_strength,
            surface_effect: SurfaceEffect::from_u32(q.surface_effect),
            surface_effect_intensity: q.surface_effect_intensity,
            surface_effect_chromatic: q.surface_effect_chromatic,
            surface_effect_speed: q.surface_effect_speed,
            bevel_intensity: q.bevel_intensity,
            bevel_spread: q.bevel_spread,
            bevel_color: color_from_array(q.bevel_color),
            corner_smoothing: q.corner_smoothing,
            border,
            shadows: self.shadows.clone(),
            shadow_mode,
        }
    }

    /// Reconstructs a [`Material`] from a canonical [`MaterialConfig`].
    pub fn from_config(config: &MaterialConfig) -> Self {
        let mut mat = Self::new().corner_smoothing(config.corner_smoothing);

        if let Some(mut backdrop) = config.backdrop {
            // Keep the backdrop copy of corner_smoothing in sync before calling
            // `backdrop_blur` so lens shapes do not trip the smoothing warning
            // and `from_material` reads back the same value.
            backdrop.corner_smoothing = config.corner_smoothing;
            mat = mat.backdrop_blur(backdrop);
        }

        if let Some(grad) = config.fill_gradient
            && !grad.is_empty()
        {
            mat = match grad.kind {
                MaterialGradientKind::Linear => {
                    mat.gradient(grad.start, grad.end, grad.angle_degrees)
                }
                MaterialGradientKind::Conic => {
                    mat.conic_gradient(grad.start, grad.end, grad.angle_degrees)
                }
            };
        }

        // Write optical fields directly rather than clamping through setters
        // only when non-zero, so `to_config` -> `from_config` is exact even for
        // inactive default parameters (e.g. `specular_power: 8.0`).
        mat.inner.specular_intensity = config.specular_intensity;
        mat.inner.specular_power = config.specular_power;
        mat.inner.fresnel_intensity = config.fresnel_intensity;
        mat.inner.light_position_x = config.light_position[0];
        mat.inner.light_position_y = config.light_position[1];
        mat.inner.lighting_mode = config.lighting_mode as u32;
        mat.inner.lighting_strength = config.lighting_strength;

        mat.inner.surface_effect = config.surface_effect as u32;
        mat.inner.surface_effect_intensity = config.surface_effect_intensity;
        mat.inner.surface_effect_chromatic = config.surface_effect_chromatic;
        mat.inner.surface_effect_speed = config.surface_effect_speed;

        mat.inner.bevel_intensity = config.bevel_intensity;
        mat.inner.bevel_spread = config.bevel_spread;
        mat.inner.bevel_color = config.bevel_color.into();

        if let Some(border) = config.border
            && !border.is_empty()
        {
            mat.inner.border_widths = border.widths;
            mat.inner.border_color_top = border.colors[0].into();
            mat.inner.border_color_right = border.colors[1].into();
            mat.inner.border_color_bottom = border.colors[2].into();
            mat.inner.border_color_left = border.colors[3].into();
        }

        if !config.shadows.is_empty() {
            mat = mat.box_shadow(config.shadows.clone());
        }
        mat = mat.shadow_mode(config.shadow_mode);
        mat
    }
}

impl From<&Material> for MaterialConfig {
    fn from(material: &Material) -> Self {
        material.to_config()
    }
}

impl From<MaterialConfig> for Material {
    fn from(config: MaterialConfig) -> Self {
        Self::from_config(&config)
    }
}

#[inline]
fn color_from_array(c: [f32; 4]) -> Color {
    Color::linear(c[0], c[1], c[2], c[3])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{BlurRamp, ColorScheme};
    use crate::backend::materials::GlassVariant;
    use crate::compositor::{AdaptiveVibrancyConfig, BlurAlgorithm, VibrancyBlendMode};

    fn all_presets() -> Vec<(&'static str, Material)> {
        vec![
            ("new", Material::new()),
            (
                "glass_regular_light",
                Material::glass(GlassVariant::Regular, ColorScheme::Light),
            ),
            (
                "glass_regular_dark",
                Material::glass(GlassVariant::Regular, ColorScheme::Dark),
            ),
            (
                "glass_clear_light",
                Material::glass(GlassVariant::Clear, ColorScheme::Light),
            ),
            (
                "glass_clear_dark",
                Material::glass(GlassVariant::Clear, ColorScheme::Dark),
            ),
            (
                "glass_menu_light",
                Material::glass(GlassVariant::Menu, ColorScheme::Light),
            ),
            (
                "glass_menu_dark",
                Material::glass(GlassVariant::Menu, ColorScheme::Dark),
            ),
            (
                "glass_tooltip_light",
                Material::glass(GlassVariant::Tooltip, ColorScheme::Light),
            ),
            (
                "glass_tooltip_dark",
                Material::glass(GlassVariant::Tooltip, ColorScheme::Dark),
            ),
            (
                "frosted_glass",
                Material::new().backdrop_blur(BackdropConfig::frosted_glass()),
            ),
            (
                "vibrant_dark",
                Material::new().backdrop_blur(BackdropConfig::vibrant_dark()),
            ),
            (
                "ultra_thin",
                Material::new().backdrop_blur(BackdropConfig::ultra_thin()),
            ),
            (
                "thick",
                Material::new().backdrop_blur(BackdropConfig::thick()),
            ),
            ("refractive_glass", Material::refractive_glass()),
            ("glass_lens", Material::glass_lens()),
            ("glass_subtle", Material::glass_subtle()),
            ("holographic", Material::holographic()),
            ("energy_field", Material::energy_field()),
            ("machined_metal", Material::machined_metal()),
            ("recessed_display", Material::recessed_display()),
            ("touch_surface", Material::touch_surface()),
            ("touch_surface_pressed", Material::touch_surface_pressed()),
            ("chrome_bar", Material::chrome_bar()),
            ("modal_panel", Material::modal_panel()),
            ("live_data", Material::live_data()),
        ]
    }

    #[test]
    fn default_config_matches_material_new() {
        assert_eq!(MaterialConfig::default(), Material::new().to_config());
        assert_eq!(
            Material::from_config(&MaterialConfig::default()),
            Material::new()
        );
    }

    #[test]
    fn all_presets_roundtrip_through_config() {
        for (name, preset) in all_presets() {
            let cfg = preset.to_config();
            let rebuilt = Material::from_config(&cfg);
            assert_eq!(
                rebuilt, preset,
                "preset `{name}` did not round-trip identically through MaterialConfig"
            );
        }
    }

    #[test]
    fn advanced_backdrop_and_per_edge_border_roundtrip() {
        let mut backdrop = BackdropConfig::default()
            .blur_radius(18.0)
            .algorithm(BlurAlgorithm::DualFilter)
            .vibrancy(1.4)
            .brightness(-0.1)
            .noise_intensity(0.04)
            .with_blue_noise(true)
            .ramp(BlurRamp::radial([0.5, 0.5], 0.2, 0.8))
            .with_adaptive_config(AdaptiveVibrancyConfig {
                sample_radius: 2.0,
                vibrancy_boost: 0.25,
                border_blend: 0.4,
                temporal_blend: 0.3,
                blend_mode: VibrancyBlendMode::Overlay,
            });
        backdrop.tint = Color::linear(0.2, 0.4, 1.5, 0.35); // HDR blue channel

        let mat = Material::new()
            .corner_smoothing(0.75)
            .backdrop_blur(backdrop)
            .border_top(1.0, Color::WHITE)
            .border_bottom(2.0, Color::BLACK)
            .shadow(12.0, Color::srgba(0.1, 0.2, 0.3, 0.5), [2.0, 6.0]);

        let cfg = mat.to_config();
        assert_eq!(Material::from_config(&cfg), mat);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn all_presets_roundtrip_through_json() {
        for (name, preset) in all_presets() {
            let cfg = preset.to_config();
            let json = serde_json::to_string(&cfg).expect("serialize MaterialConfig");
            let decoded: MaterialConfig =
                serde_json::from_str(&json).expect("deserialize MaterialConfig");
            assert_eq!(
                decoded, cfg,
                "preset `{name}` MaterialConfig drifted across JSON round-trip"
            );
            assert_eq!(
                Material::from_config(&decoded),
                preset,
                "preset `{name}` Material drifted across JSON round-trip"
            );
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn empty_json_object_deserializes_to_default() {
        let cfg: MaterialConfig = serde_json::from_str("{}").expect("empty object");
        assert_eq!(cfg, MaterialConfig::default());
        assert_eq!(Material::from_config(&cfg), Material::new());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn hdr_color_survives_json_roundtrip() {
        let cfg = MaterialConfig {
            bevel_color: Color::linear(2.5, 0.5, 0.125, 0.75),
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).expect("serialize");
        let back: MaterialConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.bevel_color, cfg.bevel_color);
    }

    #[test]
    fn fill_gradient_linear_conic_and_solid_roundtrip() {
        let cases = [
            MaterialGradient::linear(
                Color::srgb(0.84, 0.86, 0.90),
                Color::srgb(0.56, 0.59, 0.65),
                135.0,
            ),
            MaterialGradient::conic(
                Color::srgba(0.2, 0.8, 1.0, 0.8),
                Color::srgba(0.9, 0.2, 0.8, 0.8),
                45.0,
            ),
            MaterialGradient::solid(Color::srgb(0.98, 0.97, 0.95)),
        ];

        for grad in cases {
            let cfg = MaterialConfig {
                fill_gradient: Some(grad),
                ..Default::default()
            };
            let mat = Material::from_config(&cfg);
            let back = mat.to_config();
            let back_grad = back.fill_gradient.expect("fill_gradient preserved");
            assert_eq!(back_grad.start, grad.start);
            assert_eq!(back_grad.end, grad.end);
            assert_eq!(back_grad.kind, grad.kind);
            assert!((back_grad.angle_degrees - grad.angle_degrees).abs() < 1e-3);
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn fill_gradient_roundtrips_through_json() {
        let cfg = MaterialConfig {
            fill_gradient: Some(MaterialGradient::linear(
                Color::srgb(0.18, 0.20, 0.24),
                Color::srgb(0.08, 0.09, 0.12),
                180.0,
            )),
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).expect("serialize");
        let back: MaterialConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, cfg);
    }
}
