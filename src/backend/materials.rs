//! Material system for shared quad visual properties.
//!
//! This module provides a GPU-efficient material system that allows multiple quads
//! to share visual properties (borders, shadows, gradients, textures, backdrop blur).
//! Materials are stored in a storage buffer and referenced by ID.
//!
//! # Architecture
//!
//! Materials are built from **flat orthogonal effects**:
//! every effect is an independent property that can be freely combined. This avoids
//! the artificial mutual exclusivity of enum-based approaches.
//!
//! ```text
//! ┌─────────────────────────────────────────────────────────────┐
//! │                     QuadMaterial                            │
//! │  ┌─────────┐ ┌─────────┐ ┌─────────┐ ┌─────────┐           │
//! │  │ Border  │ │ Shadow  │ │Gradient │ │ Texture │ ...       │
//! │  │ (opt)   │ │ (opt)   │ │ (opt)   │ │ (opt)   │           │
//! │  └─────────┘ └─────────┘ └─────────┘ └─────────┘           │
//! └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! # Usage
//!
//! ```ignore
//! // Create a material with multiple effects
//! let glass_card = Material::new()
//!     .backdrop_blur(BackdropConfig::frosted_glass())
//!     .border(1.0, Color::WHITE.with_alpha(0.3))
//!     .shadow(20.0, Color::BLACK.with_alpha(0.4), [0.0, 8.0])
//!     .build();
//!
//! // Add to buffer and get ID for use in quads
//! let material_id = material_buffer.add(glass_card);
//!
//! // Or use cache for automatic deduplication
//! let material_id = material_cache.get_or_insert(glass_card);
//! ```

use std::hash::{Hash, Hasher};

use bytemuck::{Pod, Zeroable};

use super::runs::Runs;
use super::table_rows::{TableRow, TableRows};

use crate::ColorScheme;
use crate::api::Color;

mod builder;
#[cfg(test)]
mod tests;
mod types;

pub use builder::Material;
use types::GlassFit;
pub use types::{DisplacementShape, GlassVariant, LightingMode, MaterialError, SurfaceEffect};

