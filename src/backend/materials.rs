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

/// Dynamic lighting mode for optical materials.
///
/// Controls how specular highlights respond to cursor position or time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LightingMode {
    /// Highlights are static, based on `light_position`.
    #[default]
    Static = 0,
    /// Highlights shift based on cursor position relative to element.
    /// Creates interactive, touch-responsive surfaces.
    Cursor = 1,
    /// Highlights animate over time with subtle circular motion.
    /// Creates living, dynamic surfaces without user interaction.
    Animated = 2,
}

impl LightingMode {
    /// Decodes a `QuadMaterial::lighting_mode` discriminant into a [`LightingMode`].
    pub const fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::Cursor,
            2 => Self::Animated,
            _ => Self::Static,
        }
    }
}

/// Animated procedural surface effects.
///
/// These add visual interest through animated color overlays, not optical distortion.
/// For true refraction effects (UV displacement), see [`DisplacementShape`].
///
/// # Effects
///
/// - `Static`: Subtle constant refraction pattern (glass, ice look)
/// - `Shimmer`: Iridescent color shift, like oil on water or holographic foil
/// - `Pulse`: Radial energy pulse from center outward (sci-fi force fields)
/// - `Ripple`: Caustic light patterns, like light through water
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum SurfaceEffect {
    /// Static refraction pattern - subtle glass/ice look.
    #[default]
    Static = 0,
    /// Iridescent color shift, like oil on water or holographic foil.
    Shimmer = 1,
    /// Radial energy pulse from center outward. Sci-fi force fields.
    Pulse = 2,
    /// Caustic light patterns, like light through water.
    Ripple = 3,
}

impl SurfaceEffect {
    /// Decodes a `QuadMaterial::surface_effect` discriminant into a [`SurfaceEffect`].
    pub const fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::Shimmer,
            2 => Self::Pulse,
            3 => Self::Ripple,
            _ => Self::Static,
        }
    }
}

/// Shape of UV displacement for true optical refraction.
///
/// Unlike [`SurfaceEffect`] which adds color overlays, displacement shapes
/// actually distort the UV coordinates used to sample the backdrop texture,
/// creating realistic refraction effects like a glass lens.
///
/// # Lens shapes
///
/// The `ConvexLens` shape reads as a thick pane of glass:
/// - Center of the element magnifies the backdrop (like looking through glass)
/// - Edges compress slightly (spherical aberration)
/// - Combined with backdrop blur, creates a "floating glass" look
///
/// The `EdgeBand` shape is the measured refraction of the glass presets: a
/// fixed-width band inside the edge, in logical pixels, with a flat interior.
///
/// # Animated Effects
///
/// Some shapes like `Ripple`, `HeatHaze`, and `Swirl` are animated and use
/// the compositor's time uniform. These create dynamic distortion effects
/// useful for water, heat shimmer, and vortex visuals.
///
/// # Example
///
/// ```ignore
/// // Thick optical glass with convex lens displacement
/// Material::refractive_glass()
///     .displacement(DisplacementShape::ConvexLens, 0.15, 0.08, 1.5)
///     .corner_smoothing(0.6)
///
/// // Water ripple effect (edge_strength ignored for non-lens shapes)
/// Material::new()
///     .backdrop_blur_simple(1.0, Color::TRANSPARENT)
///     .displacement(DisplacementShape::Ripple, 0.1, 0.0, 1.0)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[repr(u32)]
pub enum DisplacementShape {
    /// No UV displacement (default). Backdrop sampled at original coordinates.
    #[default]
    None = 0,
    /// Convex lens magnification - center magnifies, edges compress.
    ///
    /// Simulates looking through a thick glass lens. The center of the element
    /// appears magnified while edges show subtle compression.
    ///
    /// Parameters:
    /// - `strength`: Magnification amount (0.0-0.5, typical: 0.1-0.2)
    /// - `ior`: Index of refraction (1.0-2.0, glass ≈ 1.5)
    ConvexLens = 1,
    /// Concave lens minification - center shrinks, edges expand (fisheye).
    ///
    /// Opposite of convex lens. Creates a "looking through a peephole" effect
    /// where the center appears smaller/further away.
    ///
    /// Use cases: Minimap views, portal effects, security camera look
    ///
    /// Parameters:
    /// - `strength`: Minification amount (0.0-0.5, typical: 0.1-0.3)
    /// - `ior`: Index of refraction (affects edge distortion)
    ConcaveLens = 2,
    /// Concentric waves from center (animated).
    ///
    /// Creates expanding circular ripples like water after a droplet impact.
    /// The effect is time-animated for continuous motion.
    ///
    /// Use cases: Water surfaces, impact effects, sonar/radar displays
    ///
    /// Parameters:
    /// - `strength`: Wave amplitude (0.0-0.3, typical: 0.05-0.15)
    /// - `ior`: Wave frequency multiplier (higher = more waves)
    Ripple = 3,
    /// Animated noise displacement (heat shimmer).
    ///
    /// Creates wavy distortion like heat rising from hot surfaces.
    /// Uses time-animated noise for organic movement.
    ///
    /// Use cases: Hot surfaces, mirages, force fields, dream sequences
    ///
    /// Parameters:
    /// - `strength`: Distortion amount (0.0-0.2, typical: 0.03-0.08)
    /// - `ior`: Noise scale (higher = finer detail)
    HeatHaze = 4,
    /// A fixed-width inward pull along the element's edge, the refraction
    /// of thick glass measured on a reference material: the backdrop is
    /// drawn inward by `displacement_edge_pull` logical px at the edge,
    /// decaying as `exp(-distance / displacement_edge_width)`, with a flat
    /// interior. Width and pull are in logical pixels and do not scale with
    /// the element, unlike the lens shapes. See
    /// [`BackdropConfig::edge_band`](crate::compositor::BackdropConfig::edge_band).
    EdgeBand = 6,
    /// Rotational displacement (vortex).
    ///
    /// Creates a swirling effect that rotates UVs around the center.
    /// The rotation amount varies by distance from center.
    ///
    /// Use cases: Portals, loading spinners, magical effects, whirlpools
    ///
    /// Parameters:
    /// - `strength`: Maximum rotation in radians (0.0-2.0, typical: 0.3-1.0)
    /// - `ior`: Falloff exponent (higher = rotation concentrated at center)
    Swirl = 5,
}

impl DisplacementShape {
    /// Decodes a `QuadMaterial::displacement_shape` discriminant into a [`DisplacementShape`].
    pub const fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::ConvexLens,
            2 => Self::ConcaveLens,
            3 => Self::Ripple,
            4 => Self::HeatHaze,
            5 => Self::Swirl,
            6 => Self::EdgeBand,
            _ => Self::None,
        }
    }
}

/// Which of the reference's measured glass surfaces a [`Material::glass`]
/// draws. Each variant has a light and a dark fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum GlassVariant {
    /// Heavy frosted glass: content behind it is unreadable, its colours
    /// bleed through. Panels, sidebars, cards.
    Regular,
    /// Light frosting: content behind it stays readable. Toolbars, tab bars.
    Clear,
    /// The menu surface: its own fill, a lighter blur than `Regular`, and a
    /// rim inside the edge that brightens with the backdrop. Menus,
    /// popovers.
    Menu,
    /// The label surface: a translucent fill that barely blurs and does
    /// not refract, with a rim like the menu's and a soft halo outside the
    /// edge in its own colour. Tool tips.
    Tooltip,
}

/// The fitted constants of one glass variant in one scheme, as
/// [`Material::glass`] assembles them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GlassFit {
    blur_radius: f32,
    vibrancy: f32,
    brightness: f32,
    fill: f32,
    fill_alpha: f32,
    effect_strength: f32,
    /// The edge band's pull and e-fold width in logical px, or none.
    edge_band: Option<(f32, f32)>,
    /// The colour stage's rim band inside the edge, or none.
    rim: Option<GlassRim>,
    /// A halo outside the edge, or none.
    halo: Option<GlassHalo>,
    /// The sRGB grey the reference draws under its reduce-transparency
    /// setting, measured over a mid-grey backdrop: what the glass falls back
    /// to. Clear darkens over brighter backdrops (light 88 over black to 54
    /// over white, dark 14 to 0); the others are solid in the dark and read
    /// 229 to 255 in the light.
    solid_fallback: u8,
}

/// A fitted drop shadow with no offset: a wide, faint darkening past the
/// edge. `sigma` in logical px; `color` is a grey level.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GlassHalo {
    sigma: f32,
    color: f32,
    alpha: f32,
}

/// The measured edge band of the glass shapes: pull and e-fold width,
/// logical px.
const EDGE_BAND: (f32, f32) = (51.5, 5.8);

/// A fitted [`BackdropConfig::rim`](crate::compositor::BackdropConfig::rim):
/// the band's width in logical px and the grey fill and brightness the
/// stage runs with inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GlassRim {
    width: f32,
    fill: f32,
    fill_alpha: f32,
    brightness: f32,
}

impl GlassFit {
    fn of(variant: GlassVariant, scheme: ColorScheme) -> Self {
        use ColorScheme::{Dark, Light};
        use GlassVariant::{Clear, Menu, Regular, Tooltip};
        match (variant, scheme) {
            (Regular, Light) => Self {
                solid_fallback: 246,
                blur_radius: 8.8,
                vibrancy: 2.68,
                brightness: 0.094,
                fill: 0.928,
                fill_alpha: 0.651,
                effect_strength: 0.61,
                edge_band: Some(EDGE_BAND),
                rim: None,
                halo: None,
            },
            (Regular, Dark) => Self {
                solid_fallback: 51,
                blur_radius: 8.6,
                vibrancy: 3.83,
                brightness: -0.4,
                fill: 0.37,
                fill_alpha: 0.576,
                effect_strength: 0.98,
                edge_band: Some(EDGE_BAND),
                rim: None,
                halo: None,
            },
            (Clear, Light) => Self {
                solid_fallback: 71,
                blur_radius: 18.1,
                vibrancy: 1.99,
                brightness: -0.072,
                fill: 1.0,
                fill_alpha: 0.298,
                effect_strength: 0.66,
                edge_band: Some(EDGE_BAND),
                rim: None,
                halo: None,
            },
            (Clear, Dark) => Self {
                solid_fallback: 7,
                blur_radius: 17.9,
                vibrancy: 2.92,
                brightness: -0.38,
                fill: 0.916,
                fill_alpha: 0.134,
                effect_strength: 0.55,
                edge_band: Some(EDGE_BAND),
                rim: None,
                halo: None,
            },
            (Menu, Light) => Self {
                solid_fallback: 246,
                blur_radius: 6.0,
                vibrancy: 2.31,
                brightness: 0.088,
                fill: 1.0,
                fill_alpha: 0.676,
                effect_strength: 0.40,
                rim: Some(GlassRim {
                    width: 0.781,
                    fill: 1.0,
                    fill_alpha: 0.882,
                    brightness: 0.1,
                }),
                edge_band: Some(EDGE_BAND),
                halo: None,
            },
            (Menu, Dark) => Self {
                solid_fallback: 51,
                blur_radius: 5.7,
                vibrancy: 2.83,
                brightness: -0.35,
                fill: 0.239,
                fill_alpha: 0.613,
                effect_strength: 0.92,
                rim: Some(GlassRim {
                    width: 0.742,
                    fill: 0.464,
                    fill_alpha: 0.557,
                    brightness: -0.144,
                }),
                edge_band: Some(EDGE_BAND),
                halo: None,
            },
            (Tooltip, Light) => Self {
                solid_fallback: 246,
                blur_radius: 0.9,
                vibrancy: 2.31,
                brightness: -0.037,
                fill: 1.0,
                fill_alpha: 0.689,
                effect_strength: 0.40,
                edge_band: None,
                rim: Some(GlassRim {
                    width: 0.781,
                    fill: 0.994,
                    fill_alpha: 0.814,
                    brightness: 0.113,
                }),
                halo: Some(GlassHalo {
                    sigma: 36.0,
                    color: 0.0,
                    alpha: 0.25,
                }),
            },
            (Tooltip, Dark) => Self {
                solid_fallback: 51,
                blur_radius: 1.2,
                vibrancy: 2.83,
                brightness: -0.344,
                fill: 0.277,
                fill_alpha: 0.650,
                effect_strength: 1.0,
                edge_band: None,
                rim: Some(GlassRim {
                    width: 0.734,
                    fill: 0.502,
                    fill_alpha: 0.612,
                    brightness: -0.25,
                }),
                halo: Some(GlassHalo {
                    sigma: 22.0,
                    color: 0.0,
                    alpha: 0.07,
                }),
            },
        }
    }
}

/// Error type for material operations.
#[derive(Debug, thiserror::Error)]
pub enum MaterialError {
    /// Failed to create material buffer.
    #[error("Failed to create material buffer: {0}")]
    BufferCreation(String),

    /// Material buffer sync failed.
    #[error("Material buffer sync failed: {0}")]
    SyncFailed(String),

    /// A material table was sized past what the device binds.
    #[error(transparent)]
    OverDeviceLimit(#[from] super::OverDeviceLimit),

    /// `Material::build()` was called on a material carrying box-shadows.
    ///
    /// `QuadMaterial` has no shadow representation — shadows are interned into
    /// a separate buffer keyed by `material_id`, which only
    /// [`MaterialCache::get_or_insert`] can do. Route shadowed materials through
    /// the cache instead of `build()`.
    #[error("Material::build() cannot carry box-shadows; intern via MaterialCache::get_or_insert")]
    ShadowsRequireCache,
}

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
    pub border_widths: [f32; 4],
    /// Gradient painted into the border annulus, as an index into
    /// [`GradientBuffer`](crate::GradientBuffer). 0 = flat border colours only.
    ///
    /// The gradient spans the border box in the shape's local space and is
    /// clipped to the annulus (CSS `border-image` semantics), compositing
    /// *over* the edge border colours just as the fill gradient composites
    /// over the background — an opaque gradient replaces the colour, a
    /// translucent one tints it.
    pub border_gradient_id: u32,
    /// Padding for GPU alignment (completes the 16-byte row).
    pub _pad0: [u32; 3],
    /// Top border color [r, g, b, a].
    pub border_color_top: [f32; 4],
    /// Right border color [r, g, b, a].
    pub border_color_right: [f32; 4],
    /// Bottom border color [r, g, b, a].
    pub border_color_bottom: [f32; 4],
    /// Left border color [r, g, b, a].
    pub border_color_left: [f32; 4],

