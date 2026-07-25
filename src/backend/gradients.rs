//! Advanced gradient support with multi-stop, radial, conic, and perceptual interpolation.
//!
//! This module provides GPU-accelerated gradients beyond the simple 2-color linear
//! gradients in [`QuadMaterial`](crate::QuadMaterial). Features include:
//!
//! - **Multi-stop gradients** (up to 8 color stops)
//! - **Gradient types:** Linear, radial, and conic/sweep
//! - **Tile modes:** Clamp, repeat, and mirror
//! - **Color spaces:** linear sRGB (fast), Oklab (perceptually uniform), or
//!   gamma sRGB (browser-parity)
//! - **Per-stop easing** for non-linear color transitions
//!
//! # Architecture
//!
//! Gradients are stored in a separate GPU storage buffer ([`GradientBuffer`]) at bind
//! group 4. This design:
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
//! let gradient_id = gradient_buffer.add(sunset);
//!
//! // Use in a material
//! let material = Material::new()
//!     .advanced_gradient(gradient_id)
//!     .build();
//! ```

use bytemuck::{Pod, Zeroable};
use thiserror::Error;

use crate::api::Color;

/// Maximum number of color stops per gradient.
///
/// 8 stops is sufficient for 99% of use cases. CSS gradients rarely exceed 6.
pub const MAX_GRADIENT_STOPS: usize = 8;

// ============================================================================
// Enums
// ============================================================================

/// Gradient type determines how the interpolation parameter (t) is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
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
#[repr(u32)]
pub enum GradientTile {
    /// Clamp to edge colors (no repeat).
    #[default]
    Clamp = 0,

    /// Repeat the gradient pattern.
    Repeat = 1,

    /// Mirror/reflect at boundaries.
    Mirror = 2,
}

/// Color interpolation space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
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
// GPU Data Structures
// ============================================================================

/// GPU-resident gradient definition (256 bytes, 16-byte aligned).
///
/// This struct is uploaded to a storage buffer and accessed by the fragment
/// shader. It uses vec4 packing throughout to ensure identical layout between
/// Rust and WGSL (avoiding vec2/vec3 alignment mismatches).
///
/// # Memory Layout
///
/// | Offset | Size | Field |
/// |--------|------|-------|
/// | 0 | 128 | stop_colors (8 * vec4) |
/// | 128 | 32 | stop_positions (2 * vec4, packed) |
/// | 160 | 32 | stop_easing (2 * vec4, packed) |
/// | 192 | 16 | config [type, tile, colorspace, count] |
/// | 208 | 16 | params0 (type-specific) |
/// | 224 | 16 | params1 (radial focal point) |
/// | 240 | 16 | _padding |
///
/// Total: 256 bytes
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct GradientDefinition {
    /// Stop colors: 8 stops * vec4 = 128 bytes.
    ///
    /// Colors are stored in linear sRGB with premultiplied alpha.
    pub stop_colors: [[f32; 4]; MAX_GRADIENT_STOPS],

    /// Stop positions: packed as 2 * vec4 = 32 bytes.
    ///
    /// Access pattern: `stop_positions[i / 4][i % 4]`
    pub stop_positions: [[f32; 4]; 2],

    /// Stop easing exponents: packed as 2 * vec4 = 32 bytes.
    ///
    /// Easing is applied to the local t between consecutive stops:
    /// - 1.0 = linear (default)
    /// - < 1.0 = ease-in (slow start)
    /// - > 1.0 = ease-out (slow end)
    pub stop_easing: [[f32; 4]; 2],

    /// Configuration: [gradient_type, tile_mode, color_space, stop_count].
    ///
    /// All values stored as f32 for uniform access in WGSL.
    pub config: [f32; 4],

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

    /// Padding to reach 256-byte alignment for cache efficiency.
    pub _padding: [f32; 4],
}

impl GradientDefinition {
    /// Size in bytes (256).
    pub const SIZE: usize = 256;

    /// Default empty gradient (fully transparent).
    pub const DEFAULT: Self = Self {
        stop_colors: [[0.0; 4]; MAX_GRADIENT_STOPS],
        stop_positions: [[0.0; 4]; 2],
        stop_easing: [[1.0; 4]; 2], // Linear easing by default
        config: [0.0; 4],           // Linear, Clamp, LinearSrgb, 0 stops
        params0: [0.0; 4],
        params1: [0.0; 4],
        _padding: [0.0; 4],
    };

    /// Number of color stops this definition carries.
    pub fn stop_count(&self) -> usize {
        (self.config[3] as usize).min(MAX_GRADIENT_STOPS)
    }