/// Material properties shared across multiple quads.
///
/// All effects are orthogonal and composable - any combination is valid.
/// Effects are independent properties, never mutually exclusive.
///
/// Stored in a **storage buffer** (not uniform) at bind group 3, binding 0.
/// Storage buffer allows dynamic material count with no 64KB limit.
/// Indexed by `QuadInstance::material_id`.
///
/// # Effect Rendering Order
///
/// The shader processes effects in this order:
/// 1. Backdrop blur (if `backdrop_blur_enabled`)
/// 2. Base color (from quad's `color` field)
/// 3. Texture blend (if `texture_id != 0`)
/// 4. Gradient overlay (if gradient colors have alpha)
/// 5. Border (if `border_width > 0`)
/// 6. Shadow (if `shadow_softness > 0`)
///
/// # GPU Representation
///
/// This struct is `#[repr(C)]` and implements `Pod`/`Zeroable` for direct GPU upload.
/// All fields are padded for proper GPU alignment.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct QuadMaterial {
    // === Border (zero widths = disabled) ===
    // NOTE: Uses vec4 padding throughout to ensure identical layout between
    // Rust and WGSL. vec3<f32> has 16-byte alignment in WGSL but [f32; 3]
    // only has 4-byte alignment in Rust, causing size mismatches.
    /// Per-edge border thicknesses `[top, right, bottom, left]` in logical
    /// pixels. Zero on an edge = no border on that edge.
    pub(crate) border_widths: [f32; 4],
    /// Gradient painted into the border annulus, as an index into
    /// [`GradientBuffer`](crate::GradientBuffer). 0 = flat border colours only.
    ///
    /// The gradient spans the border box in the shape's local space and is
    /// clipped to the annulus (CSS `border-image` semantics), compositing
    /// *over* the edge border colours just as the fill gradient composites
    /// over the background — an opaque gradient replaces the colour, a
    /// translucent one tints it.
    pub(crate) border_gradient_id: u32,
    /// Padding for GPU alignment (completes the 16-byte row).
    pub(crate) _pad0: [u32; 3],
    /// Top border color [r, g, b, a].
    pub(crate) border_color_top: [f32; 4],
    /// Right border color [r, g, b, a].
    pub(crate) border_color_right: [f32; 4],
    /// Bottom border color [r, g, b, a].
    pub(crate) border_color_bottom: [f32; 4],
    /// Left border color [r, g, b, a].
    pub(crate) border_color_left: [f32; 4],

    // === Shadows (zero count = disabled) ===
    /// Index of this material's first `ShadowInstance` in the shadow buffer.
    /// Only meaningful when `shadow_count > 0`.
    pub(crate) shadow_offset: u32,
    /// Number of stacked shadows (0 = none). Outer + inset shadows are stored
    /// contiguously in list order starting at `shadow_offset`.
    pub(crate) shadow_count: u32,
    /// Padding for GPU alignment (completes the 16-byte row).
    pub(crate) _pad1: [u32; 2],

    // === Caustic Shadows (backdrop-tinted shadows) ===
    /// Shadow rendering mode: 0 = solid color (default), 1 = caustic.
    ///
    /// Caustic shadows tint their color from the scene behind the glass —
    /// light passing through picks up the backdrop's color and focuses it
    /// under the shape. Applies to all outer shadows of this material.
    /// See [`ShadowMode`].
    pub(crate) shadow_mode: u32,
    /// Caustic saturation boost (1.0 = neutral, 1.2 = vibrant).
    /// Only read when `shadow_mode == 1`.
    pub(crate) shadow_saturation_boost: f32,
    /// Caustic brightness boost (0.0 = neutral, 0.1 = slight brightening).
    /// Only read when `shadow_mode == 1`.
    pub(crate) shadow_brightness_boost: f32,
    /// Padding for GPU alignment (completes the 16-byte row).
    pub(crate) _pad_shadow_mode: f32,

    // === Gradient (zero alpha on both colors = disabled) ===
    /// Simple gradient start color [r, g, b, a].
    ///
    /// Used when `gradient_id == 0`. For multi-stop gradients, use `gradient_id`
    /// to reference a [`GradientBuffer`](crate::GradientBuffer) entry instead.
    pub(crate) gradient_start: [f32; 4],
    /// Simple gradient end color [r, g, b, a].
    ///
    /// Used when `gradient_id == 0`.
    pub(crate) gradient_end: [f32; 4],
    /// Simple gradient angle in radians. 0 = left-to-right, PI/2 = top-to-bottom.
    ///
    /// Used when `gradient_id == 0`.
    pub(crate) gradient_angle: f32,
    /// Advanced gradient ID into [`GradientBuffer`](crate::GradientBuffer).
    ///
    /// When non-zero, the shader uses the referenced gradient definition instead
    /// of the simple `gradient_start`/`gradient_end` fields. This enables:
    /// - Multi-stop gradients (any number of stops)
    /// - Radial and conic gradients
    /// - Perceptual Oklab interpolation
    /// - Tile modes (repeat, mirror)
    ///
    /// Set to 0 to use the simple 2-color gradient above.
    pub(crate) gradient_id: u32,
    /// Simple gradient type: `0.0` = linear (default), `1.0` = conic.
    ///
    /// Conic gradients sweep angularly around the element center, interpolating
    /// from `gradient_start` to `gradient_end` over a full rotation. Use
    /// `gradient_angle` to offset the starting position.
    pub(crate) gradient_type: f32,
    /// Padding for GPU alignment.
    pub(crate) _pad3: f32,

    // === Style Transforms ===
    /// Horizontal and vertical skew factors [x, y].
    pub(crate) skew: [f32; 2],
    /// SDF distortion strength for wobbly edges.
    pub(crate) distortion: f32,
    /// Padding for GPU alignment.
    pub(crate) _pad4: f32,

    // === Texture (texture_id 0 = disabled) ===
    /// Texture array index. 0 = no texture.
    pub(crate) texture_id: u32,
    /// Template rendering mode. 0 = normal blend, 1 = use texture alpha as stencil for fill color.
    pub(crate) texture_is_template: u32,
    /// How the texture maps onto the quad: an
    /// [`ImageFit::material_code`](crate::api::ImageFit::material_code).
    /// 0 stretches the texture over the quad.
    pub(crate) image_fit: u32,
    /// 1 when the texture is one of Lumina's own render targets: its texels
    /// are premultiplied, in the encoding the frame renders in (gamma-encoded
    /// bytes on a raw target), and the shader converts them to straight
    /// linear colour. 0 for an image.
    pub(crate) texture_is_render_target: u32,
    /// Texture blend factor. 0 = pure color, 1 = pure texture.
    pub(crate) texture_blend: f32,
    /// Texture tiling scale [x, y].
    pub(crate) texture_scale: [f32; 2],
    /// Padding for GPU alignment.
    pub(crate) _pad6: f32,

    // === Backdrop Blur (full config embedded) ===
    /// Whether backdrop blur is enabled. 0 = disabled, 1 = enabled.
    pub(crate) backdrop_blur_enabled: u32,
    /// Blur radius in pixels. Default 24.0.
    pub(crate) backdrop_blur_radius: f32,
    /// Vibrancy multiplier. 1.0 = neutral, higher = more saturated.
    pub(crate) backdrop_vibrancy: f32,
    /// Brightness offset. 0.0 = neutral, -1.0 = black, +1.0 = 2x. Applied as `color *= 1 + brightness`.
    pub(crate) backdrop_brightness: f32,
    /// Noise intensity for texture. 0.0 = none.
    pub(crate) backdrop_noise: f32,
    /// Padding for GPU alignment (3 floats to complete vec4).
    pub(crate) _pad7: [f32; 3],
    /// Tint laid over the finished backdrop blur [r, g, b, a]; alpha is the
    /// overlay's opacity, 0 = no tint.
    pub(crate) backdrop_tint: [f32; 4],

    // === Optical Material Effects ===
    /// Specular highlight intensity (0.0 = disabled).
    /// Higher values create brighter highlights. Typical: 0.4-0.8.
    pub(crate) specular_intensity: f32,
    /// Specular highlight sharpness (higher = tighter highlight).
    /// 1.0 = diffuse glow, 64.0 = mirror-like. Typical: 8.0-24.0.
    pub(crate) specular_power: f32,
    /// Light source X position in normalized coords (0-1).
    /// 0.5 = centered horizontally.
    pub(crate) light_position_x: f32,
    /// Light source Y position in normalized coords (0-1).
    /// 0.0 = top, 1.0 = bottom.
    pub(crate) light_position_y: f32,

    /// Surface effect intensity (0.0 = disabled).
    /// Controls the strength of animated procedural overlays. Typical: 0.1-0.4.
    pub(crate) surface_effect_intensity: f32,
    /// Chromatic aberration amount for surface effects.
    /// 1.0 = no color separation, 1.5 = moderate, 2.0 = heavy.
    /// (Also used as IOR for true displacement in Phase 2.)
    pub(crate) surface_effect_chromatic: f32,
    /// Surface effect animation mode:
    /// 0 = static, 1 = shimmer, 2 = pulse, 3 = ripple.
    pub(crate) surface_effect: u32,
    /// Animation speed multiplier for surface effects.
    /// Default speeds: Shimmer=2.0, Pulse=1.5, Ripple=1.0.
    pub(crate) surface_effect_speed: f32,

    /// Bevel intensity (0.0 = disabled). A directional, light-driven edge
    /// shading (highlight on the lit edge, shadow on the away edge) that fakes
    /// a 3-D bevelled rim — it does not change geometry. Typical: 0.2-0.5.
    /// (Not to be confused with a CSS inset *shadow* — see `Shadow`.)
    pub(crate) bevel_intensity: f32,
    /// Bevel spread: how far from the edge the shading extends, in pixels.
    /// Typical: 8.0-32.0.
    pub(crate) bevel_spread: f32,
    /// Fresnel rim intensity (0.0 = default 0.3 weight, >0 = explicit weight).
    ///
    /// Controls the Fresnel reflection component of specular highlights.
    /// - 0.0 = use default (0.3 Fresnel / 0.7 Gaussian)
    /// - 0.1-1.0 = explicit Fresnel weight (higher = more edge glow)
    pub(crate) fresnel_intensity: f32,
    /// Padding for GPU alignment.
    pub(crate) _pad_bevel_b: f32,
    /// Bevel shading colour [r, g, b, a] (the shadow side; the lit side is white).
    pub(crate) bevel_color: [f32; 4],

    /// Dynamic lighting mode:
    /// 0 = static, 1 = cursor-relative, 2 = time-animated.
    pub(crate) lighting_mode: u32,
    /// Dynamic lighting strength (how much cursor/time affects highlights).
    /// 0.0 = no effect, 1.0 = full effect. Typical: 0.2-0.6.
    pub(crate) lighting_strength: f32,
    /// Padding for GPU alignment.
    pub(crate) _pad_lighting: [f32; 2],

    // === Corner Smoothing (squircle) ===
    /// Corner smoothing for squircle geometry (G3 continuity).
    ///
    /// Standard rounded rectangles have abrupt curvature changes at corners.
    /// Corner smoothing blends toward a superellipse (squircle) for smoother
    /// optical effects, which lens refraction needs.
    ///
    /// - `0.0` = standard corners (default)
    /// - `0.6` = squircle (recommended for UI)
    /// - `1.0` = full superellipse
    pub(crate) corner_smoothing: f32,
    /// Padding for GPU alignment.
    pub(crate) _pad_corner: [f32; 3],

    // === UV Displacement (lens effect) ===
    /// Displacement shape for UV refraction.
    ///
    /// 0 = None (disabled), 1 = ConvexLens (center magnifies).
    /// See [`DisplacementShape`] for full documentation.
    pub(crate) displacement_shape: u32,
    /// Displacement strength (magnification amount).
    ///
    /// For ConvexLens: 0.0 = no effect, 0.1-0.2 = subtle glass, 0.3+ = heavy distortion.
    pub(crate) displacement_strength: f32,
    /// Index of refraction for displacement calculations.
    ///
    /// 1.0 = air (no refraction), 1.5 = glass, 2.0 = heavy crystal.
    /// Higher values increase the magnification effect.
    pub(crate) displacement_ior: f32,
    /// Displacement edge refraction strength.
    ///
    /// Controls edge refraction independently from center magnification.
    /// Only applies to lens shapes (ConvexLens, ConcaveLens).
    /// When 0.0, the shader uses `displacement_strength` for both center and edge.
    pub(crate) displacement_edge_strength: f32,
    /// [`DisplacementShape::EdgeBand`] parameters in logical px:
    /// `x` = e-fold width, `y` = pull at the edge; `z`, `w` unused.
    pub(crate) displacement_edge_band: [f32; 4],

    // === Glass Fill & Tint (glass presets) ===
    /// Glass fill color [r, g, b, a] blended over blurred backdrop before processing.
    /// Provides the semi-opaque base for glass opacity control.
    /// Alpha controls blend strength. Default `[0,0,0,0]` = no fill.
    pub(crate) backdrop_glass_fill_color: [f32; 4],
    /// `x` = `BackdropConfig::effect_strength`, valid when flags bit 6 is
    /// set; the rest is padding. Carried for `from_material`; the shader
    /// never reads it.
    pub(crate) backdrop_effect: [f32; 4],

    // === Interaction Ripple (Material Design ink splash) ===
    /// Number of active ripples (0–3). 0 = disabled.
    pub(crate) ripple_count: u32,
    /// Padding for GPU alignment.
    pub(crate) _pad_ripple_count: [f32; 3],

    /// Shared ripple overlay color [r, g, b, a].
    /// Typically `text_color.with_alpha(0.12)`.
    pub(crate) ripple_color: [f32; 4],

    /// Ripple 0: [origin_x, origin_y, progress, opacity].
    /// Origin is in normalized view coordinates (0–1).
    /// Progress is 0.0 (just started) to 1.0 (fully expanded).
    /// Opacity is 0.0 (invisible) to 1.0 (fully visible).
    pub(crate) ripple_0: [f32; 4],
    /// Ripple 1: [origin_x, origin_y, progress, opacity].
    pub(crate) ripple_1: [f32; 4],
    /// Ripple 2: [origin_x, origin_y, progress, opacity].
    pub(crate) ripple_2: [f32; 4],

    // === Reveal Highlight (Windows Fluent cursor-tracking light) ===
    /// Reveal highlight: [position_x, position_y, opacity, radius].
    /// Position is in normalized view coordinates (0–1).
    /// Opacity controls fade in/out. Radius is in normalized coordinates.
    /// Disabled when opacity == 0.0.
    pub(crate) reveal: [f32; 4],
    /// Reveal highlight color [r, g, b, a].
    pub(crate) reveal_color: [f32; 4],

    // === Blur Dispatch (CPU-only, not read by the shader) ===
    // These carry BackdropConfig fields consumed by the compositor when
    // scheduling blur passes, so `Style::with_material(...)` can round-trip
    // via `BackdropConfig::from_material`. The shader never reads them —
    // layout assertions include them purely so Rust/WGSL sizes match.
    /// Blur algorithm (`BlurAlgorithm as u32`). `0` = Kawase (default).
    pub(crate) backdrop_algorithm: u32,
    /// Capture density for the blur slot. `0.0` is the sentinel for "use
    /// the library default" (0.5); non-zero stores the explicit
    /// `BackdropConfig::capture_scale`.
    pub(crate) backdrop_capture_scale: f32,
    /// Backdrop boolean flags, bit-packed: bit 0 = `noise_stable`,
    /// bit 1 = `blue_noise`, bit 2 = `reduced_transparency`,
    /// bit 3 = adaptive vibrancy enabled (`adaptive.is_some()`).
    pub(crate) backdrop_flags: u32,
    /// Backdrop stacking layer (`BackdropConfig::layer`).
    pub(crate) backdrop_layer: u32,
    /// Solid color used when `reduced_transparency` is set [r, g, b, a].
    pub(crate) backdrop_solid_fallback: [f32; 4],
    /// Adaptive vibrancy sample radius (valid when flags bit 3 is set).
    pub(crate) adaptive_sample_radius: f32,
    /// Adaptive vibrancy boost (additive to base vibrancy).
    pub(crate) adaptive_vibrancy_boost: f32,
    /// Adaptive vibrancy border blend (0 = feathered, 1 = hard).
    pub(crate) adaptive_border_blend: f32,
    /// Adaptive vibrancy temporal blend factor.
    pub(crate) adaptive_temporal_blend: f32,
    /// Adaptive vibrancy blend mode (`VibrancyBlendMode as u32`).
    pub(crate) adaptive_blend_mode: u32,
    /// Padding for GPU alignment — keeps total size a multiple of 16.
    pub(crate) _pad_backdrop_ext: [f32; 3],
    /// Progressive-blur ramp for the backdrop (valid when flags bit 4 is
    /// set): `[from.x, from.y, to.x, to.y]` for a linear ramp, or
    /// `[center.x, center.y, inner, outer]` when bit 5 marks it radial.
    /// Carried for `BackdropConfig::from_material`; the shader never reads it.
    pub(crate) backdrop_ramp: [f32; 4],
    /// `BackdropConfig::rim`: `x` = width in logical px (0 = none), `y` =
    /// brightness inside the band; `z`, `w` unused. Carried for
    /// `from_material`; the material shader reads it from its own uniforms.
    pub(crate) backdrop_rim: [f32; 4],
    /// `BackdropConfig::rim_fill_color` [r, g, b, a].
    pub(crate) backdrop_rim_fill_color: [f32; 4],
    /// Backdrop sampling transform for offset/zoom magnifiers:
    /// `[offset_x, offset_y, sample_scale, _pad]`.
    /// `offset_x`/`offset_y` shift the sampled region in logical pixels;
    /// `sample_scale` (`0.0` sentinel → `1.0`) zooms uniformly about the
    /// sampled center. Carried for `BackdropConfig::from_material`; the
    /// shader never reads it directly.
    pub(crate) backdrop_sample: [f32; 4],
    /// Normalized sub-rectangle `[u0, v0, u_span, v_span]` within the bound
    /// texture for atlas-packed textures (such as the SVG icon atlas).
    /// `[0.0, 0.0, 1.0, 1.0]` samples the entire texture.
    pub(crate) texture_uv_rect: [f32; 4],
}

