//! Shape primitives for SDF rendering.
//!
//! Shapes define the geometry of UI elements. Lumina supports optimized primitives
//! (RoundedRect, Ellipse) and general polygons for triangles, stars, callouts, etc.
//!
//! # Examples
//!
//! ```ignore
//! use lumina::{Style, Shape, TriangleDirection, Edge, CalloutConfig};
//!
//! // Dropdown indicator triangle
//! Style::new()
//!     .shape(Shape::triangle(TriangleDirection::Down))
//!     .size(12.0, 8.0);
//!
//! // Circular avatar
//! Style::new()
//!     .shape(Shape::Ellipse)
//!     .size(48.0, 48.0);
//!
//! // Tooltip callout with pointer
//! let (w, h) = (200.0, 100.0);
//! Style::new()
//!     .shape(CalloutConfig::new(Edge::Bottom).build(w, h))
//!     .size(w, h);
//!
//! // Horizontal separator line
//! Style::new()
//!     .shape(Shape::line_horizontal())
//!     .size(200.0, 1.0);
//! ```

use std::f32::consts::{FRAC_PI_2, TAU};

// ============================================================================
// Constants
// ============================================================================

/// Maximum vertices supported in a polygon shape.
///
/// 24 covers: triangles (3), quads (4), pentagons-dodecagons (5-12),
/// callouts (7), stars (up to 12-pointed), and most practical UI shapes.
pub const MAX_POLYGON_VERTICES: usize = 24;

/// Default miter-length-to-half-width limit for [`Shape::polyline`] joins.
///
/// Matches SVG 1.1, HTML Canvas 2D, and CSS `stroke-miterlimit` (`4.0`), which
/// bevels outer miter corners sharper than `2 * asin(1 / 4) ≈ 28.96°` so sharp
/// hairpins do not spike past the element bounds.
pub const POLYLINE_MITER_LIMIT: f32 = 4.0;

/// Classic 5-pointed star inner radius ratio (golden ratio based).
///
/// Use with `Shape::star(5, CLASSIC_STAR_RATIO)` for a traditional star.
pub const CLASSIC_STAR_RATIO: f32 = 0.382;

/// Minimum position along edge for callout pointer (prevents clipping at corners).
pub const CALLOUT_POSITION_MIN: f32 = 0.1;

/// Maximum position along edge for callout pointer (prevents clipping at corners).
pub const CALLOUT_POSITION_MAX: f32 = 0.9;

/// Minimum pointer width in logical pixels.
pub const CALLOUT_POINTER_WIDTH_MIN: f32 = 2.0;

/// Minimum pointer height in logical pixels.
pub const CALLOUT_POINTER_HEIGHT_MIN: f32 = 2.0;

// ============================================================================
// Error Type
// ============================================================================

/// Error type for invalid shape construction.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ShapeError {
    /// Polygon has fewer than 3 vertices.
    TooFewVertices {
        /// The number of vertices provided.
        count: usize,
    },
    /// Polygon exceeds MAX_POLYGON_VERTICES.
    TooManyVertices {
        /// The number of vertices provided.
        count: usize,
        /// The maximum allowed.
        max: usize,
    },
    /// Vertex count doesn't match radii count.
    MismatchedRadii {
        /// Number of vertices.
        vertices: usize,
        /// Number of radii.
        radii: usize,
    },
    /// Polygon vertices are collinear (zero area).
    CollinearVertices,
    /// Polygon edges intersect (self-intersecting).
    SelfIntersecting,
}

impl std::fmt::Display for ShapeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFewVertices { count } => {
                write!(f, "polygon requires at least 3 vertices, got {count}")
            }
            Self::TooManyVertices { count, max } => {
                write!(f, "polygon has {count} vertices, maximum is {max}")
            }
            Self::MismatchedRadii { vertices, radii } => {
                write!(f, "polygon has {vertices} vertices but {radii} radii")
            }
            Self::CollinearVertices => {
                write!(f, "polygon vertices are collinear (zero area)")
            }
            Self::SelfIntersecting => {
                write!(f, "polygon edges intersect (self-intersecting)")
            }
        }
    }
}

impl std::error::Error for ShapeError {}

// ============================================================================
// Supporting Enums
// ============================================================================

/// Cap style for line endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CapStyle {
    /// Semicircular caps (capsule shape). Default and most common.
    #[default]
    Round,
    /// Square caps extending by half the line width.
    Square,
    /// Flat caps ending exactly at the endpoints.
    Flat,
}

/// Style for joins between polyline segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JoinStyle {
    /// Sharp corner (extends to intersection point).
    #[default]
    Miter,
    /// Rounded corner.
    Round,
    /// Flat corner (beveled).
    Bevel,
}

/// Edge of a shape, used for callout pointer positioning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Top edge.
    Top,
    /// Bottom edge.
    Bottom,
    /// Left edge.
    Left,
    /// Right edge.
    Right,
}

/// Direction for triangle and chevron presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriangleDirection {
    /// Pointing up.
    Up,
    /// Pointing down.
    Down,
    /// Pointing left.
    Left,
    /// Pointing right.
    Right,
}

// ============================================================================
// Stroke Pattern
// ============================================================================

/// Pattern for dashed or dotted strokes.
///
/// Applies to `Shape::Line` fill and to borders on any shape.
/// The pattern is applied along the stroke path in screen pixels.
///
/// # Examples
///
/// ```ignore
/// use lumina::{Style, Shape, StrokePattern};
///
/// // Dashed separator
/// Style::new()
///     .shape(Shape::line_horizontal())
///     .stroke_pattern(StrokePattern::dashed(8.0, 4.0));
///
/// // Dotted focus indicator
/// Style::new()
///     .border(1.0, Color::BLUE)
///     .stroke_pattern(StrokePattern::dotted(2.0));
///
/// // Animated "marching ants" selection
/// Style::new()
///     .border(1.0, Color::BLACK)
///     .stroke_pattern(StrokePattern::dashed(4.0, 4.0).with_offset(time * 30.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct StrokePattern {
    /// Length of each dash in pixels.
    pub dash: f32,
    /// Length of each gap in pixels.
    pub gap: f32,
    /// Offset into the pattern (for animation). Wraps at dash + gap.
    pub offset: f32,
}

impl StrokePattern {
    /// Solid stroke (no pattern). This is the default.
    pub const SOLID: Self = Self {
        dash: 0.0,
        gap: 0.0,
        offset: 0.0,
    };

    /// Standard dashed pattern.
    ///
    /// # Arguments
    ///
    /// * `dash` - Length of each dash in pixels
    /// * `gap` - Length of each gap in pixels
    #[inline]
    pub const fn dashed(dash: f32, gap: f32) -> Self {
        Self {
            dash,
            gap,
            offset: 0.0,
        }
    }

    /// Dotted pattern (dash length equals gap length).
    ///
    /// # Arguments
    ///
    /// * `size` - Size of both dots and gaps in pixels
    #[inline]
    pub const fn dotted(size: f32) -> Self {
        Self {
            dash: size,
            gap: size,
            offset: 0.0,
        }
    }

    /// Set animation offset for "marching ants" effect.
    ///
    /// Animate this value over time to create selection rectangles
    /// or progress indicators.
    ///
    /// # Arguments
    ///
    /// * `offset` - Offset in pixels into the dash pattern
    #[inline]
    pub const fn with_offset(mut self, offset: f32) -> Self {
        self.offset = offset;
        self
    }

    /// Returns true if this is a solid (non-patterned) stroke.
    #[inline]
    pub const fn is_solid(&self) -> bool {
        self.dash <= 0.0 || self.gap <= 0.0
    }
}

impl Default for StrokePattern {
    fn default() -> Self {
        Self::SOLID
    }
}

// ============================================================================
// Callout Configuration
// ============================================================================

/// Configuration for callout shapes (tooltips, dropdowns, popovers).
///
/// All dimensions are in logical pixels. Call `.build(width, height)` with
/// the element dimensions to produce the `Shape`.
///
/// # Example
///
/// ```ignore
/// use lumina::{CalloutConfig, Edge};
///
/// let shape = CalloutConfig::new(Edge::Bottom)
///     .pointer_size(12.0, 8.0) // 12px wide, 8px tall
///     .corner_radius(6.0)      // 6px rounded corners
///     .build(200.0, 100.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct CalloutConfig {
    /// Which edge the pointer extends from.
    pub edge: Edge,
    /// Position along edge (0.0 = start, 0.5 = center, 1.0 = end).
    pub position: f32,
    /// Width of pointer base in logical pixels.
    pub pointer_width: f32,
    /// Height of pointer in logical pixels.
    pub pointer_height: f32,
    /// Corner radius for the rectangle body in logical pixels.
    pub corner_radius: f32,
}

impl CalloutConfig {
    /// Create a new callout configuration with the pointer on the specified edge.
    ///
    /// Default values:
    /// - position: 0.5 (centered)
    /// - pointer_width: 12.0px
    /// - pointer_height: 8.0px
    /// - corner_radius: 0.0px (sharp corners)
    #[inline]
    pub const fn new(edge: Edge) -> Self {
        Self {
            edge,
            position: 0.5,
            pointer_width: 12.0,
            pointer_height: 8.0,
            corner_radius: 0.0,
        }
    }

    /// Set the position along the edge (0.0 = start, 0.5 = center, 1.0 = end).
    ///
    /// Values outside [0.1, 0.9] are clamped to prevent the pointer from
    /// overlapping with rounded corners.
    #[inline]
    pub const fn position(mut self, position: f32) -> Self {
        self.position = position;
        self
    }

    /// Set the pointer dimensions in logical pixels.
    #[inline]
    pub const fn pointer_size(mut self, width: f32, height: f32) -> Self {
        self.pointer_width = width;
        self.pointer_height = height;
        self
    }

    /// Set the corner radius in logical pixels.
    ///
    /// The pointer apex receives half this radius for a smooth tip.
    #[inline]
    pub const fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = radius;
        self
    }

    /// Build the callout shape for the given element dimensions.
    ///
    /// The dimensions are needed to convert pixel values to normalized
    /// polygon coordinates and to ensure the pointer has the same visual
    /// shape regardless of which edge it's on.
    #[inline]
    pub fn build(self, width: f32, height: f32) -> Shape {
        Shape::callout_from_config_sized(self, width, height)
    }
}

// ============================================================================
// DeferredShape
// ============================================================================

/// A shape whose final geometry depends on the view's resolved dimensions.
///
/// Some shapes (like callouts) need to convert pixel-based parameters to
/// normalized polygon coordinates, which requires knowing the element's width
/// and height. Views that auto-size to content don't know their dimensions
/// until after layout.
///
/// `DeferredShape` stores the shape parameters and is resolved to a concrete
/// [`Shape::Polygon`] during quad generation, when the view's final bounds
/// are available.
///
/// # Example
///
/// ```ignore
/// use lumina::{Style, CalloutConfig, Edge, Color};
///
/// // No need to know dimensions up front — the shape resolves after layout
/// Style::new()
///     .callout(CalloutConfig::new(Edge::Bottom).corner_radius(6.0))
///     .background(Color::WHITE)
///     .padding(Space::Lg)
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum DeferredShape {
    /// A callout shape that will be built with the view's resolved dimensions.
    Callout(CalloutConfig),
}

impl DeferredShape {
    /// Resolve the deferred shape using the view's final layout dimensions.
    ///
    /// Returns the concrete [`Shape`] to use for rendering.
    #[inline]
    pub fn resolve(self, width: f32, height: f32) -> Shape {
        match self {
            DeferredShape::Callout(config) => config.build(width, height),
        }
    }
}

// ============================================================================
// Shape Enum
// ============================================================================