    /// A copy of this gradient's geometry with every stop set to one flat
    /// color — the gradient a solid fill "already is", so an animation from a
    /// flat background into a gradient has something to blend from.
    pub fn flattened_to(&self, color: Color) -> Self {
        let mut def = *self;
        let stop = [color.r, color.g, color.b, color.a];
        for slot in def.stop_colors.iter_mut().take(self.stop_count()) {
            *slot = stop;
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
        let same_shape = self.config == to.config;
        if !same_shape {
            return if t < 0.5 { *self } else { *to };
        }
        let lerp4 = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        };
        let mut def = *self;
        for i in 0..self.stop_count() {
            def.stop_colors[i] = lerp4(self.stop_colors[i], to.stop_colors[i]);
        }
        for i in 0..2 {
            def.stop_positions[i] = lerp4(self.stop_positions[i], to.stop_positions[i]);
            def.stop_easing[i] = lerp4(self.stop_easing[i], to.stop_easing[i]);
        }
        def.params0 = lerp4(self.params0, to.params0);
        def.params1 = lerp4(self.params1, to.params1);
        def
    }
}

impl Default for GradientDefinition {
    fn default() -> Self {
        Self::DEFAULT
    }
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
    stops: Vec<(Color, f32, f32)>, // (color, position, easing)
    // Type-specific parameters
    angle: f32,
    center: [f32; 2],
    radius: [f32; 2],
    focal: [f32; 2],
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
            focal: [0.5, 0.5],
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
            focal: [0.5, 0.5],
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
    ///
    /// # Panics
    ///
    /// The `build()` method will panic if more than 8 stops are added.
    pub fn stop(mut self, color: Color, position: f32) -> Self {
        self.stops.push((color, position.clamp(0.0, 1.0), 1.0));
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
        self.stops
            .push((color, position.clamp(0.0, 1.0), easing.max(0.01)));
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
        self.focal = [x, y];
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
    /// Logical pixels: on a 2x display one period covers `2 * period` device
    /// pixels, consistent with every other style unit.
    ///
    /// Periods that give a visible band less than ~2 logical pixels render
    /// but shimmer under motion (stop edges are not yet antialiased); treat
    /// that as the supported floor.
    ///
    /// Linear gradients only in v1; ignored (debug assertion) for
    /// radial/conic.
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
        debug_assert!(
            self.gradient_type == GradientType::Linear,
            "period_px only applies to linear gradients in v1"
        );
        self.period_px = period.max(0.0);
        self
    }

    /// Shifts the pattern along its axis, in logical pixels.
    ///
    /// Only meaningful with a nonzero [`period_px`](Self::period_px); animate
    /// this for marquee / barber-pole motion without rebuilding stop lists.
    ///
    /// Linear gradients only in v1; ignored (debug assertion) for
    /// radial/conic.
    pub fn phase_px(mut self, phase: f32) -> Self {
        debug_assert!(
            self.gradient_type == GradientType::Linear,
            "phase_px only applies to linear gradients in v1"
        );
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

    /// Builds the GPU-ready gradient definition.
    ///
    /// Stops are sorted by position. The first stop's easing is ignored
    /// (there's no previous stop to interpolate from).
    ///
    /// # Panics
    ///
    /// - Panics if fewer than 2 stops are defined.
    /// - Panics if more than 8 stops are defined.
    pub fn build(self) -> GradientDefinition {
        assert!(
            self.stops.len() >= 2,
            "Gradient requires at least 2 color stops, got {}",
            self.stops.len()
        );
        assert!(
            self.stops.len() <= MAX_GRADIENT_STOPS,
            "Gradient has {} stops, maximum is {}",
            self.stops.len(),
            MAX_GRADIENT_STOPS
        );

        let mut def = GradientDefinition::DEFAULT;

        // Sort stops by position
        let mut stops = self.stops;
        stops.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

        // Fill stop arrays
        for (i, (color, position, easing)) in stops.iter().enumerate() {
            def.stop_colors[i] = [color.r, color.g, color.b, color.a];

            // Pack positions into vec4s: stop_positions[i / 4][i % 4]
            let vec_idx = i / 4;
            let comp_idx = i % 4;
            def.stop_positions[vec_idx][comp_idx] = *position;
            def.stop_easing[vec_idx][comp_idx] = *easing;
        }

        // Config: [type, tile_mode, color_space, stop_count]
        def.config = [
            self.gradient_type as u32 as f32,
            self.tile_mode as u32 as f32,
            self.color_space as u32 as f32,
            stops.len() as f32,
        ];

        // Type-specific parameters
        match self.gradient_type {
            GradientType::Linear => {
                def.params0 = [self.angle, self.period_px, self.phase_px, 0.0];
            }
            GradientType::Radial => {
                def.params0 = [
                    self.center[0],
                    self.center[1],
                    self.radius[0],
                    self.radius[1],
                ];
                def.params1 = [self.focal[0], self.focal[1], 0.0, 0.0];
            }
            GradientType::Conic => {
                def.params0 = [self.center[0], self.center[1], self.start_angle, 0.0];
            }
        }

        def
    }
}

// ============================================================================
// GradientBuffer
// ============================================================================

/// Error type for gradient operations.
#[derive(Debug, Error)]
pub enum GradientError {
    /// Failed to create GPU buffer.
    #[error("Failed to create gradient buffer: {0}")]
    BufferCreation(String),
}

/// Manages gradient definitions on the GPU.
///
/// Similar to [`MaterialBuffer`](crate::MaterialBuffer) but for gradient definitions.
/// Gradients are stored in a storage buffer at bind group 4 and accessed by
/// `gradient_id` from materials.
///
/// # Example
///
/// ```ignore
/// // Create buffer
/// let mut gradients = GradientBuffer::new(&device)?;
///
/// // Add gradients
/// let sunset_id = gradients.add(
///     Gradient::linear(45.0)
///         .stop(Color::ORANGE, 0.0)
///         .stop(Color::PURPLE, 1.0)
///         .build()
/// );
///
/// let rainbow_id = gradients.add(
///     Gradient::linear(0.0)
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
    gradients: Vec<GradientDefinition>,
    /// Content hash → id, so re-adding an identical definition returns the
    /// existing entry. Styles are rebuilt every frame and hand their gradient
    /// to [`add`](GradientBuffer::add) each time; without interning, a single
    /// animated gradient quad would append a new 256-byte entry per frame and
    /// churn its material id (which embeds the gradient id) along with it.
    lookup: std::collections::HashMap<u64, u32>,
    gpu_buffer: wgpu::Buffer,
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    dirty: bool,
    capacity: usize,
}