    // === Shadows (zero count = disabled) ===
    /// Index of this material's first [`ShadowInstance`] in the shadow buffer.
    /// Only meaningful when `shadow_count > 0`.
    pub shadow_offset: u32,
    /// Number of stacked shadows (0 = none). Outer + inset shadows are stored
    /// contiguously in list order starting at `shadow_offset`.
    pub shadow_count: u32,
    /// Padding for GPU alignment (completes the 16-byte row).
    pub _pad1: [u32; 2],

    // === Caustic Shadows (backdrop-tinted shadows) ===
    /// Shadow rendering mode: 0 = solid color (default), 1 = caustic.
    ///
    /// Caustic shadows tint their color from the scene behind the glass —
    /// light passing through picks up the backdrop's color and focuses it
    /// under the shape. Applies to all outer shadows of this material.
    /// See [`ShadowMode`].
    pub shadow_mode: u32,
    /// Caustic saturation boost (1.0 = neutral, 1.2 = vibrant).
    /// Only read when `shadow_mode == 1`.
    pub shadow_saturation_boost: f32,
    /// Caustic brightness boost (0.0 = neutral, 0.1 = slight brightening).
    /// Only read when `shadow_mode == 1`.
    pub shadow_brightness_boost: f32,
    /// Padding for GPU alignment (completes the 16-byte row).
    pub _pad_shadow_mode: f32,

    // === Gradient (zero alpha on both colors = disabled) ===
    /// Simple gradient start color [r, g, b, a].
    ///
    /// Used when `gradient_id == 0`. For multi-stop gradients, use `gradient_id`
    /// to reference a [`GradientBuffer`](crate::GradientBuffer) entry instead.
    pub gradient_start: [f32; 4],
    /// Simple gradient end color [r, g, b, a].
    ///
    /// Used when `gradient_id == 0`.
    pub gradient_end: [f32; 4],
    /// Simple gradient angle in radians. 0 = left-to-right, PI/2 = top-to-bottom.
    ///
    /// Used when `gradient_id == 0`.
    pub gradient_angle: f32,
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
    pub gradient_id: u32,
    /// Simple gradient type: `0.0` = linear (default), `1.0` = conic.
    ///
    /// Conic gradients sweep angularly around the element center, interpolating
    /// from `gradient_start` to `gradient_end` over a full rotation. Use
    /// `gradient_angle` to offset the starting position.
    pub gradient_type: f32,
    /// Padding for GPU alignment.
    pub _pad3: f32,

    // === Style Transforms ===
    /// Horizontal and vertical skew factors [x, y].
    pub skew: [f32; 2],
    /// SDF distortion strength for wobbly edges.
    pub distortion: f32,
    /// Padding for GPU alignment.
    pub _pad4: f32,

    // === Texture (texture_id 0 = disabled) ===
    /// Texture array index. 0 = no texture.
    pub texture_id: u32,
    /// Template rendering mode. 0 = normal blend, 1 = use texture alpha as stencil for fill color.
    pub texture_is_template: u32,
    /// How the texture maps onto the quad: an
    /// [`ImageFit::material_code`](crate::api::ImageFit::material_code).
    /// 0 stretches the texture over the quad.
    pub image_fit: u32,
    /// 1 when the texture is one of Lumina's own render targets: its texels
    /// are premultiplied, in the encoding the frame renders in (gamma-encoded
    /// bytes on a raw target), and the shader converts them to straight
    /// linear colour. 0 for an image.
    pub texture_is_render_target: u32,
    /// Texture blend factor. 0 = pure color, 1 = pure texture.
    pub texture_blend: f32,
    /// Texture tiling scale [x, y].
    pub texture_scale: [f32; 2],
    /// Padding for GPU alignment.
    pub _pad6: f32,

    // === Backdrop Blur (full config embedded) ===
    /// Whether backdrop blur is enabled. 0 = disabled, 1 = enabled.
    pub backdrop_blur_enabled: u32,
    /// Blur radius in pixels. Default 24.0.
    pub backdrop_blur_radius: f32,
    /// Vibrancy multiplier. 1.0 = neutral, higher = more saturated.
    pub backdrop_vibrancy: f32,
    /// Brightness offset. 0.0 = neutral, -1.0 = black, +1.0 = 2x. Applied as `color *= 1 + brightness`.
    pub backdrop_brightness: f32,
    /// Noise intensity for texture. 0.0 = none.
    pub backdrop_noise: f32,
    /// Padding for GPU alignment (3 floats to complete vec4).
    pub _pad7: [f32; 3],
    /// Tint laid over the finished backdrop blur [r, g, b, a]; alpha is the
    /// overlay's opacity, 0 = no tint.
    pub backdrop_tint: [f32; 4],

    // === Optical Material Effects ===
    /// Specular highlight intensity (0.0 = disabled).
    /// Higher values create brighter highlights. Typical: 0.4-0.8.
    pub specular_intensity: f32,
    /// Specular highlight sharpness (higher = tighter highlight).
    /// 1.0 = diffuse glow, 64.0 = mirror-like. Typical: 8.0-24.0.
    pub specular_power: f32,
    /// Light source X position in normalized coords (0-1).
    /// 0.5 = centered horizontally.
    pub light_position_x: f32,
    /// Light source Y position in normalized coords (0-1).
    /// 0.0 = top, 1.0 = bottom.
    pub light_position_y: f32,

    /// Surface effect intensity (0.0 = disabled).
    /// Controls the strength of animated procedural overlays. Typical: 0.1-0.4.
    pub surface_effect_intensity: f32,
    /// Chromatic aberration amount for surface effects.
    /// 1.0 = no color separation, 1.5 = moderate, 2.0 = heavy.
    /// (Also used as IOR for true displacement in Phase 2.)
    pub surface_effect_chromatic: f32,
    /// Surface effect animation mode:
    /// 0 = static, 1 = shimmer, 2 = pulse, 3 = ripple.
    pub surface_effect: u32,
    /// Animation speed multiplier for surface effects.
    /// Default speeds: Shimmer=2.0, Pulse=1.5, Ripple=1.0.
    pub surface_effect_speed: f32,

    /// Bevel intensity (0.0 = disabled). A directional, light-driven edge
    /// shading (highlight on the lit edge, shadow on the away edge) that fakes
    /// a 3-D bevelled rim — it does not change geometry. Typical: 0.2-0.5.
    /// (Not to be confused with a CSS inset *shadow* — see `Shadow`.)
    pub bevel_intensity: f32,
    /// Bevel spread: how far from the edge the shading extends, in pixels.
    /// Typical: 8.0-32.0.
    pub bevel_spread: f32,
    /// Fresnel rim intensity (0.0 = default 0.3 weight, >0 = explicit weight).
    ///
    /// Controls the Fresnel reflection component of specular highlights.
    /// - 0.0 = use default (0.3 Fresnel / 0.7 Gaussian)
    /// - 0.1-1.0 = explicit Fresnel weight (higher = more edge glow)
    pub fresnel_intensity: f32,
    /// Padding for GPU alignment.
    pub _pad_bevel_b: f32,
    /// Bevel shading colour [r, g, b, a] (the shadow side; the lit side is white).
    pub bevel_color: [f32; 4],

    /// Dynamic lighting mode:
    /// 0 = static, 1 = cursor-relative, 2 = time-animated.
    pub lighting_mode: u32,
    /// Dynamic lighting strength (how much cursor/time affects highlights).
    /// 0.0 = no effect, 1.0 = full effect. Typical: 0.2-0.6.
    pub lighting_strength: f32,
    /// Padding for GPU alignment.
    pub _pad_lighting: [f32; 2],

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
    pub corner_smoothing: f32,
    /// Padding for GPU alignment.
    pub _pad_corner: [f32; 3],

    // === UV Displacement (lens effect) ===
    /// Displacement shape for UV refraction.
    ///
    /// 0 = None (disabled), 1 = ConvexLens (center magnifies).
    /// See [`DisplacementShape`] for full documentation.
    pub displacement_shape: u32,
    /// Displacement strength (magnification amount).
    ///
    /// For ConvexLens: 0.0 = no effect, 0.1-0.2 = subtle glass, 0.3+ = heavy distortion.
    pub displacement_strength: f32,
    /// Index of refraction for displacement calculations.
    ///
    /// 1.0 = air (no refraction), 1.5 = glass, 2.0 = heavy crystal.
    /// Higher values increase the magnification effect.
    pub displacement_ior: f32,
    /// Displacement edge refraction strength.
    ///
    /// Controls edge refraction independently from center magnification.
    /// Only applies to lens shapes (ConvexLens, ConcaveLens).
    /// When 0.0, the shader uses `displacement_strength` for both center and edge.
    pub displacement_edge_strength: f32,
    /// [`DisplacementShape::EdgeBand`] parameters in logical px:
    /// `x` = e-fold width, `y` = pull at the edge; `z`, `w` unused.
    pub displacement_edge_band: [f32; 4],

    // === Glass Fill & Tint (glass presets) ===
    /// Glass fill color [r, g, b, a] blended over blurred backdrop before processing.
    /// Provides the semi-opaque base for glass opacity control.
    /// Alpha controls blend strength. Default [0,0,0,0] = no fill.
    pub backdrop_glass_fill_color: [f32; 4],
    /// `x` = `BackdropConfig::effect_strength`, valid when flags bit 6 is
    /// set; the rest is padding. Carried for `from_material`; the shader
    /// never reads it.
    pub backdrop_effect: [f32; 4],

    // === Interaction Ripple (Material Design ink splash) ===
    /// Number of active ripples (0–3). 0 = disabled.
    pub ripple_count: u32,
    /// Padding for GPU alignment.
    pub _pad_ripple_count: [f32; 3],

    /// Shared ripple overlay color [r, g, b, a].
    /// Typically `text_color.with_alpha(0.12)`.
    pub ripple_color: [f32; 4],

    /// Ripple 0: [origin_x, origin_y, progress, opacity].
    /// Origin is in normalized view coordinates (0–1).
    /// Progress is 0.0 (just started) to 1.0 (fully expanded).
    /// Opacity is 0.0 (invisible) to 1.0 (fully visible).
    pub ripple_0: [f32; 4],
    /// Ripple 1: [origin_x, origin_y, progress, opacity].
    pub ripple_1: [f32; 4],
    /// Ripple 2: [origin_x, origin_y, progress, opacity].
    pub ripple_2: [f32; 4],

    // === Reveal Highlight (Windows Fluent cursor-tracking light) ===
    /// Reveal highlight: [position_x, position_y, opacity, radius].
    /// Position is in normalized view coordinates (0–1).
    /// Opacity controls fade in/out. Radius is in normalized coordinates.
    /// Disabled when opacity == 0.0.
    pub reveal: [f32; 4],
    /// Reveal highlight color [r, g, b, a].
    pub reveal_color: [f32; 4],

    // === Blur Dispatch (CPU-only, not read by the shader) ===
    // These carry BackdropConfig fields consumed by the compositor when
    // scheduling blur passes, so `Style::with_material(...)` can round-trip
    // via `BackdropConfig::from_material`. The shader never reads them —
    // layout assertions include them purely so Rust/WGSL sizes match.
    /// Blur algorithm (`BlurAlgorithm as u32`). `0` = Kawase (default).
    pub backdrop_algorithm: u32,
    /// Capture density for the blur slot. `0.0` is the sentinel for "use
    /// the library default" (0.5); non-zero stores the explicit
    /// `BackdropConfig::capture_scale`.
    pub backdrop_capture_scale: f32,
    /// Backdrop boolean flags, bit-packed: bit 0 = `noise_stable`,
    /// bit 1 = `blue_noise`, bit 2 = `reduced_transparency`,
    /// bit 3 = adaptive vibrancy enabled (`adaptive.is_some()`).
    pub backdrop_flags: u32,
    /// Backdrop stacking layer (`BackdropConfig::layer`).
    pub backdrop_layer: u32,
    /// Solid color used when `reduced_transparency` is set [r, g, b, a].
    pub backdrop_solid_fallback: [f32; 4],
    /// Adaptive vibrancy sample radius (valid when flags bit 3 is set).
    pub adaptive_sample_radius: f32,
    /// Adaptive vibrancy boost (additive to base vibrancy).
    pub adaptive_vibrancy_boost: f32,
    /// Adaptive vibrancy border blend (0 = feathered, 1 = hard).
    pub adaptive_border_blend: f32,
    /// Adaptive vibrancy temporal blend factor.
    pub adaptive_temporal_blend: f32,
    /// Adaptive vibrancy blend mode (`VibrancyBlendMode as u32`).
    pub adaptive_blend_mode: u32,
    /// Padding for GPU alignment — keeps total size a multiple of 16.
    pub _pad_backdrop_ext: [f32; 3],
    /// Progressive-blur ramp for the backdrop (valid when flags bit 4 is
    /// set): `[from.x, from.y, to.x, to.y]` for a linear ramp, or
    /// `[center.x, center.y, inner, outer]` when bit 5 marks it radial.
    /// Carried for `BackdropConfig::from_material`; the shader never reads it.
    pub backdrop_ramp: [f32; 4],
    /// `BackdropConfig::rim`: `x` = width in logical px (0 = none), `y` =
    /// brightness inside the band; `z`, `w` unused. Carried for
    /// `from_material`; the material shader reads it from its own uniforms.
    pub backdrop_rim: [f32; 4],
    /// `BackdropConfig::rim_fill_color` [r, g, b, a].
    pub backdrop_rim_fill_color: [f32; 4],
}