/// Backdrop flag bits carried on [`QuadMaterial::backdrop_flags`].
///
/// Bit values are chosen so that an all-zero flags word decodes to the
/// library-default `BackdropConfig` — the same sentinel principle as
/// `backdrop_capture_scale`'s `0.0` (see
/// `from_default_material_reads_library_defaults`). That is why the
/// noise-stability bit is stored *inverted*: `noise_stable` defaults to
/// `true`, so the bit records the non-default state.
pub(crate) mod backdrop_flags {
    /// Inverse of `BackdropConfig::noise_stable` (which defaults to true).
    pub const NOISE_UNSTABLE: u32 = 1 << 0;
    /// `BackdropConfig::blue_noise`.
    pub const BLUE_NOISE: u32 = 1 << 1;
    /// `BackdropConfig::reduced_transparency`.
    pub const REDUCED_TRANSPARENCY: u32 = 1 << 2;
    /// `BackdropConfig::ramp` is set; `QuadMaterial::backdrop_ramp` holds it.
    pub const RAMP: u32 = 1 << 4;
    /// The ramp is radial (centre, inner, outer) rather than linear (from, to).
    pub const RAMP_RADIAL: u32 = 1 << 5;
    /// `QuadMaterial::backdrop_effect[0]` holds `BackdropConfig::effect_strength`.
    pub const EFFECT_STRENGTH_SET: u32 = 1 << 6;
    /// The material's colour stage (fill, vibrancy, brightness) runs on
    /// encoded values: `BackdropConfig::filter_space` is `Srgb`.
    pub const FILTER_SRGB: u32 = 1 << 7;
    /// `BackdropConfig::adaptive.is_some()`.
    pub const ADAPTIVE: u32 = 1 << 3;
    /// `BackdropConfig::solid_fallback_color` is set;
    /// `QuadMaterial::backdrop_solid_fallback` holds it.
    pub const SOLID_FALLBACK_SET: u32 = 1 << 8;
}

