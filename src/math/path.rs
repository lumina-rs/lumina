//! Pure vector-path geometry: cubic-to-quadratic lowering, SVG elliptical arc
//! conversion, and a zero-dependency SVG `d="..."` path parser.
//!
//! All coordinates produced by lowering live in normalized `[0, 1]²` element
//! space (top-left `(0, 0)`, bottom-right `(1, 1)`), matching [`crate::Shape::Polygon`]
//! and [`crate::Shape::Polyline`].

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Maximum number of lowered line/quadratic segments permitted in one analytic
/// [`crate::VectorPath`].
///
/// Analytic per-fragment evaluation loops over lowered segments (with per-segment
/// AABB early-skip). At `512` segments, one path uses `1024 × 16 B = 16 KiB` of
/// `polygon_vertices` storage and stays within the 120 Hz frame budget on
/// mid-range GPUs without risking a GPU watchdog timeout on complex SVGs.
pub const PATH_MAX_SEGMENTS: usize = 512;

/// Maximum Hausdorff deviation (in normalized `[0, 1]²` element units) when
/// lowering a cubic Bézier to quadratic Bézier segments.
///
/// `2e-4` corresponds to `< 0.2 px` on a `1000 px` quad and `< 0.05 px` on a
/// `256 px` icon—below 8-bit `1/256` coverage quantization.
pub const PATH_CURVE_TOLERANCE: f32 = 2e-4;

/// Upper bound on uniform quadratic subdivisions per cubic Bézier segment.
///
/// Caps worst-case work on extreme cusps while keeping cubic-to-quadratic error
/// within [`PATH_CURVE_TOLERANCE`] for every practical UI or icon curve.
pub const PATH_MAX_CUBIC_SUBDIVISIONS: usize = 16;

/// Segment flag: segment is a quadratic Bézier (`p0, p1, p2`) rather than a
/// straight line (`p0 → p2`).
pub const SEG_FLAG_QUAD: u32 = 1 << 0;
/// Segment flag: first segment of a contour.
pub const SEG_FLAG_CONTOUR_START: u32 = 1 << 1;
/// Segment flag: last segment of a contour.
pub const SEG_FLAG_CONTOUR_END: u32 = 1 << 2;
/// Segment flag: contour is explicitly closed (wraps from end back to start).
pub const SEG_FLAG_CONTOUR_CLOSED: u32 = 1 << 3;

/// One lowered line or quadratic Bézier segment in normalized `[0, 1]²` space.
///
/// Mirrors the two consecutive `vec4<f32>` entries stored per segment in
/// `polygon_vertices` on the GPU:
/// - `[p0.x, p0.y, p1.x, p1.y]`
/// - `[p2.x, p2.y, flags as f32, 0.0]`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoweredSegment {
    /// Segment start point in normalized `[0, 1]²` space.
    pub p0: [f32; 2],
    /// Quadratic control point (equals midpoint `0.5 * (p0 + p2)` for lines).
    pub p1: [f32; 2],
    /// Segment end point in normalized `[0, 1]²` space.
    pub p2: [f32; 2],
    /// Bitfield of `SEG_FLAG_*` flags.
    pub flags: u32,
}

impl LoweredSegment {
    /// Returns `true` if this segment is a quadratic Bézier curve.
    #[inline]
    pub const fn is_quad(self) -> bool {
        (self.flags & SEG_FLAG_QUAD) != 0
    }

    /// Returns `true` if this segment starts a contour.
    #[inline]
    pub const fn is_contour_start(self) -> bool {
        (self.flags & SEG_FLAG_CONTOUR_START) != 0
    }

    /// Returns `true` if this segment ends a contour.
    #[inline]
    pub const fn is_contour_end(self) -> bool {
        (self.flags & SEG_FLAG_CONTOUR_END) != 0
    }

    /// Returns `true` if this segment belongs to a closed contour.
    #[inline]
    pub const fn is_contour_closed(self) -> bool {
        (self.flags & SEG_FLAG_CONTOUR_CLOSED) != 0
    }
}

/// High-level path command recorded before lowering.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum PathCommand {
    /// Start a new contour at `(x, y)`.
    MoveTo([f32; 2]),
    /// Straight line to `(x, y)`.
    LineTo([f32; 2]),
    /// Quadratic Bézier with control point `c` and endpoint `to`.
    QuadTo {
        /// Quadratic control point.
        c: [f32; 2],
        /// Endpoint.
        to: [f32; 2],
    },
    /// Cubic Bézier with control points `c1`, `c2` and endpoint `to`.
    CubicTo {
        /// First cubic control point.
        c1: [f32; 2],
        /// Second cubic control point.
        c2: [f32; 2],
        /// Endpoint.
        to: [f32; 2],
    },
    /// SVG elliptical arc to `to`.
    ArcTo {
        /// Radii `(rx, ry)`.
        radii: [f32; 2],
        /// X-axis rotation in degrees.
        x_rotation_deg: f32,
        /// Large-arc sweep flag.
        large_arc: bool,
        /// Positive-angle sweep flag.
        sweep: bool,
        /// Endpoint.
        to: [f32; 2],
    },
    /// Close the current contour back to its initial `MoveTo` point.
    Close,
}

