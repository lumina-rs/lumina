//! Advanced gradient support with multi-stop, radial, conic, and perceptual interpolation.
//!
//! This module provides GPU-accelerated gradients beyond the simple 2-color linear
//! gradients in [`QuadMaterial`](crate::QuadMaterial). Features include:
//!
//! - **Multi-stop gradients** (any number of color stops)
//! - **Gradient types:** Linear, radial, and conic/sweep
//! - **Tile modes:** Clamp, repeat, and mirror
//! - **Color spaces:** linear sRGB (fast), Oklab (perceptually uniform), or
//!   gamma sRGB (browser-parity)
//! - **Per-stop easing** for non-linear color transitions
//!
//! # Architecture
//!
//! A [`GradientBuffer`] keeps two GPU storage tables: one 64-byte record per
//! gradient, and the stops of every gradient in a second table, each record
//! naming its own run. A gradient therefore holds as many stops as it was
//! given. This design:
//! - Keeps [`QuadMaterial`](crate::QuadMaterial) lean for simple cases
//! - Allows gradient sharing across many quads
//! - Maintains backward compatibility with existing 2-color gradients
//!
//! # Example
//!
//! ```ignore
//! use lumina::{Gradient, GradientBuffer, Color};
//!
//! // Create a sunset gradient with Oklab interpolation
//! let sunset = Gradient::linear(45.0)
//!     .stop(Color::hex(0xFF6B6B), 0.0)
//!     .stop(Color::hex(0xFFE66D), 0.5)
//!     .stop(Color::hex(0x4ECDC4), 1.0)
//!     .in_oklab()
//!     .build();
//!
//! // Register with the buffer
//! let gradient_id = gradient_buffer.add(&sunset);
//!
//! // Use in a material
//! let material = Material::new()
//!     .advanced_gradient(gradient_id)
//!     .build();
//! ```

use bytemuck::{Pod, Zeroable};
use thiserror::Error;

use super::runs::Runs;
use super::table_rows::{TableRow, TableRows};
use crate::api::Color;

// ============================================================================
// Enums
// ============================================================================

/// Gradient type determines how the interpolation parameter (t) is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[repr(u32)]
#[non_exhaustive]
pub enum GradientType {
    /// Linear gradient along a direction vector.
    ///
    /// Parameters: angle in radians (0 = left-to-right, PI/2 = top-to-bottom)
    #[default]
    Linear = 0,

    /// Radial gradient from center outward.
    ///
    /// Parameters: center (normalized 0-1), radii (x, y for elliptical)
    Radial = 1,

    /// Conic/sweep gradient around center.
    ///
    /// Parameters: center (normalized 0-1), start_angle in radians
    Conic = 2,
}

/// Tiling mode for gradients that extend beyond [0, 1].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[repr(u32)]
#[non_exhaustive]
pub enum GradientTile {
    /// Clamp to edge colors (no repeat).
    #[default]
    Clamp = 0,

    /// Repeat the gradient pattern.
    Repeat = 1,

    /// Repeat the gradient pattern, every other repeat backward (SVG
    /// `spreadMethod="reflect"`).
    Mirror = 2,
}

/// Color interpolation space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[repr(u32)]
#[non_exhaustive]
pub enum ColorSpace {
    /// Linear-light sRGB interpolation (CSS `in srgb-linear`; the default, fast).
    ///
    /// Physically correct light mixing, but perceptually too light on the
    /// black↔white axis and can produce muddy colors between complementary
    /// hues (e.g., red to green).
    #[default]
    LinearSrgb = 0,

    /// Oklab perceptual color space interpolation (CSS `in oklab`).
    ///
    /// Produces more natural-looking gradients, especially for:
    /// - Red to green (avoids brown/gray in the middle)
    /// - Blue to yellow (maintains saturation)
    /// - Any colors with different hues
    ///
    /// Costs ~20 additional ALU operations per pixel.
    Oklab = 1,

    /// Gamma-encoded sRGB interpolation (CSS `in srgb` — the browser default).
    ///
    /// Mixes the encoded channel values the way browsers interpolate CSS
    /// gradients that don't specify a color space. Use for pixel parity with
    /// verbatim CSS ports; a browser's `linear-gradient(a, b)` midpoint only
    /// matches Lumina's in this space. Alpha interpolates linearly (alpha is
    /// never gamma-encoded).
    Srgb = 2,
}

// ============================================================================
// Definition
// ============================================================================

/// One color stop of a [`GradientDefinition`].
///
/// Laid out as the GPU reads it (32 bytes): the stops of every gradient share
/// one storage table, and each gradient's record names its run.
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[repr(C)]
pub struct GradientStop {
    /// The stop's color: linear light, straight alpha.
    pub color: Color,
    /// Where the stop sits along the gradient, from 0 to 1.
    pub position: f32,
    /// Exponent applied to the local `t` of the span ending at this stop:
    /// 1 is linear, below 1 eases in, above 1 eases out. A first stop's
    /// easing is unused, since no span ends there.
    pub easing: f32,
    #[cfg_attr(feature = "serde", serde(skip))]
    _padding: [f32; 2],
}

impl GradientStop {
    /// A stop of `color` at `position`, reached from the previous stop
    /// through `t^easing`.
    ///
    /// The position is clamped to 0–1, and the easing to at least 0.01, where
    /// `t^easing` is still a curve rather than a step.
    pub fn new(color: Color, position: f32, easing: f32) -> Self {
        Self {
            color,
            position: position.clamp(0.0, 1.0),
            easing: easing.max(0.01),
            _padding: [0.0; 2],
        }
    }
}

/// A gradient ready to draw: how `t` runs across the box, the space its
/// stops mix in, and the stops.
///
/// Build one with [`Gradient`], then register it with a [`GradientBuffer`] or
/// set it on a style with [`Style::inline_gradient`](crate::Style::inline_gradient).
/// Any number of stops draws: none is transparent, one is a solid fill.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct GradientDefinition {
    /// How the gradient's `t` is computed across the box.
    pub gradient_type: GradientType,
    /// What the gradient does beyond its stops.
    pub tile_mode: GradientTile,
    /// The space the stops are mixed in.
    pub color_space: ColorSpace,
    /// Type-specific parameters (first set):
    ///
    /// - **Linear:** [angle, period_px, phase_px, 0]
    /// - **Radial:** [center_x, center_y, radius_x, radius_y]
    /// - **Conic:** [center_x, center_y, start_angle, 0]
    pub params0: [f32; 4],
    /// Type-specific parameters (second set):
    ///
    /// - **Linear:** unused
    /// - **Radial:** [focal_x, focal_y, 0, 0] for spotlight effects
    /// - **Conic:** unused
    pub params1: [f32; 4],
    /// The color stops, in order of position.
    pub stops: Vec<GradientStop>,
}