impl Default for QuadMaterial {
    fn default() -> Self {
        Self::DEFAULT
    }
}

// ============================================================================
// Compile-Time WGSL Alignment Verification
// ============================================================================
//
// These assertions verify at compile time that the Rust struct matches
// the WGSL shader struct layout exactly. If these fail, the shader will
// read garbage data from the GPU buffer.
//
// WGSL Alignment Rules:
// - vec4<f32> requires 16-byte alignment
// - vec3<f32> has 16-byte alignment in WGSL (not 12!)
// - vec2<f32> requires 8-byte alignment
// - f32 requires 4-byte alignment
//
// We avoid vec2/vec3 in the struct to prevent alignment mismatches.
// All fields use f32, u32, or [f32; 4] (which maps to vec4).

/// Expected size of QuadMaterial in WGSL (in bytes).
/// This value is computed by counting the struct fields in sdf.wgsl.
/// 336 (base, shadows as a 16-byte (offset, count) range)
/// + 16 (shadow mode: caustic params + pad)
/// + 16 (ripple_count) + 16 (ripple_color) + 48 (3×ripple) + 32 (reveal)
/// + 16 (blur dispatch: algorithm/capture scale/flags/layer)
/// + 16 (solid fallback color) + 16 (adaptive vibrancy scalars)
/// + 16 (adaptive blend mode + pad) + 16 (backdrop ramp)
/// + 16 (edge-band displacement) + 32 (colour-stage rim)
/// + 64 (per-edge border widths + 4 edge colours)
/// + 16 (backdrop_sample: offset + uniform zoom)
/// + 16 (texture_uv_rect: atlas sub-rectangle) = 688
pub const QUAD_MATERIAL_WGSL_SIZE: usize = 688;

const _QUAD_MATERIAL_SIZE_CHECK: () = {
    // Verify struct size matches WGSL layout
    assert!(
        std::mem::size_of::<QuadMaterial>() == QUAD_MATERIAL_WGSL_SIZE,
        "QuadMaterial size mismatch: Rust struct does not match WGSL layout"
    );

    // Verify 16-byte alignment for GPU storage buffer compatibility
    assert!(
        std::mem::align_of::<QuadMaterial>() >= 4,
        "QuadMaterial must have at least 4-byte alignment for GPU"
    );

    // Verify size is multiple of 16 (required for storage buffers with array stride)
    assert!(
        std::mem::size_of::<QuadMaterial>().is_multiple_of(16),
        "QuadMaterial size must be multiple of 16 for GPU storage buffer alignment"
    );
};

/// One CSS-style box shadow.
///
/// Mirrors the CSS `box-shadow` long-hand: an offset, a blur radius, a spread
/// that grows (outer) or shrinks (inset) the box before blurring, a colour, and
/// an `inset` flag. Outer and inset shadows stack in list order via
/// [`Style::box_shadow`](crate::Style::box_shadow).
///
/// `blur` is the CSS blur *radius*; the engine converts it to a Gaussian
/// standard deviation σ = `blur` / 2 at upload (the browser convention), so you
/// write the same number you would in CSS.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Shadow {
    /// Shadow offset `[x, y]` in pixels.
    #[cfg_attr(feature = "serde", serde(default))]
    pub offset: [f32; 2],
    /// CSS blur radius in pixels (`>= 0`). σ = `blur` / 2.
    #[cfg_attr(feature = "serde", serde(default))]
    pub blur: f32,
    /// Spread in pixels: grows the box (outer) or shrinks it (inset) before blur.
    #[cfg_attr(feature = "serde", serde(default))]
    pub spread: f32,
    /// Shadow colour.
    pub color: Color,
    /// `true` = inset shadow (painted inside the shape), `false` = outer.
    #[cfg_attr(feature = "serde", serde(default))]
    pub inset: bool,
}

/// How a material's outer shadows are colored.
///
/// Set via [`Material::shadow_mode`]. Applies to every outer shadow of the
/// material; inset shadows are always solid.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ShadowMode {
    /// Standard solid-color shadow (default). The shadow renders in the
    /// color given to [`Material::shadow`] / [`Material::box_shadow`].
    #[default]
    Solid,
    /// Caustic shadow tinted by the scene behind the glass.
    ///
    /// Light passing through glass picks up the color of what's visible
    /// through it and focuses onto the surface below — a leaf's shadow under
    /// a glass paperweight is green-tinted. The shader samples the captured
    /// backdrop scene around the shape's center, averages it, and tints the
    /// shadow with the boosted result. Where no backdrop scene is available
    /// (paths without backdrop capture), the shadow falls back to solid.
    Caustic {
        /// Saturation boost applied to the sampled backdrop color.
        /// 1.0 = neutral, 1.2 = vibrant. Typical: 1.1-1.3.
        saturation_boost: f32,
        /// Brightness boost added to the sampled backdrop color.
        /// 0.0 = neutral, 0.1 = slight brightening. Typical: 0.0-0.15.
        brightness_boost: f32,
    },
}

impl Shadow {
    /// Lowers this shadow to its GPU representation, converting the CSS blur
    /// radius to a Gaussian σ (`blur` / 2).
    pub(crate) fn to_instance(self) -> ShadowInstance {
        ShadowInstance {
            offset_x: self.offset[0],
            offset_y: self.offset[1],
            sigma: self.blur * 0.5,
            spread: self.spread,
            color: self.color.into(),
            inset: u32::from(self.inset),
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        }
    }
}

/// GPU representation of one [`Shadow`], indexed by a `(shadow_offset,
/// shadow_count)` range stored on [`QuadMaterial`].
///
/// 48 bytes. Like [`QuadMaterial`], it uses only `f32`/`u32`/`vec4` so the Rust
/// and WGSL layouts are byte-identical (the `color` vec4 sits at the 16-aligned
/// offset 16). Mirrors `ShadowInstance` in `sdf.wgsl` (`@group(1) @binding(4)`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct ShadowInstance {
    /// Offset x in pixels.
    pub offset_x: f32,
    /// Offset y in pixels.
    pub offset_y: f32,
    /// Gaussian standard deviation in pixels (= CSS blur / 2).
    pub sigma: f32,
    /// Spread in pixels (grows outer, shrinks inset).
    pub spread: f32,
    /// Shadow colour `[r, g, b, a]`.
    pub color: [f32; 4],
    /// `1` = inset, `0` = outer.
    pub inset: u32,
    /// Padding for GPU alignment.
    pub _pad0: u32,
    /// Padding for GPU alignment.
    pub _pad1: u32,
    /// Padding for GPU alignment.
    pub _pad2: u32,
}

/// Expected size of `ShadowInstance` in WGSL (bytes).
const SHADOW_INSTANCE_WGSL_SIZE: usize = 48;

