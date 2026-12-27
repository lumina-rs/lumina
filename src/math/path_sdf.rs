//! CPU mirrors of the WGSL analytical vector-path SDF and winding functions in
//! `common.wgsl`, `sdf.wgsl`, and `material.wgsl`.
//!
//! Having exact Rust counterparts lets unit tests and `proptest` suites verify
//! distance, winding, fill rules, caps, joins, and dashes without GPU readback.

use super::path::{
    LoweredSegment, SEG_FLAG_CONTOUR_CLOSED, SEG_FLAG_CONTOUR_END, SEG_FLAG_CONTOUR_START,
    SEG_FLAG_QUAD,
};
use super::sdf::{sd_polyline_join, sd_polyline_segment};

/// Minimum squared distance and closest parameter `t ∈ [0, 1]` from `p` to the
/// line segment `a → b`.
///
/// Mirror of `sd_segment_dist_t` in `common.wgsl`.
#[inline]
pub fn sd_segment_dist_t(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    let pa = [p[0] - a[0], p[1] - a[1]];
    let ba = [b[0] - a[0], b[1] - a[1]];
    let ba2 = ba[0] * ba[0] + ba[1] * ba[1];
    let t = if ba2 > 1e-12 {
        ((pa[0] * ba[0] + pa[1] * ba[1]) / ba2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rx = pa[0] - ba[0] * t;
    let ry = pa[1] - ba[1] * t;
    [rx * rx + ry * ry, t]
}

/// Minimum squared distance and closest parameter `t ∈ [0, 1]` from `p` to the
/// quadratic Bézier curve `(a, b, c)` using closed-form depressed cubic roots.
///
/// Mirror of `sd_quad_bezier_dist_t` in `common.wgsl`.
pub fn sd_quad_bezier_dist_t(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> [f32; 2] {
    let av = [b[0] - a[0], b[1] - a[1]];
    let bv = [a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1]];
    let bb = bv[0] * bv[0] + bv[1] * bv[1];
    let chord = [c[0] - a[0], c[1] - a[1]];
    let chord2 = chord[0] * chord[0] + chord[1] * chord[1];
    if bb < 1e-7 * chord2.max(1.0) {
        return sd_segment_dist_t(p, a, c);
    }

    let cv = [av[0] * 2.0, av[1] * 2.0];
    let dv = [a[0] - p[0], a[1] - p[1]];

    let kk = 1.0 / bb;
    let kx = kk * (av[0] * bv[0] + av[1] * bv[1]);
    let ky = kk * (2.0 * (av[0] * av[0] + av[1] * av[1]) + (dv[0] * bv[0] + dv[1] * bv[1])) / 3.0;
    let kz = kk * (dv[0] * av[0] + dv[1] * av[1]);

    let p_c = ky - kx * kx;
    let p3 = p_c * p_c * p_c;
    let q_c = kx * (2.0 * kx * kx - 3.0 * ky) + kz;
    let h = q_c * q_c + 4.0 * p3;

    let eval_d2 = |t: f32| -> f32 {
        let qx = dv[0] + (cv[0] + bv[0] * t) * t;
        let qy = dv[1] + (cv[1] + bv[1] * t) * t;
        qx * qx + qy * qy
    };

    if h >= 0.0 {
        let sh = h.sqrt();
        let x0 = (sh - q_c) * 0.5;
        let x1 = (-sh - q_c) * 0.5;
        let u0 = cbrt_signed(x0);
        let u1 = cbrt_signed(x1);
        let t = (u0 + u1 - kx).clamp(0.0, 1.0);
        [eval_d2(t), t]
    } else {
        let z = (-p_c).max(0.0).sqrt();
        let denom = p_c * z * 2.0;
        let v = if denom.abs() > 1e-12 {
            (q_c / denom).clamp(-1.0, 1.0).acos() / 3.0
        } else {
            0.0
        };
        let m = v.cos();
        let n = v.sin() * 1.732_050_8;
        let t0 = ((m + m) * z - kx).clamp(0.0, 1.0);
        let t1 = ((-n - m) * z - kx).clamp(0.0, 1.0);
        let d0 = eval_d2(t0);
        let d1 = eval_d2(t1);
        if d0 <= d1 { [d0, t0] } else { [d1, t1] }
    }
}

#[inline]
fn cbrt_signed(x: f32) -> f32 {
    let ax = x.abs();
    if ax <= 0.0 {
        0.0
    } else {
        x.signum() * ax.powf(1.0 / 3.0)
    }
}

/// Exact horizontal-ray (`+x`) winding contribution of a quadratic Bézier (or
/// line when `b = 0.5 * (a + c)`) relative to query point `p`.
///
/// Uses Eric Lengyel's 3-bit vertical half-space classification (`y > 0` vs
/// `y <= 0`) with Citardauq root stabilization so shared contour vertices,
/// horizontal segments, and local extrema never double-count or divide by zero.
///
/// Mirror of `quad_bezier_winding` in `common.wgsl`.
pub fn quad_bezier_winding(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> i32 {
    let p0 = [a[0] - p[0], a[1] - p[1]];
    let p1 = [b[0] - p[0], b[1] - p[1]];
    let p2 = [c[0] - p[0], c[1] - p[1]];

    let code =
        u32::from(p0[1] > 0.0) | (u32::from(p1[1] > 0.0) << 1) | (u32::from(p2[1] > 0.0) << 2);
    if code == 0 || code == 7 {
        return 0;
    }

    // y(t) = ay*t^2 - 2*by*t + cy
    let ay = p0[1] - 2.0 * p1[1] + p2[1];
    let by = p0[1] - p1[1];
    let cy = p0[1];

    let disc = by * by - ay * cy;
    if disc < 0.0 {
        return 0;
    }
    let s = disc.sqrt();

    // Citardauq stable roots:
    // t1 = (by - s) / ay (downward crossing: y goes + -> -, contributes -1)
    // t2 = (by + s) / ay (upward crossing:   y goes - -> +, contributes +1)
    let (t1, t2) = if by >= 0.0 {
        let q = by + s;
        let t1 = if q > 1e-12 { cy / q } else { 0.0 };
        let t2 = if ay.abs() > 1e-12 { q / ay } else { 0.0 };
        (t1, t2)
    } else {
        let q = by - s;
        let t1 = if ay.abs() > 1e-12 { q / ay } else { 0.0 };
        let t2 = if q.abs() > 1e-12 { cy / q } else { 0.0 };
        (t1, t2)
    };

    let ax = p0[0] - 2.0 * p1[0] + p2[0];
    let bx = p1[0] - p0[0];
    let eval_x = |t: f32| -> f32 { (ax * t + 2.0 * bx) * t + p0[0] };

    // Downward root `t1` is active for codes 1 (001), 2 (010), 3 (011), 5 (101).
    let use_t1 = matches!(code, 1 | 2 | 3 | 5);
    // Upward root `t2` is active for codes 2 (010), 4 (100), 5 (101), 6 (110).
    let use_t2 = matches!(code, 2 | 4 | 5 | 6);

    let mut w = 0i32;
    if use_t1 && eval_x(t1) > 0.0 {
        w -= 1;
    }
    if use_t2 && eval_x(t2) > 0.0 {
        w += 1;
    }
    w
}

/// 3-point Gauss-Legendre arc length of quadratic Bézier `(a, b, c)` over
/// `[0, t_end]` in pixel space.
///
/// Mirror of `quad_bezier_arc_length` in `common.wgsl`.
#[inline]
pub fn quad_bezier_arc_length(a: [f32; 2], b: [f32; 2], c: [f32; 2], t_end: f32) -> f32 {
    if t_end <= 0.0 {
        return 0.0;
    }
    let ab = [b[0] - a[0], b[1] - a[1]];
    let d2 = [a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1]];
    let speed = |u: f32| -> f32 {
        let vx = 2.0 * (ab[0] + d2[0] * u);
        let vy = 2.0 * (ab[1] + d2[1] * u);
        (vx * vx + vy * vy).sqrt()
    };

    // 3-point Gauss-Legendre nodes/weights mapped from [-1, 1] to [0, t_end].
    let half = 0.5 * t_end;
    let offset = half * 0.774_596_7; // sqrt(3/5)
    let w_edge = 5.0 / 9.0;
    let w_mid = 8.0 / 9.0;
    half * (w_edge * speed(half - offset) + w_mid * speed(half) + w_edge * speed(half + offset))
}

/// Unit start and end tangents for a segment `(a, b, c)`.
///
/// Mirror of `path_segment_tangents` in `common.wgsl`.
#[inline]
fn segment_tangents(a: [f32; 2], b: [f32; 2], c: [f32; 2], is_quad: bool) -> ([f32; 2], [f32; 2]) {
    let chord = [c[0] - a[0], c[1] - a[1]];
    let chord_len = (chord[0] * chord[0] + chord[1] * chord[1]).sqrt();
    let fallback = if chord_len > 1e-6 {
        [chord[0] / chord_len, chord[1] / chord_len]
    } else {
        [1.0, 0.0]
    };
    if !is_quad {
        return (fallback, fallback);
    }
    let s0 = [b[0] - a[0], b[1] - a[1]];
    let l0 = (s0[0] * s0[0] + s0[1] * s0[1]).sqrt();
    let t_start = if l0 > 1e-6 {
        [s0[0] / l0, s0[1] / l0]
    } else {
        fallback
    };
    let s1 = [c[0] - b[0], c[1] - b[1]];
    let l1 = (s1[0] * s1[0] + s1[1] * s1[1]).sqrt();
    let t_end = if l1 > 1e-6 {
        [s1[0] / l1, s1[1] / l1]
    } else {
        fallback
    };
    (t_start, t_end)
}

/// Signed distance to a flat-capped line segment where each end may independently
/// be flat (`true`) or round (`false`).
///
/// Mirror of `sd_line_capped` in `common.wgsl`.
#[inline]
fn sd_line_capped(
    p: [f32; 2],
    a: [f32; 2],
    b: [f32; 2],
    half_width: f32,
    flat_start: bool,
    flat_end: bool,
) -> f32 {
    if flat_start && flat_end {
        return sd_polyline_segment(p, a, b, half_width);
    }
    if !flat_start && !flat_end {
        return sd_segment_dist_t(p, a, b)[0].sqrt() - half_width;
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return 1e10;
    }
    let tx = dx / len;
    let ty = dy / len;
    let nx = -ty;
    let ny = tx;
    let wx = p[0] - a[0];
    let wy = p[1] - a[1];
    let u = wx * tx + wy * ty;
    let v = (wx * nx + wy * ny).abs();

    // Past the round end: Euclidean distance to the endpoint disk.
    if !flat_start && u < 0.0 {
        return (u * u + v * v).sqrt() - half_width;
    }
    if !flat_end && u > len {
        let du = u - len;
        return (du * du + v * v).sqrt() - half_width;
    }
    // Past the flat end (or inside the body): box distance against the flat end.
    let qx = if flat_start && u < 0.0 {
        -u
    } else if flat_end && u > len {
        u - len
    } else {
        // Inside [0, len]: distance to nearest flat end plane (negative).
        let d_s = if flat_start { -u } else { -1e10 };
        let d_e = if flat_end { u - len } else { -1e10 };
        d_s.max(d_e)
    };
    let qy = v - half_width;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    qx.max(qy).min(0.0) + outside
}

/// Apply a local flat cut at endpoint `endpoint` with outward unit tangent
/// `out_t` to a quadratic Bézier stroke distance `d_seg` when `t` is near that
/// endpoint.
#[inline]
fn apply_quad_flat_end(
    p: [f32; 2],
    endpoint: [f32; 2],
    out_t: [f32; 2],
    half_width: f32,
    d_seg: f32,
    at_endpoint: bool,
    in_end_half: bool,
) -> f32 {
    let wx = p[0] - endpoint[0];
    let wy = p[1] - endpoint[1];
    let dx = wx * out_t[0] + wy * out_t[1];
    if at_endpoint && dx >= 0.0 {
        let nx = -out_t[1];
        let ny = out_t[0];
        let dy = (wx * nx + wy * ny).abs() - half_width;
        return (dx * dx + dy.max(0.0).powi(2)).sqrt();
    }
    if in_end_half && dx < 0.0 {
        return d_seg.max(dx);
    }
    d_seg
}

/// Signed distance to a 1D repeating dash pattern `[0, dash]` over period
/// `dash + gap` with offset `offset`, combined with perpendicular distance `r`
/// (distance to centerline) and `half_width` under `cap` (`0`=Round, `1`=Square, `2`=Flat).
///
/// Mirror of `sd_dash_stroke` in `common.wgsl`.
#[inline]
pub fn sd_dash_stroke(
    r: f32,
    s: f32,
    half_width: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    cap: u32,
) -> f32 {
    let period = dash + gap;
    let shifted = s + offset;
    let phase = shifted - (shifted / period).floor() * period;
    let d_along = if phase <= dash {
        (-phase).max(phase - dash)
    } else {
        (phase - dash).min(period - phase)
    };
    if cap == 0 {
        // Round dash caps: semicircular pills along the curve.
        let along_out = d_along.max(0.0);
        (r * r + along_out * along_out).sqrt() - half_width
    } else {
        let da = if cap == 1 {
            d_along - half_width
        } else {
            d_along
        };
        let dp = r - half_width;
        let out = (dp.max(0.0).powi(2) + da.max(0.0).powi(2)).sqrt();
        dp.max(da).min(0.0) + out
    }
}

/// Squared distance from point `p` to the axis-aligned box `[min, max]`.
#[inline]
fn dist_sq_aabb(p: [f32; 2], min: [f32; 2], max: [f32; 2]) -> f32 {
    let dx = (min[0] - p[0]).max(p[0] - max[0]).max(0.0);
    let dy = (min[1] - p[1]).max(p[1] - max[1]).max(0.0);
    dx * dx + dy * dy
}

/// Signed distance to a filled [`LoweredSegment`] path in pixel space centered
/// on the element (`[-half_size, +half_size]`).
///
/// - `even_odd`: `false` = `FillRule::NonZero`, `true` = `FillRule::EvenOdd`.
///
/// Mirror of `sd_vector_path_fill_buf` in `sdf.wgsl` and `material.wgsl`.
pub fn sd_vector_path_fill(
    p: [f32; 2],
    segments: &[LoweredSegment],
    even_odd: bool,
    size: [f32; 2],
    half_size: [f32; 2],
) -> f32 {
    if segments.is_empty() {
        return 1e10;
    }

    let mut best_d2 = 1e20_f32;
    let mut winding = 0i32;

    for seg in segments {
        let a = [
            seg.p0[0] * size[0] - half_size[0],
            seg.p0[1] * size[1] - half_size[1],
        ];
        let b = [
            seg.p1[0] * size[0] - half_size[0],
            seg.p1[1] * size[1] - half_size[1],
        ];
        let c = [
            seg.p2[0] * size[0] - half_size[0],
            seg.p2[1] * size[1] - half_size[1],
        ];

        winding += quad_bezier_winding(p, a, b, c);

        let is_quad = (seg.flags & SEG_FLAG_QUAD) != 0;
        let min_pt = if is_quad {
            [a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1])]
        } else {
            [a[0].min(c[0]), a[1].min(c[1])]
        };
        let max_pt = if is_quad {
            [a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])]
        } else {
            [a[0].max(c[0]), a[1].max(c[1])]
        };

        if dist_sq_aabb(p, min_pt, max_pt) < best_d2 {
            let d2 = if is_quad {
                sd_quad_bezier_dist_t(p, a, b, c)[0]
            } else {
                sd_segment_dist_t(p, a, c)[0]
            };
            best_d2 = best_d2.min(d2);
        }
    }

    let inside = if even_odd {
        (winding & 1) != 0
    } else {
        winding != 0
    };
    let dist = best_d2.sqrt();
    if inside { -dist } else { dist }
}