/// Backdrop flag bits carried on [`QuadMaterial::backdrop_flags`].
///
/// Bit values are chosen so that an all-zero flags word decodes to the
/// library-default `BackdropConfig` — the same sentinel principle as
/// `backdrop_capture_scale`'s `0.0` (see
/// `from_default_material_reads_library_defaults`). That is why the
/// noise-stability bit is stored *inverted*: `noise_stable` defaults to
/// `true`, so the bit records the non-default state.
pub mod backdrop_flags {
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
/// + 64 (per-edge border widths + 4 edge colours) = 656
pub const QUAD_MATERIAL_WGSL_SIZE: usize = 656;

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
    pub fn to_instance(&self) -> ShadowInstance {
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
pub struct ShadowInstance {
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
pub const SHADOW_INSTANCE_WGSL_SIZE: usize = 48;

const _SHADOW_INSTANCE_SIZE_CHECK: () = {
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
    };

    /// Returns true if any edge has a non-zero border width.
    #[inline]
    pub fn has_border(&self) -> bool {
        self.border_widths.iter().any(|&w| w > 0.0)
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

/// Builder for creating materials with composable effects.
///
/// All methods are composable - call any combination in any order.
/// Effects are independent and don't affect each other.
///
/// # Example
///
/// ```ignore
/// // Frosted glass card with texture overlay and shadow
/// let glass_card = Material::new()
///     .backdrop_blur(BackdropConfig::frosted_glass())
///     .texture(TextureId(1), 0.15)
///     .border(1.0, Color::WHITE.with_alpha(0.3))
///     .shadow(20.0, Color::BLACK.with_alpha(0.4), [0.0, 8.0])
///     .build();
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub(super) inner: QuadMaterial,
    /// Box-shadow list, which a [`MaterialCache`] keeps beside the material
    /// and lays out in its shadow table. Empty = no shadows.
    pub(super) shadows: Vec<Shadow>,
}

impl Default for Material {
    fn default() -> Self {
        Self::new()
    }
}

impl From<QuadMaterial> for Material {
    /// A pre-built [`QuadMaterial`] is a shadowless `Material`: shadows come
    /// only from a `Material`'s own list. Lets callers intern raw materials
    /// and builder materials through the same path.
    fn from(inner: QuadMaterial) -> Self {
        Self {
            inner,
            shadows: Vec::new(),
        }
    }
}

impl Material {
    /// Creates a new material builder with all effects disabled.
    pub fn new() -> Self {
        Self {
            inner: QuadMaterial::DEFAULT,
            shadows: Vec::new(),
        }
    }

    /// Sets a uniform border width and color on all four edges.
    ///
    /// # Arguments
    /// * `width` - Border thickness in pixels
    /// * `color` - Border color
    pub fn border(mut self, width: f32, color: Color) -> Self {
        let c: [f32; 4] = color.into();
        self.inner.border_widths = [width; 4];
        self.inner.border_color_top = c;
        self.inner.border_color_right = c;
        self.inner.border_color_bottom = c;
        self.inner.border_color_left = c;
        self
    }

    /// Sets the top edge border width and color.
    pub fn border_top(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[0] = width;
        self.inner.border_color_top = color.into();
        self
    }

    /// Sets the right edge border width and color.
    pub fn border_right(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[1] = width;
        self.inner.border_color_right = color.into();
        self
    }

    /// Sets the bottom edge border width and color.
    pub fn border_bottom(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[2] = width;
        self.inner.border_color_bottom = color.into();
        self
    }

    /// Sets the left edge border width and color.
    pub fn border_left(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[3] = width;
        self.inner.border_color_left = color.into();
        self
    }

    /// Returns the border widths `[top, right, bottom, left]` in logical
    /// pixels (clamped non-negative).
    #[inline]
    pub fn border_widths(&self) -> [f32; 4] {
        self.inner.border_widths.map(|w| w.max(0.0))
    }

    /// Multiplies every edge's border width by `factor`.
    #[inline]
    pub(crate) fn scale_borders(&mut self, factor: f32) {
        for w in &mut self.inner.border_widths {
            *w *= factor;
        }
    }

    /// Paints the border annulus from a [`GradientBuffer`](crate::GradientBuffer)
    /// entry instead of a flat colour.
    ///
    /// The gradient composites over the border colour, so pair it with a
    /// transparent [`border`](Self::border) for a pure gradient border or with
    /// a solid one to tint. Requires a non-zero border width — the annulus is
    /// what the gradient is clipped to.
    pub fn border_gradient(mut self, gradient_id: u32) -> Self {
        self.inner.border_gradient_id = gradient_id;
        self
    }

    /// Sets a single drop shadow, replacing any existing shadow list.
    ///
    /// Sugar for a one-element [`box_shadow`](Self::box_shadow) with no spread,
    /// outer. `softness` is the CSS blur radius (σ = softness / 2).
    ///
    /// # Arguments
    /// * `softness` - Shadow blur radius in pixels
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow offset [x, y] in pixels
    pub fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.shadows = vec![Shadow {
            offset,
            blur: softness,
            spread: 0.0,
            color,
            inset: false,
        }];
        self
    }

    /// Sets the CSS `box-shadow` list: any number of stacked outer and inset
    /// shadows, composited in order. Replaces any existing shadows.
    pub fn box_shadow(mut self, shadows: impl Into<Vec<Shadow>>) -> Self {
        self.shadows = shadows.into();
        self
    }

    /// Removes every box-shadow, leaving the rest of the material as it is.
    pub fn clear_shadows(mut self) -> Self {
        self.shadows.clear();
        self
    }

    /// The box-shadow list set on this builder (before interning).
    pub fn shadows(&self) -> &[Shadow] {
        &self.shadows
    }

    /// The GPU-side material this builder has accumulated so far, shadows
    /// aside: what [`build`](Self::build) would return for a shadowless
    /// material. Read it to inspect or round-trip a material's fields
    /// (through [`BackdropConfig::from_material`](crate::compositor::BackdropConfig::from_material),
    /// say) without having to strip its shadows first.
    pub fn quad(&self) -> &QuadMaterial {
        &self.inner
    }

    /// Sets how this material's outer shadows are colored.
    ///
    /// [`ShadowMode::Caustic`] tints the shadow from the backdrop scene
    /// behind the shape, as if light focused through the glass onto the
    /// surface below. Requires a backdrop-capturing render path (any
    /// material with backdrop blur qualifies); elsewhere the shadow
    /// falls back to its solid color.
    ///
    /// # Example
    /// ```ignore
    /// Material::new()
    ///     .backdrop_blur(BackdropConfig::default())
    ///     .shadow(20.0, Color::BLACK.with_alpha(0.25), [0.0, 10.0])
    ///     .shadow_mode(ShadowMode::Caustic {
    ///         saturation_boost: 1.15,
    ///         brightness_boost: 0.05,
    ///     })
    /// ```
    pub fn shadow_mode(mut self, mode: ShadowMode) -> Self {
        match mode {
            ShadowMode::Solid => {
                self.inner.shadow_mode = 0;
                self.inner.shadow_saturation_boost = 1.0;
                self.inner.shadow_brightness_boost = 0.0;
            }
            ShadowMode::Caustic {
                saturation_boost,
                brightness_boost,
            } => {
                self.inner.shadow_mode = 1;
                self.inner.shadow_saturation_boost = saturation_boost;
                self.inner.shadow_brightness_boost = brightness_boost;
            }
        }
        self
    }

    /// Sets a simple linear gradient fill.
    ///
    /// The gradient is applied over the base color. Use transparent colors
    /// to disable. For multi-stop, radial, or conic gradients, use
    /// [`advanced_gradient()`](Self::advanced_gradient) instead.
    ///
    /// # Arguments
    /// * `start` - Gradient start color
    /// * `end` - Gradient end color
    /// * `angle_degrees` - Direction in degrees (0 = right, 90 = down)
    pub fn gradient(mut self, start: Color, end: Color, angle_degrees: f32) -> Self {
        self.inner.gradient_start = start.into();
        self.inner.gradient_end = end.into();
        self.inner.gradient_angle = angle_degrees.to_radians();
        self.inner.gradient_type = 0.0;
        self.inner.gradient_id = 0;
        self
    }

    /// Sets a simple 2-color conic (angular/sweep) gradient.
    ///
    /// The gradient sweeps angularly around the element center, interpolating
    /// from `start` to `end` over a full rotation. Use `start_angle_degrees`
    /// to offset the starting position (0 = top/12 o'clock, 90 = right).
    ///
    /// For multi-stop conic gradients with Oklab interpolation, use
    /// [`advanced_gradient()`](Self::advanced_gradient) with [`Gradient::conic()`](crate::Gradient::conic).
    pub fn conic_gradient(mut self, start: Color, end: Color, start_angle_degrees: f32) -> Self {
        self.inner.gradient_start = start.into();
        self.inner.gradient_end = end.into();
        self.inner.gradient_angle = start_angle_degrees.to_radians();
        self.inner.gradient_type = 1.0;
        self.inner.gradient_id = 0;
        self
    }

    /// Sets an advanced gradient from a [`GradientBuffer`](crate::GradientBuffer).
    ///
    /// Advanced gradients support:
    /// - Any number of color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    /// - Per-stop easing
    ///
    /// # Arguments
    /// * `gradient_id` - ID returned by [`GradientBuffer::add()`](crate::GradientBuffer::add)
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, GradientBuffer, Material};
    ///
    /// // Create a sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::hex("#FF6B6B"), 0.0)
    ///     .stop(Color::hex("#FFE66D"), 0.5)
    ///     .stop(Color::hex("#845EC2"), 1.0)
    ///     .in_oklab()
    ///     .build();
    ///
    /// // Add to buffer and use in material
    /// let id = gradient_buffer.add(sunset);
    /// let material = Material::new().advanced_gradient(id).build();
    /// ```
    pub fn advanced_gradient(mut self, gradient_id: u32) -> Self {
        self.inner.gradient_id = gradient_id;
        // Clear simple gradient colors so they don't interfere
        self.inner.gradient_start = [0.0, 0.0, 0.0, 0.0];
        self.inner.gradient_end = [0.0, 0.0, 0.0, 0.0];
        self
    }

    /// Sets a texture to blend with the base color.
    ///
    /// # Arguments
    /// * `id` - Texture ID from TextureManager
    /// * `blend` - Blend factor (0 = pure color, 1 = pure texture)
    pub fn texture(mut self, id: crate::api::TextureId, blend: f32) -> Self {
        self.inner.texture_id = id.0;
        self.inner.texture_blend = blend;
        self
    }

    /// Sets a texture with custom tiling scale.
    ///
    /// # Arguments
    /// * `id` - Texture ID from TextureManager
    /// * `blend` - Blend factor (0 = pure color, 1 = pure texture)
    /// * `scale` - Tiling scale [x, y] (values > 1 tile, < 1 stretch)
    pub fn texture_scaled(
        mut self,
        id: crate::api::TextureId,
        blend: f32,
        scale: [f32; 2],
    ) -> Self {
        self.inner.texture_id = id.0;
        self.inner.texture_blend = blend;
        self.inner.texture_scale = scale;
        self
    }

    /// Enables template rendering for the texture.
    ///
    /// In template mode, the texture's alpha channel acts as a stencil for the
    /// fill color: `output.rgb = fill_color.rgb`, `output.a = fill_color.a * texture.a`.
    pub fn texture_template(mut self, template: bool) -> Self {
        self.inner.texture_is_template = if template { 1 } else { 0 };
        self
    }

    /// Marks the texture as one of Lumina's own render targets, whose
    /// premultiplied texels the shader converts to straight linear colour.
    pub(crate) fn texture_render_target(mut self) -> Self {
        self.inner.texture_is_render_target = 1;
        self
    }

    /// Sets how the texture maps onto the quad's box.
    ///
    /// The fit is computed in the shader from the quad size and the bound
    /// texture's dimensions, so it needs no CPU-side knowledge of the
    /// texture. `Contain` and `ScaleDown` leave bars where the fill shows
    /// through, as CSS `object-fit` paints `background-color` there.
    pub fn texture_fit(mut self, fit: crate::api::ImageFit) -> Self {
        self.inner.image_fit = fit.material_code();
        self
    }

    /// Enables backdrop blur with full configuration.
    ///
    /// Backdrop blur samples the content behind the quad and applies a
    /// blur effect. The config specifies blur radius, vibrancy, brightness,
    /// noise, and tint for frosted glass effects.
    ///
    /// # Arguments
    /// * `config` - Full backdrop blur configuration
    ///
    /// # Example
    /// ```ignore
    /// let glass = Material::new()
    ///     .backdrop_blur(BackdropConfig::frosted_glass())
    ///     .border(1.0, Color::WHITE.with_alpha(0.3))
    ///     .shadow(16.0, Color::BLACK.with_alpha(0.3), [0.0, 6.0])
    ///     .build();
    /// ```
    pub fn backdrop_blur(mut self, config: crate::compositor::BackdropConfig) -> Self {
        self.inner.backdrop_blur_enabled = 1;
        self.inner.backdrop_blur_radius = config.blur_radius;
        self.inner.backdrop_vibrancy = config.vibrancy;
        self.inner.backdrop_brightness = config.brightness;
        self.inner.backdrop_noise = config.noise_intensity;
        self.inner.backdrop_tint = config.tint.into();
        // Blur dispatch fields — carried on QuadMaterial purely so
        // `BackdropConfig::from_material` can round-trip them. The shader
        // never reads these.
        self.inner.backdrop_algorithm = config.algorithm as u32;
        self.inner.backdrop_capture_scale = config.capture_scale;
        let mut flags = 0;
        if !config.noise_stable {
            flags |= backdrop_flags::NOISE_UNSTABLE;
        }
        if config.blue_noise {
            flags |= backdrop_flags::BLUE_NOISE;
        }
        if config.reduced_transparency {
            flags |= backdrop_flags::REDUCED_TRANSPARENCY;
        }
        if !config.filter_space.is_linear() {
            flags |= backdrop_flags::FILTER_SRGB;
        }
        self.inner.backdrop_layer = config.layer;
        if let Some(color) = config.solid_fallback_color {
            flags |= backdrop_flags::SOLID_FALLBACK_SET;
            self.inner.backdrop_solid_fallback = color.into();
        } else {
            self.inner.backdrop_solid_fallback = [0.0; 4];
        }
        if let Some(ref adaptive) = config.adaptive {
            flags |= backdrop_flags::ADAPTIVE;
            self.inner.adaptive_sample_radius = adaptive.sample_radius;
            self.inner.adaptive_vibrancy_boost = adaptive.vibrancy_boost;
            self.inner.adaptive_border_blend = adaptive.border_blend;
            self.inner.adaptive_temporal_blend = adaptive.temporal_blend;
            self.inner.adaptive_blend_mode = adaptive.blend_mode as u32;
        } else {
            self.inner.adaptive_sample_radius = 0.0;
            self.inner.adaptive_vibrancy_boost = 0.0;
            self.inner.adaptive_border_blend = 0.0;
            self.inner.adaptive_temporal_blend = 0.0;
            self.inner.adaptive_blend_mode = 0;
        }
        match config.ramp {
            Some(crate::api::BlurRamp::Linear { from, to }) => {
                flags |= backdrop_flags::RAMP;
                self.inner.backdrop_ramp = [from[0], from[1], to[0], to[1]];
            }
            Some(crate::api::BlurRamp::Radial {
                center,
                inner,
                outer,
            }) => {
                flags |= backdrop_flags::RAMP | backdrop_flags::RAMP_RADIAL;
                self.inner.backdrop_ramp = [center[0], center[1], inner, outer];
            }
            None => self.inner.backdrop_ramp = [0.0; 4],
        }
        flags |= backdrop_flags::EFFECT_STRENGTH_SET;
        self.inner.backdrop_flags = flags;
        // Copy displacement settings from config
        self.inner.displacement_shape = config.displacement_shape;
        self.inner.displacement_strength = config.displacement_strength;
        self.inner.displacement_edge_strength = config.displacement_edge_strength;
        self.inner.displacement_ior = config.displacement_ior;
        self.inner.displacement_edge_band = [
            config.displacement_edge_width,
            config.displacement_edge_pull,
            0.0,
            0.0,
        ];
        self.inner.backdrop_glass_fill_color = config.glass_fill_color.into();
        self.inner.backdrop_effect = [config.effect_strength, 0.0, 0.0, 0.0];
        self.inner.backdrop_rim = [config.rim_width, config.rim_brightness, 0.0, 0.0];
        self.inner.backdrop_rim_fill_color = config.rim_fill_color.into();
        // Copy corner smoothing from config, but only if explicitly set (non-zero)
        // This allows .corner_smoothing(0.6).backdrop_blur(config) to work
        if config.corner_smoothing > 0.0 {
            self.inner.corner_smoothing = config.corner_smoothing;
        }

        // Warn if lens effects used without squircle corners (causes diagonal artifacts)
        let is_lens = config.displacement_shape == 1 || config.displacement_shape == 2;
        if is_lens && self.inner.corner_smoothing < 0.5 {
            tracing::warn!(
                "Lens displacement (ConvexLens/ConcaveLens) without corner_smoothing >= 0.5 \
                 will show diagonal artifacts. Use .corner_smoothing(0.6) or set \
                 BackdropConfig.corner_smoothing = 0.6 for G2+ continuous corners."
            );
        }
        self
    }

    /// Overrides the backdrop blur radius.
    ///
    /// This is useful for adjusting blur intensity on a preset like `glass(..)`
    /// without replacing the entire backdrop config.
    ///
    /// # Arguments
    /// * `radius` - Blur radius in logical pixels (0.0 = no blur)
    pub fn blur_radius(mut self, radius: f32) -> Self {
        self.inner.backdrop_blur_radius = radius.max(0.0);
        self
    }

    /// Sets horizontal and vertical skew for slanted geometry.
    ///
    /// # Arguments
    /// * `x` - Horizontal shear factor
    /// * `y` - Vertical shear factor
    pub fn skew(mut self, x: f32, y: f32) -> Self {
        self.inner.skew = [x, y];
        self
    }

    /// Sets SDF distortion for wobbly/hand-painted edges.
    ///
    /// # Arguments
    /// * `strength` - Distortion intensity (0 = none)
    pub fn distortion(mut self, strength: f32) -> Self {
        self.inner.distortion = strength;
        self
    }

    // =========================================================================
    // Optical Material Effects
    // =========================================================================

    /// Enables specular highlights.
    ///
    /// Creates bright edge highlights that simulate light reflecting off
    /// a curved surface. The highlight position depends on `light_position`
    /// and optionally responds to cursor movement via `dynamic_lighting`.
    ///
    /// # Arguments
    /// * `intensity` - Highlight brightness (0.0-1.0, typical: 0.4-0.8)
    /// * `power` - Highlight sharpness (1.0-64.0, typical: 8.0-24.0)
    ///
    /// # Example
    /// ```ignore
    /// // Sharp metallic highlight
    /// Material::new().specular(0.7, 24.0)
    ///
    /// // Soft diffuse glow
    /// Material::new().specular(0.4, 4.0)
    /// ```
    pub fn specular(mut self, intensity: f32, power: f32) -> Self {
        self.inner.specular_intensity = intensity;
        self.inner.specular_power = power;
        self
    }

    /// Sets the Fresnel rim intensity for specular highlights.
    ///
    /// Controls the Fresnel (edge glow) component independently from
    /// the Gaussian (center highlight) component. The specular result
    /// is `highlight * (1 - fresnel_weight) + fresnel * fresnel_weight`.
    ///
    /// # Arguments
    /// * `intensity` - Fresnel weight (0.0 = default 0.3, up to 1.0 = all Fresnel)
    ///
    /// # Example
    /// ```ignore
    /// // Strong edge glow, subtle center highlight
    /// Material::new()
    ///     .specular(0.5, 12.0)
    ///     .fresnel(0.6)
    /// ```
    pub fn fresnel(mut self, intensity: f32) -> Self {
        self.inner.fresnel_intensity = intensity.clamp(0.0, 2.0);
        self
    }

    /// Sets the light source position for specular highlights.
    ///
    /// Position is in normalized coordinates where [0.5, 0.0] is top-center
    /// and [0.0, 0.0] is top-left corner.
    ///
    /// # Arguments
    /// * `x` - Horizontal position (0.0 = left, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 1.0 = bottom)
    pub fn light_position(mut self, x: f32, y: f32) -> Self {
        self.inner.light_position_x = x;
        self.inner.light_position_y = y;
        self
    }

    /// Enables an animated procedural surface effect.
    ///
    /// Surface effects add visual interest through color overlays and patterns,
    /// not actual optical distortion. They're great for sci-fi UIs, energy fields,
    /// and dynamic materials.
    ///
    /// # Arguments
    /// * `effect` - The type of surface effect (Shimmer, Pulse, Ripple, or Static)
    /// * `intensity` - Effect strength (0.0-1.0, typical: 0.1-0.4)
    ///
    /// # Example
    /// ```ignore
    /// // Holographic shimmer
    /// Material::new().surface_effect(SurfaceEffect::Shimmer, 0.3)
    ///
    /// // Force field pulse
    /// Material::new().surface_effect(SurfaceEffect::Pulse, 0.4)
    ///
    /// // Water ripples
    /// Material::new().surface_effect(SurfaceEffect::Ripple, 0.25)
    /// ```
    pub fn surface_effect(mut self, effect: SurfaceEffect, intensity: f32) -> Self {
        self.inner.surface_effect = effect as u32;
        self.inner.surface_effect_intensity = intensity;
        self
    }

    /// Sets the animation speed for surface effects.
    ///
    /// Default speeds per effect: Shimmer=2.0, Pulse=1.5, Ripple=1.0.
    /// Use this to make effects faster or slower.
    ///
    /// # Example
    /// ```ignore
    /// // Fast shimmer
    /// Material::new()
    ///     .surface_effect(SurfaceEffect::Shimmer, 0.3)
    ///     .surface_effect_speed(3.0)
    /// ```
    pub fn surface_effect_speed(mut self, speed: f32) -> Self {
        self.inner.surface_effect_speed = speed;
        self
    }

    /// Sets chromatic aberration amount for surface effects.
    ///
    /// Higher values create more color separation in the effect.
    /// Default: 1.5 (moderate). Range: 1.0-2.0.
    ///
    /// # Example
    /// ```ignore
    /// // Heavy chromatic aberration
    /// Material::new()
    ///     .surface_effect(SurfaceEffect::Shimmer, 0.3)
    ///     .surface_effect_chromatic(1.8)
    /// ```
    pub fn surface_effect_chromatic(mut self, chromatic: f32) -> Self {
        self.inner.surface_effect_chromatic = chromatic;
        self
    }

    /// Enables the bevel effect: directional, light-driven edge shading.
    ///
    /// Lights the edges facing the light and shadows the edges facing away,
    /// confined to a band near the rim — faking a bevelled 3-D edge without
    /// changing geometry. This is *not* a CSS inset shadow (see
    /// [`box_shadow`](Self::box_shadow) with `Shadow { inset: true, .. }`).
    ///
    /// # Arguments
    /// * `intensity` - Shading strength (0.0-1.0, typical: 0.2-0.5)
    /// * `spread` - How far the shading extends from the edge, in pixels (typical: 8.0-32.0)
    ///
    /// # Example
    /// ```ignore
    /// // Subtle glass depth
    /// Material::new().bevel(0.25, 24.0)
    ///
    /// // Deep machined bevel
    /// Material::new().bevel(0.5, 8.0)
    /// ```
    pub fn bevel(mut self, intensity: f32, spread: f32) -> Self {
        self.inner.bevel_intensity = intensity;
        self.inner.bevel_spread = spread;
        // Default to a black shadow side.
        self.inner.bevel_color = [0.0, 0.0, 0.0, 1.0];
        self
    }

    /// Sets the bevel shading colour (default: black).
    ///
    /// # Example
    /// ```ignore
    /// // Warm bevel for a wood panel
    /// Material::new()
    ///     .bevel(0.3, 16.0)
    ///     .bevel_color(Color::rgb(0.2, 0.1, 0.05))
    /// ```
    pub fn bevel_color(mut self, color: Color) -> Self {
        self.inner.bevel_color = color.into();
        self
    }

    /// Enables dynamic lighting response.
    ///
    /// Makes specular highlights shift based on cursor position or time,
    /// creating interactive, living surfaces.
    ///
    /// # Arguments
    /// * `mode` - Response mode: Static, Cursor, or Animated
    /// * `strength` - How much the mode affects highlights (0.0-1.0)
    ///
    /// # Example
    /// ```ignore
    /// // Touch-responsive kiosk button
    /// Material::new()
    ///     .specular(0.5, 12.0)
    ///     .dynamic_lighting(LightingMode::Cursor, 0.5)
    ///
    /// // Idle shimmer animation
    /// Material::new()
    ///     .specular(0.3, 8.0)
    ///     .dynamic_lighting(LightingMode::Animated, 0.2)
    /// ```
    pub fn dynamic_lighting(mut self, mode: LightingMode, strength: f32) -> Self {
        self.inner.lighting_mode = mode as u32;
        self.inner.lighting_strength = strength;
        self
    }

    /// Sets corner smoothing for squircle geometry.
    ///
    /// Standard rounded rectangles have abrupt curvature changes at corners.
    /// Corner smoothing blends toward a superellipse (squircle) for smoother
    /// optical effects, which lens refraction needs. The measured glass
    /// presets use `0.0`: the reference's corners are circular.
    ///
    /// # Arguments
    /// * `smoothing` - Smoothing factor:
    ///   - `0.0` = standard corners (default)
    ///   - `0.6` = squircle (recommended for UI)
    ///   - `1.0` = full superellipse
    ///
    /// # Example
    /// ```ignore
    /// // Squircle optical glass
    /// Material::refractive_glass()
    ///     .corner_smoothing(0.6)
    ///
    /// // Full superellipse for softer look
    /// Material::new()
    ///     .corner_smoothing(1.0)
    ///     .border(1.0, Color::WHITE.with_alpha(0.2))
    /// ```
    pub fn corner_smoothing(mut self, smoothing: f32) -> Self {
        self.inner.corner_smoothing = smoothing.clamp(0.0, 1.0);
        self
    }

    /// Enables UV displacement for true optical refraction.
    ///
    /// Unlike surface effects which add color overlays, displacement actually
    /// distorts the UV coordinates used to sample the backdrop texture, creating
    /// realistic refraction effects like looking through glass.
    ///
    /// For lens shapes, `strength` controls center magnification and
    /// `edge_strength` controls edge refraction independently. When
    /// `edge_strength` is 0.0, the shader uses `strength` for both.
    ///
    /// # Arguments
    /// * `shape` - The displacement pattern ([`DisplacementShape`])
    /// * `strength` - Center magnification amount (0.0-1.0, typical: 0.1-0.2)
    /// * `edge_strength` - Edge refraction amount (0.0-1.0, 0.0 = use center strength)
    /// * `ior` - Index of refraction (1.0-3.0, glass ≈ 1.5)
    ///
    /// # Corner Smoothing for Lens Effects
    ///
    /// **Important:** `ConvexLens` and `ConcaveLens` require `corner_smoothing >= 0.5`
    /// to avoid diagonal artifacts. Standard rounded rectangles have curvature
    /// discontinuities that cause visible "pinch" patterns in the refraction.
    ///
    /// Use `.corner_smoothing(0.6)` for squircle corners, or use the
    /// [`Material::refractive_glass()`] preset which includes this automatically.
    ///
    /// # Example
    /// ```ignore
    /// // Optical glass with convex lens (includes corner smoothing)
    /// Material::refractive_glass()
    ///
    /// // Manual setup: strong center magnification, subtle edge refraction
    /// Material::new()
    ///     .corner_smoothing(0.6)  // Required for lens effects!
    ///     .backdrop_blur_simple(1.0, Color::WHITE.with_alpha(0.1))
    ///     .displacement(DisplacementShape::ConvexLens, 0.15, 0.08, 1.5)
    /// ```
    pub fn displacement(
        mut self,
        shape: DisplacementShape,
        strength: f32,
        edge_strength: f32,
        ior: f32,
    ) -> Self {
        self.inner.displacement_shape = shape as u32;
        self.inner.displacement_strength = strength.clamp(0.0, 1.0);
        self.inner.displacement_edge_strength = edge_strength.clamp(0.0, 1.0);
        self.inner.displacement_ior = ior.clamp(1.0, 3.0);

        // Warn if lens effects used without squircle corners (causes diagonal artifacts)
        let is_lens =
            shape == DisplacementShape::ConvexLens || shape == DisplacementShape::ConcaveLens;
        if is_lens && self.inner.corner_smoothing < 0.5 {
            tracing::warn!(
                shape = ?shape,
                "Lens displacement without corner_smoothing >= 0.5 will show diagonal \
                 artifacts. Call .corner_smoothing(0.6) before .displacement() for G2+ \
                 continuous corners."
            );
        }
        self
    }

    // =========================================================================
    // Interaction Ripple & Reveal
    // =========================================================================

    /// Sets interaction ripple data from active ripple instances.
    ///
    /// This is called internally during quad generation — not typically
    /// used directly. Use `View::ripple(color)` to enable ripples on a view.
    ///
    /// # Arguments
    /// * `ripples` - Slice of active ripple instances (max 3)
    /// * `color` - Shared ripple overlay color
    pub fn interaction_ripples(
        mut self,
        ripples: &[crate::ripple::RippleInstance],
        color: Color,
    ) -> Self {
        let count = ripples.len().min(crate::ripple::MAX_RIPPLES_PER_VIEW);
        self.inner.ripple_count = count as u32;
        self.inner.ripple_color = color.into();

        if count > 0 {
            let r = &ripples[0];
            self.inner.ripple_0 = [r.origin[0], r.origin[1], r.progress, r.opacity()];
        }
        if count > 1 {
            let r = &ripples[1];
            self.inner.ripple_1 = [r.origin[0], r.origin[1], r.progress, r.opacity()];
        }
        if count > 2 {
            let r = &ripples[2];
            self.inner.ripple_2 = [r.origin[0], r.origin[1], r.progress, r.opacity()];
        }
        self
    }

    /// Sets reveal highlight data from active reveal state.
    ///
    /// This is called internally during quad generation — not typically
    /// used directly. Use `View::reveal_highlight(color)` to enable reveal on a view.
    ///
    /// # Arguments
    /// * `reveal` - Active reveal state
    pub fn interaction_reveal(mut self, reveal: &crate::ripple::RevealState) -> Self {
        self.inner.reveal = [
            reveal.position[0],
            reveal.position[1],
            reveal.opacity,
            0.35, // Fixed radius in normalized coordinates
        ];
        self.inner.reveal_color = reveal.color.into();
        self
    }

    // =========================================================================
    // Material Presets
    // =========================================================================

    /// Thick optical glass with every effect enabled: an effects showcase,
    /// not a measured material.
    ///
    /// Where [`glass`](Self::glass) is the measured frosted surface, this is
    /// the complete "thick optical glass" treatment:
    /// - G3-continuous squircle corners (smooth refraction seams)
    /// - Convex-lens refraction — center magnification, Snell edge bending
    /// - Light blur (24px) so content ghosts through instead of frosting out
    /// - Sharp "wet" specular highlights that follow the cursor
    /// - Caustic shadows tinted by the backdrop behind the glass
    /// - Thin light edge
    ///
    /// Pair with
    /// [`Compositor::enable_cursor_smoothing`](crate::Compositor::enable_cursor_smoothing)
    /// so the cursor-driven highlight trails the pointer with fluid inertia
    /// instead of rigid tracking.
    ///
    /// Best for: Premium floating panels, modals, system UI.
    pub fn refractive_glass() -> Self {
        use crate::compositor::BackdropConfig;

        let mut backdrop = BackdropConfig::default()
            .blur_radius(24.0)
            .vibrancy(1.05)
            .brightness(-0.05);
        backdrop.displacement_shape = DisplacementShape::ConvexLens as u32;
        backdrop.displacement_strength = 0.45;
        backdrop.displacement_edge_strength = 0.30;
        backdrop.displacement_ior = 1.45;

        Self::new()
            .corner_smoothing(0.6)
            .backdrop_blur(backdrop)
            .specular(0.75, 8.0)
            .fresnel(0.3)
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Cursor, 0.5)
            .bevel(0.12, 16.0)
            .shadow(20.0, Color::BLACK.with_alpha(0.25), [0.0, 10.0])
            .shadow_mode(ShadowMode::Caustic {
                saturation_boost: 1.15,
                brightness_boost: 0.05,
            })
            .border(1.0, Color::WHITE.with_alpha(0.1))
    }