const _: () = {
    assert!(
        std::mem::size_of::<ShadowInstance>() == SHADOW_INSTANCE_WGSL_SIZE,
        "ShadowInstance size mismatch: Rust struct does not match WGSL layout"
    );
    assert!(
        std::mem::size_of::<ShadowInstance>().is_multiple_of(16),
        "ShadowInstance size must be a multiple of 16 for GPU storage buffer alignment"
    );
};

impl QuadMaterial {
    /// Default material with all effects disabled.
    ///
    /// This is the material at index 0 in any MaterialCache. Quads with
    /// `material_id = 0` use this, meaning no material effects are applied.
    pub const DEFAULT: Self = Self {
        border_widths: [0.0; 4],
        border_gradient_id: 0,
        _pad0: [0; 3],
        border_color_top: [0.0, 0.0, 0.0, 0.0],
        border_color_right: [0.0, 0.0, 0.0, 0.0],
        border_color_bottom: [0.0, 0.0, 0.0, 0.0],
        border_color_left: [0.0, 0.0, 0.0, 0.0],
        shadow_offset: 0,
        shadow_count: 0,
        _pad1: [0; 2],
        shadow_mode: 0,
        shadow_saturation_boost: 1.0,
        shadow_brightness_boost: 0.0,
        _pad_shadow_mode: 0.0,
        gradient_start: [0.0, 0.0, 0.0, 0.0],
        gradient_end: [0.0, 0.0, 0.0, 0.0],
        gradient_angle: 0.0,
        gradient_id: 0,
        gradient_type: 0.0,
        _pad3: 0.0,
        skew: [0.0, 0.0],
        distortion: 0.0,
        _pad4: 0.0,
        texture_id: 0,
        texture_is_template: 0,
        image_fit: 0,
        texture_is_render_target: 0,
        texture_blend: 0.0,
        texture_scale: [1.0, 1.0],
        _pad6: 0.0,
        backdrop_blur_enabled: 0,
        backdrop_blur_radius: 24.0,
        backdrop_vibrancy: 1.0,
        backdrop_brightness: 0.0,
        backdrop_noise: 0.0,
        _pad7: [0.0; 3],
        backdrop_tint: [0.0, 0.0, 0.0, 0.0],

        // Optical effects disabled by default
        specular_intensity: 0.0,
        specular_power: 8.0, // Reasonable default when enabled
        light_position_x: 0.5,
        light_position_y: 0.0, // Top-center light by default
        surface_effect_intensity: 0.0,
        surface_effect_chromatic: 1.5, // Glass-like when enabled
        surface_effect: 0,             // Static
        surface_effect_speed: 1.0,     // Normal speed
        bevel_intensity: 0.0,
        bevel_spread: 16.0, // Reasonable default when enabled
        fresnel_intensity: 0.0,
        _pad_bevel_b: 0.0,
        bevel_color: [0.0, 0.0, 0.0, 1.0], // Black shadow
        lighting_mode: 0,                  // Static
        lighting_strength: 0.0,
        _pad_lighting: [0.0; 2],

        // Corner smoothing disabled by default
        corner_smoothing: 0.0,
        _pad_corner: [0.0; 3],

        // Displacement disabled by default
        displacement_shape: 0, // DisplacementShape::None
        displacement_strength: 0.0,
        displacement_ior: 1.5, // Glass-like when enabled
        displacement_edge_strength: 0.0,
        displacement_edge_band: [0.0; 4],
        backdrop_glass_fill_color: [0.0; 4],
        backdrop_effect: [0.0; 4],

        // Ripple disabled by default
        ripple_count: 0,
        _pad_ripple_count: [0.0; 3],
        ripple_color: [0.0; 4],
        ripple_0: [0.0; 4],
        ripple_1: [0.0; 4],
        ripple_2: [0.0; 4],

        // Reveal disabled by default
        reveal: [0.0; 4],
        reveal_color: [0.0; 4],

        // Blur dispatch — 0 encodes "use library defaults" on read-back
        // (Kawase algorithm, 0.5 capture scale).
        backdrop_algorithm: 0,
        backdrop_capture_scale: 0.0,
        backdrop_flags: 0,
        backdrop_layer: 0,
        backdrop_solid_fallback: [0.0; 4],
        adaptive_sample_radius: 0.0,
        adaptive_vibrancy_boost: 0.0,
        adaptive_border_blend: 0.0,
        adaptive_temporal_blend: 0.0,
        adaptive_blend_mode: 0,
        _pad_backdrop_ext: [0.0; 3],
        backdrop_ramp: [0.0; 4],
        backdrop_rim: [0.0; 4],
        backdrop_rim_fill_color: [0.0; 4],
        backdrop_sample: [0.0; 4],
        texture_uv_rect: [0.0, 0.0, 1.0, 1.0],
    };

    /// Returns true if any edge has a non-zero border width.
    #[inline]
    pub fn has_border(&self) -> bool {
        self.border_widths.iter().any(|&w| w > 0.0)
    }

    /// Per-edge border thicknesses `[top, right, bottom, left]` in logical pixels.
    #[inline]
    pub const fn border_widths(&self) -> [f32; 4] {
        self.border_widths
    }

