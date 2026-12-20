//! Material configuration enums, glass fit tables, and error types.

use crate::ColorScheme;

/// Dynamic lighting mode for optical materials.
///
/// Controls how specular highlights respond to cursor position or time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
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
#[non_exhaustive]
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
#[non_exhaustive]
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

/// Which of the reference's measured glass surfaces a [`Material::glass`](super::Material::glass)
/// draws. Each variant has a light and a dark fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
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
pub(super) struct GlassFit {
    pub(super) blur_radius: f32,
    pub(super) vibrancy: f32,
    pub(super) brightness: f32,
    pub(super) fill: f32,
    pub(super) fill_alpha: f32,
    pub(super) effect_strength: f32,
    /// The edge band's pull and e-fold width in logical px, or none.
    pub(super) edge_band: Option<(f32, f32)>,
    /// The colour stage's rim band inside the edge, or none.
    pub(super) rim: Option<GlassRim>,
    /// A halo outside the edge, or none.
    pub(super) halo: Option<GlassHalo>,
    /// The sRGB grey the reference draws under its reduce-transparency
    /// setting, measured over a mid-grey backdrop: what the glass falls back
    /// to. Clear darkens over brighter backdrops (light 88 over black to 54
    /// over white, dark 14 to 0); the others are solid in the dark and read
    /// 229 to 255 in the light.
    pub(super) solid_fallback: u8,
}

/// A fitted drop shadow with no offset: a wide, faint darkening past the
/// edge. `softness` is the CSS blur radius (`2σ`) in logical px passed to
/// `Material::shadow`; `color` is a grey level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GlassHalo {
    pub(super) softness: f32,
    pub(super) color: f32,
    pub(super) alpha: f32,
}

/// The measured edge band of the glass shapes: pull and e-fold width,
/// logical px.
const EDGE_BAND: (f32, f32) = (51.5, 5.8);

/// A fitted [`BackdropConfig::rim`](crate::compositor::BackdropConfig::rim):
/// the band's width in logical px and the grey fill and brightness the
/// stage runs with inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GlassRim {
    pub(super) width: f32,
    pub(super) fill: f32,
    pub(super) fill_alpha: f32,
    pub(super) brightness: f32,
}

impl GlassFit {
    pub(super) fn of(variant: GlassVariant, scheme: ColorScheme) -> Self {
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
                    softness: 36.0,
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
                    softness: 22.0,
                    color: 0.0,
                    alpha: 0.07,
                }),
            },
        }
    }
}

/// Error type for material operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MaterialError {
    /// Failed to create material buffer.
    #[error("Failed to create material buffer: {0}")]
    BufferCreation(String),

    /// Material buffer sync failed.
    #[error("Material buffer sync failed: {0}")]
    SyncFailed(String),

    /// A material table was sized past what the device binds.
    #[error(transparent)]
    OverDeviceLimit(#[from] crate::backend::OverDeviceLimit),

    /// `Material::build()` was called on a material carrying box-shadows.
    ///
    /// `QuadMaterial` has no shadow representation — shadows are interned into
    /// a separate buffer keyed by `material_id`, which only
    /// [`MaterialCache::get_or_insert`](super::MaterialCache::get_or_insert) can do. Route shadowed materials through
    /// the cache instead of `build()`.
    #[error("Material::build() cannot carry box-shadows; intern via MaterialCache::get_or_insert")]
    ShadowsRequireCache,
}
