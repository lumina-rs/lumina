//! Analytical GPU vector paths ([`VectorPath`], [`VectorPathBuilder`],
//! [`FillRule`], [`PathStroke`], [`PathError`]).
//!
//! A [`VectorPath`] stores lowered normalized `[0, 1]²` line and quadratic
//! Bézier segments that evaluate analytically on the GPU inside `sdf.wgsl` and
//! `material.wgsl`, sharing Lumina's single `Shape` chokepoint:
//!
//! - Multi-contour and holed fills using [`FillRule::NonZero`] or [`FillRule::EvenOdd`]
//! - Open and closed curved strokes with uniform logical-pixel width, caps,
//!   joins, and dashed [`StrokePattern`](crate::StrokePattern) support
//! - Zero-dependency SVG `d="..."` path parsing ([`VectorPath::from_svg_d`] and
//!   [`VectorPath::from_svg_d_in_viewbox`]) for CSS `clip-path: path(...)` parity
//! - Full composition with gradients, drop shadows, borders, `clip_shape`,
//!   `alpha_mask`, and translucent backdrop/glass materials
//!
//! # Example
//!
//! ```ignore
//! use lumina::{FillRule, Shape, Style, VectorPath};
//!
//! // Concentric ring with a cutout using EvenOdd fill
//! let ring = VectorPath::from_svg_d_in_viewbox(
//!     "M 2 12 A 10 10 0 1 0 22 12 A 10 10 0 1 0 2 12 Z \
//!      M 7 12 A 5 5 0 1 0 17 12 A 5 5 0 1 0 7 12 Z",
//!     [0.0, 0.0, 24.0, 24.0],
//! )?
//! .build_fill(FillRule::EvenOdd)?;
//!
//! let style = Style::new()
//!     .shape(Shape::path(ring))
//!     .size(96.0, 96.0);
//! ```

use std::sync::Arc;

use crate::api::shape::{CapStyle, JoinStyle, POLYLINE_MITER_LIMIT};
pub use crate::math::path::PATH_MAX_SEGMENTS;
use crate::math::path::{
    LoweredSegment, PathCommand, PathMathError, lower_commands, normalize_commands_to_viewbox,
    parse_svg_path_commands,
};

/// Winding rule used to determine the interior of a filled [`VectorPath`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FillRule {
    /// Non-zero winding rule (SVG and CSS default).
    #[default]
    NonZero,
    /// Even-odd parity rule (alternating inside/outside on each boundary crossing).
    EvenOdd,
}

/// Stroke style for an open or closed [`VectorPath`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PathStroke {
    /// Uniform stroke width in logical pixels (scales with DPI).
    pub width: f32,
    /// Endpoint cap style for open contours.
    pub cap: CapStyle,
    /// Corner join style between consecutive segments.
    pub join: JoinStyle,
    /// Maximum outer miter-to-half-width ratio before falling back to bevel
    /// (default: [`POLYLINE_MITER_LIMIT`] = `4.0`).
    pub miter_limit: f32,
}

impl PathStroke {
    /// Creates a new stroke style with the given logical-pixel width, round
    /// caps, round joins, and default miter limit (`4.0`).
    #[inline]
    pub const fn new(width: f32) -> Self {
        Self {
            width,
            cap: CapStyle::Round,
            join: JoinStyle::Round,
            miter_limit: POLYLINE_MITER_LIMIT,
        }
    }

    /// Sets the endpoint cap style for open contours.
    #[inline]
    pub const fn cap(mut self, cap: CapStyle) -> Self {
        self.cap = cap;
        self
    }

    /// Sets the corner join style between consecutive segments.
    #[inline]
    pub const fn join(mut self, join: JoinStyle) -> Self {
        self.join = join;
        self
    }

    /// Sets the maximum miter-length-to-half-width ratio before beveling.
    #[inline]
    pub const fn miter_limit(mut self, miter_limit: f32) -> Self {
        self.miter_limit = miter_limit;
        self
    }

    fn validate(self) -> Result<(), PathError> {
        if !self.width.is_finite() || self.width <= 0.0 {
            return Err(PathError::InvalidStroke(
                "stroke width must be finite and greater than 0",
            ));
        }
        if !self.miter_limit.is_finite() || self.miter_limit < 1.0 {
            return Err(PathError::InvalidStroke(
                "miter_limit must be finite and >= 1.0",
            ));
        }
        Ok(())
    }
}

impl Default for PathStroke {
    fn default() -> Self {
        Self::new(1.0)
    }
}

/// Rendering mode of a [`VectorPath`]: filled interior or stroked outline.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum PathMode {
    /// Filled interior determined by the specified [`FillRule`].
    Fill(FillRule),
    /// Stroked curve outline styled by [`PathStroke`].
    Stroke(PathStroke),
}