/// Error returned by [`parse_svg_path_commands`] or [`lower_commands`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PathMathError {
    /// Path contains zero drawable segments.
    Empty,
    /// A coordinate or parameter is non-finite (`NaN` or `±Inf`).
    NonFinite,
    /// Lowered segment count exceeded [`PATH_MAX_SEGMENTS`].
    TooManySegments {
        /// Produced segment count.
        segments: usize,
        /// Configured ceiling.
        max: usize,
    },
    /// Syntax error while parsing SVG `d="..."` path data.
    InvalidSvgPath {
        /// Byte offset in the input string.
        offset: usize,
        /// Human-readable reason.
        message: &'static str,
    },
}

/// Result of lowering a sequence of [`PathCommand`]s into GPU-ready segments.
#[derive(Debug, Clone, PartialEq)]
pub struct LoweredPath {
    /// Lowered line and quadratic Bézier segments in normalized `[0, 1]²` space.
    pub segments: Vec<LoweredSegment>,
    /// Conservative normalized bounding box `[min_x, min_y, max_x, max_y]`.
    pub bounds: [f32; 4],
}

/// Lower high-level path commands into normalized line/quadratic segments.
///
/// When `close_open_contours` is `true` (filled paths), any contour without an
/// explicit `Close` gets a closing line segment back to its start point so GPU
/// fill evaluation never needs implicit-close branching.
pub fn lower_commands(
    commands: &[PathCommand],
    close_open_contours: bool,
) -> Result<LoweredPath, PathMathError> {
    let mut segments: Vec<LoweredSegment> = Vec::new();
    let mut current: Option<[f32; 2]> = None;
    let mut contour_start: Option<[f32; 2]> = None;
    let mut contour_first_seg: Option<usize> = None;

    let finalize_contour = |segments: &mut Vec<LoweredSegment>,
                            current: Option<[f32; 2]>,
                            contour_start: Option<[f32; 2]>,
                            contour_first_seg: &mut Option<usize>,
                            explicit_close: bool|
     -> Result<(), PathMathError> {
        let Some(first_idx) = contour_first_seg.take() else {
            return Ok(());
        };
        let closed = explicit_close || close_open_contours;
        if closed
            && let (Some(cur), Some(start)) = (current, contour_start)
            && dist_sq(cur, start) > 1e-12
        {
            push_line(segments, cur, start)?;
        }
        if first_idx < segments.len() {
            let last_idx = segments.len() - 1;
            segments[first_idx].flags |= SEG_FLAG_CONTOUR_START;
            segments[last_idx].flags |= SEG_FLAG_CONTOUR_END;
            if closed {
                for seg in &mut segments[first_idx..=last_idx] {
                    seg.flags |= SEG_FLAG_CONTOUR_CLOSED;
                }
            }
        }
        Ok(())
    };

    for &cmd in commands {
        match cmd {
            PathCommand::MoveTo(pt) => {
                check_finite_pt(pt)?;
                finalize_contour(
                    &mut segments,
                    current,
                    contour_start,
                    &mut contour_first_seg,
                    false,
                )?;
                current = Some(pt);
                contour_start = Some(pt);
            }
            PathCommand::LineTo(to) => {
                check_finite_pt(to)?;
                let from = current.unwrap_or([0.0, 0.0]);
                if contour_start.is_none() {
                    contour_start = Some(from);
                }
                if dist_sq(from, to) > 1e-12 {
                    if contour_first_seg.is_none() {
                        contour_first_seg = Some(segments.len());
                    }
                    push_line(&mut segments, from, to)?;
                }
                current = Some(to);
            }
            PathCommand::QuadTo { c, to } => {
                check_finite_pt(c)?;
                check_finite_pt(to)?;
                let from = current.unwrap_or([0.0, 0.0]);
                if contour_start.is_none() {
                    contour_start = Some(from);
                }
                if dist_sq(from, to) > 1e-12 || dist_sq(from, c) > 1e-12 {
                    if contour_first_seg.is_none() {
                        contour_first_seg = Some(segments.len());
                    }
                    push_quad(&mut segments, from, c, to)?;
                }
                current = Some(to);
            }
            PathCommand::CubicTo { c1, c2, to } => {
                check_finite_pt(c1)?;
                check_finite_pt(c2)?;
                check_finite_pt(to)?;
                let from = current.unwrap_or([0.0, 0.0]);
                if contour_start.is_none() {
                    contour_start = Some(from);
                }
                let before = segments.len();
                lower_cubic_to_quads(from, c1, c2, to, &mut segments)?;
                if segments.len() > before && contour_first_seg.is_none() {
                    contour_first_seg = Some(before);
                }
                current = Some(to);
            }
            PathCommand::ArcTo {
                radii,
                x_rotation_deg,
                large_arc,
                sweep,
                to,
            } => {
                check_finite_pt(radii)?;
                check_finite_pt(to)?;
                if !x_rotation_deg.is_finite() {
                    return Err(PathMathError::NonFinite);
                }
                let from = current.unwrap_or([0.0, 0.0]);
                if contour_start.is_none() {
                    contour_start = Some(from);
                }
                let before = segments.len();
                lower_arc_to_quads(
                    from,
                    radii,
                    x_rotation_deg,
                    large_arc,
                    sweep,
                    to,
                    &mut segments,
                )?;
                if segments.len() > before && contour_first_seg.is_none() {
                    contour_first_seg = Some(before);
                }
                current = Some(to);
            }
            PathCommand::Close => {
                finalize_contour(
                    &mut segments,
                    current,
                    contour_start,
                    &mut contour_first_seg,
                    true,
                )?;
                current = contour_start;
            }
        }
    }

    finalize_contour(
        &mut segments,
        current,
        contour_start,
        &mut contour_first_seg,
        false,
    )?;

    if segments.is_empty() {
        return Err(PathMathError::Empty);
    }

    let bounds = compute_bounds(&segments);
    Ok(LoweredPath { segments, bounds })
}