    /// A measured glass surface: `variant` picks which of the reference's
    /// surfaces, `scheme` its light or dark appearance. Every constant in
    /// the result was fitted to captures of the reference over the probe
    /// suite (`tests/glass_fit.rs`), not set by eye: the interior colour
    /// stage in encoded sRGB, the blur, the edge band, and for the menu
    /// surface the rim band of that same colour stage. The corners are
    /// circular; the shapes carry no light stack and no shadow, because
    /// the reference draws none at rest.
    pub fn glass(variant: GlassVariant, scheme: ColorScheme) -> Self {
        use crate::compositor::BackdropConfig;

        let f = GlassFit::of(variant, scheme);
        let mut backdrop = BackdropConfig::default()
            .blur_radius(f.blur_radius)
            .vibrancy(f.vibrancy)
            .brightness(f.brightness)
            .filter_space(crate::backend::BlendSpace::Srgb);
        if let Some((pull, width)) = f.edge_band {
            backdrop = backdrop.edge_band(pull, width);
        }
        backdrop.glass_fill_color = Color::srgb(f.fill, f.fill, f.fill).with_alpha(f.fill_alpha);
        backdrop.effect_strength = f.effect_strength;
        let grey = f.solid_fallback;
        backdrop = backdrop.with_solid_fallback(Color::rgb(grey, grey, grey));
        if let Some(rim) = f.rim {
            backdrop = backdrop.rim(
                rim.width,
                Color::srgb(rim.fill, rim.fill, rim.fill).with_alpha(rim.fill_alpha),
                rim.brightness,
            );
        }

        let material = Self::new().corner_smoothing(0.0).backdrop_blur(backdrop);
        match f.halo {
            Some(h) => material.shadow(
                h.sigma,
                Color::srgb(h.color, h.color, h.color).with_alpha(h.alpha),
                [0.0, 0.0],
            ),
            None => material,
        }
    }