impl GradientDefinition {
    /// A copy of this gradient's geometry with every stop set to one flat
    /// color — the gradient a solid fill "already is", so an animation from a
    /// flat background into a gradient has something to blend from.
    pub fn flattened_to(&self, color: Color) -> Self {
        let mut def = self.clone();
        for stop in &mut def.stops {
            stop.color = color;
        }
        def
    }

    /// Interpolates toward `to` at `t`.
    ///
    /// Two gradients blend stop-wise only when they agree on shape — type,
    /// tile mode, color space, and stop count. Anything else has no meaningful
    /// per-stop correspondence (a 3-stop linear does not morph into a 5-stop
    /// radial), so those swap discretely at the midpoint, matching how
    /// `lerp_filter_chain` treats mismatched chains.
    pub fn lerp(&self, to: &Self, t: f32) -> Self {
        let same_shape = self.gradient_type == to.gradient_type
            && self.tile_mode == to.tile_mode
            && self.color_space == to.color_space
            && self.stops.len() == to.stops.len();
        if !same_shape {
            return if t < 0.5 { self.clone() } else { to.clone() };
        }
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let lerp4 =
            |a: [f32; 4], b: [f32; 4]| -> [f32; 4] { std::array::from_fn(|i| mix(a[i], b[i])) };
        let stops = self
            .stops
            .iter()
            .zip(&to.stops)
            .map(|(a, b)| {
                let [ar, ag, ab, aa] = a.color.to_linear_rgba();
                let [br, bg, bb, ba] = b.color.to_linear_rgba();
                GradientStop {
                    color: Color::linear(mix(ar, br), mix(ag, bg), mix(ab, bb), mix(aa, ba)),
                    position: mix(a.position, b.position),
                    easing: mix(a.easing, b.easing),
                    _padding: [0.0; 2],
                }
            })
            .collect();
        Self {
            params0: lerp4(self.params0, to.params0),
            params1: lerp4(self.params1, to.params1),
            stops,
            ..*self
        }
    }
}

/// A gradient as the GPU reads it (64 bytes): its parameters, and the run of
/// the stop table that holds its stops. Mirrors `GradientRecord` in
/// `sdf.wgsl`.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct GradientRecord {
    params0: [f32; 4],
    params1: [f32; 4],
    gradient_type: u32,
    tile_mode: u32,
    color_space: u32,
    first_stop: u32,
    stop_count: u32,
    _padding: [u32; 3],
}

// ============================================================================
// Gradient Builder
// ============================================================================

/// Builder for creating gradient definitions.
///
/// # Examples
///
/// ## Linear Gradient
///
/// ```ignore
/// let horizontal = Gradient::linear(0.0)
///     .stop(Color::RED, 0.0)
///     .stop(Color::BLUE, 1.0)
///     .build();
///
/// let diagonal = Gradient::linear(45.0)
///     .stop(Color::hex(0xFF6B6B), 0.0)
///     .stop(Color::hex(0xFFE66D), 0.5)
///     .stop(Color::hex(0x4ECDC4), 1.0)
///     .in_oklab()
///     .build();
/// ```
///
/// ## Radial Gradient
///
/// ```ignore
/// let spotlight = Gradient::radial()
///     .center(0.5, 0.5)
///     .radius(0.5, 0.5)
///     .stop(Color::WHITE, 0.0)
///     .stop(Color::TRANSPARENT, 1.0)
///     .build();
///
/// let elliptical = Gradient::radial()
///     .center(0.3, 0.3)
///     .radius(0.8, 0.4)
///     .stop(Color::YELLOW, 0.0)
///     .stop(Color::ORANGE, 0.5)
///     .stop(Color::RED, 1.0)
///     .build();
/// ```
///
/// ## Conic Gradient
///
/// ```ignore
/// let color_wheel = Gradient::conic()
///     .center(0.5, 0.5)
///     .stop(Color::RED, 0.0)
///     .stop(Color::YELLOW, 0.166)
///     .stop(Color::GREEN, 0.333)
///     .stop(Color::CYAN, 0.5)
///     .stop(Color::BLUE, 0.666)
///     .stop(Color::MAGENTA, 0.833)
///     .stop(Color::RED, 1.0)
///     .build();
/// ```
#[derive(Debug, Clone)]
pub struct Gradient {
    gradient_type: GradientType,
    tile_mode: GradientTile,
    color_space: ColorSpace,
    stops: Vec<GradientStop>,
    // Type-specific parameters
    angle: f32,
    center: [f32; 2],
    radius: [f32; 2],
    focal: Option<[f32; 2]>,
    start_angle: f32,
    period_px: f32,
    phase_px: f32,
}

impl Default for Gradient {
    fn default() -> Self {
        Self {
            gradient_type: GradientType::Linear,
            tile_mode: GradientTile::Clamp,
            color_space: ColorSpace::LinearSrgb,
            stops: Vec::new(),
            angle: 0.0,
            center: [0.5, 0.5],
            radius: [0.5, 0.5],
            focal: None,
            start_angle: 0.0,
            period_px: 0.0,
            phase_px: 0.0,
        }
    }
}

impl Gradient {
    // =========================================================================
    // Constructors
    // =========================================================================

    /// Creates a linear gradient with the given angle in degrees.
    ///
    /// - 0 degrees: left to right
    /// - 90 degrees: top to bottom
    /// - 180 degrees: right to left
    /// - 270 degrees: bottom to top
    ///
    /// # Example
    ///
    /// ```ignore
    /// let sunset = Gradient::linear(90.0)
    ///     .stop(Color::hex(0xFF7E5F), 0.0)
    ///     .stop(Color::hex(0xFEB47B), 1.0)
    ///     .build();
    /// ```
    pub fn linear(angle_degrees: f32) -> Self {
        Self {
            gradient_type: GradientType::Linear,
            angle: angle_degrees.to_radians(),
            ..Self::default()
        }
    }