/// Polygon geometry for [`Shape::Polygon`].
///
/// Stored behind a `Box` inside [`Shape::Polygon`] so that common shapes
/// (`RoundedRect`, `Ellipse`, `Line`, `Arc`) keep `Shape` (and therefore
/// [`crate::Style`] and [`crate::View`]) compact on the stack.
#[derive(Debug, Clone, PartialEq)]
pub struct PolygonShape {
    /// Vertex positions in normalized coordinates (0-1).
    /// Unused vertices (beyond `count`) are ignored.
    pub vertices: [(f32, f32); MAX_POLYGON_VERTICES],
    /// Corner radius for each vertex. Unused radii are ignored.
    pub radii: [f32; MAX_POLYGON_VERTICES],
    /// Number of active vertices (3-24).
    pub count: u8,
}

/// Shape primitive for SDF rendering.
///
/// Shapes are mutually exclusive - an element can only have one shape.
/// This matches the mathematical reality: a point has one distance to
/// the shape boundary, not distances to multiple boundaries.
///
/// # Default Shape
///
/// The default shape is `RoundedRect`, which is the most common UI element.
///
/// # Examples
///
/// ```ignore
/// use lumina::{Style, Shape, TriangleDirection};
///
/// // Default rounded rectangle
/// Style::new().corner_radius(Radius::Lg);
///
/// // Ellipse/circle
/// Style::new().shape(Shape::Ellipse).size(48.0, 48.0);
///
/// // Triangle
/// Style::new().shape(Shape::triangle(TriangleDirection::Down));
///
/// // Hexagon
/// Style::new().shape(Shape::hexagon()).size(80.0, 80.0);
///
/// // Star
/// Style::new().shape(Shape::star(5, 0.4)).size(32.0, 32.0);
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum Shape {
    /// Rounded rectangle (default). Corner radii controlled via Style.
    ///
    /// This is an optimized primitive - no vertex data needed.
    #[default]
    RoundedRect,

    /// Ellipse/oval inscribed in the element bounds.
    ///
    /// A square element with Ellipse shape produces a circle.
    /// This is an optimized primitive - no vertex data needed.
    Ellipse,

    /// Line segment from start to end point.
    ///
    /// ## Coordinate System
    ///
    /// Points are normalized coordinates where (0,0) is **top-left** and
    /// (1,1) is **bottom-right**, matching other shapes.
    ///
    /// ## Line Thickness
    ///
    /// Line thickness is specified in **logical pixels** via the `thickness` field.
    /// This decouples thickness from element bounds, allowing thin diagonal lines
    /// and consistent thickness regardless of orientation.
    ///
    /// Default thickness is 1.0 logical pixel, matching SVG/Canvas conventions.
    ///
    /// ## Cap Styles
    ///
    /// - `Round`: Semicircular caps (capsule shape) - default, most common
    /// - `Square`: Rectangular caps extending by half-width beyond endpoints
    /// - `Flat`: No caps, line ends exactly at endpoints
    Line {
        /// Start point in normalized coordinates (0-1).
        start: (f32, f32),
        /// End point in normalized coordinates (0-1).
        end: (f32, f32),
        /// Cap style at endpoints.
        cap: CapStyle,
        /// Line thickness in logical pixels. Default: 1.0.
        thickness: f32,
    },

    /// Arbitrary polygon with up to MAX_POLYGON_VERTICES vertices.
    ///
    /// ## Coordinate System
    ///
    /// Vertices are normalized coordinates where (0,0) is **top-left** and
    /// (1,1) is **bottom-right**. This matches CSS/HTML coordinate conventions.
    ///
    /// ## Vertex Winding Order
    ///
    /// Vertices must be specified in **counter-clockwise (CCW) order** when
    /// viewed in screen coordinates (Y-down). This determines:
    ///
    /// - **Inside/outside**: The SDF returns negative values inside the polygon
    /// - **Correct rendering**: Shadows and borders extend outward correctly
    ///
    /// All built-in constructors (`triangle()`, `hexagon()`, `callout()`, etc.)
    /// use the correct winding order. Only `polygon()` and `polygon_rounded()`
    /// require manual vertex ordering.
    ///
    /// ## Per-Vertex Corner Radii
    ///
    /// Each vertex can have an independent corner radius expressed as a
    /// fraction of `min(width, height)`.
    ///
    /// ## Element Bounds Clipping
    ///
    /// Every polygon (including strokes built by [`Shape::polyline`] and
    /// [`Shape::polyline_px`]) is intersected with the element's `[0, 1]²`
    /// bounding box in the SDF shader. Any vertex or stroke half-width
    /// extending past `0.0` or `1.0` is cleanly anti-aliased along the element
    /// edge rather than overflowing the quad; inset centerline points by half
    /// the stroke width when a full-width stroke near an edge is desired.
    Polygon(Box<PolygonShape>),

    /// Arc (annular sector) for progress rings, spinners, gauges, pie slices.
    ///
    /// An arc is defined by a start angle, sweep angle, and inner/outer radii.
    /// The arc is centered in the element bounds and scaled to fit.
    ///
    /// ## Coordinate System
    ///
    /// - Angles are in **radians**, measured clockwise from the top (12 o'clock).
    /// - A sweep of `TAU` (2π) produces a full ring/circle.
    /// - `inner_radius = 0.0` produces a pie/wedge shape.
    /// - `inner_radius > 0.0` produces an annular (donut) sector.
    ///
    /// ## Radius Convention
    ///
    /// Radii are normalized to `[0.0, 1.0]` where `1.0` means the arc touches
    /// the element boundary (half the minimum dimension). `outer_radius` is
    /// clamped to be >= `inner_radius`.
    ///
    /// ## Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape};
    /// use std::f32::consts::TAU;
    ///
    /// // 75% progress ring
    /// Style::new()
    ///     .shape(Shape::arc(0.0, 0.75 * TAU, 0.8, 1.0))
    ///     .size(64.0, 64.0);
    ///
    /// // Pie slice (no hole)
    /// Style::new()
    ///     .shape(Shape::arc(0.0, TAU / 4.0, 0.0, 1.0))
    ///     .size(100.0, 100.0);
    /// ```
    Arc {
        /// Start angle in radians, clockwise from top (12 o'clock).
        start_angle: f32,
        /// Sweep angle in radians (positive = clockwise). Clamped to [0, TAU].
        sweep_angle: f32,
        /// Inner radius as fraction of half the minimum dimension (0.0 = solid).
        inner_radius: f32,
        /// Outer radius as fraction of half the minimum dimension (1.0 = full).
        outer_radius: f32,
        /// Endpoint cap style (`CapStyle::Flat` for radial cuts, `CapStyle::Round`
        /// for semicircular end caps).
        cap: CapStyle,
    },
}

impl Shape {
    // ========================================================================
    // Line Constructors
    // ========================================================================

    /// Horizontal line spanning the element width.
    ///
    /// The line is centered vertically. Default thickness is 1.0 logical pixel.
    /// Use `.thickness()` to adjust.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 2px separator
    /// Style::new()
    ///     .shape(Shape::line_horizontal().thickness(2.0))
    ///     .size(200.0, 20.0)  // Element bounds, not line thickness
    ///     .background(Color::GRAY);
    /// ```
    #[inline]
    pub const fn line_horizontal() -> Self {
        Self::Line {
            start: (0.0, 0.5),
            end: (1.0, 0.5),
            cap: CapStyle::Round,
            thickness: 1.0,
        }
    }

    /// Vertical line spanning the element height.
    ///
    /// The line is centered horizontally. Default thickness is 1.0 logical pixel.
    /// Use `.thickness()` to adjust.
    #[inline]
    pub const fn line_vertical() -> Self {
        Self::Line {
            start: (0.5, 0.0),
            end: (0.5, 1.0),
            cap: CapStyle::Round,
            thickness: 1.0,
        }
    }

    /// Diagonal line from top-left to bottom-right.
    ///
    /// Default thickness is 1.0 logical pixel. Use `.thickness()` to adjust.
    #[inline]
    pub const fn line_diagonal_down() -> Self {
        Self::Line {
            start: (0.0, 0.0),
            end: (1.0, 1.0),
            cap: CapStyle::Round,
            thickness: 1.0,
        }
    }

    /// Diagonal line from bottom-left to top-right.
    ///
    /// Default thickness is 1.0 logical pixel. Use `.thickness()` to adjust.
    #[inline]
    pub const fn line_diagonal_up() -> Self {
        Self::Line {
            start: (0.0, 1.0),
            end: (1.0, 0.0),
            cap: CapStyle::Round,
            thickness: 1.0,
        }
    }

    /// Custom line segment with specified endpoints and cap style.
    ///
    /// Default thickness is 1.0 logical pixel. Use `.thickness()` to adjust.
    ///
    /// # Arguments
    ///
    /// * `start` - Start point in normalized coordinates (0-1)
    /// * `end` - End point in normalized coordinates (0-1)
    /// * `cap` - Cap style for line endpoints
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 4px diagonal connector
    /// Style::new()
    ///     .shape(Shape::line((0.1, 0.1), (0.9, 0.9), CapStyle::Flat).thickness(4.0))
    ///     .size(100.0, 100.0)  // Element bounds, not line thickness
    ///     .background(Color::BLUE);
    /// ```
    #[inline]
    pub const fn line(start: (f32, f32), end: (f32, f32), cap: CapStyle) -> Self {
        Self::Line {
            start,
            end,
            cap,
            thickness: 1.0,
        }
    }

    /// Sets the line thickness in logical pixels.
    ///
    /// This decouples line thickness from element bounds, enabling thin diagonal
    /// lines and consistent thickness for all orientations.
    ///
    /// # Arguments
    ///
    /// * `thickness` - Line thickness in logical pixels (default: 1.0)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Thin diagonal line (impossible with the old element-height approach)
    /// Style::new()
    ///     .shape(Shape::line_diagonal_down().thickness(2.0))
    ///     .size(100.0, 100.0);  // 45° angle, 2px thick
    /// ```
    #[inline]
    pub fn thickness(self, thickness: f32) -> Self {
        match self {
            Self::Line {
                start,
                end,
                cap,
                thickness: _,
            } => Self::Line {
                start,
                end,
                cap,
                thickness,
            },
            // For non-line shapes, thickness has no effect - return unchanged
            other => other,
        }
    }

    /// Sets the endpoint cap style for [`Shape::Line`] or [`Shape::Arc`].
    ///
    /// For [`Shape::Arc`], [`CapStyle::Round`] adds semicircular end caps of
    /// radius `(outer - inner) / 2` centered on the arc endpoints, while
    /// [`CapStyle::Flat`] (and [`CapStyle::Square`]) uses radial cuts.
    /// Has no effect on other shapes.
    #[inline]
    pub fn cap(self, cap: CapStyle) -> Self {
        match self {
            Self::Line {
                start,
                end,
                cap: _,
                thickness,
            } => Self::Line {
                start,
                end,
                cap,
                thickness,
            },
            Self::Arc {
                start_angle,
                sweep_angle,
                inner_radius,
                outer_radius,
                cap: _,
            } => Self::Arc {
                start_angle,
                sweep_angle,
                inner_radius,
                outer_radius,
                cap,
            },
            other => other,
        }
    }

    // ========================================================================
    // Arc Constructors
    // ========================================================================