impl GradientBuffer {
    /// Initial capacity (32 gradients = 8KB).
    const INITIAL_CAPACITY: usize = 32;

    /// Creates a new gradient buffer.
    ///
    /// The buffer starts with a single "empty" gradient at index 0. When
    /// `material.gradient_id == 0`, the shader falls back to simple 2-color
    /// gradient behavior.
    pub fn new(device: &wgpu::Device) -> Result<Self, GradientError> {
        let capacity = Self::INITIAL_CAPACITY;
        let buffer_size = (capacity * GradientDefinition::SIZE) as wgpu::BufferAddress;

        let gpu_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Gradient Storage Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Gradient Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Gradient Bind Group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: gpu_buffer.as_entire_binding(),
            }],
        });

        Ok(Self {
            gradients: vec![GradientDefinition::DEFAULT], // Index 0 = empty
            lookup: std::collections::HashMap::new(),
            gpu_buffer,
            bind_group_layout,
            bind_group,
            dirty: true,
            capacity,
        })
    }

    /// Adds a gradient and returns its ID (1-indexed).
    ///
    /// ID 0 is reserved for "no gradient" (uses simple 2-color gradient in material).
    /// The returned ID can be used with `Material::advanced_gradient(id)`.
    ///
    /// Identical definitions are interned: adding the same gradient twice
    /// returns the same ID and stores one entry.
    pub fn add(&mut self, gradient: GradientDefinition) -> u32 {
        let hash = hash_gradient(&gradient);
        if let Some(&id) = self.lookup.get(&hash) {
            return id;
        }
        let id = self.gradients.len() as u32;
        self.gradients.push(gradient);
        self.lookup.insert(hash, id);
        self.dirty = true;
        id
    }

    /// Syncs gradient data to the GPU.
    ///
    /// Call this before rendering if gradients have been added or modified.
    /// Does nothing if the buffer is already up-to-date.
    ///
    /// # Returns
    /// - `SyncResult::NoChanges` if buffer was already up-to-date
    /// - `SyncResult::Updated` if data was uploaded in place
    /// - `SyncResult::Reallocated` if the buffer was recreated (bind groups must be rebuilt)
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<super::SyncResult, GradientError> {
        if !self.dirty {
            return Ok(super::SyncResult::NoChanges);
        }

        // Grow buffer if needed
        let reallocated = if self.gradients.len() > self.capacity {
            self.grow_buffer(device);
            true
        } else {
            false
        };

        // Upload data
        let data = bytemuck::cast_slice(&self.gradients);
        queue.write_buffer(&self.gpu_buffer, 0, data);
        self.dirty = false;

        Ok(if reallocated {
            super::SyncResult::Reallocated
        } else {
            super::SyncResult::Updated
        })
    }

    /// Returns the bind group for this buffer.
    #[deprecated(note = "Use gpu_buffer() with combined bind group instead")]
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Returns the bind group layout.
    #[deprecated(note = "Use SdfPipeline::materials_gradients_bind_group_layout() instead")]
    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.bind_group_layout
    }

    /// Returns a reference to the underlying GPU buffer.
    ///
    /// Use this with `MaterialCache::gpu_buffer()` to create a combined bind group
    /// via `SdfPipeline::materials_gradients_bind_group_layout()`.
    pub fn gpu_buffer(&self) -> &wgpu::Buffer {
        &self.gpu_buffer
    }

    /// Returns the number of gradients (including the empty one at index 0).
    pub fn len(&self) -> usize {
        self.gradients.len()
    }

    /// Returns true if no user gradients have been added.
    pub fn is_empty(&self) -> bool {
        self.gradients.len() <= 1 // Only the default empty gradient
    }

    /// Clears all gradients except the default empty one at index 0.
    pub fn clear(&mut self) {
        self.gradients.truncate(1);
        self.lookup.clear();
        self.dirty = true;
    }

    fn grow_buffer(&mut self, device: &wgpu::Device) {
        self.capacity = self.capacity.max(self.gradients.len()) * 2;
        let buffer_size = (self.capacity * GradientDefinition::SIZE) as wgpu::BufferAddress;

        self.gpu_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Gradient Storage Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        self.bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Gradient Bind Group"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.gpu_buffer.as_entire_binding(),
            }],
        });
    }
}