    /// Creates a radial gradient with default center (0.5, 0.5) and radius (0.5, 0.5).
    ///
    /// Use `.center()` and `.radius()` to customize the shape.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let vignette = Gradient::radial()
    ///     .stop(Color::TRANSPARENT, 0.0)
    ///     .stop(Color::BLACK.with_alpha(0.8), 1.0)
    ///     .build();
    /// ```
    pub fn radial() -> Self {
        Self {
            gradient_type: GradientType::Radial,
            center: [0.5, 0.5],
            radius: [0.5, 0.5],
            focal: None,
            ..Self::default()
        }
    }

    /// Creates a conic/sweep gradient with default center (0.5, 0.5).
    ///
    /// The gradient sweeps around the center point. Use `.start_angle()`
    /// to rotate the starting position.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let gauge = Gradient::conic()
    ///     .start_angle(-90.0)  // Start from top
    ///     .stop(Color::GREEN, 0.0)
    ///     .stop(Color::YELLOW, 0.5)
    ///     .stop(Color::RED, 1.0)
    ///     .build();
    /// ```
    pub fn conic() -> Self {
        Self {
            gradient_type: GradientType::Conic,
            center: [0.5, 0.5],
            ..Self::default()
        }
    }

    // =========================================================================
    // Stop Management
    // =========================================================================

    /// Adds a color stop at the given position (0.0 - 1.0).
    ///
    /// Stops are automatically sorted by position when building. If you add
    /// stops out of order, they will be reordered.
    pub fn stop(mut self, color: Color, position: f32) -> Self {
        self.stops.push(GradientStop::new(color, position, 1.0));
        self
    }

    /// Adds a color stop with custom easing to this stop.
    ///
    /// The easing controls the interpolation curve *to* this stop from
    /// the previous stop. It uses a power function: `t^easing`.
    ///
    /// - `easing < 1.0`: ease-in (slow start, fast end)
    /// - `easing = 1.0`: linear (default)
    /// - `easing > 1.0`: ease-out (fast start, slow end)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Ease into the middle color, ease out of it
    /// Gradient::linear(0.0)
    ///     .stop(Color::RED, 0.0)
    ///     .stop_eased(Color::WHITE, 0.5, 0.5)  // Ease-in
    ///     .stop_eased(Color::BLUE, 1.0, 2.0)   // Ease-out
    ///     .build();
    /// ```
    pub fn stop_eased(mut self, color: Color, position: f32, easing: f32) -> Self {
        self.stops.push(GradientStop::new(color, position, easing));
        self
    }

    // =========================================================================
    // Configuration
    // =========================================================================

    /// Sets the gradient center (normalized 0-1).
    ///
    /// Used by radial and conic gradients.
    /// - (0, 0) = top-left
    /// - (0.5, 0.5) = center (default)
    /// - (1, 1) = bottom-right
    pub fn center(mut self, x: f32, y: f32) -> Self {
        self.center = [x, y];
        self
    }

    /// Sets the radial gradient radii (normalized).
    ///
    /// Values are relative to the quad size:
    /// - (0.5, 0.5) = circular gradient reaching edges (default)
    /// - (1.0, 0.5) = ellipse twice as wide as tall
    /// - (0.25, 0.25) = small circle in center
    pub fn radius(mut self, x: f32, y: f32) -> Self {
        self.radius = [x, y];
        self
    }

    /// Sets the focal point for radial gradients.
    ///
    /// The focal point creates an off-center spotlight effect. When different
    /// from center, the gradient appears to emanate from the focal point
    /// while still being bounded by the radii around the center.
    ///
    /// Default: same as center (uniform radial gradient).
    pub fn focal(mut self, x: f32, y: f32) -> Self {
        self.focal = Some([x, y]);
        self
    }

    /// Sets the conic gradient start angle in degrees.
    ///
    /// - 0 degrees: start from right (3 o'clock)
    /// - 90 degrees: start from bottom (6 o'clock)
    /// - -90 degrees: start from top (12 o'clock)
    pub fn start_angle(mut self, degrees: f32) -> Self {
        self.start_angle = degrees.to_radians();
        self
    }

    /// Sets the pattern period in logical pixels along the gradient axis.
    ///
    /// The stops' `0.0..=1.0` positions span one period instead of the box's
    /// projection, so the pattern keeps its pixel size on any box — the tile
    /// mode decides what happens beyond the first period. `0.0` (the
    /// default) spans the box, today's behavior.
    ///
    /// Geometry by gradient type:
    /// - **Linear:** distance along the gradient line from its starting corner.
    /// - **Radial:** distance outward from the center (true circular rings of
    ///   `period` logical pixels when `focal` equals `center`, or scaled along
    ///   the focal ellipse's mean radius when `focal` is offset).
    /// - **Conic:** arc length along the inscribed circle (`π · min(width, height)`),
    ///   keeping contours straight rays from the center at a DPI-invariant
    ///   logical-pixel rim width.
    ///
    /// Logical pixels: on a 2x display one period covers `2 * period` device
    /// pixels, consistent with every other style unit.
    ///
    /// Periods that give a visible band less than ~2 logical pixels render
    /// but shimmer under motion (stop edges are not yet antialiased); treat
    /// that as the supported floor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 4px gray / 4px white pinstripes, on any box, forever
    /// Gradient::linear(90.0)
    ///     .stop(gray, 0.0)
    ///     .stop(gray, 0.5)
    ///     .stop(white, 0.5)
    ///     .stop(white, 1.0)
    ///     .repeating()
    ///     .period_px(8.0)
    ///     .build();
    /// ```
    pub fn period_px(mut self, period: f32) -> Self {
        self.period_px = period.max(0.0);
        self
    }

    /// Shifts the pattern along its axis, in logical pixels.
    ///
    /// Only meaningful with a nonzero [`period_px`](Self::period_px); animate
    /// this for marquee, expanding-ring, or spinning-wedge motion without
    /// rebuilding stop lists. Positive values shift along increasing `t`
    /// (gradient direction for linear, outward from center for radial,
    /// clockwise along the inscribed rim for conic).
    pub fn phase_px(mut self, phase: f32) -> Self {
        self.phase_px = phase;
        self
    }

    // =========================================================================
    // Color Space
    // =========================================================================

    /// Interpolates in Oklab perceptual color space (CSS `in oklab`).
    ///
    /// Oklab produces more natural-looking gradients, especially for:
    /// - Red to green (avoids brown/gray in the middle)
    /// - Blue to yellow (maintains saturation)
    /// - Any colors with different hues
    ///
    /// This adds ~20 ALU operations per pixel but produces significantly
    /// better results for multi-hue gradients.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Red-to-green with Oklab goes through yellow, not brown
    /// Gradient::linear(0.0)
    ///     .stop(Color::RED, 0.0)
    ///     .stop(Color::GREEN, 1.0)
    ///     .in_oklab()
    ///     .build();
    /// ```
    pub fn in_oklab(mut self) -> Self {
        self.color_space = ColorSpace::Oklab;
        self
    }