    /// Top border color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn border_color_top(&self) -> [f32; 4] {
        self.border_color_top
    }

    /// Right border color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn border_color_right(&self) -> [f32; 4] {
        self.border_color_right
    }

    /// Bottom border color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn border_color_bottom(&self) -> [f32; 4] {
        self.border_color_bottom
    }

    /// Left border color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn border_color_left(&self) -> [f32; 4] {
        self.border_color_left
    }

    /// Corner smoothing factor (`0.0` = circular corners, `0.6` = squircle, `1.0` = superellipse).
    #[inline]
    pub const fn corner_smoothing(&self) -> f32 {
        self.corner_smoothing
    }

    /// Specular highlight intensity (`0.0` = disabled).
    #[inline]
    pub const fn specular_intensity(&self) -> f32 {
        self.specular_intensity
    }

    /// Specular highlight sharpness exponent.
    #[inline]
    pub const fn specular_power(&self) -> f32 {
        self.specular_power
    }

    /// Fresnel rim weight (`0.0` = default blend).
    #[inline]
    pub const fn fresnel_intensity(&self) -> f32 {
        self.fresnel_intensity
    }

    /// Normalized light source position `[x, y]`.
    #[inline]
    pub const fn light_position(&self) -> [f32; 2] {
        [self.light_position_x, self.light_position_y]
    }

    /// Normalized light source X coordinate.
    #[inline]
    pub const fn light_position_x(&self) -> f32 {
        self.light_position_x
    }

    /// Normalized light source Y coordinate.
    #[inline]
    pub const fn light_position_y(&self) -> f32 {
        self.light_position_y
    }

    /// Dynamic lighting mode.
    #[inline]
    pub const fn lighting_mode(&self) -> LightingMode {
        LightingMode::from_u32(self.lighting_mode)
    }

    /// Dynamic lighting strength (`0.0` = no effect, `1.0` = full effect).
    #[inline]
    pub const fn lighting_strength(&self) -> f32 {
        self.lighting_strength
    }

    /// Bevel shading intensity (`0.0` = disabled).
    #[inline]
    pub const fn bevel_intensity(&self) -> f32 {
        self.bevel_intensity
    }

    /// Bevel shading spread in logical pixels.
    #[inline]
    pub const fn bevel_spread(&self) -> f32 {
        self.bevel_spread
    }

    /// Bevel shadow-side color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn bevel_color(&self) -> [f32; 4] {
        self.bevel_color
    }

    /// Animated procedural surface effect mode.
    #[inline]
    pub const fn surface_effect(&self) -> SurfaceEffect {
        SurfaceEffect::from_u32(self.surface_effect)
    }

    /// Surface effect intensity (`0.0` = disabled).
    #[inline]
    pub const fn surface_effect_intensity(&self) -> f32 {
        self.surface_effect_intensity
    }

    /// Surface effect chromatic separation factor.
    #[inline]
    pub const fn surface_effect_chromatic(&self) -> f32 {
        self.surface_effect_chromatic
    }

    /// Surface effect animation speed multiplier.
    #[inline]
    pub const fn surface_effect_speed(&self) -> f32 {
        self.surface_effect_speed
    }

    /// Whether backdrop blur is enabled on this material.
    #[inline]
    pub const fn backdrop_blur_enabled(&self) -> bool {
        self.backdrop_blur_enabled != 0
    }

    /// Backdrop blur radius in logical pixels.
    #[inline]
    pub const fn backdrop_blur_radius(&self) -> f32 {
        self.backdrop_blur_radius
    }

    /// Backdrop vibrancy saturation multiplier.
    #[inline]
    pub const fn backdrop_vibrancy(&self) -> f32 {
        self.backdrop_vibrancy
    }

    /// Backdrop brightness offset.
    #[inline]
    pub const fn backdrop_brightness(&self) -> f32 {
        self.backdrop_brightness
    }

    /// Backdrop noise intensity.
    #[inline]
    pub const fn backdrop_noise(&self) -> f32 {
        self.backdrop_noise
    }

    /// Backdrop tint overlay color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn backdrop_tint(&self) -> [f32; 4] {
        self.backdrop_tint
    }

    /// Backdrop rim fill color `[r, g, b, a]` in linear RGBA.
    #[inline]
    pub const fn backdrop_rim_fill_color(&self) -> [f32; 4] {
        self.backdrop_rim_fill_color
    }

    /// UV displacement strength.
    #[inline]
    pub const fn displacement_strength(&self) -> f32 {
        self.displacement_strength
    }

    /// UV displacement index of refraction.
    #[inline]
    pub const fn displacement_ior(&self) -> f32 {
        self.displacement_ior
    }

    /// UV displacement edge refraction strength.
    #[inline]
    pub const fn displacement_edge_strength(&self) -> f32 {
        self.displacement_edge_strength
    }

    /// Returns true if this material has no effects (equivalent to DEFAULT).
    pub fn is_empty(&self) -> bool {
        !self.has_border()
            && self.shadow_count == 0
            && self.gradient_start[3] == 0.0
            && self.gradient_end[3] == 0.0
            && self.gradient_id == 0
            && self.texture_id == 0
            && self.backdrop_blur_enabled == 0
            && self.skew == [0.0, 0.0]
            && self.distortion == 0.0
            && self.specular_intensity == 0.0
            && self.surface_effect_intensity == 0.0
            && self.bevel_intensity == 0.0
            && self.corner_smoothing == 0.0
            && self.displacement_shape == 0
            && self.ripple_count == 0
            && self.reveal[2] == 0.0 // reveal opacity
    }

    /// Computes a hash of the material's content for deduplication.
    fn content_hash(&self) -> u64 {
        let mut hasher = crate::hash::FastHasher::default();

        // Hash all effect-relevant fields (skip padding)
        for w in &self.border_widths {
            w.to_bits().hash(&mut hasher);
        }
        self.border_gradient_id.hash(&mut hasher);
        for edge in [
            &self.border_color_top,
            &self.border_color_right,
            &self.border_color_bottom,
            &self.border_color_left,
        ] {
            for c in edge {
                c.to_bits().hash(&mut hasher);
            }
        }
        // The shadow list is not part of the material: `MaterialCache` hashes
        // it beside the material, and the offset is where its shadow table
        // lays the list out, not what the material looks like.
        self.shadow_count.hash(&mut hasher);
        self.shadow_mode.hash(&mut hasher);
        self.shadow_saturation_boost.to_bits().hash(&mut hasher);
        self.shadow_brightness_boost.to_bits().hash(&mut hasher);
        for c in &self.gradient_start {
            c.to_bits().hash(&mut hasher);
        }
        for c in &self.gradient_end {
            c.to_bits().hash(&mut hasher);
        }
        self.gradient_angle.to_bits().hash(&mut hasher);
        self.gradient_id.hash(&mut hasher);
        self.gradient_type.to_bits().hash(&mut hasher);
        for v in &self.skew {
            v.to_bits().hash(&mut hasher);
        }
        self.distortion.to_bits().hash(&mut hasher);
        self.texture_id.hash(&mut hasher);
        self.texture_is_template.hash(&mut hasher);
        self.image_fit.hash(&mut hasher);
        self.texture_is_render_target.hash(&mut hasher);
        self.texture_blend.to_bits().hash(&mut hasher);
        for v in &self.texture_scale {
            v.to_bits().hash(&mut hasher);
        }
        for v in &self.texture_uv_rect {
            v.to_bits().hash(&mut hasher);
        }
        self.backdrop_blur_enabled.hash(&mut hasher);
        self.backdrop_blur_radius.to_bits().hash(&mut hasher);
        self.backdrop_vibrancy.to_bits().hash(&mut hasher);
        self.backdrop_brightness.to_bits().hash(&mut hasher);
        self.backdrop_noise.to_bits().hash(&mut hasher);
        for c in &self.backdrop_tint {
            c.to_bits().hash(&mut hasher);
        }

        // Optical effects
        self.specular_intensity.to_bits().hash(&mut hasher);
        self.specular_power.to_bits().hash(&mut hasher);
        self.light_position_x.to_bits().hash(&mut hasher);
        self.light_position_y.to_bits().hash(&mut hasher);
        self.surface_effect_intensity.to_bits().hash(&mut hasher);
        self.surface_effect_chromatic.to_bits().hash(&mut hasher);
        self.surface_effect.hash(&mut hasher);
        self.surface_effect_speed.to_bits().hash(&mut hasher);
        self.bevel_intensity.to_bits().hash(&mut hasher);
        self.bevel_spread.to_bits().hash(&mut hasher);
        self.fresnel_intensity.to_bits().hash(&mut hasher);
        for c in &self.bevel_color {
            c.to_bits().hash(&mut hasher);
        }
        self.lighting_mode.hash(&mut hasher);
        self.lighting_strength.to_bits().hash(&mut hasher);
        self.corner_smoothing.to_bits().hash(&mut hasher);

        // Displacement
        self.displacement_shape.hash(&mut hasher);
        self.displacement_strength.to_bits().hash(&mut hasher);
        self.displacement_ior.to_bits().hash(&mut hasher);
        self.displacement_edge_strength.to_bits().hash(&mut hasher);
        for c in &self.displacement_edge_band {
            c.to_bits().hash(&mut hasher);
        }
        for c in &self.backdrop_glass_fill_color {
            c.to_bits().hash(&mut hasher);
        }
        for c in &self.backdrop_effect {
            c.to_bits().hash(&mut hasher);
        }
        for c in &self.backdrop_rim {
            c.to_bits().hash(&mut hasher);
        }
        for c in &self.backdrop_rim_fill_color {
            c.to_bits().hash(&mut hasher);
        }

        // Ripple
        self.ripple_count.hash(&mut hasher);
        for c in &self.ripple_color {
            c.to_bits().hash(&mut hasher);
        }
        for v in &self.ripple_0 {
            v.to_bits().hash(&mut hasher);
        }
        for v in &self.ripple_1 {
            v.to_bits().hash(&mut hasher);
        }
        for v in &self.ripple_2 {
            v.to_bits().hash(&mut hasher);
        }

        // Reveal
        for v in &self.reveal {
            v.to_bits().hash(&mut hasher);
        }
        for c in &self.reveal_color {
            c.to_bits().hash(&mut hasher);
        }

        // Blur dispatch (algorithm/capture scale change blur output even when
        // every other field is identical, so they must participate in the
        // content hash or MaterialCache will dedupe distinct configurations).
        self.backdrop_algorithm.hash(&mut hasher);
        self.backdrop_capture_scale.to_bits().hash(&mut hasher);
        // Backdrop dispatch extension — same rationale: noise character,
        // layering, reduced-transparency fallback, and adaptive vibrancy
        // all change the composited output.
        self.backdrop_flags.hash(&mut hasher);
        self.backdrop_layer.hash(&mut hasher);
        for c in &self.backdrop_solid_fallback {
            c.to_bits().hash(&mut hasher);
        }
        for v in &self.backdrop_ramp {
            v.to_bits().hash(&mut hasher);
        }
        for v in &self.backdrop_sample {
            v.to_bits().hash(&mut hasher);
        }
        self.adaptive_sample_radius.to_bits().hash(&mut hasher);
        self.adaptive_vibrancy_boost.to_bits().hash(&mut hasher);
        self.adaptive_border_blend.to_bits().hash(&mut hasher);
        self.adaptive_temporal_blend.to_bits().hash(&mut hasher);
        self.adaptive_blend_mode.hash(&mut hasher);

        hasher.finish()
    }

    /// Returns true when the material's lighting reacts to cursor position.
    #[inline]
    pub fn is_cursor_reactive(&self) -> bool {
        self.lighting_mode == LightingMode::Cursor as u32 && self.lighting_strength > 0.0
    }

    /// Returns true when the material's lighting or surface effect animates with time.
    #[inline]
    pub fn is_time_animated(&self) -> bool {
        (self.lighting_mode == LightingMode::Animated as u32 && self.lighting_strength > 0.0)
            || (self.surface_effect_intensity > 0.0
                && self.surface_effect != 0
                && self.surface_effect_speed != 0.0)
    }
}