    /// Apply a tint color to glass.
    ///
    /// The tint is overlaid on the fully-processed glass surface. Works with
    /// any glass preset.
    ///
    /// # Example
    ///
    /// ```ignore
    /// Material::glass(GlassVariant::Regular, ColorScheme::Light)
    ///     .glass_tint(Color::linear(0.2, 0.4, 0.9, 0.3))
    /// ```
    pub fn glass_tint(mut self, color: Color) -> Self {
        self.inner.backdrop_tint = color.into();
        self
    }

    /// Lighter optical glass with moderate convex-lens magnification and no drop shadow.
    ///
    /// Subtler refraction (`0.15` vs [`refractive_glass`](Self::refractive_glass)'s
    /// `0.45`) with tighter blur (`16px`) so backdrop detail stays legible behind
    /// interactive controls or hero accents.
    ///
    /// Best for: Featured cards, interactive elements, game UI
    pub fn glass_lens() -> Self {
        use crate::compositor::BackdropConfig;

        let mut backdrop = BackdropConfig::default()
            .blur_radius(16.0) // Less blur to show displacement
            .vibrancy(1.05)
            .brightness(-0.02);
        backdrop.displacement_shape = DisplacementShape::ConvexLens as u32;
        backdrop.displacement_strength = 0.15; // More visible center magnification
        backdrop.displacement_edge_strength = 0.10; // Visible edge refraction
        backdrop.displacement_ior = 1.45;
        backdrop.corner_smoothing = 0.6; // G2 corners for smooth normals

        Self::new()
            .corner_smoothing(0.6)
            .backdrop_blur(backdrop)
            .specular(0.4, 16.0)
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Cursor, 0.3)
            .bevel(0.1, 16.0)
            .border(1.0, Color::WHITE.with_alpha(0.12))
    }

    /// Subtle optical glass for smaller UI elements.
    ///
    /// Even more minimal for buttons, chips, and compact controls.
    pub fn glass_subtle() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(BackdropConfig::frosted_glass())
            .bevel(0.1, 12.0)
            .border(0.5, Color::WHITE.with_alpha(0.08))
    }

    /// Holographic projection effect.
    ///
    /// Subtle rim lighting with animated shimmer for sci-fi aesthetics.
    /// No bevel depth (holograms are projected light, not physical).
    ///
    /// Best for: Game HUDs, sci-fi interfaces, floating displays
    pub fn holographic() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(
                BackdropConfig::default()
                    .blur_radius(8.0)
                    .vibrancy(1.2)
                    .brightness(0.05),
            )
            .specular(0.35, 16.0) // Subtle rim, tighter highlight
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Animated, 0.4)
            .surface_effect(SurfaceEffect::Shimmer, 0.1) // Subtle shimmer effect
            .surface_effect_chromatic(1.3)
            .surface_effect_speed(1.5)
            .border(1.0, Color::linear(0.4, 0.8, 1.0, 0.4))
    }

    /// Energy shield / force field effect.
    ///
    /// Animated glow with edge emphasis. Perfect for
    /// damage indicators, shields, and protective barriers.
    ///
    /// Best for: Shield indicators, force fields, magic barriers
    pub fn energy_field() -> Self {
        Self::new()
            .specular(0.4, 12.0)
            .light_position(0.5, 0.5) // Center light
            .bevel(0.25, 16.0) // Edge glow via bevel
            .dynamic_lighting(LightingMode::Animated, 0.5)
            .surface_effect(SurfaceEffect::Pulse, 0.15) // Pulsing force field
            .surface_effect_chromatic(1.5)
            .surface_effect_speed(1.0)
            .border(2.0, Color::linear(0.3, 0.7, 1.0, 0.5))
    }

    /// Machined aluminum / brushed metal.
    ///
    /// Subtle metallic highlights with beveled edges.
    /// No backdrop blur (opaque metal).
    ///
    /// Best for: Audio knobs, hardware controls, premium buttons
    pub fn machined_metal() -> Self {
        Self::new()
            .specular(0.25, 32.0) // Subtle, tight metallic highlight
            .light_position(0.3, 0.1) // Top-left light (studio lighting)
            .bevel(0.3, 6.0) // Subtle bevel
            .dynamic_lighting(LightingMode::Cursor, 0.15)
    }

    /// Recessed display panel.
    ///
    /// VU meters, LCD displays, and status indicators that appear
    /// sunken behind protective glass.
    ///
    /// Best for: Meters, gauges, embedded displays
    pub fn recessed_display() -> Self {
        Self::new()
            .specular(0.15, 24.0) // Very subtle glass reflection
            .light_position(0.5, 0.0)
            .bevel(0.4, 12.0) // Deep recess
            .bevel_color(Color::linear(0.0, 0.0, 0.0, 0.6))
            .border(1.5, Color::linear(0.25, 0.25, 0.25, 1.0))
    }

    /// Touch-responsive surface for kiosks and embedded devices.
    ///
    /// Cursor-responsive highlight for tactile-like feedback before
    /// the user even touches the screen.
    ///
    /// Best for: Kiosk buttons, smart appliance controls, touch panels
    pub fn touch_surface() -> Self {
        Self::new()
            .specular(0.2, 20.0) // Subtle highlight
            .light_position(0.5, 0.0)
            .bevel(0.15, 10.0)
            .dynamic_lighting(LightingMode::Cursor, 0.4)
    }

    /// Pressed/active state for touch surfaces.
    ///
    /// Deeper bevel and shifted lighting to indicate activation.
    pub fn touch_surface_pressed() -> Self {
        Self::new()
            .specular(0.15, 20.0)
            .light_position(0.5, 0.2) // Light moves down
            .bevel(0.25, 12.0) // Deeper press
            .dynamic_lighting(LightingMode::Static, 0.0)
    }

    /// Window title bar with polished chrome look.
    ///
    /// Subtle specular across the top edge, minimal depth.
    ///
    /// Best for: Window decorations, toolbars, headers
    pub fn chrome_bar() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(BackdropConfig::default().blur_radius(20.0))
            .specular(0.2, 28.0) // Subtle, tight highlight
            .light_position(0.5, 0.0)
            .bevel(0.08, 3.0)
    }

    /// Modal dialog with depth separation.
    ///
    /// Stronger backdrop blur and bevel to visually separate from content.
    ///
    /// Best for: Dialogs, alerts, security prompts
    pub fn modal_panel() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(BackdropConfig::default().blur_radius(40.0).brightness(-0.1))
            .specular(0.15, 24.0) // Very subtle top highlight
            .light_position(0.5, 0.0)
            .bevel(0.2, 16.0)
            .border(1.0, Color::WHITE.with_alpha(0.1))
    }

    /// Active data indicator with animated response.
    ///
    /// For real-time data that should draw attention.
    ///
    /// Best for: Live charts, streaming indicators, active connections
    pub fn live_data() -> Self {
        Self::new()
            .specular(0.2, 18.0) // Subtle animated highlight
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Animated, 0.25)
    }

    /// Returns true if this material uses UV displacement effects.
    ///
    /// Displacement requires the compositor's composite pass to run,
    /// so quads with displacement need the backdrop flag set.
    pub fn has_displacement(&self) -> bool {
        self.inner.displacement_shape != 0
    }

    /// Returns true when this material's lighting reacts to cursor position.
    #[inline]
    pub fn is_cursor_reactive(&self) -> bool {
        self.inner.is_cursor_reactive()
    }

    /// Returns true when this material's lighting or surface effect animates with time.
    #[inline]
    pub fn is_time_animated(&self) -> bool {
        self.inner.is_time_animated()
    }

    /// Returns the backdrop blur radius in pixels, or `0.0` when backdrop
    /// blur is disabled.
    pub fn backdrop_blur_radius(&self) -> f32 {
        if self.inner.backdrop_blur_enabled != 0 {
            self.inner.backdrop_blur_radius
        } else {
            0.0
        }
    }

    /// Converts the builder to the bare GPU representation.
    ///
    /// `build()` is for shadowless materials and the direct/dynamic buffer path.
    /// `QuadMaterial` has no shadow representation, so a material carrying
    /// box-shadows cannot be built directly — it returns
    /// [`MaterialError::ShadowsRequireCache`]. Interning shadows requires a
    /// [`MaterialCache`]; add such a material via
    /// [`get_or_insert`](MaterialCache::get_or_insert) instead.
    ///
    /// # Errors
    ///
    /// Returns [`MaterialError::ShadowsRequireCache`] if the builder carries any
    /// box-shadows (set via [`shadow`](Self::shadow) / [`box_shadow`](Self::box_shadow)).
    pub fn build(self) -> Result<QuadMaterial, MaterialError> {
        if !self.shadows.is_empty() {
            return Err(MaterialError::ShadowsRequireCache);
        }
        Ok(self.inner)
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
        let shadows = material.shadows.iter().map(Shadow::to_instance).collect();
        let row = MaterialRow::new(inner, shadows);
        let new = self.rows.find(&row).is_none();
        if new
            && let Some(key) = row.shadow_key()
            && !self.shadows.has_room(key, row.shadows.len())
        {
            return super::NO_ROW;
        }
        let Some(id) = self.rows.intern(row.clone(), pin) else {
            return super::NO_ROW;
        };
        if new {
            self.misses += 1;
            if let Some(key) = row.shadow_key() {
                self.shadows.add_user(key, row.shadows.len());
            }
        } else {
            self.hits += 1;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_material_is_empty() {
        let mat = QuadMaterial::DEFAULT;
        assert!(mat.is_empty());
    }

    // Helper colors for tests
    const RED: Color = Color::linear(1.0, 0.0, 0.0, 1.0);
    const BLUE: Color = Color::linear(0.0, 0.0, 1.0, 1.0);

    /// Every variant × scheme's fitted constants survive the trip through
    /// `QuadMaterial` and back into a `BackdropConfig`.
    #[test]
    fn glass_fits_round_trip_through_quad_material() {
        use crate::compositor::BackdropConfig;
        for variant in [
            GlassVariant::Regular,
            GlassVariant::Clear,
            GlassVariant::Menu,
            GlassVariant::Tooltip,
        ] {
            for scheme in [ColorScheme::Light, ColorScheme::Dark] {
                let fit = GlassFit::of(variant, scheme);
                let material = Material::glass(variant, scheme);
                let quad = *material.quad();
                let cfg = BackdropConfig::from_material(&quad);
                let label = format!("{variant:?}/{scheme:?}");
                assert_eq!(cfg.blur_radius, fit.blur_radius, "{label}");
                assert_eq!(cfg.vibrancy, fit.vibrancy, "{label}");
                assert_eq!(cfg.brightness, fit.brightness, "{label}");
                assert_eq!(cfg.effect_strength, fit.effect_strength, "{label}");
                assert_eq!(cfg.glass_fill_color.a, fit.fill_alpha, "{label}");
                assert_eq!(
                    cfg.filter_space,
                    crate::backend::BlendSpace::Srgb,
                    "{label}"
                );
                assert_eq!(quad.corner_smoothing, 0.0, "{label}");
                let rim = fit.rim.map_or(0.0, |r| r.width);
                assert_eq!(cfg.rim_width, rim, "{label}");
                assert_eq!(
                    cfg.rim_brightness,
                    fit.rim.map_or(0.0, |r| r.brightness),
                    "{label}"
                );
                assert_eq!(
                    quad.border_widths, [0.0; 4],
                    "{label} draws its rim in the colour stage"
                );
                assert_eq!(
                    cfg.displacement_edge_pull,
                    fit.edge_band.map_or(0.0, |b| b.0),
                    "{label}"
                );
                assert_eq!(
                    material.shadows().len(),
                    usize::from(fit.halo.is_some()),
                    "{label}: a halo is its only shadow"
                );
            }
        }
    }

    #[test]
    fn test_material_builder_border() {
        let mat = Material::new().border(2.0, RED).build().unwrap();

        assert_eq!(mat.border_widths, [2.0; 4]);
        let expected: [f32; 4] = RED.into();
        assert_eq!(mat.border_color_top, expected);
        assert_eq!(mat.border_color_right, expected);
        assert_eq!(mat.border_color_bottom, expected);
        assert_eq!(mat.border_color_left, expected);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_shadow() {
        let mat = Material::new().shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]);

        assert_eq!(mat.shadows().len(), 1);
        assert_eq!(mat.shadows()[0].blur, 10.0);
        assert_eq!(mat.shadows()[0].offset, [4.0, 4.0]);
        assert!(!mat.shadows()[0].inset);
    }

    /// A shadowed material's quad fields are readable in place, so a value
    /// read off a material round-trips without stripping its shadows.
    #[test]
    fn quad_reads_a_shadowed_material_without_building() {
        let shadowed =
            Material::new()
                .border(2.0, RED)
                .shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]);
        let unshadowed = Material::new().border(2.0, RED).build().expect("builds");
        assert_eq!(shadowed.quad().border_widths, unshadowed.border_widths);
        assert_eq!(
            shadowed.quad().border_color_top,
            unshadowed.border_color_top
        );
        assert_eq!(shadowed.shadows().len(), 1);
    }

    #[test]
    fn build_rejects_shadowed_material_instead_of_dropping_it() {
        // A shadowless material builds fine.
        assert!(Material::new().border(2.0, RED).build().is_ok());

        // A material carrying box-shadows cannot be built directly —
        // QuadMaterial has no shadow representation, so build() must surface the
        // error rather than silently returning a shadowless QuadMaterial (the
        // release-mode data-loss footgun this guards against).
        let shadowed = Material::new().shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]);
        assert!(matches!(
            shadowed.build(),
            Err(MaterialError::ShadowsRequireCache)
        ));

        // box_shadow (multi-shadow) is rejected the same way.
        let boxed = Material::new().box_shadow(vec![Shadow {
            offset: [0.0, 4.0],
            blur: 8.0,
            spread: 0.0,
            color: Color::BLACK.with_alpha(0.3),
            inset: false,
        }]);
        assert!(boxed.build().is_err());
    }

    #[test]
    fn shadow_to_instance_maps_blur_to_sigma() {
        let s = Shadow {
            offset: [1.0, 2.0],
            blur: 8.0,
            spread: 3.0,
            color: Color::BLACK,
            inset: true,
        };
        let inst = s.to_instance();
        assert_eq!(inst.sigma, 4.0); // σ = blur / 2 (browser convention)
        assert_eq!(inst.spread, 3.0);
        assert_eq!(inst.offset_x, 1.0);
        assert_eq!(inst.offset_y, 2.0);
        assert_eq!(inst.inset, 1);
        // Padding is zeroed so a shadow list hashes deterministically.
        assert_eq!([inst._pad0, inst._pad1, inst._pad2], [0, 0, 0]);
    }

    #[test]
    fn test_material_builder_gradient() {
        let mat = Material::new().gradient(RED, BLUE, 90.0).build().unwrap();

        let expected_start: [f32; 4] = RED.into();
        let expected_end: [f32; 4] = BLUE.into();
        assert_eq!(mat.gradient_start, expected_start);
        assert_eq!(mat.gradient_end, expected_end);
        assert!((mat.gradient_angle - std::f32::consts::FRAC_PI_2).abs() < 0.001);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_backdrop_blur() {
        let mat = Material::new()
            .backdrop_blur(
                crate::compositor::BackdropConfig::default()
                    .blur_radius(24.0)
                    .vibrancy(1.2)
                    .effect_strength(0.8),
            )
            .build()
            .unwrap();

        assert_eq!(mat.backdrop_blur_enabled, 1);
        assert_eq!(mat.backdrop_vibrancy, 1.2);
        assert_eq!(mat.backdrop_blur_radius, 24.0);
        assert_eq!(mat.backdrop_effect[0], 0.8);
        assert_ne!(mat.backdrop_flags & backdrop_flags::EFFECT_STRENGTH_SET, 0);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_composable() {
        // QuadMaterial-backed effects compose into one built material.
        let mat = Material::new()
            .border(1.0, Color::WHITE)
            .gradient(RED, BLUE, 45.0)
            .backdrop_blur(crate::compositor::BackdropConfig::default().effect_strength(0.5))
            .skew(0.1, 0.0)
            .distortion(0.05)
            .build()
            .unwrap();

        assert_eq!(mat.border_widths, [1.0; 4]);
        assert_eq!(mat.backdrop_blur_enabled, 1);
        assert_eq!(mat.skew, [0.1, 0.0]);
        assert_eq!(mat.distortion, 0.05);

        // Shadows compose on the builder too (interned separately by the cache).
        let shadowed =
            Material::new()
                .border(1.0, Color::WHITE)
                .shadow(10.0, Color::BLACK, [0.0, 4.0]);
        assert_eq!(shadowed.shadows().len(), 1);
        assert_eq!(shadowed.shadows()[0].blur, 10.0);
    }

    #[test]
    fn test_material_content_hash_same() {
        let mat1 = Material::new().border(2.0, RED).build().unwrap();
        let mat2 = Material::new().border(2.0, RED).build().unwrap();

        assert_eq!(mat1.content_hash(), mat2.content_hash());
    }

    #[test]
    fn content_hash_sees_the_rim() {
        use crate::compositor::BackdropConfig;
        let rim = |width: f32, alpha: f32, brightness: f32| {
            Material::new()
                .backdrop_blur(BackdropConfig::default().rim(
                    width,
                    Color::WHITE.with_alpha(alpha),
                    brightness,
                ))
                .build()
                .expect("builds")
                .content_hash()
        };
        assert_ne!(rim(1.0, 0.5, 0.1), rim(0.5, 0.5, 0.1));
        assert_ne!(rim(1.0, 0.5, 0.1), rim(1.0, 0.6, 0.1));
        assert_ne!(rim(1.0, 0.5, 0.1), rim(1.0, 0.5, 0.2));
    }

    #[test]
    fn content_hash_sees_the_edge_band() {
        use crate::compositor::BackdropConfig;
        let a = Material::new()
            .backdrop_blur(BackdropConfig::default().edge_band(40.0, 8.0))
            .build()
            .expect("builds");
        let b = Material::new()
            .backdrop_blur(BackdropConfig::default().edge_band(32.0, 4.0))
            .build()
            .expect("builds");
        assert_ne!(a.content_hash(), b.content_hash());
    }

    #[test]
    fn test_material_content_hash_different() {
        let mat1 = Material::new().border(2.0, RED).build().unwrap();
        let mat2 = Material::new().border(3.0, RED).build().unwrap();

        assert_ne!(mat1.content_hash(), mat2.content_hash());
    }

    #[test]
    fn test_quad_material_size_alignment() {
        // Ensure proper GPU alignment (should be multiple of 16 bytes)
        let size = std::mem::size_of::<QuadMaterial>();
        // Print size for verification (visible in test output with --nocapture)
        println!("QuadMaterial size: {size} bytes");
        assert_eq!(
            size % 16,
            0,
            "QuadMaterial size {size} is not 16-byte aligned"
        );
        // Field-by-field breakdown: QUAD_MATERIAL_WGSL_SIZE.
        assert_eq!(size, 656, "QuadMaterial size changed unexpectedly");
        // Also verify compile-time constant matches
        assert_eq!(size, super::QUAD_MATERIAL_WGSL_SIZE);
    }

    /// Verifies field offsets match the WGSL struct layout in sdf.wgsl.
    ///
    /// These offsets are computed from the WGSL struct definition:
    /// - Each row is 16 bytes (aligned to vec4)
    /// - Fields are packed to fill each row
    ///
    /// If any of these assertions fail, the shader will read incorrect data.
    #[test]
    fn test_quad_material_field_offsets() {
        use std::mem::offset_of;

        // Row 0: border_widths [top, right, bottom, left] (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, border_widths), 0);

        // Row 1: border_gradient_id + _pad0 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, border_gradient_id), 16);
        assert_eq!(offset_of!(QuadMaterial, _pad0), 20);

        // Rows 2-5: per-edge border colors (64 bytes)
        assert_eq!(offset_of!(QuadMaterial, border_color_top), 32);
        assert_eq!(offset_of!(QuadMaterial, border_color_right), 48);
        assert_eq!(offset_of!(QuadMaterial, border_color_bottom), 64);
        assert_eq!(offset_of!(QuadMaterial, border_color_left), 80);

        // Row 6: shadow range — shadow_offset + shadow_count + _pad1 (16 bytes).
        assert_eq!(offset_of!(QuadMaterial, shadow_offset), 96);
        assert_eq!(offset_of!(QuadMaterial, shadow_count), 100);
        assert_eq!(offset_of!(QuadMaterial, _pad1), 104);

        // Row 7: caustic shadow mode + boosts + pad (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, shadow_mode), 112);
        assert_eq!(offset_of!(QuadMaterial, shadow_saturation_boost), 116);
        assert_eq!(offset_of!(QuadMaterial, shadow_brightness_boost), 120);
        assert_eq!(offset_of!(QuadMaterial, _pad_shadow_mode), 124);

        // Row 8: gradient_start (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, gradient_start), 128);

        // Row 9: gradient_end (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, gradient_end), 144);

        // Row 10: gradient_angle + gradient_id + gradient_type + _pad3 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, gradient_angle), 160);
        assert_eq!(offset_of!(QuadMaterial, gradient_id), 164);
        assert_eq!(offset_of!(QuadMaterial, gradient_type), 168);
        assert_eq!(offset_of!(QuadMaterial, _pad3), 172);

        // Row 11: skew + distortion + _pad4 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, skew), 176);
        assert_eq!(offset_of!(QuadMaterial, distortion), 184);
        assert_eq!(offset_of!(QuadMaterial, _pad4), 188);

        // Row 12: texture_id + texture_is_template + image_fit + texture_is_render_target (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, texture_id), 192);
        assert_eq!(offset_of!(QuadMaterial, texture_is_template), 196);
        assert_eq!(offset_of!(QuadMaterial, image_fit), 200);
        assert_eq!(offset_of!(QuadMaterial, texture_is_render_target), 204);

        // Row 13: texture_blend + texture_scale + _pad6 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, texture_blend), 208);
        assert_eq!(offset_of!(QuadMaterial, texture_scale), 212);
        assert_eq!(offset_of!(QuadMaterial, _pad6), 220);

        // Row 14: backdrop_blur_enabled/radius/vibrancy/brightness (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_blur_enabled), 224);
        assert_eq!(offset_of!(QuadMaterial, backdrop_blur_radius), 228);
        assert_eq!(offset_of!(QuadMaterial, backdrop_vibrancy), 232);
        assert_eq!(offset_of!(QuadMaterial, backdrop_brightness), 236);

        // Row 15: backdrop_noise + _pad7 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_noise), 240);
        assert_eq!(offset_of!(QuadMaterial, _pad7), 244);

        // Row 16: backdrop_tint (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_tint), 256);

        // Row 17: specular_intensity/power + light_position_x/y (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, specular_intensity), 272);
        assert_eq!(offset_of!(QuadMaterial, specular_power), 276);
        assert_eq!(offset_of!(QuadMaterial, light_position_x), 280);
        assert_eq!(offset_of!(QuadMaterial, light_position_y), 284);

        // Row 18: surface_effect fields (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, surface_effect_intensity), 288);
        assert_eq!(offset_of!(QuadMaterial, surface_effect_chromatic), 292);
        assert_eq!(offset_of!(QuadMaterial, surface_effect), 296);
        assert_eq!(offset_of!(QuadMaterial, surface_effect_speed), 300);

        // Row 19: bevel_intensity/spread + fresnel_intensity + pad (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, bevel_intensity), 304);
        assert_eq!(offset_of!(QuadMaterial, bevel_spread), 308);
        assert_eq!(offset_of!(QuadMaterial, fresnel_intensity), 312);
        assert_eq!(offset_of!(QuadMaterial, _pad_bevel_b), 316);

        // Row 20: bevel_color (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, bevel_color), 320);

        // Row 21: lighting_mode/strength + _pad_lighting (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, lighting_mode), 336);
        assert_eq!(offset_of!(QuadMaterial, lighting_strength), 340);
        assert_eq!(offset_of!(QuadMaterial, _pad_lighting), 344);

        // Row 22: corner_smoothing + _pad_corner (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, corner_smoothing), 352);
        assert_eq!(offset_of!(QuadMaterial, _pad_corner), 356);

        // Row 23: displacement fields (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, displacement_shape), 368);
        assert_eq!(offset_of!(QuadMaterial, displacement_strength), 372);
        assert_eq!(offset_of!(QuadMaterial, displacement_ior), 376);
        assert_eq!(offset_of!(QuadMaterial, displacement_edge_strength), 380);

        // Row 25: glass fill color (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_glass_fill_color), 400);

        // Row 26: backdrop effect strength (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_effect), 416);

        // Row 27: ripple_count + _pad (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, ripple_count), 432);
        assert_eq!(offset_of!(QuadMaterial, _pad_ripple_count), 436);

        // Row 28: ripple_color (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, ripple_color), 448);

        // Row 29: ripple_0 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, ripple_0), 464);

        // Row 30: ripple_1 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, ripple_1), 480);

        // Row 31: ripple_2 (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, ripple_2), 496);

        // Row 32: reveal (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, reveal), 512);

        // Row 33: reveal_color (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, reveal_color), 528);

        // Row 34: backdrop_algorithm + backdrop_capture_scale + flags + layer (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_algorithm), 544);
        assert_eq!(offset_of!(QuadMaterial, backdrop_capture_scale), 548);
        assert_eq!(offset_of!(QuadMaterial, backdrop_flags), 552);
        assert_eq!(offset_of!(QuadMaterial, backdrop_layer), 556);

        // Row 35: backdrop_solid_fallback (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_solid_fallback), 560);

        // Row 36: adaptive vibrancy scalars (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, adaptive_sample_radius), 576);
        assert_eq!(offset_of!(QuadMaterial, adaptive_vibrancy_boost), 580);
        assert_eq!(offset_of!(QuadMaterial, adaptive_border_blend), 584);
        assert_eq!(offset_of!(QuadMaterial, adaptive_temporal_blend), 588);

        // Row 37: adaptive_blend_mode + _pad_backdrop_ext (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, adaptive_blend_mode), 592);
        assert_eq!(offset_of!(QuadMaterial, _pad_backdrop_ext), 596);

        // Row 38: backdrop_ramp (16 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_ramp), 608);

        // Rows 39-40: colour-stage rim (32 bytes)
        assert_eq!(offset_of!(QuadMaterial, backdrop_rim), 624);
        assert_eq!(offset_of!(QuadMaterial, backdrop_rim_fill_color), 640);

        // Final size check (41 rows × 16 bytes = 656 bytes)
        assert_eq!(std::mem::size_of::<QuadMaterial>(), 656);
    }

    fn cache_on(
        config: crate::backend::headless::HeadlessConfig,
    ) -> (crate::HeadlessContext, MaterialCache) {
        let ctx = pollster::block_on(crate::HeadlessContext::new(config.software()))
            .expect("software GPU for material cache tests");
        let cache = MaterialCache::new(ctx.device()).expect("material tables");
        (ctx, cache)
    }

    fn cache() -> (crate::HeadlessContext, MaterialCache) {
        cache_on(crate::HeadlessConfig::new(16, 16))
    }

    /// A distinct material per `n`: a border `n` hundredths of a pixel wide.
    fn bordered(n: u32) -> Material {
        Material::new().border(1.0 + n as f32 / 100.0, Color::BLACK)
    }

    fn shadowed(n: u32) -> Material {
        Material::new().shadow(1.0 + n as f32, Color::BLACK, [0.0, 2.0])
    }

    /// Particles with a material each, new every frame, as an animated
    /// shadow makes: each render call frees the last call's rows, so the
    /// table holds one call's materials however long the animation runs.
    #[test]
    fn animated_materials_keep_the_table_at_one_calls_rows() {
        let (ctx, mut cache) = cache();
        for call in 0..20u32 {
            for particle in 0..50 {
                cache.intern(bordered(call * 50 + particle));
            }
            cache.sync(ctx.device(), ctx.queue()).expect("sync");
            cache.end_render_call([]);
            assert_eq!(
                cache.len(),
                51,
                "call {call}: the default and its particles"
            );
            assert!(cache.rows.rows().len() <= 101, "call {call}");
        }
    }

    #[test]
    fn a_drawn_material_keeps_its_row_and_a_pinned_one_outlives_frames_without_it() {
        let (_ctx, mut cache) = cache();
        let drawn = cache.intern(bordered(1));
        let pinned = cache.get_or_insert(bordered(2));
        for _ in 0..5 {
            cache.end_render_call([drawn]);
        }
        assert!(cache.get(drawn).is_some() && cache.get(pinned).is_some());
        assert_eq!(
            cache.intern(bordered(2)),
            pinned,
            "interning finds the pinned row"
        );

        cache.unpin_all();
        cache.end_render_call([drawn]);
        cache.end_render_call([drawn]);
        assert!(
            cache.get(pinned).is_none(),
            "unpinned, it lives only while drawn"
        );
        assert!(cache.get(drawn).is_some());
    }

    /// Materials with identical shadow lists share one run; the table is laid
    /// out again when a new list arrives, without the lists no live material
    /// uses.
    #[test]
    fn shadow_lists_are_shared_and_laid_out_from_live_materials() {
        let (ctx, mut cache) = cache();
        let a = cache.intern(shadowed(1));
        let b = cache.intern(shadowed(1).border(2.0, Color::WHITE));
        assert_ne!(a, b);
        cache.sync(ctx.device(), ctx.queue()).expect("sync");
        assert_eq!((cache.shadows.laid_out(), cache.shadows.total()), (1, 1));

        cache.end_render_call([]);
        cache.end_render_call([]);
        assert_eq!(cache.shadows.total(), 0, "no live material uses the list");

        let c = cache.intern(shadowed(2));
        let d = cache.intern(shadowed(3));
        cache.sync(ctx.device(), ctx.queue()).expect("sync");
        assert_eq!(
            cache.shadows.laid_out(),
            2,
            "only the live lists are laid out"
        );
        assert_eq!(cache.get(c).map(|m| m.shadow_count), Some(1));
        assert_ne!(
            c, d,
            "materials apart only in their shadows have rows of their own"
        );
    }

    /// On a device whose buffers stop at 64 KiB the material table holds 99
    /// rows of 656 bytes and the shadow table 1365 shadows; a material past
    /// either, or reading a gradient that had no row, gets no row.
    #[test]
    fn materials_past_what_the_device_binds_have_no_row() {
        let (ctx, mut cache) =
            cache_on(crate::HeadlessConfig::new(16, 16).max_buffer_size(64 * 1024));
        let slots = (64 * 1024 / std::mem::size_of::<QuadMaterial>() - 1) as u32;
        assert_eq!(slots, 98);
        let held: Vec<u32> = (0..slots).map(|n| cache.intern(bordered(n))).collect();
        assert!(held.iter().all(|&id| id != crate::backend::NO_ROW));
        assert_eq!(cache.intern(bordered(slots)), crate::backend::NO_ROW);
        assert_eq!(
            cache.intern(bordered(5)),
            held[5],
            "a material it holds is found"
        );

        cache.end_render_call([]);
        cache.end_render_call([]);
        let shadow = |blur: f32| Shadow {
            offset: [0.0, 1.0],
            blur,
            spread: 0.0,
            color: Color::BLACK,
            inset: false,
        };
        let many = Material::new().box_shadow(vec![shadow(2.0); 1000]);
        assert_ne!(cache.intern(many), crate::backend::NO_ROW);
        cache
            .sync(ctx.device(), ctx.queue())
            .expect("1000 shadows fit");
        let more = Material::new().box_shadow(vec![shadow(3.0); 400]);
        assert_eq!(cache.intern(more), crate::backend::NO_ROW, "1400 shadows");

        let no_gradient = Material::new().advanced_gradient(crate::backend::NO_ROW);
        assert_eq!(cache.intern(no_gradient), crate::backend::NO_ROW);
    }

    #[test]
    fn a_unique_material_is_updated_in_place_and_keeps_its_id() {
        let (ctx, mut cache) = cache();
        let id = cache.add_unique(bordered(1).build().expect("no shadows"));
        assert_ne!(
            cache.intern(bordered(1)),
            id,
            "a unique row is not interned"
        );
        assert!(cache.update(id, bordered(7).build().expect("no shadows")));
        assert_eq!(cache.get(id).map(|m| m.border_widths[0]), Some(1.07));
        cache.end_render_call([]);
        assert!(cache.get(id).is_some(), "pinned");
        assert!(!cache.update(9999, QuadMaterial::DEFAULT));
        cache.sync(ctx.device(), ctx.queue()).expect("sync");
    }

    #[test]
    fn test_material_builder_specular() {
        let mat = Material::new()
            .specular(0.7, 24.0)
            .light_position(0.3, 0.1)
            .build()
            .unwrap();

        assert_eq!(mat.specular_intensity, 0.7);
        assert_eq!(mat.specular_power, 24.0);
        assert_eq!(mat.light_position_x, 0.3);
        assert_eq!(mat.light_position_y, 0.1);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_bevel() {
        let mat = Material::new()
            .bevel(0.4, 16.0)
            .bevel_color(RED)
            .build()
            .unwrap();

        assert_eq!(mat.bevel_intensity, 0.4);
        assert_eq!(mat.bevel_spread, 16.0);
        let expected_color: [f32; 4] = RED.into();
        assert_eq!(mat.bevel_color, expected_color);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_surface_effect() {
        let mat = Material::new()
            .surface_effect(SurfaceEffect::Shimmer, 0.15)
            .surface_effect_chromatic(1.8)
            .build()
            .unwrap();

        assert_eq!(mat.surface_effect_intensity, 0.15);
        assert_eq!(mat.surface_effect_chromatic, 1.8);
        assert_eq!(mat.surface_effect, SurfaceEffect::Shimmer as u32);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_dynamic_lighting() {
        let mat = Material::new()
            .specular(0.5, 12.0)
            .dynamic_lighting(LightingMode::Cursor, 0.5)
            .build()
            .unwrap();

        assert_eq!(mat.lighting_mode, LightingMode::Cursor as u32);
        assert_eq!(mat.lighting_strength, 0.5);
    }

    #[test]
    fn test_material_builder_optical_composable() {
        // All optical effects should be composable with existing effects
        let mat = Material::new()
            .backdrop_blur(crate::compositor::BackdropConfig::default().vibrancy(1.1))
            .specular(0.6, 12.0)
            .light_position(0.5, 0.0)
            .surface_effect(SurfaceEffect::Static, 0.08)
            .surface_effect_chromatic(1.45)
            .bevel(0.25, 24.0)
            .dynamic_lighting(LightingMode::Cursor, 0.3)
            .border(1.0, Color::WHITE.with_alpha(0.15))
            .build()
            .unwrap();

        // Verify all effects are set
        assert_eq!(mat.backdrop_blur_enabled, 1);
        assert_eq!(mat.specular_intensity, 0.6);
        assert_eq!(mat.surface_effect_intensity, 0.08);
        assert_eq!(mat.bevel_intensity, 0.25);
        assert_eq!(mat.lighting_mode, LightingMode::Cursor as u32);
        assert_eq!(mat.border_widths, [1.0; 4]);
    }

    #[test]
    fn test_lighting_mode_values() {
        assert_eq!(LightingMode::Static as u32, 0);
        assert_eq!(LightingMode::Cursor as u32, 1);
        assert_eq!(LightingMode::Animated as u32, 2);
    }

    #[test]
    fn test_surface_effect_values() {
        assert_eq!(SurfaceEffect::Static as u32, 0);
        assert_eq!(SurfaceEffect::Shimmer as u32, 1);
        assert_eq!(SurfaceEffect::Pulse as u32, 2);
        assert_eq!(SurfaceEffect::Ripple as u32, 3);
    }

    #[test]
    fn test_material_builder_surface_effect_with_speed() {
        let mat = Material::new()
            .surface_effect(SurfaceEffect::Pulse, 0.2)
            .surface_effect_chromatic(1.8)
            .surface_effect_speed(2.5)
            .build()
            .unwrap();

        assert_eq!(mat.surface_effect_intensity, 0.2);
        assert_eq!(mat.surface_effect_chromatic, 1.8);
        assert_eq!(mat.surface_effect, SurfaceEffect::Pulse as u32);
        assert_eq!(mat.surface_effect_speed, 2.5);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_surface_effect_defaults() {
        // Default should be Static with speed 1.0
        let mat = Material::new()
            .surface_effect(SurfaceEffect::Static, 0.1)
            .build()
            .unwrap();

        assert_eq!(mat.surface_effect, SurfaceEffect::Static as u32);
        assert_eq!(mat.surface_effect_speed, 1.0);
    }

    #[test]
    fn test_material_builder_corner_smoothing() {
        // Test standard corners (default)
        let mat = Material::new().build().unwrap();
        assert_eq!(mat.corner_smoothing, 0.0);

        // Test squircle
        let mat = Material::new().corner_smoothing(0.6).build().unwrap();
        assert_eq!(mat.corner_smoothing, 0.6);
        assert!(!mat.is_empty());

        // Test full superellipse
        let mat = Material::new().corner_smoothing(1.0).build().unwrap();
        assert_eq!(mat.corner_smoothing, 1.0);

        // Test clamping
        let mat = Material::new().corner_smoothing(1.5).build().unwrap();
        assert_eq!(mat.corner_smoothing, 1.0);

        let mat = Material::new().corner_smoothing(-0.5).build().unwrap();
        assert_eq!(mat.corner_smoothing, 0.0);
    }

    #[test]
    fn test_displacement_shape_values() {
        assert_eq!(DisplacementShape::None as u32, 0);
        assert_eq!(DisplacementShape::ConvexLens as u32, 1);
        assert_eq!(DisplacementShape::ConcaveLens as u32, 2);
        assert_eq!(DisplacementShape::Ripple as u32, 3);
        assert_eq!(DisplacementShape::HeatHaze as u32, 4);
        assert_eq!(DisplacementShape::Swirl as u32, 5);
    }

    #[test]
    fn test_material_builder_displacement() {
        // Test basic displacement with center and edge strength
        let mat = Material::new()
            .displacement(DisplacementShape::ConvexLens, 0.15, 0.08, 1.5)
            .build()
            .unwrap();

        assert_eq!(mat.displacement_shape, DisplacementShape::ConvexLens as u32);
        assert_eq!(mat.displacement_strength, 0.15);
        assert_eq!(mat.displacement_edge_strength, 0.08);
        assert_eq!(mat.displacement_ior, 1.5);
        assert!(!mat.is_empty());

        // Test edge_strength = 0.0 (use center strength for both)
        let mat = Material::new()
            .displacement(DisplacementShape::ConvexLens, 0.15, 0.0, 1.5)
            .build()
            .unwrap();
        assert_eq!(mat.displacement_strength, 0.15);
        assert_eq!(mat.displacement_edge_strength, 0.0);

        // Test disabled displacement
        let mat = Material::new()
            .displacement(DisplacementShape::None, 0.0, 0.0, 1.0)
            .build()
            .unwrap();
        assert_eq!(mat.displacement_shape, DisplacementShape::None as u32);

        // Test clamping
        let mat = Material::new()
            .displacement(DisplacementShape::ConvexLens, 2.0, 2.0, 5.0)
            .build()
            .unwrap();
        assert_eq!(mat.displacement_strength, 1.0); // clamped to max
        assert_eq!(mat.displacement_edge_strength, 1.0); // clamped to max
        assert_eq!(mat.displacement_ior, 3.0); // clamped to max

        let mat = Material::new()
            .displacement(DisplacementShape::ConvexLens, -0.5, -0.5, 0.5)
            .build()
            .unwrap();
        assert_eq!(mat.displacement_strength, 0.0); // clamped to min
        assert_eq!(mat.displacement_edge_strength, 0.0); // clamped to min
        assert_eq!(mat.displacement_ior, 1.0); // clamped to min
    }

    #[test]
    fn test_material_builder_fresnel() {
        // Test default (0.0 = use hardcoded 0.3 weight)
        let mat = Material::new().build().unwrap();
        assert_eq!(mat.fresnel_intensity, 0.0);

        // Test explicit fresnel
        let mat = Material::new().fresnel(0.5).build().unwrap();
        assert_eq!(mat.fresnel_intensity, 0.5);

        // Test clamping
        let mat = Material::new().fresnel(3.0).build().unwrap();
        assert_eq!(mat.fresnel_intensity, 2.0);

        let mat = Material::new().fresnel(-1.0).build().unwrap();
        assert_eq!(mat.fresnel_intensity, 0.0);
    }

    #[test]
    fn test_material_displacement_composable() {
        // Displacement should work with all other effects
        let mat = Material::new()
            .backdrop_blur(crate::compositor::BackdropConfig::default().vibrancy(1.1))
            .displacement(DisplacementShape::ConvexLens, 0.12, 0.06, 1.45)
            .corner_smoothing(0.6)
            .specular(0.3, 12.0)
            .fresnel(0.4)
            .border(1.0, Color::WHITE.with_alpha(0.1))
            .build()
            .unwrap();

        assert_eq!(mat.backdrop_blur_enabled, 1);
        assert_eq!(mat.displacement_shape, DisplacementShape::ConvexLens as u32);
        assert_eq!(mat.displacement_strength, 0.12);
        assert_eq!(mat.displacement_edge_strength, 0.06);
        assert_eq!(mat.displacement_ior, 1.45);
        assert_eq!(mat.corner_smoothing, 0.6);
        assert_eq!(mat.specular_intensity, 0.3);
        assert_eq!(mat.fresnel_intensity, 0.4);
        assert_eq!(mat.border_widths, [1.0; 4]);
    }

    #[test]
    fn test_material_builder_interaction_ripples() {
        use crate::ripple::RippleInstance;

        let color = Color::WHITE.with_alpha(0.12);
        let ripples = vec![
            RippleInstance::new([0.3, 0.4], color),
            RippleInstance::new([0.7, 0.8], color),
        ];

        let mat = Material::new()
            .interaction_ripples(&ripples, color)
            .build()
            .unwrap();

        assert_eq!(mat.ripple_count, 2);
        assert_eq!(mat.ripple_0[0], 0.3); // origin_x
        assert_eq!(mat.ripple_0[1], 0.4); // origin_y
        assert_eq!(mat.ripple_0[2], 0.0); // progress (new ripple)
        assert_eq!(mat.ripple_0[3], 1.0); // opacity (new ripple, no fade)

        assert_eq!(mat.ripple_1[0], 0.7);
        assert_eq!(mat.ripple_1[1], 0.8);

        // ripple_2 should be zeroed (only 2 ripples)
        assert_eq!(mat.ripple_2, [0.0, 0.0, 0.0, 0.0]);

        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_builder_interaction_ripples_max() {
        use crate::ripple::RippleInstance;

        let color = Color::WHITE.with_alpha(0.12);
        let ripples = vec![
            RippleInstance::new([0.1, 0.2], color),
            RippleInstance::new([0.3, 0.4], color),
            RippleInstance::new([0.5, 0.6], color),
        ];

        let mat = Material::new()
            .interaction_ripples(&ripples, color)
            .build()
            .unwrap();

        assert_eq!(mat.ripple_count, 3);
        assert_eq!(mat.ripple_0[0], 0.1);
        assert_eq!(mat.ripple_1[0], 0.3);
        assert_eq!(mat.ripple_2[0], 0.5);
    }

    #[test]
    fn test_material_builder_interaction_ripples_empty() {
        let color = Color::WHITE.with_alpha(0.12);
        let ripples: Vec<crate::ripple::RippleInstance> = vec![];

        let mat = Material::new()
            .interaction_ripples(&ripples, color)
            .build()
            .unwrap();

        assert_eq!(mat.ripple_count, 0);
        assert!(mat.is_empty()); // No other effects, so should be empty
    }

    #[test]
    fn test_material_builder_interaction_reveal() {
        use crate::ripple::RevealState;

        let color = Color::WHITE.with_alpha(0.08);
        let mut reveal = RevealState::new(color);
        reveal.position = [0.4, 0.6];
        reveal.opacity = 0.75;

        let mat = Material::new().interaction_reveal(&reveal).build().unwrap();

        assert_eq!(mat.reveal[0], 0.4); // position_x
        assert_eq!(mat.reveal[1], 0.6); // position_y
        assert_eq!(mat.reveal[2], 0.75); // opacity
        assert_eq!(mat.reveal[3], 0.35); // fixed radius

        let expected_color: [f32; 4] = color.into();
        assert_eq!(mat.reveal_color, expected_color);
        assert!(!mat.is_empty());
    }

    #[test]
    fn test_material_ripple_and_reveal_composable() {
        use crate::ripple::{RevealState, RippleInstance};

        let ripple_color = Color::WHITE.with_alpha(0.12);
        let reveal_color = Color::WHITE.with_alpha(0.08);

        let ripples = vec![RippleInstance::new([0.5, 0.5], ripple_color)];
        let mut reveal = RevealState::new(reveal_color);
        reveal.opacity = 0.5;

        let builder = Material::new()
            .border(1.0, RED)
            .shadow(8.0, Color::BLACK.with_alpha(0.3), [0.0, 4.0])
            .interaction_ripples(&ripples, ripple_color)
            .interaction_reveal(&reveal);

        // The shadow lives on the builder (interned by the cache).
        assert_eq!(builder.shadows().len(), 1);
        assert_eq!(builder.shadows()[0].blur, 8.0);

        let mat = builder.box_shadow(Vec::new()).build().unwrap();

        // The QuadMaterial-backed effects coexist.
        assert_eq!(mat.border_widths, [1.0; 4]);
        assert_eq!(mat.ripple_count, 1);
        assert_eq!(mat.reveal[2], 0.5);
    }

    #[test]
    fn shadow_mode_caustic_sets_material_fields() {
        let mat = Material::new()
            .shadow(10.0, Color::BLACK.with_alpha(0.5), [0.0, 4.0])
            .shadow_mode(ShadowMode::Caustic {
                saturation_boost: 1.2,
                brightness_boost: 0.1,
            });
        assert_eq!(mat.inner.shadow_mode, 1);
        assert_eq!(mat.inner.shadow_saturation_boost, 1.2);
        assert_eq!(mat.inner.shadow_brightness_boost, 0.1);

        // Solid resets to neutral values.
        let solid = Material::new()
            .shadow_mode(ShadowMode::Caustic {
                saturation_boost: 1.2,
                brightness_boost: 0.1,
            })
            .shadow_mode(ShadowMode::Solid)
            .build()
            .unwrap();
        assert_eq!(solid.shadow_mode, 0);
        assert_eq!(solid.shadow_saturation_boost, 1.0);
        assert_eq!(solid.shadow_brightness_boost, 0.0);
    }

    #[test]
    fn shadow_mode_participates_in_content_hash() {
        // Same shadow list, different mode — the cache must not dedupe them.
        let solid = Material::new().shadow(10.0, Color::BLACK.with_alpha(0.5), [0.0, 4.0]);
        let caustic = solid.clone().shadow_mode(ShadowMode::Caustic {
            saturation_boost: 1.2,
            brightness_boost: 0.1,
        });
        assert_ne!(solid.inner.content_hash(), caustic.inner.content_hash());
    }

    #[test]
    fn refractive_glass_composes_all_optical_features() {
        let mat = Material::refractive_glass();
        // One caustic outer shadow…
        assert_eq!(mat.shadows().len(), 1);
        assert!(!mat.shadows()[0].inset);
        let built = &mat.inner;
        assert_eq!(built.shadow_mode, 1, "caustic shadows");
        // …over squircle geometry with convex-lens refraction,
        assert_eq!(built.corner_smoothing, 0.6);
        assert_eq!(
            built.displacement_shape,
            DisplacementShape::ConvexLens as u32
        );
        assert!(built.displacement_strength > 0.0);
        assert_eq!(built.backdrop_blur_enabled, 1);
        // …cursor-driven wet highlights,
        assert_eq!(built.lighting_mode, LightingMode::Cursor as u32);
        assert!(built.specular_intensity > 0.0);
        // …and a thin light edge.
        assert_eq!(built.border_widths, [1.0; 4]);
    }

    #[test]
    fn test_material_ripple_content_hash_differs() {
        use crate::ripple::RippleInstance;

        let color = Color::WHITE.with_alpha(0.12);

        let ripples_a = vec![RippleInstance::new([0.3, 0.3], color)];
        let ripples_b = vec![RippleInstance::new([0.7, 0.7], color)];

        let mat_a = Material::new()
            .interaction_ripples(&ripples_a, color)
            .build()
            .unwrap();
        let mat_b = Material::new()
            .interaction_ripples(&ripples_b, color)
            .build()
            .unwrap();

        assert_ne!(mat_a.content_hash(), mat_b.content_hash());
    }

    /// The SDF shader picks a surface effect and a lighting mode by comparing
    /// the material's number with constants of its own. A constant out of
    /// step with the builder draws one effect as another, which no render
    /// assertion short of the effect's exact pattern would notice.
    #[test]
    fn surface_effects_and_lighting_modes_match_the_shader_constants() {
        let shader = include_str!("shaders/sdf.wgsl");
        let effect = |effect| {
            Material::new()
                .surface_effect(effect, 0.1)
                .build()
                .unwrap()
                .surface_effect
        };
        let lighting = |mode| {
            Material::new()
                .dynamic_lighting(mode, 0.1)
                .build()
                .unwrap()
                .lighting_mode
        };
        for (constant, value) in [
            ("SURFACE_EFFECT_STATIC", effect(SurfaceEffect::Static)),
            ("SURFACE_EFFECT_SHIMMER", effect(SurfaceEffect::Shimmer)),
            ("SURFACE_EFFECT_PULSE", effect(SurfaceEffect::Pulse)),
            ("SURFACE_EFFECT_RIPPLE", effect(SurfaceEffect::Ripple)),
            ("LIGHTING_STATIC", lighting(LightingMode::Static)),
            ("LIGHTING_CURSOR", lighting(LightingMode::Cursor)),
            ("LIGHTING_ANIMATED", lighting(LightingMode::Animated)),
        ] {
            let declaration = format!("const {constant}: u32 = {value}u;");
            assert!(
                shader.contains(&declaration),
                "sdf.wgsl should declare `{declaration}`"
            );
        }
    }
}