/// Signed distance to a stroked [`LoweredSegment`] path in pixel space centered
/// on the element (`[-half_size, +half_size]`).
///
/// - `cap`: `0` = Round, `1` = Square, `2` = Flat.
/// - `join`: `0` = Miter, `1` = Round, `2` = Bevel.
/// - `dash`, `gap`, `offset`: pixel-space dash parameters (`dash <= 0 || gap <= 0` = solid).
///
/// Mirror of `sd_vector_path_stroke_buf` in `sdf.wgsl` and `material.wgsl`.
#[allow(clippy::too_many_arguments)]
pub fn sd_vector_path_stroke(
    p: [f32; 2],
    segments: &[LoweredSegment],
    half_width: f32,
    cap: u32,
    join: u32,
    miter_limit: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    size: [f32; 2],
    half_size: [f32; 2],
) -> f32 {
    if segments.is_empty() || half_width <= 0.0 {
        return 1e10;
    }

    let is_dashed = dash > 0.0 && gap > 0.0;
    let mut d = 1e10_f32;
    let mut cum_len = 0.0_f32;
    let mut prev_t_end = [1.0_f32, 0.0];
    let mut prev_len = 0.0_f32;
    let mut first_t_start = [1.0_f32, 0.0];
    let mut first_len = 0.0_f32;

    for seg in segments {
        let a = [
            seg.p0[0] * size[0] - half_size[0],
            seg.p0[1] * size[1] - half_size[1],
        ];
        let b = [
            seg.p1[0] * size[0] - half_size[0],
            seg.p1[1] * size[1] - half_size[1],
        ];
        let c = [
            seg.p2[0] * size[0] - half_size[0],
            seg.p2[1] * size[1] - half_size[1],
        ];

        let is_quad = (seg.flags & SEG_FLAG_QUAD) != 0;
        let is_start = (seg.flags & SEG_FLAG_CONTOUR_START) != 0;
        let is_end = (seg.flags & SEG_FLAG_CONTOUR_END) != 0;
        let is_closed = (seg.flags & SEG_FLAG_CONTOUR_CLOSED) != 0;

        if is_start {
            cum_len = 0.0;
        }

        let (t_start, t_end) = segment_tangents(a, b, c, is_quad);
        let seg_len = if is_quad {
            if is_dashed {
                quad_bezier_arc_length(a, b, c, 1.0)
            } else {
                // Control-polygon length upper-bounds the arc length for join back-clamping.
                let l0 = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                let l1 = ((c[0] - b[0]).powi(2) + (c[1] - b[1]).powi(2)).sqrt();
                l0 + l1
            }
        } else {
            ((c[0] - a[0]).powi(2) + (c[1] - a[1]).powi(2)).sqrt()
        };

        if is_start {
            first_t_start = t_start;
            first_len = seg_len;
        }

        let min_pt = if is_quad {
            [a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1])]
        } else {
            [a[0].min(c[0]), a[1].min(c[1])]
        };
        let max_pt = if is_quad {
            [a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])]
        } else {
            [a[0].max(c[0]), a[1].max(c[1])]
        };
        let bound_margin = d.max(0.0) + half_width * miter_limit.max(1.0);
        let near = dist_sq_aabb(p, min_pt, max_pt) <= bound_margin * bound_margin;

        if near {
            if is_dashed {
                let dt = if is_quad {
                    sd_quad_bezier_dist_t(p, a, b, c)
                } else {
                    sd_segment_dist_t(p, a, c)
                };
                let r = dt[0].sqrt();
                let s_local = if is_quad {
                    quad_bezier_arc_length(a, b, c, dt[1])
                } else {
                    dt[1] * seg_len
                };
                d = d.min(sd_dash_stroke(
                    r,
                    cum_len + s_local,
                    half_width,
                    dash,
                    gap,
                    offset,
                    cap,
                ));
            } else {
                let flat_start = (is_start && !is_closed && cap != 0)
                    || (!is_start && join != 1)
                    || (is_start && is_closed && join != 1);
                let flat_end = (is_end && !is_closed && cap != 0)
                    || (!is_end && join != 1)
                    || (is_end && is_closed && join != 1);

                let d_seg = if is_quad {
                    let dt = sd_quad_bezier_dist_t(p, a, b, c);
                    let mut ds = dt[0].sqrt() - half_width;
                    if flat_start {
                        ds = apply_quad_flat_end(
                            p,
                            a,
                            [-t_start[0], -t_start[1]],
                            half_width,
                            ds,
                            dt[1] <= 1e-5,
                            dt[1] < 0.5,
                        );
                    }
                    if flat_end {
                        ds = apply_quad_flat_end(
                            p,
                            c,
                            t_end,
                            half_width,
                            ds,
                            dt[1] >= 1.0 - 1e-5,
                            dt[1] > 0.5,
                        );
                    }
                    ds
                } else {
                    sd_line_capped(p, a, c, half_width, flat_start, flat_end)
                };
                d = d.min(d_seg);

                // Square caps on open contour endpoints extend `half_width` along outward tangent.
                if cap == 1 && is_start && !is_closed {
                    let ext = [
                        a[0] - t_start[0] * half_width,
                        a[1] - t_start[1] * half_width,
                    ];
                    d = d.min(sd_polyline_segment(p, ext, a, half_width));
                }
                if cap == 1 && is_end && !is_closed {
                    let ext = [c[0] + t_end[0] * half_width, c[1] + t_end[1] * half_width];
                    d = d.min(sd_polyline_segment(p, c, ext, half_width));
                }

                // Interior corner joins (Miter / Bevel; Round is already handled by round ends).
                if !is_start && join != 1 {
                    d = d.min(sd_polyline_join(
                        p,
                        a,
                        prev_t_end,
                        prev_len,
                        t_start,
                        seg_len,
                        half_width,
                        join,
                        miter_limit,
                    ));
                }
                if is_end && is_closed && join != 1 {
                    d = d.min(sd_polyline_join(
                        p,
                        c,
                        t_end,
                        seg_len,
                        first_t_start,
                        first_len,
                        half_width,
                        join,
                        miter_limit,
                    ));
                }
            }
        }

        if is_dashed {
            cum_len += seg_len;
        }
        prev_t_end = t_end;
        prev_len = seg_len;
    }

    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::path::{lower_commands, parse_svg_path_commands};
    use crate::math::sdf::sd_polyline;

    #[test]
    fn concentric_ring_distinguishes_nonzero_and_evenodd() {
        // Two concentric squares with the SAME winding (both CW in Y-down).
        let same_winding = "M 0.1 0.1 L 0.9 0.1 L 0.9 0.9 L 0.1 0.9 Z \
                            M 0.3 0.3 L 0.7 0.3 L 0.7 0.7 L 0.3 0.7 Z";
        let cmds = parse_svg_path_commands(same_winding).expect("parse");
        let lowered = lower_commands(&cmds, true).expect("lower");
        let size = [100.0, 100.0];
        let half = [50.0, 50.0];

        // Center (0.5, 0.5) -> p = (0, 0): NonZero sees winding=2 (inside), EvenOdd sees hole!
        let d_nz = sd_vector_path_fill([0.0, 0.0], &lowered.segments, false, size, half);
        let d_eo = sd_vector_path_fill([0.0, 0.0], &lowered.segments, true, size, half);
        assert!(
            d_nz < -19.0,
            "NonZero center should be inside (-20), got {d_nz}"
        );
        assert!(
            d_eo > 19.0,
            "EvenOdd center should be outside (+20), got {d_eo}"
        );

        // Ring wall (0.2, 0.5) -> p = (-30, 0): inside for BOTH rules.
        let d_wall_nz = sd_vector_path_fill([-30.0, 0.0], &lowered.segments, false, size, half);
        let d_wall_eo = sd_vector_path_fill([-30.0, 0.0], &lowered.segments, true, size, half);
        assert!((d_wall_nz + 10.0).abs() < 1e-3);
        assert!((d_wall_eo + 10.0).abs() < 1e-3);

        // Opposite winding (inner CCW): hole under BOTH NonZero and EvenOdd.
        let opp_winding = "M 0.1 0.1 L 0.9 0.1 L 0.9 0.9 L 0.1 0.9 Z \
                           M 0.3 0.3 L 0.3 0.7 L 0.7 0.7 L 0.7 0.3 Z";
        let opp = lower_commands(&parse_svg_path_commands(opp_winding).expect("parse"), true)
            .expect("lower");
        let d_opp_nz = sd_vector_path_fill([0.0, 0.0], &opp.segments, false, size, half);
        assert!(
            d_opp_nz > 19.0,
            "Opposite winding hole should be outside, got {d_opp_nz}"
        );
    }

    #[test]
    fn shared_vertex_horizontal_ray_has_no_scanline_glitch() {
        // Diamond whose left/right vertices sit exactly at y = 0.5 (p.y = 0.0).
        let diamond = "M 0.5 0.1 L 0.9 0.5 L 0.5 0.9 L 0.1 0.5 Z";
        let lowered =
            lower_commands(&parse_svg_path_commands(diamond).expect("parse"), true).expect("lower");
        let size = [100.0, 100.0];
        let half = [50.0, 50.0];

        // Query directly along y = 0.0 (the horizontal line passing through both vertices).
        assert!(sd_vector_path_fill([0.0, 0.0], &lowered.segments, false, size, half) < 0.0);
        assert!(sd_vector_path_fill([-45.0, 0.0], &lowered.segments, false, size, half) > 0.0);
        assert!(sd_vector_path_fill([45.0, 0.0], &lowered.segments, false, size, half) > 0.0);
    }

    #[test]
    fn svg_circle_sdf_matches_analytic_circle() {
        let circle = "M 0.1 0.5 A 0.4 0.4 0 1 0 0.9 0.5 A 0.4 0.4 0 1 0 0.1 0.5 Z";
        let lowered =
            lower_commands(&parse_svg_path_commands(circle).expect("parse"), true).expect("lower");
        let size = [200.0, 200.0];
        let half = [100.0, 100.0];
        let r = 80.0_f32;

        for y in (-95..=95).step_by(19) {
            for x in (-95..=95).step_by(19) {
                let p = [x as f32, y as f32];
                let expected = (p[0] * p[0] + p[1] * p[1]).sqrt() - r;
                let got = sd_vector_path_fill(p, &lowered.segments, false, size, half);
                assert!(
                    (got - expected).abs() < 0.15,
                    "circle SDF mismatch at {p:?}: got {got}, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn straight_stroked_path_matches_sd_polyline() {
        let pts_norm = [[0.1_f32, 0.8], [0.5, 0.2], [0.9, 0.7]];
        let d = "M 0.1 0.8 L 0.5 0.2 L 0.9 0.7";
        let lowered =
            lower_commands(&parse_svg_path_commands(d).expect("parse"), false).expect("lower");
        let size = [100.0, 100.0];
        let half = [50.0, 50.0];
        let pts_px: Vec<[f32; 2]> = pts_norm
            .iter()
            .map(|p| [p[0] * size[0] - half[0], p[1] * size[1] - half[1]])
            .collect();

        for join in [0u32, 1, 2] {
            for y in (-45..=45).step_by(9) {
                for x in (-45..=45).step_by(9) {
                    let p = [x as f32, y as f32];
                    let expected = sd_polyline(p, &pts_px, 4.0, join, 4.0);
                    let got = sd_vector_path_stroke(
                        p,
                        &lowered.segments,
                        4.0,
                        2, // Flat cap matches sd_polyline
                        join,
                        4.0,
                        0.0,
                        0.0,
                        0.0,
                        size,
                        half,
                    );
                    assert!(
                        (got - expected).abs() < 1e-3,
                        "join={join} at {p:?}: got {got}, expected {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn dashed_bezier_alternates_inside_and_gap() {
        let d = "M 0.0 0.5 Q 0.5 0.5 1.0 0.5";
        let lowered =
            lower_commands(&parse_svg_path_commands(d).expect("parse"), false).expect("lower");
        let size = [100.0, 100.0];
        let half = [50.0, 50.0];
        // Dash=10px, Gap=10px along horizontal line x in [-50, 50].
        // At s=5 (x=-45): inside first dash -> negative.
        let d_in = sd_vector_path_stroke(
            [-45.0, 0.0],
            &lowered.segments,
            2.0,
            2,
            1,
            4.0,
            10.0,
            10.0,
            0.0,
            size,
            half,
        );
        // At s=15 (x=-35): middle of first gap -> positive (~5px).
        let d_gap = sd_vector_path_stroke(
            [-35.0, 0.0],
            &lowered.segments,
            2.0,
            2,
            1,
            4.0,
            10.0,
            10.0,
            0.0,
            size,
            half,
        );
        assert!(d_in < -1.5, "expected inside dash, got {d_in}");
        assert!(d_gap > 4.0, "expected in gap, got {d_gap}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod prop {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn quad_bezier_dist_never_nan_or_negative(
                px in -200.0_f32..200.0,
                py in -200.0_f32..200.0,
                ax in -100.0_f32..100.0,
                ay in -100.0_f32..100.0,
                bx in -100.0_f32..100.0,
                by in -100.0_f32..100.0,
                cx in -100.0_f32..100.0,
                cy in -100.0_f32..100.0,
            ) {
                let res = sd_quad_bezier_dist_t([px, py], [ax, ay], [bx, by], [cx, cy]);
                prop_assert!(res[0].is_finite() && res[0] >= 0.0);
                prop_assert!(res[1].is_finite() && (0.0..=1.0).contains(&res[1]));
            }

            #[test]
            fn cubic_lower_and_fill_never_nan(
                px in -100.0_f32..100.0,
                py in -100.0_f32..100.0,
                c1x in 0.0_f32..1.0,
                c1y in 0.0_f32..1.0,
                c2x in 0.0_f32..1.0,
                c2y in 0.0_f32..1.0,
            ) {
                let cmds = [
                    crate::math::path::PathCommand::MoveTo([0.1, 0.5]),
                    crate::math::path::PathCommand::CubicTo {
                        c1: [c1x, c1y],
                        c2: [c2x, c2y],
                        to: [0.9, 0.5],
                    },
                    crate::math::path::PathCommand::Close,
                ];
                let lowered = lower_commands(&cmds, true).expect("lower");
                let d_fill = sd_vector_path_fill([px, py], &lowered.segments, false, [200.0, 200.0], [100.0, 100.0]);
                let d_stroke = sd_vector_path_stroke([px, py], &lowered.segments, 3.0, 0, 0, 4.0, 0.0, 0.0, 0.0, [200.0, 200.0], [100.0, 100.0]);
                prop_assert!(d_fill.is_finite());
                prop_assert!(d_stroke.is_finite());
            }
        }
    }
}