/// A material as the table interns it: its [`QuadMaterial`] with the shadow
/// offset left at zero, and its box-shadow list, which the shadow table lays
/// out where it has room.
#[derive(Debug, Clone)]
struct MaterialRow {
    material: QuadMaterial,
    shadows: std::sync::Arc<[ShadowInstance]>,
}

impl MaterialRow {
    fn new(mut material: QuadMaterial, shadows: std::sync::Arc<[ShadowInstance]>) -> Self {
        material.shadow_offset = 0;
        material.shadow_count = shadows.len() as u32;
        Self { material, shadows }
    }

    /// The key its shadow list is laid out under; `None` without shadows.
    fn shadow_key(&self) -> Option<u64> {
        (!self.shadows.is_empty()).then(|| Runs::key(&self.shadows))
    }
}

impl TableRow for MaterialRow {
    fn key(&self) -> u64 {
        use std::hash::Hasher;
        let mut hasher = crate::hash::FastHasher::default();
        hasher.write_u64(self.material.content_hash());
        hasher.write_u64(Runs::key(&self.shadows));
        hasher.finish()
    }

    fn same(&self, other: &Self) -> bool {
        bytemuck::bytes_of(&self.material) == bytemuck::bytes_of(&other.material)
            && bytemuck::cast_slice::<ShadowInstance, u8>(&self.shadows)
                == bytemuck::cast_slice::<ShadowInstance, u8>(&other.shadows)
    }
}

/// The GPU table of materials, and of the box-shadow lists beside it.
///
/// Materials live in a **storage buffer** the SDF pipeline binds in its group
/// 1, indexed by a quad's `material_id`; the default material (all effects
/// off) is always at index 0, so `material_id = 0` applies none. A material's
/// box-shadows are a run in a second table, which the cache lays out from the
/// lists its materials hold.
///
/// # Lifecycle
///
/// Identical materials share a row. A row a [`Quad`](crate::Quad) registers
/// as it converts lives while render calls register or draw it, so a material
/// drawn every frame keeps one row and one that changes every frame (an
/// animated shadow) frees the last frame's row for this frame's. A material
/// added through [`get_or_insert`](Self::get_or_insert) or
/// [`add_unique`](Self::add_unique) is pinned: its ID stays valid across
/// frames that do not draw it, until [`unpin_all`](Self::unpin_all).
///
/// # Limit
///
/// The table holds as many materials as one storage binding does (226
/// thousand in the 128 MiB lumina asks for), and the shadow table as many
/// shadows (2.8 million). A new material past either gets
/// [`NO_ROW`](super::NO_ROW), and a quad using it is not drawn and is
/// reported.
///
/// # Example
///
/// ```ignore
/// let mut cache = MaterialCache::new(device)?;
///
/// // These return the same ID because the materials are identical
/// let id1 = cache.get_or_insert(Material::new().border(1.0, Color::BLACK));
/// let id2 = cache.get_or_insert(Material::new().border(1.0, Color::BLACK));
/// assert_eq!(id1, id2);
/// ```
pub struct MaterialCache {
    rows: TableRows<MaterialRow>,
    gpu: wgpu::Buffer,
    /// Rows the GPU table holds.
    capacity: usize,
    shadows: Runs<ShadowInstance>,
    hits: usize,
    misses: usize,
}

impl MaterialCache {
    /// Rows each GPU table holds before its first growth.
    const INITIAL_CAPACITY: usize = 64;

    /// Creates a cache holding the default material at index 0.
    ///
    /// # Errors
    /// [`MaterialError::OverDeviceLimit`] only for a table the device cannot
    /// bind; its rows are cut to what it binds first.
    pub fn new(device: &wgpu::Device) -> Result<Self, MaterialError> {
        let max_rows = super::allocate::table_rows::<QuadMaterial>(device);
        let capacity = Self::INITIAL_CAPACITY.min(max_rows);
        Ok(Self {
            rows: TableRows::new(
                MaterialRow::new(QuadMaterial::DEFAULT, std::sync::Arc::new([])),
                max_rows,
            ),
            gpu: Self::create_table(device, capacity)?,
            capacity,
            shadows: Runs::new(device, "Shadow Storage Buffer", Self::INITIAL_CAPACITY)?,
            hits: 0,
            misses: 0,
        })
    }

    fn create_table(device: &wgpu::Device, rows: usize) -> Result<wgpu::Buffer, MaterialError> {
        Ok(super::allocate::table_buffer::<QuadMaterial>(
            device,
            "Material Storage Buffer",
            rows,
        )?)
    }