    /// Interpolates in linear-light sRGB (CSS `in srgb-linear`; the default).
    ///
    /// Physically correct light mixing — fast, but can produce muddy or
    /// desaturated colors between complementary hues.
    pub fn in_srgb_linear(mut self) -> Self {
        self.color_space = ColorSpace::LinearSrgb;
        self
    }

    /// Interpolates on gamma-encoded values (CSS `in srgb` — the browser
    /// default for gradients that don't specify a color space).
    ///
    /// Use this for pixel parity when porting CSS verbatim: a browser's
    /// `linear-gradient(black, white)` midpoint is encoded 128, which only
    /// this space reproduces.
    pub fn in_srgb(mut self) -> Self {
        self.color_space = ColorSpace::Srgb;
        self
    }

    // =========================================================================
    // Tile Mode
    // =========================================================================

    /// Makes the gradient pattern repeat to fill the space.
    ///
    /// This matches CSS `repeating-linear-gradient` semantics: define a short
    /// pattern using stops, and it automatically repeats to fill the element.
    ///
    /// # How it works
    ///
    /// The pattern length is determined by your last stop position. For example,
    /// if your last stop is at 0.2 (20%), the pattern repeats 5 times.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Creates 5 dark→light stripes
    /// Gradient::linear(0.0)
    ///     .stop(Color::linear_rgb(0.1, 0.1, 0.3), 0.0)
    ///     .stop(Color::linear_rgb(0.9, 0.9, 1.0), 0.2)  // 20% pattern
    ///     .repeating()  // Repeats 5 times (100% / 20% = 5)
    ///     .build();
    ///
    /// // Creates 10 thin stripes
    /// Gradient::linear(45.0)
    ///     .stop(Color::BLACK, 0.0)
    ///     .stop(Color::WHITE, 0.1)  // 10% pattern = 10 repeats
    ///     .repeating()
    ///     .build();
    /// ```
    pub fn repeating(mut self) -> Self {
        self.tile_mode = GradientTile::Repeat;
        self
    }

    /// Makes the gradient mirror/reflect at boundaries (ping-pong).
    ///
    /// Like `repeating()`, but alternating cycles go backward, creating
    /// seamless transitions without hard edges.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Smooth red↔blue waves (no hard edges)
    /// Gradient::linear(0.0)
    ///     .stop(Color::RED, 0.0)
    ///     .stop(Color::BLUE, 0.25)  // 25% pattern
    ///     .mirrored()  // Creates: red→blue→blue→red→red→blue...
    ///     .build();
    /// ```
    pub fn mirrored(mut self) -> Self {
        self.tile_mode = GradientTile::Mirror;
        self
    }

    /// Clamps the gradient to edge colors (default).
    ///
    /// Values outside [0, 1] use the nearest edge color.
    pub fn clamped(mut self) -> Self {
        self.tile_mode = GradientTile::Clamp;
        self
    }

    // =========================================================================
    // Build
    // =========================================================================