/// Error returned when constructing or parsing a [`VectorPath`].
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum PathError {
    /// Path contains zero drawable segments.
    #[error("vector path contains no drawable segments")]
    Empty,
    /// A coordinate or parameter is non-finite (`NaN` or `±Inf`).
    #[error("vector path contains non-finite coordinate or parameter")]
    NonFinite,
    /// Viewbox width or height is non-positive or non-finite.
    #[error("vector path viewbox must have finite positive width and height")]
    InvalidViewBox,
    /// Stroke width or miter limit is invalid.
    #[error("invalid path stroke parameter: {0}")]
    InvalidStroke(&'static str),
    /// SVG `d="..."` path syntax error at byte offset.
    #[error("invalid SVG path data at byte {offset}: {message}")]
    InvalidSvgPath {
        /// Byte offset in the SVG path string where parsing failed.
        offset: usize,
        /// Human-readable reason.
        message: &'static str,
    },
    /// Lowered quadratic segment count exceeds the analytical path budget.
    #[error("vector path lowered to {segments} segments, exceeding maximum {max}")]
    TooManySegments {
        /// Number of lowered segments produced.
        segments: usize,
        /// Maximum supported segment count (`PATH_MAX_SEGMENTS`).
        max: usize,
    },
}

impl From<PathMathError> for PathError {
    fn from(err: PathMathError) -> Self {
        match err {
            PathMathError::Empty => Self::Empty,
            PathMathError::NonFinite => Self::NonFinite,
            PathMathError::TooManySegments { segments, max } => {
                Self::TooManySegments { segments, max }
            }
            PathMathError::InvalidSvgPath { offset, message } => {
                Self::InvalidSvgPath { offset, message }
            }
        }
    }
}

/// Immutable, GPU-ready analytical vector path in normalized `[0, 1]²` element
/// coordinates.
///
/// Construct via [`VectorPathBuilder`] or [`VectorPath::from_svg_d`] /
/// [`VectorPath::from_svg_d_in_viewbox`], then attach to a [`Style`](crate::Style)
/// with [`Shape::path`](crate::Shape::path).
#[derive(Debug, Clone, PartialEq)]
pub struct VectorPath {
    segments: Arc<[LoweredSegment]>,
    bounds: [f32; 4],
    mode: PathMode,
}

impl VectorPath {
    /// Starts a new [`VectorPathBuilder`] in normalized `[0, 1]²` coordinates.
    #[inline]
    pub fn builder() -> VectorPathBuilder {
        VectorPathBuilder::new()
    }

    /// Parses an SVG 1.1 / 2.0 `d="..."` path string in normalized `[0, 1]²`
    /// coordinates, returning a [`VectorPathBuilder`] ready for
    /// [`VectorPathBuilder::build_fill`] or [`VectorPathBuilder::build_stroke`].
    pub fn from_svg_d(d: &str) -> Result<VectorPathBuilder, PathError> {
        let commands = parse_svg_path_commands(d)?;
        Ok(VectorPathBuilder {
            commands,
            viewbox: None,
        })
    }

    /// Parses an SVG 1.1 / 2.0 `d="..."` path string expressed in `viewbox =
    /// [min_x, min_y, width, height]` coordinates, automatically normalizing
    /// the geometry into `[0, 1]²`.
    pub fn from_svg_d_in_viewbox(
        d: &str,
        viewbox: [f32; 4],
    ) -> Result<VectorPathBuilder, PathError> {
        validate_viewbox(viewbox)?;
        let commands = parse_svg_path_commands(d)?;
        Ok(VectorPathBuilder {
            commands,
            viewbox: Some(viewbox),
        })
    }

    /// Convenience constructor for a single stroked cubic Bézier curve in
    /// normalized `[0, 1]²` coordinates (ideal for node-graph connectors and
    /// easing-curve previews).
    pub fn cubic_curve(
        p0: (f32, f32),
        c1: (f32, f32),
        c2: (f32, f32),
        p3: (f32, f32),
        stroke: PathStroke,
    ) -> Result<Self, PathError> {
        let mut b = VectorPathBuilder::new();
        b.move_to(p0.0, p0.1)
            .cubic_to(c1.0, c1.1, c2.0, c2.1, p3.0, p3.1);
        b.build_stroke(stroke)
    }

    /// Convenience constructor for a single stroked quadratic Bézier curve in
    /// normalized `[0, 1]²` coordinates.
    pub fn quad_curve(
        p0: (f32, f32),
        ctrl: (f32, f32),
        p2: (f32, f32),
        stroke: PathStroke,
    ) -> Result<Self, PathError> {
        let mut b = VectorPathBuilder::new();
        b.move_to(p0.0, p0.1).quad_to(ctrl.0, ctrl.1, p2.0, p2.1);
        b.build_stroke(stroke)
    }

    /// Returns whether this path is filled or stroked (and its fill rule or
    /// stroke configuration).
    #[inline]
    pub const fn mode(&self) -> PathMode {
        self.mode
    }

    /// Number of lowered line/quadratic segments stored for GPU evaluation.
    #[inline]
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    /// Conservative normalized bounding box `[min_x, min_y, max_x, max_y]`.
    #[inline]
    pub const fn bounds(&self) -> [f32; 4] {
        self.bounds
    }

    /// Lowered line/quadratic segments for GPU buffer packing and hashing.
    #[inline]
    pub(crate) fn segments(&self) -> &[LoweredSegment] {
        &self.segments
    }
}

/// Fluent builder for constructing a [`VectorPath`] from lines, quadratic and
/// cubic Béziers, elliptical arcs, and multiple contours.
#[derive(Debug, Clone, Default)]
pub struct VectorPathBuilder {
    commands: Vec<PathCommand>,
    viewbox: Option<[f32; 4]>,
}

impl VectorPathBuilder {
    /// Creates an empty builder in normalized `[0, 1]²` coordinates.
    #[inline]
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
            viewbox: None,
        }
    }

    /// Creates an empty builder whose coordinates live in the specified
    /// viewbox `[min_x, min_y, width, height]` and are normalized into `[0, 1]²`
    /// when built.
    pub fn with_viewbox(
        min_x: f32,
        min_y: f32,
        width: f32,
        height: f32,
    ) -> Result<Self, PathError> {
        let vb = [min_x, min_y, width, height];
        validate_viewbox(vb)?;
        Ok(Self {
            commands: Vec::new(),
            viewbox: Some(vb),
        })
    }

    /// Begins a new sub-path contour at `(x, y)`.
    #[inline]
    pub fn move_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.commands.push(PathCommand::MoveTo([x, y]));
        self
    }

    /// Appends a straight line segment to `(x, y)`.
    #[inline]
    pub fn line_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.commands.push(PathCommand::LineTo([x, y]));
        self
    }

    /// Appends a quadratic Bézier curve with control point `(cx, cy)` to `(x, y)`.
    #[inline]
    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) -> &mut Self {
        self.commands.push(PathCommand::QuadTo {
            c: [cx, cy],
            to: [x, y],
        });
        self
    }

    /// Appends a cubic Bézier curve with control points `(c1x, c1y)` and
    /// `(c2x, c2y)` to `(x, y)`.
    #[inline]
    pub fn cubic_to(
        &mut self,
        c1x: f32,
        c1y: f32,
        c2x: f32,
        c2y: f32,
        x: f32,
        y: f32,
    ) -> &mut Self {
        self.commands.push(PathCommand::CubicTo {
            c1: [c1x, c1y],
            c2: [c2x, c2y],
            to: [x, y],
        });
        self
    }

    /// Appends an SVG elliptical arc with radii `(rx, ry)`, x-axis rotation in
    /// degrees, `large_arc` and `sweep` flags, ending at `(x, y)`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn arc_to(
        &mut self,
        rx: f32,
        ry: f32,
        x_rotation_deg: f32,
        large_arc: bool,
        sweep: bool,
        x: f32,
        y: f32,
    ) -> &mut Self {
        self.commands.push(PathCommand::ArcTo {
            radii: [rx, ry],
            x_rotation_deg,
            large_arc,
            sweep,
            to: [x, y],
        });
        self
    }

    /// Closes the current contour back to its initial [`move_to`](Self::move_to) point.
    #[inline]
    pub fn close(&mut self) -> &mut Self {
        self.commands.push(PathCommand::Close);
        self
    }

    /// Lowers the recorded commands into a filled [`VectorPath`] using `fill_rule`.
    pub fn build_fill(&self, fill_rule: FillRule) -> Result<VectorPath, PathError> {
        let mut cmds = self.commands.clone();
        if let Some(vb) = self.viewbox {
            normalize_commands_to_viewbox(&mut cmds, vb);
        }
        let lowered = lower_commands(&cmds, true)?;
        Ok(VectorPath {
            segments: Arc::from(lowered.segments),
            bounds: lowered.bounds,
            mode: PathMode::Fill(fill_rule),
        })
    }

    /// Lowers the recorded commands into a stroked [`VectorPath`] using `stroke`.
    pub fn build_stroke(&self, stroke: PathStroke) -> Result<VectorPath, PathError> {
        stroke.validate()?;
        let mut cmds = self.commands.clone();
        if let Some(vb) = self.viewbox {
            normalize_commands_to_viewbox(&mut cmds, vb);
        }
        let lowered = lower_commands(&cmds, false)?;
        Ok(VectorPath {
            segments: Arc::from(lowered.segments),
            bounds: lowered.bounds,
            mode: PathMode::Stroke(stroke),
        })
    }
}

fn validate_viewbox(vb: [f32; 4]) -> Result<(), PathError> {
    if vb.iter().all(|v| v.is_finite()) && vb[2] > 0.0 && vb[3] > 0.0 {
        Ok(())
    } else {
        Err(PathError::InvalidViewBox)
    }
}