    /// Interns a material (and its box-shadow list), pinned, and returns its
    /// ID: identical materials share one, so the ID can live in a hand-built
    /// `QuadInstance` across frames. [`NO_ROW`](super::NO_ROW) when the
    /// tables are as long as the device binds, or the material reads a
    /// gradient that had no row.
    pub fn get_or_insert(&mut self, material: impl Into<Material>) -> u32 {
        self.insert(material.into(), true)
    }

    /// Registers a material for the current render call and returns its ID,
    /// as [`get_or_insert`](Self::get_or_insert) but unpinned: the row lives
    /// while render calls register or draw it.
    pub(crate) fn intern(&mut self, material: impl Into<Material>) -> u32 {
        self.insert(material.into(), false)
    }

    fn insert(&mut self, material: Material, pin: bool) -> u32 {
        let inner = material.inner;
        if inner.gradient_id == super::NO_ROW || inner.border_gradient_id == super::NO_ROW {
            return super::NO_ROW;
        }
        let shadows: std::sync::Arc<[ShadowInstance]> = if material.shadows.is_empty() {
            std::sync::Arc::from([])
        } else {
            material
                .shadows
                .iter()
                .copied()
                .map(Shadow::to_instance)
                .collect()
        };
        let row = MaterialRow::new(inner, shadows);
        let key = row.key();
        if let Some(id) = self.rows.find_and_touch_keyed(&row, key, pin) {
            self.hits += 1;
            return id;
        }
        let shadow_info = row.shadow_key().map(|sk| (sk, row.shadows.len()));
        if let Some((sk, len)) = shadow_info
            && !self.shadows.has_room(sk, len)
        {
            return super::NO_ROW;
        }
        let Some(id) = self.rows.insert_keyed(row, key, pin) else {
            return super::NO_ROW;
        };
        self.misses += 1;
        if let Some((sk, len)) = shadow_info {
            self.shadows.add_user(sk, len);
        }
        id
    }

    /// Adds a material without interning it, pinned, for a material updated
    /// in place every frame ([`update`](Self::update)) rather than added
    /// anew. [`NO_ROW`](super::NO_ROW) when the table is full.
    pub fn add_unique(&mut self, material: QuadMaterial) -> u32 {
        self.misses += 1;
        let row = MaterialRow::new(material, std::sync::Arc::new([]));
        self.rows.insert_unique(row, true).unwrap_or(super::NO_ROW)
    }

    /// Replaces a live material in place, without box-shadows; its ID is
    /// unchanged. Returns `false` if no live material has the ID.
    ///
    /// Use this for per-frame animation of material properties: quads holding
    /// the ID draw the new values on the next render.
    pub fn update(&mut self, id: u32, material: QuadMaterial) -> bool {
        let Some(old) = self.rows.get(id) else {
            return false;
        };
        if let Some(key) = old.shadow_key() {
            self.shadows.remove_user(key);
        }
        self.rows
            .set(id, MaterialRow::new(material, std::sync::Arc::new([])))
    }

    /// Returns the live material with the given ID; its shadow range reads
    /// zero, since the shadow table places it.
    pub fn get(&self, id: u32) -> Option<&QuadMaterial> {
        self.rows.get(id).map(|row| &row.material)
    }

    /// Content hash of the live material (including its box-shadow list) at `id`.
    pub(crate) fn content_key(&self, id: u32) -> Option<u64> {
        self.rows.content_key(id)
    }

    /// Farthest outer box-shadow reach in logical pixels (`|offset| + 3*sigma + max(spread, 0)`).
    pub(crate) fn outer_shadow_reach_logical(&self, id: u32) -> f32 {
        let Some(row) = self.rows.get(id) else {
            return 0.0;
        };
        let mut reach = 0.0_f32;
        for s in row.shadows.iter() {
            if s.inset == 0 {
                let r = s.offset_x.hypot(s.offset_y) + 3.0 * s.sigma + s.spread.max(0.0);
                reach = reach.max(r);
            }
        }
        reach
    }

    /// Unpins every material added with [`get_or_insert`](Self::get_or_insert)
    /// or [`add_unique`](Self::add_unique); each is then kept only while
    /// render calls draw it.
    pub fn unpin_all(&mut self) {
        self.rows.unpin_all();
    }

    /// Ends a render call once it has recorded its draws: keeps the materials
    /// `drawn` names, and frees every unpinned one the call neither
    /// registered nor drew.
    pub(crate) fn end_render_call(&mut self, drawn: impl IntoIterator<Item = u32>) {
        self.rows.mark_drawn(drawn);
        let shadows = &mut self.shadows;
        self.rows.end_call(|row| {
            if let Some(key) = row.shadow_key() {
                shadows.remove_user(key);
            }
        });
    }

    /// The gradients the live materials read: the gradient rows they keep.
    pub(crate) fn gradient_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.rows
            .live_rows()
            .flat_map(|(_, row)| [row.material.gradient_id, row.material.border_gradient_id])
    }

    /// Uploads the materials and shadows changed since the last sync,
    /// growing either table first if it must.
    ///
    /// # Returns
    /// - `SyncResult::NoChanges` if both tables were already up to date
    /// - `SyncResult::Updated` if data was uploaded in place
    /// - `SyncResult::Reallocated` if a table was recreated (the SDF bind
    ///   group, which binds both, must be rebuilt)
    ///
    /// # Errors
    /// [`MaterialError::OverDeviceLimit`] only if a table grew past what the
    /// device binds, which interning never lets it.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<super::SyncResult, MaterialError> {
        let relaid = self.shadows.is_stale();
        let mut reallocated = relaid
            && self.shadows.lay_out(
                device,
                queue,
                self.rows
                    .live_rows()
                    .filter_map(|(_, row)| Some((row.shadow_key()?, &row.shadows[..]))),
            )?;
        let written = self.rows.take_written();
        let len = self.rows.rows().len();
        // A layout moves runs: every material's offset is uploaded again.
        let mut range = if relaid { Some(0..len) } else { written };
        if len > self.capacity {
            let capacity = (self.capacity.max(len) * 2).min(self.rows.max_rows());
            self.gpu = Self::create_table(device, capacity)?;
            self.capacity = capacity;
            reallocated = true;
            range = Some(0..len);
        }
        let Some(range) = range else {
            return Ok(super::SyncResult::NoChanges);
        };
        let shadows = &self.shadows;
        let staged: Vec<QuadMaterial> = self.rows.rows()[range.clone()]
            .iter()
            .map(|row| QuadMaterial {
                shadow_offset: row.shadow_key().map_or(0, |key| shadows.offset(key)),
                ..row.material
            })
            .collect();
        let at = (range.start * std::mem::size_of::<QuadMaterial>()) as wgpu::BufferAddress;
        queue.write_buffer(&self.gpu, at, bytemuck::cast_slice(&staged));
        Ok(if reallocated {
            super::SyncResult::Reallocated
        } else {
            super::SyncResult::Updated
        })
    }

    /// The GPU material table, for binding at `@group(1) @binding(0)`.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu
    }

    /// The GPU shadow table, for binding at `@group(1) @binding(4)`.
    pub fn shadow_gpu_buffer(&self) -> &wgpu::Buffer {
        self.shadows.gpu_buffer()
    }

    /// Returns the number of live materials, the default included.
    pub fn len(&self) -> usize {
        self.rows.live()
    }

    /// Returns true if only the default material is live.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// Returns cache hit statistics (hits, misses) for profiling.
    pub fn stats(&self) -> (usize, usize) {
        (self.hits, self.misses)
    }
}