#[inline]
fn check_finite_pt(pt: [f32; 2]) -> Result<(), PathMathError> {
    if pt[0].is_finite() && pt[1].is_finite() {
        Ok(())
    } else {
        Err(PathMathError::NonFinite)
    }
}

#[inline]
fn dist_sq(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    dx * dx + dy * dy
}

#[inline]
fn check_segment_budget(len_after: usize) -> Result<(), PathMathError> {
    if len_after > PATH_MAX_SEGMENTS {
        Err(PathMathError::TooManySegments {
            segments: len_after,
            max: PATH_MAX_SEGMENTS,
        })
    } else {
        Ok(())
    }
}

fn push_line(
    out: &mut Vec<LoweredSegment>,
    p0: [f32; 2],
    p2: [f32; 2],
) -> Result<(), PathMathError> {
    check_segment_budget(out.len() + 1)?;
    out.push(LoweredSegment {
        p0,
        p1: [0.5 * (p0[0] + p2[0]), 0.5 * (p0[1] + p2[1])],
        p2,
        flags: 0,
    });
    Ok(())
}

fn push_quad(
    out: &mut Vec<LoweredSegment>,
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
) -> Result<(), PathMathError> {
    // A quadratic whose control point sits on the midpoint is an exact line;
    // keep it flagged as a line so the GPU skips the cubic root solver.
    let mid = [0.5 * (p0[0] + p2[0]), 0.5 * (p0[1] + p2[1])];
    let dev2 = dist_sq(p1, mid);
    let chord2 = dist_sq(p0, p2);
    if dev2 <= 1e-10 * chord2.max(1e-6) {
        if chord2 > 1e-12 {
            return push_line(out, p0, p2);
        }
        return Ok(());
    }
    check_segment_budget(out.len() + 1)?;
    out.push(LoweredSegment {
        p0,
        p1,
        p2,
        flags: SEG_FLAG_QUAD,
    });
    Ok(())
}