    /// Arc (annular sector) with explicit parameters.
    ///
    /// # Arguments
    ///
    /// * `start_angle` - Start angle in radians, clockwise from top (12 o'clock)
    /// * `sweep_angle` - Sweep angle in radians (clamped to [0, TAU])
    /// * `inner_radius` - Inner radius as fraction of half-min-dimension (0.0 = solid)
    /// * `outer_radius` - Outer radius as fraction of half-min-dimension (1.0 = full)
    ///
    /// # Example
    ///
    /// ```ignore
    /// use std::f32::consts::TAU;
    ///
    /// // 75% progress ring
    /// Style::new()
    ///     .shape(Shape::arc(0.0, 0.75 * TAU, 0.8, 1.0))
    ///     .size(64.0, 64.0);
    /// ```
    #[inline]
    pub fn arc(start_angle: f32, sweep_angle: f32, inner_radius: f32, outer_radius: f32) -> Self {
        let sweep_clamped = sweep_angle.clamp(0.0, TAU);
        let inner_clamped = inner_radius.clamp(0.0, 1.0);
        let outer_clamped = outer_radius.clamp(inner_clamped, 1.0);
        Self::Arc {
            start_angle,
            sweep_angle: sweep_clamped,
            inner_radius: inner_clamped,
            outer_radius: outer_clamped,
            cap: CapStyle::Flat,
        }
    }

    /// Progress ring showing a fraction of a full circle.
    ///
    /// The arc starts at the top (12 o'clock) and sweeps clockwise.
    /// Ring thickness is 20% of the radius by default.
    ///
    /// # Arguments
    ///
    /// * `progress` - Progress value from 0.0 to 1.0
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 60% loading indicator
    /// Style::new()
    ///     .shape(Shape::progress_ring(0.6))
    ///     .size(48.0, 48.0);
    /// ```
    #[inline]
    pub fn progress_ring(progress: f32) -> Self {
        let p = progress.clamp(0.0, 1.0);
        Self::arc(0.0, p * TAU, 0.75, 1.0)
    }

    /// Semicircle facing the given direction.
    ///
    /// # Arguments
    ///
    /// * `direction` - Which way the flat edge faces
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Half-circle with flat edge at bottom
    /// Style::new()
    ///     .shape(Shape::semicircle(TriangleDirection::Down))
    ///     .size(100.0, 50.0);
    /// ```
    #[inline]
    pub fn semicircle(direction: TriangleDirection) -> Self {
        use std::f32::consts::PI;
        let start = match direction {
            // Flat edge at bottom → arc covers the top half
            TriangleDirection::Down => 0.0 - FRAC_PI_2,
            // Flat edge at top → arc covers the bottom half
            TriangleDirection::Up => FRAC_PI_2,
            // Flat edge at right → arc covers the left half
            TriangleDirection::Right => PI,
            // Flat edge at left → arc covers the right half
            TriangleDirection::Left => 0.0,
        };
        Self::arc(start, PI, 0.0, 1.0)
    }

    /// Pie slice (wedge) — a solid sector with no hole.
    ///
    /// # Arguments
    ///
    /// * `start_angle` - Start angle in radians, clockwise from top
    /// * `sweep_angle` - Sweep angle in radians
    ///
    /// # Example
    ///
    /// ```ignore
    /// use std::f32::consts::TAU;
    ///
    /// // Quarter pie slice starting from the top
    /// Style::new()
    ///     .shape(Shape::pie_slice(0.0, TAU / 4.0))
    ///     .size(100.0, 100.0);
    /// ```
    #[inline]
    pub fn pie_slice(start_angle: f32, sweep_angle: f32) -> Self {
        Self::arc(start_angle, sweep_angle, 0.0, 1.0)
    }

    // ========================================================================
    // Triangle Constructors
    // ========================================================================