    /// Builds the gradient definition.
    ///
    /// Stops are sorted by position. The first stop's easing is ignored
    /// (there's no previous stop to interpolate from). Any number of stops
    /// draws: none is transparent, one is a solid fill.
    pub fn build(self) -> GradientDefinition {
        let mut stops = self.stops;
        stops.sort_by(|a, b| {
            a.position
                .partial_cmp(&b.position)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let (params0, params1) = match self.gradient_type {
            GradientType::Linear => ([self.angle, self.period_px, self.phase_px, 0.0], [0.0; 4]),
            GradientType::Radial => {
                let focal = self.focal.unwrap_or(self.center);
                (
                    [
                        self.center[0],
                        self.center[1],
                        self.radius[0],
                        self.radius[1],
                    ],
                    [focal[0], focal[1], self.period_px, self.phase_px],
                )
            }
            GradientType::Conic => (
                [self.center[0], self.center[1], self.start_angle, 0.0],
                [0.0, 0.0, self.period_px, self.phase_px],
            ),
        };

        GradientDefinition {
            gradient_type: self.gradient_type,
            tile_mode: self.tile_mode,
            color_space: self.color_space,
            params0,
            params1,
            stops,
        }
    }
}

// ============================================================================
// GradientBuffer
// ============================================================================

/// Error type for gradient operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum GradientError {
    /// Failed to create GPU buffer.
    #[error("Failed to create gradient buffer: {0}")]
    BufferCreation(String),

    /// A gradient table was sized past what the device binds.
    #[error(transparent)]
    OverDeviceLimit(#[from] super::OverDeviceLimit),
}

/// A gradient as the table interns it: its record with the run of stops left
/// at zero, and its stops, which the stop table lays out where it has room.
#[derive(Debug, Clone)]
struct GradientRow {
    record: GradientRecord,
    stops: std::sync::Arc<[GradientStop]>,
}

impl GradientRow {
    fn new(gradient: &GradientDefinition) -> Self {
        Self {
            record: GradientRecord {
                params0: gradient.params0,
                params1: gradient.params1,
                gradient_type: gradient.gradient_type as u32,
                tile_mode: gradient.tile_mode as u32,
                color_space: gradient.color_space as u32,
                first_stop: 0,
                stop_count: gradient.stops.len() as u32,
                _padding: [0; 3],
            },
            stops: gradient.stops.as_slice().into(),
        }
    }

    /// The key its stops are laid out under; `None` without stops.
    fn stops_key(&self) -> Option<u64> {
        (!self.stops.is_empty()).then(|| Runs::key(&self.stops))
    }
}

/// Two gradients that intern alike render alike: everything a gradient draws
/// with is in its record's bytes and its stops'.
impl TableRow for GradientRow {
    fn key(&self) -> u64 {
        use std::hash::Hasher;
        let mut hasher = crate::hash::FastHasher::default();
        hasher.write(bytemuck::bytes_of(&self.record));
        hasher.write_u64(Runs::key(&self.stops));
        hasher.finish()
    }

    fn same(&self, other: &Self) -> bool {
        bytemuck::bytes_of(&self.record) == bytemuck::bytes_of(&other.record)
            && bytemuck::cast_slice::<GradientStop, u8>(&self.stops)
                == bytemuck::cast_slice::<GradientStop, u8>(&other.stops)
    }
}

/// Manages gradient definitions on the GPU.
///
/// Similar to [`MaterialCache`](crate::MaterialCache) but for gradient definitions.
/// Each gradient is a record in one storage table and a run of stops in a
/// second; the SDF pipeline binds both in its group 1, and materials name a
/// gradient by the id [`add`](Self::add) returns.
///
/// # Lifecycle
///
/// Identical gradients share a row. A gradient a [`Quad`](crate::Quad)
/// registers as it converts lives while render calls register it or draw a
/// material that reads it, so an animated gradient frees the last frame's row
/// for this frame's. One added through [`add`](Self::add) is pinned until
/// [`unpin_all`](Self::unpin_all).
///
/// # Limit
///
/// The table holds as many gradients as one storage binding does (two
/// million in the 128 MiB lumina asks for), and the stop table as many stops
/// (four million). A new gradient past either gets [`NO_ROW`](super::NO_ROW);
/// a material reading it gets none either, and its quad is not drawn and is
/// reported.
///
/// # Example
///
/// ```ignore
/// // Create buffer
/// let mut gradients = GradientBuffer::new(&device)?;
///
/// // Add gradients
/// let sunset_id = gradients.add(
///     &Gradient::linear(45.0)
///         .stop(Color::ORANGE, 0.0)
///         .stop(Color::PURPLE, 1.0)
///         .build()
/// );
///
/// let rainbow_id = gradients.add(
///     &Gradient::linear(0.0)
///         .stop(Color::RED, 0.0)
///         .stop(Color::YELLOW, 0.2)
///         .stop(Color::GREEN, 0.4)
///         .stop(Color::CYAN, 0.6)
///         .stop(Color::BLUE, 0.8)
///         .stop(Color::MAGENTA, 1.0)
///         .in_oklab()
///         .build()
/// );
///
/// // Sync to GPU before rendering
/// gradients.sync(&device, &queue)?;
/// ```
pub struct GradientBuffer {
    rows: TableRows<GradientRow>,
    gpu: wgpu::Buffer,
    /// Records the GPU table holds.
    capacity: usize,
    stops: Runs<GradientStop>,
}

impl GradientBuffer {
    /// Initial capacity (32 gradient records).
    const INITIAL_CAPACITY: usize = 32;

    /// Initial capacity of the stop table: two stops for each initial record.
    const INITIAL_STOP_CAPACITY: usize = 2 * Self::INITIAL_CAPACITY;

    /// Creates a new gradient buffer.
    ///
    /// The buffer starts with a single "empty" gradient at index 0. When
    /// `material.gradient_id == 0`, the shader falls back to simple 2-color
    /// gradient behavior.
    ///
    /// # Errors
    /// [`GradientError::OverDeviceLimit`] only for a table the device cannot
    /// bind; its rows are cut to what it binds first.
    pub fn new(device: &wgpu::Device) -> Result<Self, GradientError> {
        let max_rows = super::allocate::table_rows::<GradientRecord>(device);
        let capacity = Self::INITIAL_CAPACITY.min(max_rows);
        let empty = GradientRow {
            record: GradientRecord::zeroed(),
            stops: std::sync::Arc::new([]),
        };
        Ok(Self {
            rows: TableRows::new(empty, max_rows),
            gpu: Self::create_table(device, capacity)?,
            capacity,
            stops: Runs::new(
                device,
                "Gradient Stop Storage Buffer",
                Self::INITIAL_STOP_CAPACITY,
            )?,
        })
    }

    fn create_table(device: &wgpu::Device, rows: usize) -> Result<wgpu::Buffer, GradientError> {
        Ok(super::allocate::table_buffer::<GradientRecord>(
            device,
            "Gradient Storage Buffer",
            rows,
        )?)
    }

    /// Adds a gradient, pinned, and returns its ID (1-indexed).
    ///
    /// ID 0 is reserved for "no gradient" (uses simple 2-color gradient in material).
    /// The returned ID can be used with `Material::advanced_gradient(id)`, and
    /// stays valid across frames that do not draw it.
    ///
    /// Identical definitions are interned: adding the same gradient twice
    /// returns the same ID and stores one entry. [`NO_ROW`](super::NO_ROW)
    /// when the tables are as long as the device binds.
    pub fn add(&mut self, gradient: &GradientDefinition) -> u32 {
        self.insert(gradient, true)
    }

    /// Registers a gradient for the current render call and returns its ID,
    /// as [`add`](Self::add) but unpinned: the row lives while render calls
    /// register it or draw a material that reads it.
    pub(crate) fn intern(&mut self, gradient: &GradientDefinition) -> u32 {
        self.insert(gradient, false)
    }

    /// Content hash of the live gradient (record + stops) at `id`.
    pub(crate) fn content_key(&self, id: u32) -> Option<u64> {
        self.rows.content_key(id)
    }

    fn insert(&mut self, gradient: &GradientDefinition, pin: bool) -> u32 {
        let row = GradientRow::new(gradient);
        let new = self.rows.find(&row).is_none();
        if new
            && let Some(key) = row.stops_key()
            && !self.stops.has_room(key, row.stops.len())
        {
            return super::NO_ROW;
        }
        let Some(id) = self.rows.intern(row.clone(), pin) else {
            return super::NO_ROW;
        };
        if new && let Some(key) = row.stops_key() {
            self.stops.add_user(key, row.stops.len());
        }
        id
    }

    /// Unpins every gradient added with [`add`](Self::add); each is then kept
    /// only while render calls draw a material that reads it.
    pub fn unpin_all(&mut self) {
        self.rows.unpin_all();
    }

    /// Ends a render call once it has recorded its draws: keeps the gradients
    /// `read` names (those the live materials read), and frees every unpinned
    /// one the call neither registered nor read.
    pub(crate) fn end_render_call(&mut self, read: impl IntoIterator<Item = u32>) {
        self.rows.mark_drawn(read);
        let stops = &mut self.stops;
        self.rows.end_call(|row| {
            if let Some(key) = row.stops_key() {
                stops.remove_user(key);
            }
        });
    }

    /// Syncs gradient data to the GPU.
    ///
    /// Call this before rendering if gradients have been added or modified.
    /// Does nothing if the buffer is already up-to-date.
    ///
    /// # Returns
    /// - `SyncResult::NoChanges` if buffer was already up-to-date
    /// - `SyncResult::Updated` if data was uploaded in place
    /// - `SyncResult::Reallocated` if either table was recreated (bind groups must be rebuilt)
    ///
    /// # Errors
    /// [`GradientError::OverDeviceLimit`] only if a table grew past what the
    /// device binds, which interning never lets it.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<super::SyncResult, GradientError> {
        let relaid = self.stops.is_stale();
        let mut reallocated = relaid
            && self.stops.lay_out(
                device,
                queue,
                self.rows
                    .live_rows()
                    .filter_map(|(_, row)| Some((row.stops_key()?, &row.stops[..]))),
            )?;
        let written = self.rows.take_written();
        let len = self.rows.rows().len();
        // A layout moves runs: every record's first stop is uploaded again.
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
        let stops = &self.stops;
        let staged: Vec<GradientRecord> = self.rows.rows()[range.clone()]
            .iter()
            .map(|row| GradientRecord {
                first_stop: row.stops_key().map_or(0, |key| stops.offset(key)),
                ..row.record
            })
            .collect();
        let at = (range.start * std::mem::size_of::<GradientRecord>()) as wgpu::BufferAddress;
        queue.write_buffer(&self.gpu, at, bytemuck::cast_slice(&staged));
        Ok(if reallocated {
            super::SyncResult::Reallocated
        } else {
            super::SyncResult::Updated
        })
    }

    /// The GPU table of gradient records, indexed by gradient id.
    ///
    /// Bind it with [`stops_gpu_buffer`](Self::stops_gpu_buffer) through
    /// `SdfPipeline::create_materials_gradients_bind_group`.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu
    }