/// Lower a cubic Bézier `(p0, p1, p2, p3)` into `1..=PATH_MAX_CUBIC_SUBDIVISIONS`
/// midpoint-quadratic segments bounded by [`PATH_CURVE_TOLERANCE`].
///
/// The exact maximum Euclidean error between a cubic and its midpoint-elevated
/// quadratic `Q = 0.75 * (p1 + p2) - 0.25 * (p0 + p3)` is
/// `||p3 - 3*p2 + 3*p1 - p0|| / (12 * sqrt(3))`. Splitting uniformly into `n`
/// sub-cubics scales the third derivative by `1 / n³`, giving `n` directly.
pub fn lower_cubic_to_quads(
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    p3: [f32; 2],
    out: &mut Vec<LoweredSegment>,
) -> Result<(), PathMathError> {
    if dist_sq(p0, p3) <= 1e-12 && dist_sq(p0, p1) <= 1e-12 && dist_sq(p0, p2) <= 1e-12 {
        return Ok(());
    }

    let d3x = p3[0] - 3.0 * p2[0] + 3.0 * p1[0] - p0[0];
    let d3y = p3[1] - 3.0 * p2[1] + 3.0 * p1[1] - p0[1];
    let err = (d3x * d3x + d3y * d3y).sqrt() / (12.0 * 3.0_f32.sqrt());

    let n = if err <= PATH_CURVE_TOLERANCE {
        1usize
    } else {
        let ratio = (err / PATH_CURVE_TOLERANCE).cbrt().ceil();
        (ratio as usize).clamp(1, PATH_MAX_CUBIC_SUBDIVISIONS)
    };

    let mut rem = [p0, p1, p2, p3];
    for i in 0..n {
        let remaining = (n - i) as f32;
        let (sub, rest) = if i + 1 == n {
            (rem, rem)
        } else {
            split_cubic(rem, 1.0 / remaining)
        };
        rem = rest;

        let q_ctrl = [
            0.75 * (sub[1][0] + sub[2][0]) - 0.25 * (sub[0][0] + sub[3][0]),
            0.75 * (sub[1][1] + sub[2][1]) - 0.25 * (sub[0][1] + sub[3][1]),
        ];
        push_quad(out, sub[0], q_ctrl, sub[3])?;
    }
    Ok(())
}

#[inline]
fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn split_cubic(c: [[f32; 2]; 4], t: f32) -> ([[f32; 2]; 4], [[f32; 2]; 4]) {
    let p01 = lerp2(c[0], c[1], t);
    let p12 = lerp2(c[1], c[2], t);
    let p23 = lerp2(c[2], c[3], t);
    let p012 = lerp2(p01, p12, t);
    let p123 = lerp2(p12, p23, t);
    let mid = lerp2(p012, p123, t);
    ([c[0], p01, p012, mid], [mid, p123, p23, c[3]])
}

/// Lower an SVG 1.1 elliptical arc (Appendix F.6.5–F.6.6) into cubic Bézier
/// pieces of at most 90° and then into quadratic segments.
pub fn lower_arc_to_quads(
    from: [f32; 2],
    radii: [f32; 2],
    x_rotation_deg: f32,
    large_arc: bool,
    sweep: bool,
    to: [f32; 2],
    out: &mut Vec<LoweredSegment>,
) -> Result<(), PathMathError> {
    if dist_sq(from, to) <= 1e-12 {
        return Ok(());
    }

    let mut rx = radii[0].abs();
    let mut ry = radii[1].abs();
    if rx < 1e-7 || ry < 1e-7 {
        return push_line(out, from, to);
    }

    let phi = x_rotation_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();

    // F.6.5.1: midpoint in rotated frame.
    let dx2 = 0.5 * (from[0] - to[0]);
    let dy2 = 0.5 * (from[1] - to[1]);
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    // F.6.6.2–3: scale up radii if they cannot span the chord.
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    // F.6.5.2: center in rotated frame.
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let denom = rx2 * y1p2 + ry2 * x1p2;
    if denom < 1e-18 {
        return push_line(out, from, to);
    }
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / denom).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);

    // F.6.5.3: center in original frame.
    let mid_x = 0.5 * (from[0] + to[0]);
    let mid_y = 0.5 * (from[1] + to[1]);
    let cx = cos_phi * cxp - sin_phi * cyp + mid_x;
    let cy = sin_phi * cxp + cos_phi * cyp + mid_y;

    // F.6.5.5–6: start angle and sweep angle.
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;

    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += TAU;
    }

    let n_segs = (dtheta.abs() / FRAC_PI_2).ceil().max(1.0) as usize;
    let seg_angle = dtheta / n_segs as f32;
    let alpha = (4.0 / 3.0) * (seg_angle * 0.25).tan();

    let map_pt = |px: f32, py: f32| -> [f32; 2] {
        let sx = rx * px;
        let sy = ry * py;
        [
            cos_phi * sx - sin_phi * sy + cx,
            sin_phi * sx + cos_phi * sy + cy,
        ]
    };

    let mut cur_angle = theta1;
    let mut p0 = from;
    for seg_i in 0..n_segs {
        let next_angle = cur_angle + seg_angle;
        let (s1, c1) = cur_angle.sin_cos();
        let (s2, c2) = next_angle.sin_cos();

        let q1 = map_pt(c1 - alpha * s1, s1 + alpha * c1);
        let q2 = map_pt(c2 + alpha * s2, s2 - alpha * c2);
        let p3 = if seg_i + 1 == n_segs {
            to
        } else {
            map_pt(c2, s2)
        };

        lower_cubic_to_quads(p0, q1, q2, p3, out)?;
        p0 = p3;
        cur_angle = next_angle;
    }
    Ok(())
}