    /// Equilateral triangle pointing in the given direction.
    ///
    /// # Example
    ///
    /// ```ignore
    /// Style::new()
    ///     .shape(Shape::triangle(TriangleDirection::Down))
    ///     .size(12.0, 8.0);
    /// ```
    #[inline]
    pub fn triangle(direction: TriangleDirection) -> Self {
        let vertices = match direction {
            TriangleDirection::Up => [
                (0.5, 0.0),
                (1.0, 1.0),
                (0.0, 1.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Down => [
                (0.0, 0.0),
                (1.0, 0.0),
                (0.5, 1.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Left => [
                (1.0, 0.0),
                (1.0, 1.0),
                (0.0, 0.5),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Right => [
                (0.0, 0.0),
                (1.0, 0.5),
                (0.0, 1.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
        };
        Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: 3,
        }))
    }

    /// Custom triangle with arbitrary vertices.
    ///
    /// Vertices are normalized coordinates where (0,0) is top-left.
    #[inline]
    pub fn triangle_custom(v0: (f32, f32), v1: (f32, f32), v2: (f32, f32)) -> Self {
        Self::Polygon(Box::new(PolygonShape {
            vertices: [
                v0,
                v1,
                v2,
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: 3,
        }))
    }

    // ========================================================================
    // Regular Polygon Constructors
    // ========================================================================

    /// Regular polygon with N sides (pentagon, hexagon, etc.).
    ///
    /// Vertices are computed to inscribe the polygon in a circle centered
    /// in the element bounds, with the first vertex pointing up.
    ///
    /// # Arguments
    ///
    /// * `sides` - Number of sides (clamped to 3-24)
    pub fn regular_polygon(sides: u8) -> Self {
        let n = sides.max(3).min(MAX_POLYGON_VERTICES as u8) as usize;
        let mut vertices = [(0.0f32, 0.0f32); MAX_POLYGON_VERTICES];

        for (i, vertex) in vertices.iter_mut().take(n).enumerate() {
            // Start at top (- PI/2), go counter-clockwise
            let angle = (i as f32 / n as f32) * TAU - FRAC_PI_2;
            *vertex = (0.5 + 0.5 * angle.cos(), 0.5 + 0.5 * angle.sin());
        }

        Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: n as u8,
        }))
    }

    /// Convenience: regular hexagon.
    #[inline]
    pub fn hexagon() -> Self {
        Self::regular_polygon(6)
    }

    /// Convenience: regular octagon.
    #[inline]
    pub fn octagon() -> Self {
        Self::regular_polygon(8)
    }

    /// Diamond/rhombus shape (rotated square).
    ///
    /// Useful for decorative elements, status indicators, and game UI.
    #[inline]
    pub fn diamond() -> Self {
        Self::Polygon(Box::new(PolygonShape {
            vertices: [
                (0.5, 0.0), // top
                (1.0, 0.5), // right
                (0.5, 1.0), // bottom
                (0.0, 0.5), // left
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: 4,
        }))
    }

    /// Chevron pointing in the given direction.
    ///
    /// A chevron is a V-shape, commonly used for:
    /// - Breadcrumb separators
    /// - Navigation indicators (next/previous)
    /// - Expand/collapse indicators
    ///
    /// # Arguments
    ///
    /// * `direction` - Direction the chevron points
    /// * `thickness` - Thickness of chevron arms as fraction of width (0.1-0.5)
    pub fn chevron(direction: TriangleDirection, thickness: f32) -> Self {
        let t = thickness.clamp(0.1, 0.5);

        let vertices = match direction {
            TriangleDirection::Right => [
                (0.0, 0.0),     // top-left outer
                (1.0 - t, 0.5), // right point
                (0.0, 1.0),     // bottom-left outer
                (t, 1.0),       // bottom-left inner
                (1.0, 0.5),     // right point (outer)
                (t, 0.0),       // top-left inner
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Left => [
                (1.0, 0.0),     // top-right outer
                (1.0 - t, 0.0), // top-right inner
                (0.0, 0.5),     // left point (outer)
                (1.0 - t, 1.0), // bottom-right inner
                (1.0, 1.0),     // bottom-right outer
                (t, 0.5),       // left point
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Down => [
                (0.0, 0.0),     // top-left outer
                (0.0, t),       // top-left inner
                (0.5, 1.0),     // bottom point (outer)
                (1.0, t),       // top-right inner
                (1.0, 0.0),     // top-right outer
                (0.5, 1.0 - t), // bottom point
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Up => [
                (0.0, 1.0),     // bottom-left outer
                (0.5, 1.0 - t), // top point
                (1.0, 1.0),     // bottom-right outer
                (1.0, 1.0 - t), // bottom-right inner
                (0.5, 0.0),     // top point (outer)
                (0.0, 1.0 - t), // bottom-left inner
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
        };

        Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: 6,
        }))
    }

    /// Arrow pointing in the given direction.
    ///
    /// An arrow is a triangle with a rectangular tail, commonly used for:
    /// - Directional indicators
    /// - Navigation buttons
    /// - Flow diagrams
    ///
    /// # Arguments
    ///
    /// * `direction` - Direction the arrow points
    /// * `tail_width` - Tail width as fraction of shape width (0.2-0.6)
    pub fn arrow(direction: TriangleDirection, tail_width: f32) -> Self {
        let tw = tail_width.clamp(0.2, 0.6);
        let half_tw = tw / 2.0;
        let head_size = 0.4; // Arrow head takes 40% of length

        let vertices = match direction {
            TriangleDirection::Right => [
                (1.0, 0.5),                       // tip
                (1.0 - head_size, 0.0),           // head top
                (1.0 - head_size, 0.5 - half_tw), // neck top
                (0.0, 0.5 - half_tw),             // tail top
                (0.0, 0.5 + half_tw),             // tail bottom
                (1.0 - head_size, 0.5 + half_tw), // neck bottom
                (1.0 - head_size, 1.0),           // head bottom
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Left => [
                (0.0, 0.5),                 // tip
                (head_size, 1.0),           // head bottom
                (head_size, 0.5 + half_tw), // neck bottom
                (1.0, 0.5 + half_tw),       // tail bottom
                (1.0, 0.5 - half_tw),       // tail top
                (head_size, 0.5 - half_tw), // neck top
                (head_size, 0.0),           // head top
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Down => [
                (0.5, 1.0),                       // tip
                (0.0, 1.0 - head_size),           // head left
                (0.5 - half_tw, 1.0 - head_size), // neck left
                (0.5 - half_tw, 0.0),             // tail left
                (0.5 + half_tw, 0.0),             // tail right
                (0.5 + half_tw, 1.0 - head_size), // neck right
                (1.0, 1.0 - head_size),           // head right
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
            TriangleDirection::Up => [
                (0.5, 0.0),                 // tip
                (1.0, head_size),           // head right
                (0.5 + half_tw, head_size), // neck right
                (0.5 + half_tw, 1.0),       // tail right
                (0.5 - half_tw, 1.0),       // tail left
                (0.5 - half_tw, head_size), // neck left
                (0.0, head_size),           // head left
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
                (0.0, 0.0),
            ],
        };

        Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: 7,
        }))
    }

    /// Pill/stadium shape (rectangle with fully rounded ends).
    ///
    /// This is implemented as an ellipse because:
    /// - Ellipse SDF produces perfect semicircular ends
    /// - No vertex artifacts at the curves
    /// - More efficient than approximating with polygon vertices
    ///
    /// For a horizontal pill, use a wide rectangle with `Shape::Ellipse`.
    /// The ellipse inscribes the bounds, creating the pill shape.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Horizontal pill (tag/badge)
    /// Style::new()
    ///     .shape(Shape::pill())
    ///     .size(80.0, 24.0);  // Width > height = horizontal pill
    ///
    /// // Vertical pill
    /// Style::new()
    ///     .shape(Shape::pill())
    ///     .size(24.0, 80.0);  // Height > width = vertical pill
    /// ```
    #[inline]
    pub const fn pill() -> Self {
        // Pill is just an ellipse - the aspect ratio determines orientation
        Self::Ellipse
    }

    // ========================================================================
    // Star Constructors
    // ========================================================================

    /// N-pointed star shape.
    ///
    /// # Arguments
    ///
    /// * `points` - Number of star points (typically 5-8)
    /// * `inner_radius` - Ratio of inner to outer radius (0.0-1.0, typically 0.3-0.5)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Classic 5-pointed star
    /// Style::new()
    ///     .shape(Shape::star(5, CLASSIC_STAR_RATIO))
    ///     .size(32.0, 32.0);
    /// ```
    pub fn star(points: u8, inner_radius: f32) -> Self {
        let n = points.max(3).min((MAX_POLYGON_VERTICES / 2) as u8) as usize;
        let mut vertices = [(0.0f32, 0.0f32); MAX_POLYGON_VERTICES];
        let inner = inner_radius.clamp(0.1, 0.9);

        for (i, vertex) in vertices.iter_mut().take(n * 2).enumerate() {
            // Start at top (- PI/2)
            let angle = (i as f32 / (n * 2) as f32) * TAU - FRAC_PI_2;
            let radius = if i % 2 == 0 { 0.5 } else { 0.5 * inner };
            *vertex = (0.5 + radius * angle.cos(), 0.5 + radius * angle.sin());
        }

        Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: (n * 2) as u8,
        }))
    }

    // ========================================================================
    // Callout Constructors
    // ========================================================================

    /// Callout shape: rounded rectangle with a triangular pointer.
    ///
    /// **Prefer using `CalloutConfig` builder for better readability:**
    ///
    /// ```ignore
    /// let shape = CalloutConfig::new(Edge::Top)
    ///     .pointer_size(12.0, 8.0)
    ///     .corner_radius(6.0)
    ///     .build(200.0, 100.0);
    /// ```
    ///
    /// # Arguments
    ///
    /// * `edge` - Which edge the pointer extends from
    /// * `position` - Position along edge, clamped to [0.1, 0.9]
    /// * `pointer_width` - Pointer base width in logical pixels
    /// * `pointer_height` - Pointer height in logical pixels
    /// * `corner_radius` - Corner radius in logical pixels (pointer apex gets half)
    /// * `width` / `height` - Element dimensions
    #[inline]
    pub fn callout(
        edge: Edge,
        position: f32,
        pointer_width: f32,
        pointer_height: f32,
        corner_radius: f32,
        width: f32,
        height: f32,
    ) -> Self {
        Self::callout_from_config_sized(
            CalloutConfig {
                edge,
                position,
                pointer_width,
                pointer_height,
                corner_radius,
            },
            width,
            height,
        )
    }

    /// Build a callout shape from pixel-based config and element dimensions.
    ///
    /// Converts pixel values to normalized (0–1) polygon coordinates.
    pub(crate) fn callout_from_config_sized(
        config: CalloutConfig,
        width: f32,
        height: f32,
    ) -> Self {
        let ph_px = config.pointer_height.max(CALLOUT_POINTER_HEIGHT_MIN);
        // The pointer's base sits on the straight run of its edge, between
        // the two corner arcs: a base wider than that run would cut into
        // the arcs and the shape would no longer read as a rounded
        // rectangle with a pointer. The run is the edge minus the corners
        // as the body (the element less the pointer) can actually round
        // them, and the base is clamped to it and kept on it.
        let (edge_len, body_short) = match config.edge {
            Edge::Top | Edge::Bottom => (width, width.min(height - ph_px)),
            Edge::Left | Edge::Right => (height, height.min(width - ph_px)),
        };
        let corner_px = config.corner_radius.max(0.0).min(body_short / 2.0);
        let straight = (edge_len - 2.0 * corner_px).max(CALLOUT_POINTER_WIDTH_MIN);
        let pw_px = config
            .pointer_width
            .max(CALLOUT_POINTER_WIDTH_MIN)
            .min(straight);
        let pos = if edge_len > 0.0 {
            let reach = (corner_px + pw_px / 2.0) / edge_len;
            let (lo, hi) = (
                CALLOUT_POSITION_MIN.max(reach),
                CALLOUT_POSITION_MAX.min(1.0 - reach),
            );
            if lo <= hi {
                config.position.clamp(lo, hi)
            } else {
                0.5
            }
        } else {
            0.5
        };

        // Convert pixel dimensions to normalized (0–1) coordinates.
        // For Top/Bottom: pointer base is along x-axis, height along y-axis.
        // For Left/Right: pointer base is along y-axis, height along x-axis.
        let (pw, ph) = match config.edge {
            Edge::Top | Edge::Bottom => {
                let pw_norm = (pw_px / width).min(0.5);
                let ph_norm = (ph_px / height).min(0.4);
                (pw_norm, ph_norm)
            }
            Edge::Left | Edge::Right => {
                let pw_norm = (pw_px / height).min(0.5);
                let ph_norm = (ph_px / width).min(0.4);
                (pw_norm, ph_norm)
            }
        };

        let half_pw = pw / 2.0;

        // Corner radius: convert from pixels to fraction of min dimension
        // (matches how the shader scales radii).
        let min_dim = width.min(height);
        let corner_radius = if min_dim > 0.0 {
            config.corner_radius / min_dim
        } else {
            0.0
        };

        // Build 7-vertex polygon: rectangle with one edge having a triangular notch
        let (vertices, count) = match config.edge {
            Edge::Top => {
                let inset = ph; // How far down the rect starts
                (
                    [
                        (0.0, inset),           // top-left of rect body
                        (pos - half_pw, inset), // left of pointer base
                        (pos, 0.0),             // pointer apex
                        (pos + half_pw, inset), // right of pointer base
                        (1.0, inset),           // top-right of rect body
                        (1.0, 1.0),             // bottom-right
                        (0.0, 1.0),             // bottom-left
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                    ],
                    7,
                )
            }
            Edge::Bottom => {
                let inset = 1.0 - ph;
                (
                    [
                        (0.0, 0.0),             // top-left
                        (1.0, 0.0),             // top-right
                        (1.0, inset),           // bottom-right of rect body
                        (pos + half_pw, inset), // right of pointer base
                        (pos, 1.0),             // pointer apex
                        (pos - half_pw, inset), // left of pointer base
                        (0.0, inset),           // bottom-left of rect body
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                    ],
                    7,
                )
            }
            Edge::Left => {
                let inset = ph;
                (
                    [
                        (inset, 0.0),           // top-left of rect body
                        (1.0, 0.0),             // top-right
                        (1.0, 1.0),             // bottom-right
                        (inset, 1.0),           // bottom-left of rect body
                        (inset, pos + half_pw), // below pointer base
                        (0.0, pos),             // pointer apex
                        (inset, pos - half_pw), // above pointer base
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                    ],
                    7,
                )
            }
            Edge::Right => {
                let inset = 1.0 - ph;
                (
                    [
                        (0.0, 0.0),             // top-left
                        (inset, 0.0),           // top-right of rect body
                        (inset, pos - half_pw), // above pointer base
                        (1.0, pos),             // pointer apex
                        (inset, pos + half_pw), // below pointer base
                        (inset, 1.0),           // bottom-right of rect body
                        (0.0, 1.0),             // bottom-left
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                        (0.0, 0.0),
                    ],
                    7,
                )
            }
        };

        // Corner radii: rectangle corners get full radius, pointer base
        // vertices get zero (they're on the edge, not corners), and the apex
        // gets half the corner radius, bounded by half the pointer's height
        // so a short pointer keeps a tip rather than becoming a bump.
        let apex_radius = (corner_radius * 0.5).min(if min_dim > 0.0 {
            ph_px * 0.5 / min_dim
        } else {
            0.0
        });
        let radii = match config.edge {
            Edge::Top => [
                corner_radius,
                0.0,
                apex_radius,
                0.0,
                corner_radius,
                corner_radius,
                corner_radius,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
            Edge::Bottom => [
                corner_radius,
                corner_radius,
                corner_radius,
                0.0,
                apex_radius,
                0.0,
                corner_radius,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
            Edge::Left => [
                corner_radius,
                corner_radius,
                corner_radius,
                corner_radius,
                0.0,
                apex_radius,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
            Edge::Right => [
                corner_radius,
                corner_radius,
                0.0,
                apex_radius,
                0.0,
                corner_radius,
                corner_radius,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ],
        };

        Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii,
            count,
        }))
    }

    // ========================================================================
    // Arbitrary Polygon
    // ========================================================================

    /// Create an arbitrary polygon from a slice of vertices.
    ///
    /// All vertices get zero corner radius. Use [`Shape::polygon_rounded`] for
    /// rounded corners.
    ///
    /// Polygons are clipped to the element's `[0, 1]²` bounding box during SDF
    /// evaluation; keep vertices inside `[0.0, 1.0]` to avoid edge clipping.
    ///
    /// # Errors
    ///
    /// - `ShapeError::TooFewVertices` if fewer than 3 vertices
    /// - `ShapeError::TooManyVertices` if more than MAX_POLYGON_VERTICES
    /// - `ShapeError::CollinearVertices` if all vertices are on a line
    /// - `ShapeError::SelfIntersecting` if polygon edges cross
    ///
    /// # Example
    ///
    /// ```ignore
    /// let pentagon = Shape::polygon(&[
    ///     (0.5, 0.0), (1.0, 0.4), (0.8, 1.0), (0.2, 1.0), (0.0, 0.4),
    /// ])?;
    /// ```
    pub fn polygon(verts: &[(f32, f32)]) -> Result<Self, ShapeError> {
        Self::validate_polygon(verts)?;

        let mut vertices = [(0.0f32, 0.0f32); MAX_POLYGON_VERTICES];
        for (i, v) in verts.iter().enumerate() {
            vertices[i] = *v;
        }
        Ok(Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii: [0.0; MAX_POLYGON_VERTICES],
            count: verts.len() as u8,
        })))
    }

    /// Create an arbitrary polygon with per-vertex corner radii.
    ///
    /// Each radius is expressed as a fraction of `min(element_width, element_height)`.
    /// Polygons are clipped to the element's `[0, 1]²` bounding box during SDF
    /// evaluation; keep vertices inside `[0.0, 1.0]` to avoid edge clipping.
    ///
    /// # Errors
    ///
    /// - `ShapeError::TooFewVertices` if fewer than 3 vertices
    /// - `ShapeError::TooManyVertices` if more than MAX_POLYGON_VERTICES
    /// - `ShapeError::MismatchedRadii` if vertices and radii counts differ
    /// - `ShapeError::CollinearVertices` if all vertices are on a line
    /// - `ShapeError::SelfIntersecting` if polygon edges cross
    ///
    /// # Example
    ///
    /// ```ignore
    /// let rounded_triangle = Shape::polygon_rounded(
    ///     &[(0.5, 0.0), (0.0, 1.0), (1.0, 1.0)],
    ///     &[0.05, 0.1, 0.1],  // Fractions of min(width, height) per vertex
    /// )?;
    /// ```
    pub fn polygon_rounded(verts: &[(f32, f32)], corner_radii: &[f32]) -> Result<Self, ShapeError> {
        if verts.len() != corner_radii.len() {
            return Err(ShapeError::MismatchedRadii {
                vertices: verts.len(),
                radii: corner_radii.len(),
            });
        }
        Self::validate_polygon(verts)?;

        let mut vertices = [(0.0f32, 0.0f32); MAX_POLYGON_VERTICES];
        let mut radii = [0.0f32; MAX_POLYGON_VERTICES];
        for (i, (v, r)) in verts.iter().zip(corner_radii.iter()).enumerate() {
            vertices[i] = *v;
            radii[i] = *r;
        }
        Ok(Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii,
            count: verts.len() as u8,
        })))
    }

    /// Create a polyline from connected points in normalized `[0, 1]²` space.
    ///
    /// The polyline is rendered as a polygon with proper joins between segments:
    /// - [`JoinStyle::Miter`]: sharp outer corner at the exact offset-edge
    ///   intersection, falling back to a bevel when the miter-to-half-width
    ///   ratio exceeds [`POLYLINE_MITER_LIMIT`] (interior angle sharper than
    ///   ≈ 29°).
    /// - [`JoinStyle::Bevel`]: flat outer corner bridging the incoming and
    ///   outgoing offset edges (adds one outline vertex per bent corner).
    /// - [`JoinStyle::Round`]: exact circular arc of radius `width / 2` around
    ///   each bent vertex using per-vertex polygon corner rounding (one vertex
    ///   per normal bend, two tangent-capped vertices on ultra-acute hairpins
    ///   past [`POLYLINE_MITER_LIMIT`]).
    ///
    /// Each point takes at least two outline vertices (one per side), so up to
    /// `MAX_POLYGON_VERTICES / 2` (12) points fit when joins add no extra
    /// vertices; beveled corners and miter-limit fallbacks consume one extra
    /// vertex per bend.
    ///
    /// ## Aspect Ratio and Bounds Clipping
    ///
    /// Offsets are computed in normalized `[0, 1]²` space, so on non-square
    /// elements `width` stretches differently along X and Y. Use
    /// [`Shape::polyline_px`] when you want a uniform logical-pixel stroke
    /// width across non-square elements.
    ///
    /// Because polylines compile to [`Shape::Polygon`] and polygons are clipped
    /// to the element's `[0, 1]²` bounds, a centerline running directly along
    /// `0.0` or `1.0` renders only its inner half. Inset centerline coordinates
    /// by at least `width / 2` from the edges to show the full stroke width.
    ///
    /// # Arguments
    ///
    /// * `points` - Sequence of points in normalized coordinates (0-1)
    /// * `width` - Line width as fraction of element size (typically 0.01-0.1)
    /// * `join` - Style for corners between segments
    ///
    /// # Errors
    ///
    /// - `ShapeError::TooFewVertices` if fewer than 2 points
    /// - `ShapeError::TooManyVertices` if the resulting outline needs more than
    ///   `MAX_POLYGON_VERTICES` vertices
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Simple connector with 3 segments (inset by width / 2 to avoid edge clipping)
    /// let path = Shape::polyline(
    ///     &[(0.02, 0.5), (0.3, 0.5), (0.3, 0.02), (0.98, 0.02)],
    ///     0.02,  // 2% of element size
    ///     JoinStyle::Round,
    /// )?;
    /// ```
    pub fn polyline(
        points: &[(f32, f32)],
        width: f32,
        join: JoinStyle,
    ) -> Result<Self, ShapeError> {
        Self::build_polyline_outline(points, width, join, 1.0, 1.0)
    }

    /// Create a polyline with a uniform logical-pixel stroke width on an
    /// element of size `(element_width, element_height)`.
    ///
    /// Unlike [`Shape::polyline`], which offsets segments in normalized
    /// `[0, 1]²` space (stretching stroke widths unevenly on non-square
    /// rectangles), `polyline_px` maps `points` into logical pixel space
    /// `(x * element_width, y * element_height)`, computes perpendicular
    /// offsets, miters, bevels, and round-join arcs at exact `width_px`, and
    /// maps the resulting polygon vertices and corner radii back to normalized
    /// coordinates.
    ///
    /// ## Bounds Clipping
    ///
    /// Like all [`Shape::Polygon`] values, the resulting stroke is clipped to
    /// the element's `[0, 1]²` bounds. To keep the entire stroke inside the
    /// element near an edge, inset centerline points by at least
    /// `width_px / (2.0 * element_width)` in X and
    /// `width_px / (2.0 * element_height)` in Y.
    ///
    /// # Arguments
    ///
    /// * `points` - Sequence of centerline points in normalized coordinates (0-1)
    /// * `width_px` - Uniform stroke width in logical pixels (must be finite and `> 0`)
    /// * `join` - Style for corners between segments
    /// * `element_width` - Rendered element width in logical pixels (must be finite and `> 0`)
    /// * `element_height` - Rendered element height in logical pixels (must be finite and `> 0`)
    ///
    /// # Errors
    ///
    /// - [`ShapeError::TooFewVertices`] if fewer than 2 points
    /// - [`ShapeError::CollinearVertices`] if `width_px`, `element_width`, or
    ///   `element_height` is not finite and strictly positive
    /// - [`ShapeError::TooManyVertices`] if the resulting outline needs more than
    ///   [`MAX_POLYGON_VERTICES`] vertices
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 8 px uniform stroke on a 240×80 non-square element
    /// let path = Shape::polyline_px(
    ///     &[(0.05, 0.5), (0.5, 0.5), (0.5, 0.85)],
    ///     8.0,
    ///     JoinStyle::Round,
    ///     240.0,
    ///     80.0,
    /// )?;
    /// ```
    pub fn polyline_px(
        points: &[(f32, f32)],
        width_px: f32,
        join: JoinStyle,
        element_width: f32,
        element_height: f32,
    ) -> Result<Self, ShapeError> {
        if points.len() < 2 {
            return Err(ShapeError::TooFewVertices {
                count: points.len(),
            });
        }
        if !width_px.is_finite()
            || width_px <= 0.0
            || !element_width.is_finite()
            || element_width <= 0.0
            || !element_height.is_finite()
            || element_height <= 0.0
        {
            return Err(ShapeError::CollinearVertices);
        }
        Self::build_polyline_outline(points, width_px, join, element_width, element_height)
    }

    fn build_polyline_outline(
        points: &[(f32, f32)],
        width: f32,
        join: JoinStyle,
        scale_x: f32,
        scale_y: f32,
    ) -> Result<Self, ShapeError> {
        if points.len() < 2 {
            return Err(ShapeError::TooFewVertices {
                count: points.len(),
            });
        }

        let n = points.len();
        let half_width = width * 0.5;
        let scaled: Vec<(f32, f32)> = points
            .iter()
            .map(|&(px, py)| (px * scale_x, py * scale_y))
            .collect();

        // Unit direction and left normal (+90° in Y-down) for each segment.
        let mut dirs: Vec<(f32, f32)> = Vec::with_capacity(n - 1);
        for i in 0..(n - 1) {
            let dx = scaled[i + 1].0 - scaled[i].0;
            let dy = scaled[i + 1].1 - scaled[i].1;
            let len = dx.hypot(dy);
            if len > 1e-6 {
                dirs.push((dx / len, dy / len));
            } else {
                dirs.push(dirs.last().copied().unwrap_or((1.0, 0.0)));
            }
        }
        let normals: Vec<(f32, f32)> = dirs.iter().map(|&(dx, dy)| (-dy, dx)).collect();

        // Build both sides in forward polyline order; side_b is reversed when
        // assembling the closed polygon outline.
        let mut side_a: Vec<((f32, f32), f32)> = Vec::with_capacity(n);
        let mut side_b: Vec<((f32, f32), f32)> = Vec::with_capacity(n);

        // Start cap (flat)
        let p0 = scaled[0];
        let n0 = normals[0];
        side_a.push(((p0.0 + n0.0 * half_width, p0.1 + n0.1 * half_width), 0.0));
        side_b.push(((p0.0 - n0.0 * half_width, p0.1 - n0.1 * half_width), 0.0));

        // Interior joins
        for i in 1..(n - 1) {
            let p = scaled[i];
            let d_in = dirs[i - 1];
            let d_out = dirs[i];
            let n_in = normals[i - 1];
            let n_out = normals[i];

            let cross = d_in.0 * d_out.1 - d_in.1 * d_out.0;
            let dot = (d_in.0 * d_out.0 + d_in.1 * d_out.1).clamp(-1.0, 1.0);

            // Straight continuation: no corner bend.
            if cross.abs() < 1e-5 && dot >= 0.0 {
                side_a.push(((p.0 + n_in.0 * half_width, p.1 + n_in.1 * half_width), 0.0));
                side_b.push(((p.0 - n_in.0 * half_width, p.1 - n_in.1 * half_width), 0.0));
                continue;
            }

            // 180° reversal: cap with flat bevel or exact semicircular round join.
            let denom = 1.0 + dot;
            if denom < 1e-6 {
                match join {
                    JoinStyle::Round => {
                        let c_a = (
                            p.0 + (n_in.0 + d_in.0) * half_width,
                            p.1 + (n_in.1 + d_in.1) * half_width,
                        );
                        let c_b = (
                            p.0 + (-n_in.0 + d_in.0) * half_width,
                            p.1 + (-n_in.1 + d_in.1) * half_width,
                        );
                        side_a.push((c_a, half_width));
                        side_a.push((c_b, half_width));
                        side_b.push(((p.0 - n_in.0 * half_width, p.1 - n_in.1 * half_width), 0.0));
                    }
                    JoinStyle::Miter | JoinStyle::Bevel => {
                        side_a.push(((p.0 + n_in.0 * half_width, p.1 + n_in.1 * half_width), 0.0));
                        side_a.push((
                            (p.0 + n_out.0 * half_width, p.1 + n_out.1 * half_width),
                            0.0,
                        ));
                        side_b.push(((p.0 - n_in.0 * half_width, p.1 - n_in.1 * half_width), 0.0));
                    }
                }
                continue;
            }

            // Exact miter offset vector for the +normal side; negate for -normal.
            let miter_x = (n_in.0 + n_out.0) / denom;
            let miter_y = (n_in.1 + n_out.1) / denom;
            let miter_ratio = miter_x.hypot(miter_y);

            // cross > 0 turns toward +n_in, so -normal (side_b) is the outer corner;
            // cross < 0 turns toward -n_in, so +normal (side_a) is the outer corner.
            let outer_is_a = cross < 0.0;
            let outer_sign = if outer_is_a { 1.0_f32 } else { -1.0_f32 };
            let inner_sign = -outer_sign;

            // Inner corner: exact intersection, clamped at POLYLINE_MITER_LIMIT on
            // extreme hairpins so it cannot overshoot opposite edges.
            let inner_scale = if miter_ratio > POLYLINE_MITER_LIMIT {
                half_width * (POLYLINE_MITER_LIMIT / miter_ratio)
            } else {
                half_width
            };
            let inner_pt = (
                p.0 + inner_sign * miter_x * inner_scale,
                p.1 + inner_sign * miter_y * inner_scale,
            );

            // Outer corner vertices (in forward polyline order).
            let mut outer_pts: [((f32, f32), f32); 2] = [((0.0, 0.0), 0.0); 2];
            let outer_count = match join {
                JoinStyle::Miter if miter_ratio <= POLYLINE_MITER_LIMIT => {
                    outer_pts[0] = (
                        (
                            p.0 + outer_sign * miter_x * half_width,
                            p.1 + outer_sign * miter_y * half_width,
                        ),
                        0.0,
                    );
                    1
                }
                JoinStyle::Miter | JoinStyle::Bevel => {
                    outer_pts[0] = (
                        (
                            p.0 + outer_sign * n_in.0 * half_width,
                            p.1 + outer_sign * n_in.1 * half_width,
                        ),
                        0.0,
                    );
                    outer_pts[1] = (
                        (
                            p.0 + outer_sign * n_out.0 * half_width,
                            p.1 + outer_sign * n_out.1 * half_width,
                        ),
                        0.0,
                    );
                    2
                }
                JoinStyle::Round if miter_ratio <= POLYLINE_MITER_LIMIT => {
                    // At the exact miter vertex, sd_polygon_rounded places the
                    // circular arc of radius `half_width` centered at `p`.
                    outer_pts[0] = (
                        (
                            p.0 + outer_sign * miter_x * half_width,
                            p.1 + outer_sign * miter_y * half_width,
                        ),
                        half_width,
                    );
                    1
                }
                JoinStyle::Round => {
                    // Ultra-acute hairpin past the miter limit: two tangent-capped
                    // vertices at distance `half_width * tan(turn / 4)` along each
                    // outer edge meet tangentially on the circle `(p, half_width)`.
                    let turn = dot.acos();
                    let t = half_width * (turn * 0.25).tan();
                    outer_pts[0] = (
                        (
                            p.0 + outer_sign * n_in.0 * half_width + d_in.0 * t,
                            p.1 + outer_sign * n_in.1 * half_width + d_in.1 * t,
                        ),
                        half_width,
                    );
                    outer_pts[1] = (
                        (
                            p.0 + outer_sign * n_out.0 * half_width - d_out.0 * t,
                            p.1 + outer_sign * n_out.1 * half_width - d_out.1 * t,
                        ),
                        half_width,
                    );
                    2
                }
            };

            if outer_is_a {
                side_a.extend_from_slice(&outer_pts[..outer_count]);
                side_b.push((inner_pt, 0.0));
            } else {
                side_a.push((inner_pt, 0.0));
                side_b.extend_from_slice(&outer_pts[..outer_count]);
            }
        }

        // End cap (flat)
        let pn = scaled[n - 1];
        let nn = normals[n - 2];
        side_a.push(((pn.0 + nn.0 * half_width, pn.1 + nn.1 * half_width), 0.0));
        side_b.push(((pn.0 - nn.0 * half_width, pn.1 - nn.1 * half_width), 0.0));

        let total = side_a.len() + side_b.len();
        if total > MAX_POLYGON_VERTICES {
            return Err(ShapeError::TooManyVertices {
                count: total,
                max: MAX_POLYGON_VERTICES,
            });
        }

        // Polygon corner radii scale by `min(width, height)` in the shader.
        let radius_scale = scale_x.min(scale_y);
        let mut vertices = [(0.0f32, 0.0f32); MAX_POLYGON_VERTICES];
        let mut radii = [0.0f32; MAX_POLYGON_VERTICES];
        for (idx, (v, r)) in side_a
            .into_iter()
            .chain(side_b.into_iter().rev())
            .enumerate()
        {
            vertices[idx] = (v.0 / scale_x, v.1 / scale_y);
            radii[idx] = r / radius_scale;
        }

        Ok(Self::Polygon(Box::new(PolygonShape {
            vertices,
            radii,
            count: total as u8,
        })))
    }

    // ========================================================================
    // Query Methods
    // ========================================================================

    /// Returns the number of vertices if this is a polygon, 0 otherwise.
    #[inline]
    pub fn vertex_count(&self) -> usize {
        match self {
            Self::Polygon(poly) => poly.count as usize,
            Self::RoundedRect | Self::Ellipse | Self::Line { .. } | Self::Arc { .. } => 0,
        }
    }

    /// Returns true if this shape requires polygon data in the GPU buffer.
    #[inline]
    pub const fn needs_polygon_buffer(&self) -> bool {
        matches!(
            self,
            Self::Polygon(_) | Self::Line { .. } | Self::Arc { .. }
        )
    }

    /// Returns the shape type ID for shader dispatch.
    ///
    /// - 0: RoundedRect
    /// - 1: Ellipse
    /// - 2: Polygon
    /// - 3: Line
    /// - 4: Arc
    #[inline]
    pub const fn shape_type_id(&self) -> u8 {
        match self {
            Self::RoundedRect => 0,
            Self::Ellipse => 1,
            Self::Polygon(_) => 2,
            Self::Line { .. } => 3,
            Self::Arc { .. } => 4,
        }
    }

    // ========================================================================
    // Validation
    // ========================================================================

    /// Validates polygon vertices for common errors.
    fn validate_polygon(verts: &[(f32, f32)]) -> Result<(), ShapeError> {
        if verts.len() < 3 {
            return Err(ShapeError::TooFewVertices { count: verts.len() });
        }
        if verts.len() > MAX_POLYGON_VERTICES {
            return Err(ShapeError::TooManyVertices {
                count: verts.len(),
                max: MAX_POLYGON_VERTICES,
            });
        }

        // Check for collinear vertices (zero signed area)
        let mut signed_area = 0.0f32;
        let n = verts.len();
        for i in 0..n {
            let j = (i + 1) % n;
            signed_area += verts[i].0 * verts[j].1;
            signed_area -= verts[j].0 * verts[i].1;
        }
        if signed_area.abs() < 1e-10 {
            return Err(ShapeError::CollinearVertices);
        }

        // Check for self-intersection (any two non-adjacent edges cross)
        for i in 0..n {
            let a1 = verts[i];
            let a2 = verts[(i + 1) % n];
            for j in (i + 2)..n {
                // Skip adjacent edges
                if j == (i + n - 1) % n || (i == 0 && j == n - 1) {
                    continue;
                }
                let b1 = verts[j];
                let b2 = verts[(j + 1) % n];
                if Self::segments_intersect(a1, a2, b1, b2) {
                    return Err(ShapeError::SelfIntersecting);
                }
            }
        }

        Ok(())
    }

    /// Check if two line segments intersect (excluding endpoints).
    fn segments_intersect(a1: (f32, f32), a2: (f32, f32), b1: (f32, f32), b2: (f32, f32)) -> bool {
        fn cross(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
            (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
        }
        let d1 = cross(b1, b2, a1);
        let d2 = cross(b1, b2, a2);
        let d3 = cross(a1, a2, b1);
        let d4 = cross(a1, a2, b2);

        // Segments intersect if points are on opposite sides
        ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
            && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    /// A short tooltip with capsule corners: the pointer base is clamped to
    /// the straight run between the arcs and stays centred on it.
    #[test]
    fn callout_pointer_base_stays_between_the_corners() {
        let (w, h) = (50.0, 32.5);
        let shape = CalloutConfig::new(Edge::Bottom)
            .pointer_size(30.0, 6.5)
            .corner_radius(13.0)
            .build(w, h);
        let Shape::Polygon(poly) = shape else {
            panic!("a callout is a polygon");
        };
        let PolygonShape {
            vertices,
            count,
            radii,
        } = *poly;
        assert_eq!(count, 7);
        // Base vertices are 3 (right) and 5 (left), in normalized x.
        let (right, left) = (vertices[3].0 * w, vertices[5].0 * w);
        assert!(
            left >= 13.0 - 1e-3 && right <= w - 13.0 + 1e-3,
            "base {left}..{right}"
        );
        assert!(
            (right - left - 24.0).abs() < 1e-3,
            "base width {}",
            right - left
        );
        assert!(((left + right) / 2.0 - 25.0).abs() < 1e-3, "base centre");
        // The apex rounds by at most half the pointer's height.
        assert!(radii[4] * w.min(h) <= 6.5 * 0.5 + 1e-3);
    }

    /// A wide callout keeps the pointer it asked for, at its position.
    #[test]
    fn callout_pointer_keeps_its_size_when_it_fits() {
        let (w, h) = (119.0, 32.5);
        let shape = CalloutConfig::new(Edge::Bottom)
            .pointer_size(30.0, 6.5)
            .corner_radius(13.0)
            .position(0.3)
            .build(w, h);
        let Shape::Polygon(poly) = shape else {
            panic!("a callout is a polygon");
        };
        let vertices = poly.vertices;
        let (right, left) = (vertices[3].0 * w, vertices[5].0 * w);
        assert!((right - left - 30.0).abs() < 1e-3);
        assert!(((left + right) / 2.0 - 0.3 * w).abs() < 1e-3);
    }

    use super::*;

    #[test]
    fn test_shape_default_is_rounded_rect() {
        assert_eq!(Shape::default(), Shape::RoundedRect);
    }

    #[test]
    fn test_triangle_directions() {
        let up = Shape::triangle(TriangleDirection::Up);
        let down = Shape::triangle(TriangleDirection::Down);
        let left = Shape::triangle(TriangleDirection::Left);
        let right = Shape::triangle(TriangleDirection::Right);

        // All should be polygons with 3 vertices
        assert_eq!(up.vertex_count(), 3);
        assert_eq!(down.vertex_count(), 3);
        assert_eq!(left.vertex_count(), 3);
        assert_eq!(right.vertex_count(), 3);

        // Shape type should be 2 (Polygon)
        assert_eq!(up.shape_type_id(), 2);
    }

    #[test]
    fn test_regular_polygon_vertices() {
        let hex = Shape::hexagon();
        assert_eq!(hex.vertex_count(), 6);

        let oct = Shape::octagon();
        assert_eq!(oct.vertex_count(), 8);

        // Minimum sides is 3
        let tri = Shape::regular_polygon(2);
        assert_eq!(tri.vertex_count(), 3);

        // Maximum sides is 24
        let max = Shape::regular_polygon(30);
        assert_eq!(max.vertex_count(), 24);
    }

    #[test]
    fn test_star_vertices() {
        // 5-pointed star has 10 vertices (5 outer + 5 inner)
        let star5 = Shape::star(5, 0.4);
        assert_eq!(star5.vertex_count(), 10);

        // 3-pointed star has 6 vertices
        let star3 = Shape::star(3, 0.4);
        assert_eq!(star3.vertex_count(), 6);

        // Max 12-pointed star (24 vertices)
        let star12 = Shape::star(12, 0.4);
        assert_eq!(star12.vertex_count(), 24);

        // Clamped to max
        let star_big = Shape::star(20, 0.4);
        assert_eq!(star_big.vertex_count(), 24); // 12 points max = 24 vertices
    }

    #[test]
    fn test_callout_config() {
        let shape = CalloutConfig::new(Edge::Top)
            .position(0.5)
            .pointer_size(12.0, 8.0)
            .corner_radius(6.0)
            .build(200.0, 100.0);

        assert_eq!(shape.vertex_count(), 7);
        assert_eq!(shape.shape_type_id(), 2);
    }

    #[test]
    fn test_callout_position_clamping() {
        // Position too low should clamp to 0.1
        let low = CalloutConfig::new(Edge::Top)
            .position(0.0)
            .build(100.0, 100.0);
        if let Shape::Polygon(poly) = low {
            // The apex vertex should be at clamped position
            assert!((poly.vertices[2].0 - 0.1).abs() < 0.001);
        }

        // Position too high should clamp to 0.9
        let high = CalloutConfig::new(Edge::Top)
            .position(1.0)
            .build(100.0, 100.0);
        if let Shape::Polygon(poly) = high {
            assert!((poly.vertices[2].0 - 0.9).abs() < 0.001);
        }
    }

    #[test]
    fn test_diamond_vertices() {
        let diamond = Shape::diamond();
        assert_eq!(diamond.vertex_count(), 4);
    }

    #[test]
    fn test_chevron_vertices() {
        let chevron = Shape::chevron(TriangleDirection::Right, 0.25);
        assert_eq!(chevron.vertex_count(), 6);
    }

    #[test]
    fn test_arrow_vertices() {
        let arrow = Shape::arrow(TriangleDirection::Right, 0.3);
        assert_eq!(arrow.vertex_count(), 7);
    }

    #[test]
    fn test_line_shapes() {
        let h = Shape::line_horizontal();
        let v = Shape::line_vertical();
        let dd = Shape::line_diagonal_down();
        let du = Shape::line_diagonal_up();

        // Lines have shape type 3
        assert_eq!(h.shape_type_id(), 3);
        assert_eq!(v.shape_type_id(), 3);
        assert_eq!(dd.shape_type_id(), 3);
        assert_eq!(du.shape_type_id(), 3);

        // Lines have 0 vertices (they use start/end points)
        assert_eq!(h.vertex_count(), 0);
    }

    #[test]
    fn test_custom_line() {
        let line = Shape::line((0.1, 0.2), (0.9, 0.8), CapStyle::Flat);
        if let Shape::Line {
            start,
            end,
            cap,
            thickness,
        } = line
        {
            assert!((start.0 - 0.1).abs() < 0.001);
            assert!((start.1 - 0.2).abs() < 0.001);
            assert!((end.0 - 0.9).abs() < 0.001);
            assert!((end.1 - 0.8).abs() < 0.001);
            assert_eq!(cap, CapStyle::Flat);
            assert!((thickness - 1.0).abs() < 0.001); // Default thickness
        } else {
            panic!("Expected Line variant");
        }
    }

    #[test]
    fn test_line_thickness() {
        // Default thickness is 1.0
        let line = Shape::line_horizontal();
        if let Shape::Line { thickness, .. } = line {
            assert!((thickness - 1.0).abs() < 0.001);
        }

        // Builder sets custom thickness
        let thick_line = Shape::line_diagonal_down().thickness(4.0);
        if let Shape::Line { thickness, .. } = thick_line {
            assert!((thickness - 4.0).abs() < 0.001);
        }

        // thickness() on non-line shape returns unchanged
        let rect = Shape::RoundedRect.thickness(10.0);
        assert_eq!(rect, Shape::RoundedRect);
    }

    #[test]
    fn test_pill_is_ellipse() {
        let pill = Shape::pill();
        assert_eq!(pill, Shape::Ellipse);
    }

    #[test]
    fn test_polygon_validation() {
        // Too few vertices
        let result = Shape::polygon(&[(0.0, 0.0), (1.0, 0.0)]);
        assert!(matches!(
            result,
            Err(ShapeError::TooFewVertices { count: 2 })
        ));

        // Too many vertices
        let too_many: Vec<_> = (0..30).map(|i| (i as f32 * 0.1, 0.0)).collect();
        let result = Shape::polygon(&too_many);
        assert!(matches!(
            result,
            Err(ShapeError::TooManyVertices { count: 30, max: 24 })
        ));

        // Collinear vertices
        let result = Shape::polygon(&[(0.0, 0.0), (0.5, 0.0), (1.0, 0.0)]);
        assert!(matches!(result, Err(ShapeError::CollinearVertices)));

        // Valid triangle
        let result = Shape::polygon(&[(0.5, 0.0), (0.0, 1.0), (1.0, 1.0)]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_polygon_rounded_mismatched_radii() {
        let result = Shape::polygon_rounded(
            &[(0.5, 0.0), (0.0, 1.0), (1.0, 1.0)],
            &[4.0, 4.0], // Only 2 radii for 3 vertices
        );
        assert!(matches!(
            result,
            Err(ShapeError::MismatchedRadii {
                vertices: 3,
                radii: 2
            })
        ));
    }

    #[test]
    fn test_stroke_pattern() {
        let solid = StrokePattern::SOLID;
        assert!(solid.is_solid());

        let dashed = StrokePattern::dashed(8.0, 4.0);
        assert!(!dashed.is_solid());
        assert!((dashed.dash - 8.0).abs() < 0.001);
        assert!((dashed.gap - 4.0).abs() < 0.001);

        let dotted = StrokePattern::dotted(3.0);
        assert!(!dotted.is_solid());
        assert!((dotted.dash - 3.0).abs() < 0.001);
        assert!((dotted.gap - 3.0).abs() < 0.001);

        let animated = StrokePattern::dashed(4.0, 4.0).with_offset(10.0);
        assert!((animated.offset - 10.0).abs() < 0.001);
    }

    #[test]
    fn test_stroke_pattern_default() {
        let default = StrokePattern::default();
        assert_eq!(default, StrokePattern::SOLID);
    }

    #[test]
    fn test_polyline() {
        // Valid polyline
        let result = Shape::polyline(
            &[(0.0, 0.5), (0.5, 0.5), (0.5, 0.0), (1.0, 0.0)],
            0.05,
            JoinStyle::Miter,
        );
        assert!(result.is_ok());
        let shape = result.unwrap();
        // 4 points → 8 polygon vertices
        assert_eq!(shape.vertex_count(), 8);

        // Too few points
        let result = Shape::polyline(&[(0.0, 0.0)], 0.05, JoinStyle::Miter);
        assert!(matches!(
            result,
            Err(ShapeError::TooFewVertices { count: 1 })
        ));
    }

    /// Each point puts one outline vertex on either side, so the last point a
    /// polygon holds is its 12th; a 13th is refused, never written past the
    /// vertex array.
    #[test]
    fn polyline_holds_twelve_points_and_refuses_thirteen() {
        let points =
            |n: usize| -> Vec<(f32, f32)> { (0..n).map(|i| (i as f32 / n as f32, 0.5)).collect() };

        let twelve = Shape::polyline(&points(12), 0.05, JoinStyle::Miter)
            .expect("12 points fill the 24 vertices exactly");
        assert_eq!(twelve.vertex_count(), MAX_POLYGON_VERTICES);

        assert_eq!(
            Shape::polyline(&points(13), 0.05, JoinStyle::Miter),
            Err(ShapeError::TooManyVertices {
                count: 26,
                max: MAX_POLYGON_VERTICES
            })
        );
    }

    #[test]
    fn polyline_miter_join_keeps_exact_stroke_width_at_right_angle() {
        let Shape::Polygon(poly) =
            Shape::polyline(&[(0.0, 0.5), (0.5, 0.5), (0.5, 1.0)], 0.2, JoinStyle::Miter)
                .expect("right-angle miter")
        else {
            panic!("polyline produces a polygon");
        };
        assert_eq!(poly.count, 6);
        let verts = &poly.vertices[..6];
        // Inner corner at (0.4, 0.6), outer miter tip at (0.6, 0.4) — both exactly
        // half_width (0.1) from both segments, with zero corner radii.
        let approx =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4;
        assert!(approx(verts[1], (0.4, 0.6)), "inner corner {:?}", verts[1]);
        assert!(approx(verts[4], (0.6, 0.4)), "outer miter {:?}", verts[4]);
        assert!(poly.radii[..6].iter().all(|&r| r == 0.0));
    }

    #[test]
    fn polyline_bevel_join_cuts_outer_corner_with_two_vertices() {
        let Shape::Polygon(poly) =
            Shape::polyline(&[(0.0, 0.5), (0.5, 0.5), (0.5, 1.0)], 0.2, JoinStyle::Bevel)
                .expect("right-angle bevel")
        else {
            panic!("polyline produces a polygon");
        };
        // 3 points * 2 + 1 outer bevel corner = 7 vertices.
        assert_eq!(poly.count, 7);
        let verts = &poly.vertices[..7];
        let approx =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4;
        // Inner corner stays at (0.4, 0.6); outer side (reversed) walks
        // (0.6, 1.0) -> (0.6, 0.5) -> (0.5, 0.4) -> (0.0, 0.4).
        assert!(approx(verts[1], (0.4, 0.6)), "inner corner {:?}", verts[1]);
        assert!(approx(verts[4], (0.6, 0.5)), "bevel out {:?}", verts[4]);
        assert!(approx(verts[5], (0.5, 0.4)), "bevel in {:?}", verts[5]);
        assert!(poly.radii[..7].iter().all(|&r| r == 0.0));
    }

    #[test]
    fn polyline_round_join_sets_half_width_radius_on_outer_miter_only() {
        let Shape::Polygon(poly) =
            Shape::polyline(&[(0.0, 0.5), (0.5, 0.5), (0.5, 1.0)], 0.2, JoinStyle::Round)
                .expect("right-angle round")
        else {
            panic!("polyline produces a polygon");
        };
        assert_eq!(poly.count, 6);
        let approx =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4;
        // Outer miter at index 4 gets radius == half_width (0.1), so sd_polygon_rounded
        // centers its circular arc on (0.5, 0.5). Every other vertex stays sharp.
        assert!(approx(poly.vertices[4], (0.6, 0.4)));
        assert!((poly.radii[4] - 0.1).abs() < 1e-5);
        for (i, &r) in poly.radii[..6].iter().enumerate() {
            if i != 4 {
                assert_eq!(r, 0.0, "non-outer vertex {i} must have radius 0");
            }
        }
    }

    #[test]
    fn polyline_miter_limit_falls_back_to_bevel_on_acute_hairpin() {
        // Interior angle ~11.4° (miter_ratio ~10.05 > POLYLINE_MITER_LIMIT = 4.0).
        let hairpin = &[(0.0, 0.4), (0.8, 0.5), (0.0, 0.6)];
        let Shape::Polygon(miter) =
            Shape::polyline(hairpin, 0.08, JoinStyle::Miter).expect("hairpin miter")
        else {
            panic!("polyline produces a polygon");
        };
        let Shape::Polygon(bevel) =
            Shape::polyline(hairpin, 0.08, JoinStyle::Bevel).expect("hairpin bevel")
        else {
            panic!("polyline produces a polygon");
        };
        // Past the miter limit, Miter produces the exact same 7-vertex beveled outline.
        assert_eq!(miter.count, 7);
        assert_eq!(miter.count, bevel.count);
        for i in 0..7 {
            assert!((miter.vertices[i].0 - bevel.vertices[i].0).abs() < 1e-5);
            assert!((miter.vertices[i].1 - bevel.vertices[i].1).abs() < 1e-5);
        }

        // Round on the same acute hairpin uses 2 tangent-capped vertices with radius half_width.
        let Shape::Polygon(round) =
            Shape::polyline(hairpin, 0.08, JoinStyle::Round).expect("hairpin round")
        else {
            panic!("polyline produces a polygon");
        };
        assert_eq!(round.count, 7);
        let rounded_count = round.radii[..7]
            .iter()
            .filter(|&&r| (r - 0.04).abs() < 1e-5)
            .count();
        assert_eq!(rounded_count, 2);
    }

    #[test]
    fn polyline_bevel_respects_max_polygon_vertices() {
        // 10-point zigzag has 8 bends -> 20 + 8 = 28 > 24 vertices under Bevel.
        let zigzag: Vec<(f32, f32)> = (0..10)
            .map(|i| (i as f32 / 9.0, if i % 2 == 0 { 0.2 } else { 0.8 }))
            .collect();
        assert_eq!(
            Shape::polyline(&zigzag, 0.04, JoinStyle::Bevel),
            Err(ShapeError::TooManyVertices {
                count: 28,
                max: MAX_POLYGON_VERTICES
            })
        );
    }

    #[test]
    fn polyline_px_keeps_uniform_pixel_width_on_non_square_box() {
        // 3:1 element (240 × 80) with 12 px L-bend: horizontal and vertical
        // legs must both span exactly 12 px after scaling by (240, 80).
        let (w, h, stroke) = (240.0_f32, 80.0_f32, 12.0_f32);
        let Shape::Polygon(poly) = Shape::polyline_px(
            &[(0.1, 0.5), (0.5, 0.5), (0.5, 0.9)],
            stroke,
            JoinStyle::Miter,
            w,
            h,
        )
        .expect("valid polyline_px") else {
            panic!("polyline_px produces a polygon");
        };
        assert_eq!(poly.count, 6);
        let px: Vec<(f32, f32)> = poly.vertices[..6]
            .iter()
            .map(|&(vx, vy)| (vx * w, vy * h))
            .collect();
        // Start cap at (24, 40) -> Y spans 34..=46 (12 px)
        assert!((px[0].0 - 24.0).abs() < 1e-4 && (px[0].1 - 46.0).abs() < 1e-4);
        assert!((px[5].0 - 24.0).abs() < 1e-4 && (px[5].1 - 34.0).abs() < 1e-4);
        // End cap at (120, 72) -> X spans 114..=126 (12 px)
        assert!((px[2].0 - 114.0).abs() < 1e-4 && (px[2].1 - 72.0).abs() < 1e-4);
        assert!((px[3].0 - 126.0).abs() < 1e-4 && (px[3].1 - 72.0).abs() < 1e-4);
        // Inner/outer miter at (120, 40) ± 6 px
        assert!((px[1].0 - 114.0).abs() < 1e-4 && (px[1].1 - 46.0).abs() < 1e-4);
        assert!((px[4].0 - 126.0).abs() < 1e-4 && (px[4].1 - 34.0).abs() < 1e-4);
    }

    #[test]
    fn polyline_px_round_join_scales_radius_by_min_dimension() {
        let (w, h, stroke) = (240.0_f32, 80.0_f32, 12.0_f32);
        let Shape::Polygon(poly) = Shape::polyline_px(
            &[(0.1, 0.5), (0.5, 0.5), (0.5, 0.9)],
            stroke,
            JoinStyle::Round,
            w,
            h,
        )
        .expect("valid round polyline_px") else {
            panic!("polyline_px produces a polygon");
        };
        // Outer miter at index 4 gets radius = (stroke / 2) / min(w, h) = 6 / 80 = 0.075,
        // which multiplies by min(w, h) = 80 in sdf.wgsl back to an exact 6 px arc.
        let expected_r = (stroke * 0.5) / w.min(h);
        assert!((poly.radii[4] - expected_r).abs() < 1e-5);
        for &i in &[0usize, 1, 2, 3, 5] {
            assert_eq!(poly.radii[i], 0.0);
        }
    }

    #[test]
    fn polyline_px_matches_normalized_polyline_on_square_box() {
        let pts = &[(0.1, 0.2), (0.5, 0.8), (0.9, 0.3)];
        let Shape::Polygon(norm) = Shape::polyline(pts, 0.1, JoinStyle::Round).expect("normalized")
        else {
            panic!("polygon");
        };
        let Shape::Polygon(px) =
            Shape::polyline_px(pts, 10.0, JoinStyle::Round, 100.0, 100.0).expect("pixel")
        else {
            panic!("polygon");
        };
        assert_eq!(norm.count, px.count);
        for i in 0..usize::from(norm.count) {
            assert!((norm.vertices[i].0 - px.vertices[i].0).abs() < 1e-5);
            assert!((norm.vertices[i].1 - px.vertices[i].1).abs() < 1e-5);
            assert!((norm.radii[i] - px.radii[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn polyline_px_validates_inputs() {
        let pts = &[(0.1, 0.5), (0.9, 0.5)];
        assert_eq!(
            Shape::polyline_px(&[(0.5, 0.5)], 4.0, JoinStyle::Miter, 100.0, 50.0),
            Err(ShapeError::TooFewVertices { count: 1 })
        );
        assert_eq!(
            Shape::polyline_px(pts, 0.0, JoinStyle::Miter, 100.0, 50.0),
            Err(ShapeError::CollinearVertices)
        );
        assert_eq!(
            Shape::polyline_px(pts, 4.0, JoinStyle::Miter, 0.0, 50.0),
            Err(ShapeError::CollinearVertices)
        );
        assert_eq!(
            Shape::polyline_px(pts, 4.0, JoinStyle::Miter, 100.0, f32::NAN),
            Err(ShapeError::CollinearVertices)
        );
    }

    #[test]
    fn test_shape_error_display() {
        let err = ShapeError::TooFewVertices { count: 2 };
        assert_eq!(
            err.to_string(),
            "polygon requires at least 3 vertices, got 2"
        );

        let err = ShapeError::TooManyVertices { count: 30, max: 24 };
        assert_eq!(err.to_string(), "polygon has 30 vertices, maximum is 24");

        let err = ShapeError::MismatchedRadii {
            vertices: 4,
            radii: 3,
        };
        assert_eq!(err.to_string(), "polygon has 4 vertices but 3 radii");

        let err = ShapeError::CollinearVertices;
        assert_eq!(
            err.to_string(),
            "polygon vertices are collinear (zero area)"
        );

        let err = ShapeError::SelfIntersecting;
        assert_eq!(
            err.to_string(),
            "polygon edges intersect (self-intersecting)"
        );
    }

    #[test]
    fn test_needs_polygon_buffer() {
        assert!(!Shape::RoundedRect.needs_polygon_buffer());
        assert!(!Shape::Ellipse.needs_polygon_buffer());
        assert!(Shape::line_horizontal().needs_polygon_buffer());
        assert!(Shape::triangle(TriangleDirection::Up).needs_polygon_buffer());
        assert!(Shape::arc(0.0, 1.0, 0.5, 1.0).needs_polygon_buffer());
    }

    #[test]
    fn test_shape_type_ids() {
        assert_eq!(Shape::RoundedRect.shape_type_id(), 0);
        assert_eq!(Shape::Ellipse.shape_type_id(), 1);
        assert_eq!(Shape::triangle(TriangleDirection::Up).shape_type_id(), 2);
        assert_eq!(Shape::line_horizontal().shape_type_id(), 3);
        assert_eq!(Shape::arc(0.0, 1.0, 0.5, 1.0).shape_type_id(), 4);
    }

    // ========================================================================
    // Arc Tests
    // ========================================================================

    #[test]
    fn test_arc_basic() {
        let arc = Shape::arc(0.0, TAU * 0.75, 0.8, 1.0);
        if let Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
            cap,
        } = arc
        {
            assert!((start_angle - 0.0).abs() < 0.001);
            assert!((sweep_angle - TAU * 0.75).abs() < 0.001);
            assert!((inner_radius - 0.8).abs() < 0.001);
            assert!((outer_radius - 1.0).abs() < 0.001);
            assert_eq!(cap, CapStyle::Flat);
        } else {
            panic!("Expected Arc variant");
        }

        let rounded = Shape::arc(0.0, TAU * 0.75, 0.8, 1.0).cap(CapStyle::Round);
        if let Shape::Arc { cap, .. } = rounded {
            assert_eq!(cap, CapStyle::Round);
        } else {
            panic!("Expected Arc variant");
        }
    }

    #[test]
    fn test_arc_clamping() {
        // Sweep clamped to [0, TAU]
        let arc = Shape::arc(0.0, TAU + 1.0, 0.5, 1.0);
        if let Shape::Arc { sweep_angle, .. } = arc {
            assert!((sweep_angle - TAU).abs() < 0.001);
        }

        // Negative sweep clamped to 0
        let arc = Shape::arc(0.0, -1.0, 0.5, 1.0);
        if let Shape::Arc { sweep_angle, .. } = arc {
            assert!((sweep_angle - 0.0).abs() < 0.001);
        }

        // Inner radius clamped to [0, 1]
        let arc = Shape::arc(0.0, 1.0, -0.5, 1.0);
        if let Shape::Arc { inner_radius, .. } = arc {
            assert!((inner_radius - 0.0).abs() < 0.001);
        }

        // Outer radius clamped to >= inner
        let arc = Shape::arc(0.0, 1.0, 0.8, 0.5);
        if let Shape::Arc {
            inner_radius,
            outer_radius,
            ..
        } = arc
        {
            assert!((inner_radius - 0.8).abs() < 0.001);
            assert!((outer_radius - 0.8).abs() < 0.001);
        }
    }

    #[test]
    fn test_arc_shape_properties() {
        let arc = Shape::arc(0.0, 1.0, 0.5, 1.0);
        assert_eq!(arc.shape_type_id(), 4);
        assert_eq!(arc.vertex_count(), 0);
        assert!(arc.needs_polygon_buffer());
    }

    #[test]
    fn test_progress_ring() {
        let ring = Shape::progress_ring(0.75);
        if let Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
            ..
        } = ring
        {
            assert!((start_angle - 0.0).abs() < 0.001);
            assert!((sweep_angle - TAU * 0.75).abs() < 0.001);
            assert!((inner_radius - 0.75).abs() < 0.001);
            assert!((outer_radius - 1.0).abs() < 0.001);
        } else {
            panic!("Expected Arc variant");
        }
    }

    #[test]
    fn test_progress_ring_clamping() {
        let ring = Shape::progress_ring(1.5);
        if let Shape::Arc { sweep_angle, .. } = ring {
            assert!((sweep_angle - TAU).abs() < 0.001);
        }

        let ring = Shape::progress_ring(-0.5);
        if let Shape::Arc { sweep_angle, .. } = ring {
            assert!((sweep_angle - 0.0).abs() < 0.001);
        }
    }

    #[test]
    fn test_semicircle() {
        use std::f32::consts::PI;

        let down = Shape::semicircle(TriangleDirection::Down);
        if let Shape::Arc {
            sweep_angle,
            inner_radius,
            outer_radius,
            ..
        } = down
        {
            assert!((sweep_angle - PI).abs() < 0.001);
            assert!((inner_radius - 0.0).abs() < 0.001);
            assert!((outer_radius - 1.0).abs() < 0.001);
        } else {
            panic!("Expected Arc variant");
        }

        // All directions should produce PI-sweep arcs
        for dir in [
            TriangleDirection::Up,
            TriangleDirection::Down,
            TriangleDirection::Left,
            TriangleDirection::Right,
        ] {
            let semi = Shape::semicircle(dir);
            if let Shape::Arc { sweep_angle, .. } = semi {
                assert!((sweep_angle - PI).abs() < 0.001, "direction {dir:?}");
            }
        }
    }

    #[test]
    fn test_pie_slice() {
        let pie = Shape::pie_slice(0.5, 1.0);
        if let Shape::Arc {
            start_angle,
            sweep_angle,
            inner_radius,
            outer_radius,
            ..
        } = pie
        {
            assert!((start_angle - 0.5).abs() < 0.001);
            assert!((sweep_angle - 1.0).abs() < 0.001);
            assert!((inner_radius - 0.0).abs() < 0.001);
            assert!((outer_radius - 1.0).abs() < 0.001);
        } else {
            panic!("Expected Arc variant");
        }
    }

    // ==========================================================================
    // DeferredShape Tests
    // ==========================================================================

    #[test]
    fn test_deferred_shape_callout_resolve() {
        let config = CalloutConfig::new(Edge::Top)
            .position(0.5)
            .pointer_size(12.0, 8.0)
            .corner_radius(6.0);
        let deferred = DeferredShape::Callout(config);

        let resolved = deferred.resolve(200.0, 100.0);

        // Should produce the same shape as direct CalloutConfig::build
        let direct = config.build(200.0, 100.0);
        assert_eq!(resolved, direct);
    }

    #[test]
    fn test_deferred_shape_callout_all_edges() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let config = CalloutConfig::new(edge).corner_radius(4.0);
            let deferred = DeferredShape::Callout(config);
            let shape = deferred.resolve(150.0, 80.0);
            assert_eq!(shape.vertex_count(), 7);
            assert_eq!(shape.shape_type_id(), 2); // Polygon
        }
    }

    #[test]
    fn test_deferred_shape_callout_matches_direct_build() {
        let config = CalloutConfig::new(Edge::Bottom)
            .position(0.3)
            .pointer_size(16.0, 10.0)
            .corner_radius(8.0);

        let deferred = DeferredShape::Callout(config);
        let from_deferred = deferred.resolve(300.0, 200.0);
        let from_direct = config.build(300.0, 200.0);

        // The two paths should produce identical shapes
        assert_eq!(from_deferred, from_direct);
    }

    #[test]
    fn test_deferred_shape_equality() {
        let config_a = CalloutConfig::new(Edge::Top).corner_radius(4.0);
        let config_b = CalloutConfig::new(Edge::Top).corner_radius(4.0);
        let config_c = CalloutConfig::new(Edge::Bottom).corner_radius(4.0);

        assert_eq!(
            DeferredShape::Callout(config_a),
            DeferredShape::Callout(config_b)
        );
        assert_ne!(
            DeferredShape::Callout(config_a),
            DeferredShape::Callout(config_c)
        );
    }

    #[test]
    fn test_deferred_shape_clone() {
        let config = CalloutConfig::new(Edge::Left).pointer_size(20.0, 12.0);
        let deferred = DeferredShape::Callout(config);
        let cloned = deferred;
        assert_eq!(deferred, cloned);
    }
}