/// Hashes a gradient's raw bytes for interning. `GradientDefinition` is `Pod`,
/// so byte equality is definition equality — two gradients that hash alike
/// render alike.
fn hash_gradient(gradient: &GradientDefinition) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytemuck::bytes_of(gradient).hash(&mut hasher);
    hasher.finish()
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

    /// Interning keys on the definition's bytes, so equal gradients must hash
    /// equal (or the buffer grows without bound) and differing ones must not
    /// (or two gradients would share one entry and render as each other).
    #[test]
    fn hash_gradient_distinguishes_definitions() {
        let a = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 1.0).build();
        let same = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(hash_gradient(&a), hash_gradient(&same));

        let angle = Gradient::linear(90.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();
        assert_ne!(hash_gradient(&a), hash_gradient(&angle));

        let color = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(GREEN, 1.0)
            .build();
        assert_ne!(hash_gradient(&a), hash_gradient(&color));

        let position = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 0.5).build();
        assert_ne!(hash_gradient(&a), hash_gradient(&position));

        let conic = Gradient::conic().stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_ne!(hash_gradient(&a), hash_gradient(&conic));
    }

    #[test]
    fn test_gradient_definition_size() {
        assert_eq!(
            std::mem::size_of::<GradientDefinition>(),
            256,
            "GradientDefinition must be exactly 256 bytes for GPU alignment"
        );
    }

    #[test]
    fn test_gradient_definition_alignment() {
        assert_eq!(
            std::mem::size_of::<GradientDefinition>() % 16,
            0,
            "GradientDefinition must be 16-byte aligned"
        );
    }

    #[test]
    fn test_gradient_stop_sorting() {
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.8)
            .stop(BLUE, 0.2)
            .stop(Color::WHITE, 0.5)
            .build();

        // Stops should be sorted by position
        assert_eq!(grad.stop_positions[0][0], 0.2); // Blue
        assert_eq!(grad.stop_positions[0][1], 0.5); // White
        assert_eq!(grad.stop_positions[0][2], 0.8); // Red
    }

    #[test]
    fn test_gradient_types() {
        let linear = Gradient::linear(45.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .build();
        assert_eq!(linear.config[0] as u32, GradientType::Linear as u32);

        let radial = Gradient::radial().stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(radial.config[0] as u32, GradientType::Radial as u32);

        let conic = Gradient::conic().stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(conic.config[0] as u32, GradientType::Conic as u32);
    }

    #[test]
    fn test_gradient_tile_modes() {
        let clamped = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .clamped()
            .build();
        assert_eq!(clamped.config[1] as u32, GradientTile::Clamp as u32);

        let repeating = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .repeating()
            .build();
        assert_eq!(repeating.config[1] as u32, GradientTile::Repeat as u32);

        let mirrored = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .mirrored()
            .build();
        assert_eq!(mirrored.config[1] as u32, GradientTile::Mirror as u32);
    }

    #[test]
    fn test_gradient_color_spaces() {
        let linear = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .in_srgb_linear()
            .build();
        assert_eq!(linear.config[2] as u32, ColorSpace::LinearSrgb as u32);

        let oklab = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .in_oklab()
            .build();
        assert_eq!(oklab.config[2] as u32, ColorSpace::Oklab as u32);

        let srgb = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop(BLUE, 1.0)
            .in_srgb()
            .build();
        assert_eq!(srgb.config[2] as u32, ColorSpace::Srgb as u32);

        // The default space is linear-light sRGB.
        let default = Gradient::linear(0.0).stop(RED, 0.0).stop(BLUE, 1.0).build();
        assert_eq!(default.config[2] as u32, ColorSpace::LinearSrgb as u32);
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
        assert_eq!(grad.config[3] as u32, 4);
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
    #[cfg(debug_assertions)]
    #[should_panic(expected = "period_px only applies to linear gradients")]
    fn period_px_on_radial_asserts() {
        let _ = Gradient::radial().period_px(8.0);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "phase_px only applies to linear gradients")]
    fn phase_px_on_conic_asserts() {
        let _ = Gradient::conic().phase_px(4.0);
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

    #[test]
    fn test_max_stops() {
        let mut grad = Gradient::linear(0.0);
        for i in 0..MAX_GRADIENT_STOPS {
            grad = grad.stop(RED, i as f32 / (MAX_GRADIENT_STOPS - 1) as f32);
        }
        let def = grad.build();
        assert_eq!(def.config[3] as usize, MAX_GRADIENT_STOPS);
    }

    #[test]
    #[should_panic(expected = "at least 2 color stops")]
    fn test_minimum_stops_panics() {
        Gradient::linear(0.0).stop(RED, 0.0).build();
    }

    #[test]
    #[should_panic(expected = "maximum is 8")]
    fn test_too_many_stops_panics() {
        let mut grad = Gradient::linear(0.0);
        for i in 0..=MAX_GRADIENT_STOPS {
            grad = grad.stop(RED, i as f32 / MAX_GRADIENT_STOPS as f32);
        }
        grad.build();
    }

    #[test]
    fn test_stop_easing() {
        let grad = Gradient::linear(0.0)
            .stop(RED, 0.0)
            .stop_eased(Color::WHITE, 0.5, 0.5) // Ease-in
            .stop_eased(BLUE, 1.0, 2.0) // Ease-out
            .build();

        assert_eq!(grad.stop_easing[0][0], 1.0); // First stop easing is default
        assert_eq!(grad.stop_easing[0][1], 0.5); // Second stop
        assert_eq!(grad.stop_easing[0][2], 2.0); // Third stop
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
        assert_eq!(mid.stop_count(), 2);
        for i in 0..2 {
            assert!((mid.stop_colors[i][0] - 0.5).abs() < 1e-6);
        }
        assert_eq!(mid.config, from.config);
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

        assert_eq!(from.lerp(&to, 0.0).stop_colors, from.stop_colors);
        assert_eq!(from.lerp(&to, 1.0).stop_colors, to.stop_colors);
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

        assert_eq!(two.lerp(&three, 0.49).stop_colors, two.stop_colors);
        assert_eq!(two.lerp(&three, 0.51).stop_colors, three.stop_colors);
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

        assert_eq!(linear.lerp(&radial, 0.49).config, linear.config);
        assert_eq!(linear.lerp(&radial, 0.51).config, radial.config);
    }

    #[test]
    fn flattened_to_makes_every_stop_the_same_color() {
        let shaped = Gradient::linear(90.0)
            .stop(Color::RED, 0.0)
            .stop(Color::WHITE, 0.4)
            .stop(Color::BLUE, 1.0)
            .build();

        let flat = shaped.flattened_to(Color::GREEN);
        assert_eq!(flat.config, shaped.config);
        assert_eq!(flat.stop_positions, shaped.stop_positions);
        let expected = [
            Color::GREEN.r,
            Color::GREEN.g,
            Color::GREEN.b,
            Color::GREEN.a,
        ];
        for i in 0..flat.stop_count() {
            assert_eq!(flat.stop_colors[i], expected);
        }
    }

    #[test]
    fn flattening_then_lerping_reaches_the_target_gradient() {
        let target = Gradient::linear(90.0)
            .stop(Color::RED, 0.0)
            .stop(Color::BLUE, 1.0)
            .build();

        let blended = target.flattened_to(Color::WHITE).lerp(&target, 1.0);
        assert_eq!(blended.stop_colors, target.stop_colors);
    }
}