    /// The GPU table of every gradient's stops, which the records index into.
    pub fn stops_gpu_buffer(&self) -> &wgpu::Buffer {
        self.stops.gpu_buffer()
    }

    /// Returns the number of live gradients, the empty one at index 0 included.
    pub fn len(&self) -> usize {
        self.rows.live()
    }

    /// Returns true if no user gradients are live.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // Test color constants
    const RED: Color = Color::linear_rgb(1.0, 0.0, 0.0);
    const GREEN: Color = Color::linear_rgb(0.0, 1.0, 0.0);
    const BLUE: Color = Color::linear_rgb(0.0, 0.0, 1.0);

    /// Interning keys on the definition's bytes, so equal gradients must key
    /// equal (or the table holds a row per repeat) and differing ones must
    /// not (or two gradients would share one entry and render as each other).
    #[test]
    fn gradient_keys_distinguish_definitions() {
        let a = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 1.0).build();
        let same = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(GradientRow::new(&a).key(), GradientRow::new(&same).key());

        let angle = Gradient::linear(90.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();
        assert_ne!(GradientRow::new(&a).key(), GradientRow::new(&angle).key());

        let color = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(GREEN, 1.0)
            .build();
        assert_ne!(GradientRow::new(&a).key(), GradientRow::new(&color).key());

        let position = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 0.5).build();
        assert_ne!(
            GradientRow::new(&a).key(),
            GradientRow::new(&position).key()
        );