fn vec_angle(ux: f32, uy: f32, vx: f32, vy: f32) -> f32 {
    let dot = ux * vx + uy * vy;
    let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt();
    if len < 1e-12 {
        return 0.0;
    }
    let cos_v = (dot / len).clamp(-1.0, 1.0);
    let ang = cos_v.acos();
    if ux * vy - uy * vx < 0.0 { -ang } else { ang }
}

/// Conservative normalized bounding box `[min_x, min_y, max_x, max_y]` over the
/// control-point convex hull of `segments`.
pub fn compute_bounds(segments: &[LoweredSegment]) -> [f32; 4] {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for seg in segments {
        for pt in [seg.p0, seg.p1, seg.p2] {
            min_x = min_x.min(pt[0]);
            min_y = min_y.min(pt[1]);
            max_x = max_x.max(pt[0]);
            max_y = max_y.max(pt[1]);
        }
    }
    if !min_x.is_finite() {
        return [0.0, 0.0, 0.0, 0.0];
    }
    [min_x, min_y, max_x, max_y]
}

// ============================================================================
// Zero-Dependency SVG `d="..."` Path Parser
// ============================================================================

/// Parse an SVG 1.1 / 2.0 `d="..."` path string into absolute [`PathCommand`]s.
///
/// Supports `M/m`, `L/l`, `H/h`, `V/v`, `Q/q`, `T/t`, `C/c`, `S/s`, `A/a`, and
/// `Z/z`, including implicit repeated commands, omitted whitespace around signs
/// and decimals, scientific notation, and compact arc flags (`a5 5 0 0110 0`).
pub fn parse_svg_path_commands(d: &str) -> Result<Vec<PathCommand>, PathMathError> {
    let mut cursor = SvgCursor::new(d);
    let mut commands: Vec<PathCommand> = Vec::new();
    let mut cur = [0.0_f32; 2];
    let mut contour_start = [0.0_f32; 2];
    let mut last_cubic_ctrl: Option<[f32; 2]> = None;
    let mut last_quad_ctrl: Option<[f32; 2]> = None;
    let mut active_cmd: Option<u8> = None;

    cursor.skip_ws_and_commas(false);
    while !cursor.is_eof() {
        let cmd = if let Some(c) = cursor.peek_command() {
            cursor.pos += 1;
            c
        } else if let Some(prev) = active_cmd {
            // SVG grammar: implicit repeated commands after `M`/`m` become `L`/`l`.
            match prev {
                b'M' => b'L',
                b'm' => b'l',
                other => other,
            }
        } else {
            return Err(PathMathError::InvalidSvgPath {
                offset: cursor.pos,
                message: "expected SVG path command",
            });
        };

        let rel = cmd.is_ascii_lowercase();
        let upper = cmd.to_ascii_uppercase();
        active_cmd = Some(cmd);

        match upper {
            b'M' => {
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let pt = if rel && !commands.is_empty() {
                    [cur[0] + x, cur[1] + y]
                } else if rel {
                    // Per SVG 1.1 §8.3.2, an initial `m` is treated as absolute.
                    [x, y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::MoveTo(pt));
                cur = pt;
                contour_start = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'L' => {
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let pt = if rel {
                    [cur[0] + x, cur[1] + y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::LineTo(pt));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'H' => {
                let x = cursor.next_number()?;
                let pt = if rel {
                    [cur[0] + x, cur[1]]
                } else {
                    [x, cur[1]]
                };
                commands.push(PathCommand::LineTo(pt));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'V' => {
                let y = cursor.next_number()?;
                let pt = if rel {
                    [cur[0], cur[1] + y]
                } else {
                    [cur[0], y]
                };
                commands.push(PathCommand::LineTo(pt));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'Q' => {
                let cx = cursor.next_number()?;
                let cy = cursor.next_number()?;
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let c = if rel {
                    [cur[0] + cx, cur[1] + cy]
                } else {
                    [cx, cy]
                };
                let to = if rel {
                    [cur[0] + x, cur[1] + y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::QuadTo { c, to });
                cur = to;
                last_quad_ctrl = Some(c);
                last_cubic_ctrl = None;
            }
            b'T' => {
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let c = match last_quad_ctrl {
                    Some(prev) => [2.0 * cur[0] - prev[0], 2.0 * cur[1] - prev[1]],
                    None => cur,
                };
                let to = if rel {
                    [cur[0] + x, cur[1] + y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::QuadTo { c, to });
                cur = to;
                last_quad_ctrl = Some(c);
                last_cubic_ctrl = None;
            }
            b'C' => {
                let c1x = cursor.next_number()?;
                let c1y = cursor.next_number()?;
                let c2x = cursor.next_number()?;
                let c2y = cursor.next_number()?;
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let c1 = if rel {
                    [cur[0] + c1x, cur[1] + c1y]
                } else {
                    [c1x, c1y]
                };
                let c2 = if rel {
                    [cur[0] + c2x, cur[1] + c2y]
                } else {
                    [c2x, c2y]
                };
                let to = if rel {
                    [cur[0] + x, cur[1] + y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::CubicTo { c1, c2, to });
                cur = to;
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
            }
            b'S' => {
                let c2x = cursor.next_number()?;
                let c2y = cursor.next_number()?;
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let c1 = match last_cubic_ctrl {
                    Some(prev) => [2.0 * cur[0] - prev[0], 2.0 * cur[1] - prev[1]],
                    None => cur,
                };
                let c2 = if rel {
                    [cur[0] + c2x, cur[1] + c2y]
                } else {
                    [c2x, c2y]
                };
                let to = if rel {
                    [cur[0] + x, cur[1] + y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::CubicTo { c1, c2, to });
                cur = to;
                last_cubic_ctrl = Some(c2);
                last_quad_ctrl = None;
            }
            b'A' => {
                let rx = cursor.next_number()?;
                let ry = cursor.next_number()?;
                let x_rotation_deg = cursor.next_number()?;
                let large_arc = cursor.next_flag()?;
                let sweep = cursor.next_flag()?;
                let x = cursor.next_number()?;
                let y = cursor.next_number()?;
                let to = if rel {
                    [cur[0] + x, cur[1] + y]
                } else {
                    [x, y]
                };
                commands.push(PathCommand::ArcTo {
                    radii: [rx, ry],
                    x_rotation_deg,
                    large_arc,
                    sweep,
                    to,
                });
                cur = to;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'Z' => {
                commands.push(PathCommand::Close);
                cur = contour_start;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                // `Z` takes no parameters; the next token must be a command.
                active_cmd = None;
            }
            _ => {
                return Err(PathMathError::InvalidSvgPath {
                    offset: cursor.pos.saturating_sub(1),
                    message: "unsupported SVG path command",
                });
            }
        }

        cursor.skip_ws_and_commas(true);
    }

    Ok(commands)
}

struct SvgCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SvgCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn skip_ws_and_commas(&mut self, allow_comma: bool) {
        let mut saw_comma = false;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if allow_comma && b == b',' && !saw_comma {
                saw_comma = true;
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek_command(&self) -> Option<u8> {
        let &b = self.bytes.get(self.pos)?;
        match b.to_ascii_uppercase() {
            b'M' | b'L' | b'H' | b'V' | b'Q' | b'T' | b'C' | b'S' | b'A' | b'Z' => Some(b),
            _ => None,
        }
    }

    fn next_flag(&mut self) -> Result<bool, PathMathError> {
        self.skip_ws_and_commas(true);
        let offset = self.pos;
        match self.bytes.get(self.pos).copied() {
            Some(b'0') => {
                self.pos += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.pos += 1;
                Ok(true)
            }
            _ => Err(PathMathError::InvalidSvgPath {
                offset,
                message: "expected arc flag ('0' or '1')",
            }),
        }
    }

    fn next_number(&mut self) -> Result<f32, PathMathError> {
        self.skip_ws_and_commas(true);
        let start = self.pos;

        if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
            self.pos += 1;
        }

        let mut has_digits = false;
        while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
            has_digits = true;
            self.pos += 1;
        }

        if matches!(self.bytes.get(self.pos), Some(b'.')) {
            self.pos += 1;
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                has_digits = true;
                self.pos += 1;
            }
        }

        if !has_digits {
            return Err(PathMathError::InvalidSvgPath {
                offset: start,
                message: "expected number",
            });
        }

        // Optional exponent (`e`/`E` followed by optional sign and digits).
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            let exp_start = self.pos;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                exp_digits = true;
                self.pos += 1;
            }
            if !exp_digits {
                self.pos = exp_start;
            }
        }

        let slice = self
            .src
            .get(start..self.pos)
            .ok_or(PathMathError::InvalidSvgPath {
                offset: start,
                message: "invalid UTF-8 boundary in number",
            })?;
        let val = slice
            .parse::<f32>()
            .map_err(|_| PathMathError::InvalidSvgPath {
                offset: start,
                message: "failed to parse floating-point number",
            })?;
        if !val.is_finite() {
            return Err(PathMathError::NonFinite);
        }
        Ok(val)
    }
}

/// Transform all command coordinates from `viewbox = [vx, vy, vw, vh]` into
/// normalized `[0, 1]²` element space.
pub fn normalize_commands_to_viewbox(commands: &mut [PathCommand], viewbox: [f32; 4]) {
    let [vx, vy, vw, vh] = viewbox;
    let map = |pt: [f32; 2]| [(pt[0] - vx) / vw, (pt[1] - vy) / vh];
    for cmd in commands {
        match cmd {
            PathCommand::MoveTo(pt) | PathCommand::LineTo(pt) => *pt = map(*pt),
            PathCommand::QuadTo { c, to } => {
                *c = map(*c);
                *to = map(*to);
            }
            PathCommand::CubicTo { c1, c2, to } => {
                *c1 = map(*c1);
                *c2 = map(*c2);
                *to = map(*to);
            }
            PathCommand::ArcTo {
                radii,
                x_rotation_deg,
                to,
                ..
            } => {
                // Non-uniform viewbox scaling of a rotated ellipse is handled
                // cleanly by mapping axis-aligned radii when rotation is 0;
                // for rotated arcs under anisotropic viewboxes, convert via
                // linear transform of the ellipse matrix.
                let phi = x_rotation_deg.to_radians();
                if (vw - vh).abs() < 1e-6 || phi.abs() < 1e-6 {
                    radii[0] /= vw;
                    radii[1] /= vh;
                } else {
                    let (s, c) = phi.sin_cos();
                    let rx = radii[0];
                    let ry = radii[1];
                    // Scaled axis vectors u = S*(rx*cos, rx*sin), v = S*(-ry*sin, ry*cos).
                    let ux = rx * c / vw;
                    let uy = rx * s / vh;
                    let vx_a = -ry * s / vw;
                    let vy_a = ry * c / vh;
                    // SVD of 2x2 [u, v] recovers new radii and x-axis rotation.
                    let a = ux * ux + vx_a * vx_a;
                    let b = ux * uy + vx_a * vy_a;
                    let d = uy * uy + vy_a * vy_a;
                    let trace = a + d;
                    let diff = a - d;
                    let disc = (diff * diff + 4.0 * b * b).sqrt();
                    radii[0] = (0.5 * (trace + disc)).max(0.0).sqrt();
                    radii[1] = (0.5 * (trace - disc)).max(0.0).sqrt();
                    let new_phi = 0.5 * (2.0 * b).atan2(diff);
                    *x_rotation_deg = new_phi * (180.0 / PI);
                }
                *to = map(*to);
            }
            PathCommand::Close => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_cubic(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        [
            u2 * u * p0[0] + 3.0 * u2 * t * p1[0] + 3.0 * u * t2 * p2[0] + t2 * t * p3[0],
            u2 * u * p0[1] + 3.0 * u2 * t * p1[1] + 3.0 * u * t2 * p2[1] + t2 * t * p3[1],
        ]
    }

    fn eval_quad(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], t: f32) -> [f32; 2] {
        let u = 1.0 - t;
        [
            u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0],
            u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1],
        ]
    }

    #[test]
    fn cubic_lowering_meets_tolerance() {
        let p0 = [0.05, 0.85];
        let p1 = [0.15, 0.05];
        let p2 = [0.85, 0.95];
        let p3 = [0.95, 0.15];
        let mut segs = Vec::new();
        lower_cubic_to_quads(p0, p1, p2, p3, &mut segs).expect("lower cubic");
        assert!(!segs.is_empty());
        assert!(segs.len() <= PATH_MAX_CUBIC_SUBDIVISIONS);

        // Endpoints must match exactly.
        assert!((segs[0].p0[0] - p0[0]).abs() < 1e-6);
        assert!((segs[0].p0[1] - p0[1]).abs() < 1e-6);
        let last = segs[segs.len() - 1];
        assert!((last.p2[0] - p3[0]).abs() < 1e-6);
        assert!((last.p2[1] - p3[1]).abs() < 1e-6);

        // Every sample along the original cubic lies within PATH_CURVE_TOLERANCE
        // of the corresponding quadratic sub-segment.
        let n = segs.len();
        for i in 0..=200 {
            let t = i as f32 / 200.0;
            let c_pt = eval_cubic(p0, p1, p2, p3, t);
            let scaled = t * n as f32;
            let idx = (scaled.floor() as usize).min(n - 1);
            let local_t = (scaled - idx as f32).clamp(0.0, 1.0);
            let q_pt = eval_quad(segs[idx].p0, segs[idx].p1, segs[idx].p2, local_t);
            let err = dist_sq(c_pt, q_pt).sqrt();
            assert!(
                err <= PATH_CURVE_TOLERANCE * 1.05,
                "cubic deviation {err} exceeded tolerance at t={t}"
            );
        }
    }

    #[test]
    fn svg_arc_circle_matches_unit_circle() {
        // Circle centered at (0.5, 0.5) with radius 0.4 using two 180° arcs.
        let cmds =
            parse_svg_path_commands("M 0.1 0.5 A 0.4 0.4 0 1 0 0.9 0.5 A 0.4 0.4 0 1 0 0.1 0.5 Z")
                .expect("parse circle");
        let lowered = lower_commands(&cmds, true).expect("lower circle");
        assert!(lowered.segments.len() >= 4);
        for seg in &lowered.segments {
            for k in 0..=10 {
                let pt = eval_quad(seg.p0, seg.p1, seg.p2, k as f32 / 10.0);
                let r = dist_sq(pt, [0.5, 0.5]).sqrt();
                assert!((r - 0.4).abs() < 1e-3, "arc radius drift: {r}");
            }
        }
    }

    #[test]
    fn svg_parser_handles_compact_syntax_and_all_commands() {
        // Compact signs, adjacent decimals, compact arc flags, S/T smooth reflection.
        let d = "m.1.2h.3v.2l.1-.1q.1.2.2 0t.2 0c0 .1.1.2.2.2s.1-.2.2-.1a.1.1 0 01.1.1z";
        let cmds = parse_svg_path_commands(d).expect("compact svg");
        assert!(matches!(cmds[0], PathCommand::MoveTo(_)));
        assert!(matches!(cmds.last(), Some(PathCommand::Close)));
        let lowered = lower_commands(&cmds, true).expect("lower compact");
        assert!(!lowered.segments.is_empty());
    }

    #[test]
    fn svg_parser_rejects_malformed_input() {
        assert!(matches!(
            parse_svg_path_commands("X 1 2"),
            Err(PathMathError::InvalidSvgPath { .. })
        ));
        assert!(matches!(
            parse_svg_path_commands("M 0 0 A 1 1 0 2 0 1 1"),
            Err(PathMathError::InvalidSvgPath { .. })
        ));
        assert!(matches!(
            lower_commands(&[PathCommand::MoveTo([0.0, 0.0])], true),
            Err(PathMathError::Empty)
        ));
    }

    #[test]
    fn contour_flags_mark_multi_contour_fill_and_open_stroke() {
        let cmds = parse_svg_path_commands("M 0 0 L 1 0 L 1 1 Z M 0.2 0.2 L 0.8 0.2 L 0.8 0.8")
            .expect("parse two contours");

        // Filled path closes the second contour implicitly.
        let fill = lower_commands(&cmds, true).expect("fill");
        let starts: Vec<usize> = fill
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_contour_start())
            .map(|(i, _)| i)
            .collect();
        let ends: Vec<usize> = fill
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_contour_end())
            .map(|(i, _)| i)
            .collect();
        assert_eq!(starts.len(), 2);
        assert_eq!(ends.len(), 2);
        assert!(fill.segments.iter().all(|s| s.is_contour_closed()));

        // Stroked path leaves the second contour open.
        let stroke = lower_commands(&cmds, false).expect("stroke");
        assert!(stroke.segments[0].is_contour_closed());
        assert!(!stroke.segments[stroke.segments.len() - 1].is_contour_closed());
    }

    #[test]
    fn path_segment_budget_rejects_past_max() {
        let mut cmds = Vec::with_capacity(PATH_MAX_SEGMENTS + 3);
        cmds.push(PathCommand::MoveTo([0.0, 0.0]));
        for i in 1..=(PATH_MAX_SEGMENTS + 1) {
            let x = (i as f32) / ((PATH_MAX_SEGMENTS + 2) as f32);
            let y = if i % 2 == 0 { 0.2 } else { 0.8 };
            cmds.push(PathCommand::LineTo([x, y]));
        }
        let err = lower_commands(&cmds, false).unwrap_err();
        assert_eq!(
            err,
            PathMathError::TooManySegments {
                segments: PATH_MAX_SEGMENTS + 1,
                max: PATH_MAX_SEGMENTS,
            }
        );
    }

    #[test]
    fn cubic_subdivision_caps_at_max_cubic_subdivisions() {
        // Huge third derivative forces the subdivision count past the cap.
        let mut segs = Vec::new();
        lower_cubic_to_quads(
            [0.0, 0.0],
            [0.0, 1_000.0],
            [1.0, -1_000.0],
            [1.0, 0.0],
            &mut segs,
        )
        .expect("lower extreme cubic");
        assert_eq!(segs.len(), PATH_MAX_CUBIC_SUBDIVISIONS);
    }
}