        let conic = Gradient::conic().stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_ne!(GradientRow::new(&a).key(), GradientRow::new(&conic).key());
    }

    /// `GradientRecord` in `sdf.wgsl`: two vec4s, then five u32s padded to a
    /// 16-byte row. The array stride is the size, 64.
    #[test]
    fn gradient_record_matches_its_wgsl_layout() {
        use std::mem::offset_of;
        assert_eq!(offset_of!(GradientRecord, params0), 0);
        assert_eq!(offset_of!(GradientRecord, params1), 16);
        assert_eq!(offset_of!(GradientRecord, gradient_type), 32);
        assert_eq!(offset_of!(GradientRecord, tile_mode), 36);
        assert_eq!(offset_of!(GradientRecord, color_space), 40);
        assert_eq!(offset_of!(GradientRecord, first_stop), 44);
        assert_eq!(offset_of!(GradientRecord, stop_count), 48);
        assert_eq!(std::mem::size_of::<GradientRecord>(), 64);
    }

    /// `GradientStop` in `sdf.wgsl`: a vec4 color, then position and easing
    /// padded to a 16-byte row. The array stride is the size, 32.
    #[test]
    fn gradient_stop_matches_its_wgsl_layout() {
        use std::mem::offset_of;
        assert_eq!(offset_of!(GradientStop, color), 0);
        assert_eq!(offset_of!(GradientStop, position), 16);
        assert_eq!(offset_of!(GradientStop, easing), 20);
        assert_eq!(std::mem::size_of::<GradientStop>(), 32);
    }

    #[test]
    fn test_gradient_stop_sorting() {
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.8)
            .stop(BLUE, 0.2)
            .stop(Color::WHITE, 0.5)
            .build();

        let positions: Vec<f32> = grad.stops.iter().map(|s| s.position).collect();
        assert_eq!(positions, [0.2, 0.5, 0.8]);
        assert_eq!(grad.stops[0].color, BLUE);
    }

    #[test]
    fn test_gradient_types() {
        let linear = Gradient::linear(45.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();
        assert_eq!(linear.gradient_type, GradientType::Linear);

        let radial = Gradient::radial().stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(radial.gradient_type, GradientType::Radial);

        let conic = Gradient::conic().stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(conic.gradient_type, GradientType::Conic);
    }

    #[test]
    fn test_gradient_tile_modes() {
        let clamped = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .clamped()
            .build();
        assert_eq!(clamped.tile_mode, GradientTile::Clamp);

        let repeating = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .repeating()
            .build();
        assert_eq!(repeating.tile_mode, GradientTile::Repeat);

        let mirrored = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .mirrored()
            .build();
        assert_eq!(mirrored.tile_mode, GradientTile::Mirror);
    }

    #[test]
    fn test_gradient_color_spaces() {
        let linear = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .in_srgb_linear()
            .build();
        assert_eq!(linear.color_space, ColorSpace::LinearSrgb);

        let oklab = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .in_oklab()
            .build();
        assert_eq!(oklab.color_space, ColorSpace::Oklab);

        let srgb = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .in_srgb()
            .build();
        assert_eq!(srgb.color_space, ColorSpace::Srgb);

        // The default space is linear-light sRGB.
        let default = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(default.color_space, ColorSpace::LinearSrgb);
    }

    #[test]
    fn colorspace_discriminants_are_shader_abi() {
        // These values are read by name (COLORSPACE_*) in sdf.wgsl —
        // append-only, never reorder.
        assert_eq!(ColorSpace::LinearSrgb as u32, 0);
        assert_eq!(ColorSpace::Oklab as u32, 1);
        assert_eq!(ColorSpace::Srgb as u32, 2);
    }

    #[test]
    fn test_gradient_stop_count() {
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(GREEN, 0.33)
            .stop(BLUE, 0.66)
            .stop(Color::WHITE, 1.0)
            .build();
        assert_eq!(grad.stops.len(), 4);
    }

    #[test]
    fn test_linear_gradient_params() {
        let grad = Gradient::linear(45.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();

        // Angle should be in radians
        let expected_angle = 45.0_f32.to_radians();
        assert!((grad.params0[0] - expected_angle).abs() < 0.001);
    }

    #[test]
    fn linear_gradient_defaults_to_box_normalized() {
        // period_px = 0 is the shader's "box-normalized" flag; the default
        // build must be bit-identical to pre-period gradients.
        let grad = Gradient::linear(45.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();

        assert_eq!(grad.params0[1], 0.0); // period_px
        assert_eq!(grad.params0[2], 0.0); // phase_px
        assert_eq!(grad.params0[3], 0.0);
    }

    #[test]
    fn period_and_phase_pack_into_linear_params() {
        let grad = Gradient::linear(90.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .repeating()
            .period_px(8.0)
            .phase_px(4.0)
            .build();

        assert_eq!(grad.params0[1], 8.0);
        assert_eq!(grad.params0[2], 4.0);
        // Angle is untouched by the new slots.
        assert!((grad.params0[0] - 90.0_f32.to_radians()).abs() < 0.001);
    }

    #[test]
    fn negative_period_clamps_to_zero() {
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .period_px(-3.0)
            .build();

        assert_eq!(grad.params0[1], 0.0);
    }

    #[test]
    fn negative_phase_is_preserved() {
        // Phase is a signed shift along the axis; negative slides backward.
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .period_px(8.0)
            .phase_px(-4.0)
            .build();

        assert_eq!(grad.params0[2], -4.0);
    }

    #[test]
    fn period_and_phase_pack_into_radial_params() {
        let grad = Gradient::radial()
            .center(0.5, 0.5)
            .focal(0.4, 0.6)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .repeating()
            .period_px(16.0)
            .phase_px(4.0)
            .build();

        assert_eq!(grad.params1, [0.4, 0.6, 16.0, 4.0]);
    }

    #[test]
    fn period_and_phase_pack_into_conic_params() {
        let grad = Gradient::conic()
            .center(0.5, 0.5)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .repeating()
            .period_px(24.0)
            .phase_px(-6.0)
            .build();

        assert_eq!(grad.params1, [0.0, 0.0, 24.0, -6.0]);
    }

    #[test]
    fn test_radial_gradient_params() {
        let grad = Gradient::radial()
            .center(0.3, 0.7)
            .radius(0.4, 0.6)
            .focal(0.35, 0.65)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();

        assert_eq!(grad.params0, [0.3, 0.7, 0.4, 0.6]); // center, radius
        assert!((grad.params1[0] - 0.35).abs() < 0.001); // focal x
        assert!((grad.params1[1] - 0.65).abs() < 0.001); // focal y
    }

    #[test]
    fn test_conic_gradient_params() {
        let grad = Gradient::conic()
            .center(0.25, 0.75)
            .start_angle(-90.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();

        assert_eq!(grad.params0[0], 0.25); // center x
        assert_eq!(grad.params0[1], 0.75); // center y
        let expected_angle = (-90.0_f32).to_radians();
        assert!((grad.params0[2] - expected_angle).abs() < 0.001);
    }

    /// The stop count has no cap: the stop table grows to hold any gradient,
    /// and the shader draws none as transparent and one as a solid.
    #[test]
    fn any_number_of_stops_builds() {
        assert!(Gradient::linear(0.0).build().stops.is_empty());
        assert_eq!(Gradient::linear(0.0).stop(RED, 0.0).build().stops.len(), 1);

        let many = (0..100)
            .fold(Gradient::linear(0.0), |g, i| g.stop(RED, i as f32 / 99.0))
            .build();
        assert_eq!(many.stops.len(), 100);
        assert_eq!(many.stops[99].position, 1.0);
    }

    #[test]
    fn test_stop_easing() {
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop_eased(Color::WHITE, 0.5, 0.5) // Ease-in
            .stop_eased(BLUE, 1.0, 2.0) // Ease-out
            .build();

        let easing: Vec<f32> = grad.stops.iter().map(|s| s.easing).collect();
        assert_eq!(easing, [1.0, 0.5, 2.0]);
    }

    #[test]
    fn lerp_blends_stops_when_shapes_match() {
        let from = Gradient::linear(90.0)
            .stop(Color::srgba(0.0, 0.0, 0.0, 1.0), 0.0)
            .stop(Color::srgba(0.0, 0.0, 0.0, 1.0), 1.0)
            .build();
        let to = Gradient::linear(90.0)
            .stop(Color::srgba(1.0, 1.0, 1.0, 1.0), 0.0)
            .stop(Color::srgba(1.0, 1.0, 1.0, 1.0), 1.0)
            .build();

        let mid = from.lerp(&to, 0.5);
        assert_eq!(mid.stops.len(), 2);
        for stop in &mid.stops {
            assert!((stop.color.linear_r() - 0.5).abs() < 1e-6);
        }
        assert_eq!(mid.gradient_type, from.gradient_type);
    }

    #[test]
    fn lerp_endpoints_are_exact() {
        let from = Gradient::linear(0.0)
            .stop(Color::RED, 0.0)
            .stop(Color::BLUE, 1.0)
            .build();
        let to = Gradient::linear(0.0)
            .stop(Color::GREEN, 0.0)
            .stop(Color::WHITE, 1.0)
            .build();

        assert_eq!(from.lerp(&to, 0.0), from);
        assert_eq!(from.lerp(&to, 1.0), to);
    }

    #[test]
    fn lerp_swaps_at_midpoint_when_stop_counts_differ() {
        let two = Gradient::linear(0.0)
            .stop(Color::RED, 0.0)
            .stop(Color::BLUE, 1.0)
            .build();
        let three = Gradient::linear(0.0)
            .stop(Color::RED, 0.0)
            .stop(Color::WHITE, 0.5)
            .stop(Color::BLUE, 1.0)
            .build();

        assert_eq!(two.lerp(&three, 0.49), two);
        assert_eq!(two.lerp(&three, 0.51), three);
    }

    #[test]
    fn lerp_swaps_at_midpoint_across_gradient_types() {
        let linear = Gradient::linear(0.0)
            .stop(Color::RED, 0.0)
            .stop(Color::BLUE, 1.0)
            .build();
        let radial = Gradient::radial()
            .stop(Color::RED, 0.0)
            .stop(Color::BLUE, 1.0)
            .build();

        assert_eq!(linear.lerp(&radial, 0.49), linear);
        assert_eq!(linear.lerp(&radial, 0.51), radial);
    }

    #[test]
    fn flattened_to_makes_every_stop_the_same_color() {
        let shaped = Gradient::linear(90.0)
            .stop(Color::RED, 0.0)
            .stop(Color::WHITE, 0.4)
            .stop(Color::BLUE, 1.0)
            .build();

        let flat = shaped.flattened_to(Color::GREEN);
        assert_eq!(flat.params0, shaped.params0);
        assert_eq!(flat.stops.len(), shaped.stops.len());
        for (flat, shaped) in flat.stops.iter().zip(&shaped.stops) {
            assert_eq!(flat.color, Color::GREEN);
            assert_eq!(flat.position, shaped.position);
        }
    }

    #[test]
    fn flattening_then_lerping_reaches_the_target_gradient() {
        let target = Gradient::linear(90.0)
            .stop(Color::RED, 0.0)
            .stop(Color::BLUE, 1.0)
            .build();

        let blended = target.flattened_to(Color::WHITE).lerp(&target, 1.0);
        assert_eq!(blended, target);
    }

    fn buffer_on(config: crate::HeadlessConfig) -> (crate::HeadlessContext, GradientBuffer) {
        let ctx = pollster::block_on(crate::HeadlessContext::new(config.software()))
            .expect("software GPU for gradient table tests");
        let gradients = GradientBuffer::new(ctx.device()).expect("gradient tables");
        (ctx, gradients)
    }

    /// A distinct gradient per `n`: its angle `n` hundredths of a degree.
    fn angled(n: u32) -> GradientDefinition {
        Gradient::linear(n as f32 / 100.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build()
    }

    /// A gradient animated through its angle registers a new row each render
    /// call; the last call's row is freed, so the table holds one call's
    /// gradients. One a live material reads stays, and so does a pinned one.
    #[test]
    fn gradients_live_while_registered_read_or_pinned() {
        let (ctx, mut gradients) = buffer_on(crate::HeadlessConfig::new(16, 16));
        for call in 0..50 {
            gradients.intern(&angled(call));
            gradients.sync(ctx.device(), ctx.queue()).expect("sync");
            gradients.end_render_call([]);
            assert_eq!(
                gradients.len(),
                2,
                "call {call}: the empty one and the frame's"
            );
        }

        let read = gradients.intern(&angled(1000));
        let pinned = gradients.add(&angled(2000));
        for _ in 0..5 {
            gradients.end_render_call([read]);
        }
        assert_eq!(
            gradients.len(),
            3,
            "the empty one, the read one and the pinned one"
        );
        assert_eq!(gradients.intern(&angled(2000)), pinned);
        gradients.unpin_all();
        gradients.end_render_call([read]);
        gradients.end_render_call([read]);
        assert_eq!(gradients.len(), 2, "unpinned, it lives only while read");
    }

    /// Gradients with the same stops share their run, and the stop table is
    /// laid out from the live gradients when new stops arrive.
    #[test]
    fn identical_stops_share_a_run_laid_out_from_live_gradients() {
        let (ctx, mut gradients) = buffer_on(crate::HeadlessConfig::new(16, 16));
        gradients.intern(&angled(1));
        gradients.intern(&angled(2));
        gradients.sync(ctx.device(), ctx.queue()).expect("sync");
        assert_eq!(
            (gradients.stops.laid_out(), gradients.stops.total()),
            (1, 2)
        );

        gradients.end_render_call([]);
        gradients.end_render_call([]);
        let green = Gradient::linear(0.0)
            .stop(GREEN, 0.0)
            .stop(RED, 1.0)
            .build();
        gradients.intern(&green);
        gradients.sync(ctx.device(), ctx.queue()).expect("sync");
        assert_eq!(
            (gradients.stops.laid_out(), gradients.stops.total()),
            (1, 2)
        );
    }

    /// On a device whose buffers stop at 64 KiB the table holds 1024 records
    /// of 64 bytes and 2048 stops of 32: a gradient past either gets no row.
    #[test]
    fn gradients_past_what_the_device_binds_have_no_row() {
        let (ctx, mut gradients) =
            buffer_on(crate::HeadlessConfig::new(16, 16).max_buffer_size(64 * 1024));
        let held: Vec<u32> = (0..1023).map(|n| gradients.intern(&angled(n))).collect();
        assert!(held.iter().all(|&id| id != crate::backend::NO_ROW));
        assert_eq!(gradients.intern(&angled(1023)), crate::backend::NO_ROW);
        assert_eq!(gradients.intern(&angled(7)), held[7]);
        gradients
            .sync(ctx.device(), ctx.queue())
            .expect("a table the device binds");

        gradients.end_render_call([]);
        gradients.end_render_call([]);
        let stops = |n: usize, color: Color| {
            (0..n)
                .fold(Gradient::linear(0.0), |g, i| {
                    g.stop(color, i as f32 / n as f32)
                })
                .build()
        };
        assert_ne!(gradients.intern(&stops(2000, RED)), crate::backend::NO_ROW);
        assert_eq!(
            gradients.intern(&stops(100, BLUE)),
            crate::backend::NO_ROW,
            "2100 stops"
        );
        gradients
            .sync(ctx.device(), ctx.queue())
            .expect("2000 stops fit");
    }

    #[test]
    fn radial_focal_defaults_to_center_and_accepts_override() {
        let uniform = Gradient::radial()
            .center(0.3, 0.25)
            .radius(0.7, 0.6)
            .stop(Color::WHITE, 0.0)
            .stop(Color::BLACK, 1.0)
            .build();
        assert_eq!(uniform.params0, [0.3, 0.25, 0.7, 0.6]);
        assert_eq!(uniform.params1, [0.3, 0.25, 0.0, 0.0]);

        let spotlight = Gradient::radial()
            .center(0.5, 0.5)
            .radius(0.5, 0.5)
            .focal(0.3, 0.35)
            .stop(Color::WHITE, 0.0)
            .stop(Color::BLACK, 1.0)
            .build();
        assert_eq!(spotlight.params0, [0.5, 0.5, 0.5, 0.5]);
        assert_eq!(spotlight.params1, [0.3, 0.35, 0.0, 0.0]);
    }
}
