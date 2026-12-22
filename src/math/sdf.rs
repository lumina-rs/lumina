//! Reference implementations of SDF functions for testing.
//!
//! These are Rust ports of the WGSL functions in `src/backend/shaders/sdf.wgsl`.
//! They serve two roles:
//!
//! 1. **Property tests** — unit tests here verify mathematical invariants
//!    (boundary = 0, inside < 0, outside > 0, continuity) that golden image
//!    tests cannot catch (since goldens lock in whatever the shader produces).
//!
//! 2. **GPU conformance baseline** — the compute test in `tests/visual/sdf_compute.rs`
//!    evaluates the *real* WGSL shader on the GPU and compares against these
//!    reference implementations. This catches drift if someone edits the WGSL
//!    without updating this file (or vice versa).

use std::f32::consts::TAU;

/// Signed distance to an annular sector (thick arc) with flat radial caps.
///
/// Mirror of `sd_arc(..., false)` in `sdf.wgsl`. Parameters:
/// - `p`: point relative to element center (screen coords: x right, y down)
/// - `start_angle`: start angle in radians, clockwise from top (12 o'clock)
/// - `sweep_angle`: sweep in radians (0 to TAU)
/// - `inner_r`: inner radius in pixels
/// - `outer_r`: outer radius in pixels
pub fn sd_arc(p: [f32; 2], start_angle: f32, sweep_angle: f32, inner_r: f32, outer_r: f32) -> f32 {
    sd_arc_capped(p, start_angle, sweep_angle, inner_r, outer_r, false)
}

/// Signed distance to an annular sector (thick arc) with selectable flat or
/// semicircular round caps.
///
/// Mirror of `sd_arc` in `sdf.wgsl`.
pub fn sd_arc_capped(
    p: [f32; 2],
    start_angle: f32,
    sweep_angle: f32,
    inner_r: f32,
    outer_r: f32,
    round_caps: bool,
) -> f32 {
    // Full circle: annular ring distance
    if sweep_angle >= TAU - 0.001 {
        let dist = (p[0] * p[0] + p[1] * p[1]).sqrt();
        let mid_r = (inner_r + outer_r) * 0.5;
        let half_t = (outer_r - inner_r) * 0.5;
        return (dist - mid_r).abs() - half_t;
    }

    if sweep_angle <= 0.0001 {
        return 1e10;
    }

    let mid_angle = start_angle + sweep_angle * 0.5;
    let half_sweep = sweep_angle * 0.5;

    // Rotate so arc center aligns with -Y
    let ca = mid_angle.cos();
    let sa = mid_angle.sin();
    let qx = (p[0] * ca + p[1] * sa).abs(); // includes mirror
    let qy = -p[0] * sa + p[1] * ca;

    let sc = half_sweep.sin();
    let cc = half_sweep.cos();
    let arc_dir = [sc, -cc];

    let dist_from_center = (qx * qx + qy * qy).sqrt();
    let mid_r = (inner_r + outer_r) * 0.5;
    let half_t = (outer_r - inner_r) * 0.5;

    // Angular boundary test (IQ's arc SDF adapted to -Y center)
    let cross_val = qx * cc + qy * sc;

    if round_caps {
        if cross_val < 0.0 {
            return (dist_from_center - mid_r).abs() - half_t;
        }
        let dx = qx - arc_dir[0] * mid_r;
        let dy = qy - arc_dir[1] * mid_r;
        return (dx * dx + dy * dy).sqrt() - half_t;
    }

    if cross_val <= 0.0 {
        // Inside angular span: intersection of annular ring + angular wedge
        let radial_dist = (dist_from_center - mid_r).abs() - half_t;
        radial_dist.max(cross_val)
    } else {
        // Outside angular span: distance to cap line segment
        let p_outer = [arc_dir[0] * outer_r, arc_dir[1] * outer_r];
        let p_inner = [arc_dir[0] * inner_r, arc_dir[1] * inner_r];
        let cap_dx = p_outer[0] - p_inner[0];
        let cap_dy = p_outer[1] - p_inner[1];
        let cap_len_sq = cap_dx * cap_dx + cap_dy * cap_dy;

        if cap_len_sq > 0.001 {
            let diff = [qx - p_inner[0], qy - p_inner[1]];
            let t = ((diff[0] * cap_dx + diff[1] * cap_dy) / cap_len_sq).clamp(0.0, 1.0);
            let closest = [p_inner[0] + cap_dx * t, p_inner[1] + cap_dy * t];
            let dx = qx - closest[0];
            let dy = qy - closest[1];
            (dx * dx + dy * dy).sqrt()
        } else {
            1e10
        }
    }
}

/// Signed distance to one unbounded rounded-corner region: the intersection
/// of a corner's two edge half-planes, with the corner cut to its circle.
///
/// Mirror of `sd_rounded_corner` in `sdf.wgsl`. `corner_sign` is the corner's
/// outward direction (top-left = `[-1, -1]`). Folding `p` by the corner's own
/// signs — rather than `abs(p)` — keeps the formula exact past the box
/// midlines, where an over-half arc reaches.
fn sd_rounded_corner(p: [f32; 2], b: [f32; 2], corner_sign: [f32; 2], r: f32) -> f32 {
    let qx = corner_sign[0] * p[0] - b[0] + r;
    let qy = corner_sign[1] * p[1] - b[1] + r;
    let outer = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt();
    qx.max(qy).min(0.0) + outer - r
}

/// Signed distance to a rounded rectangle with per-corner radii.
///
/// Mirror of `sd_rounded_box` in `sdf.wgsl`. Parameters:
/// - `p`: point relative to element center
/// - `b`: half-extents (half width, half height)
/// - `r`: corner radii `[top-left, top-right, bottom-right, bottom-left]`
///
/// Radii are expected CSS-normalized (adjacent radii never oversubscribe an
/// edge — [`crate::math::normalize_corner_radii`]). A single radius may still
/// legally reach the full box dimension, so arcs can cross the midlines. When
/// every radius fits its own quadrant (≤ half the box in both axes) the
/// classic quadrant formula runs unchanged; otherwise the shape is evaluated
/// as the intersection of the four rounded-corner regions (max of their
/// SDFs) — exact for every interior point and near the exterior boundary,
/// underestimating only in the far exterior field.
pub fn sd_rounded_box(p: [f32; 2], b: [f32; 2], r: [f32; 4]) -> f32 {
    let max_radius = r[0].max(r[1]).max(r[2]).max(r[3]);
    if max_radius <= b[0].min(b[1]) {
        let mut radii = r;
        if p[0] > 0.0 {
            radii = [radii[1], radii[0], radii[3], radii[2]];
        }
        if p[1] > 0.0 {
            radii = [radii[3], radii[2], radii[1], radii[0]];
        }
        let radius = radii[0];
        let qx = p[0].abs() - b[0] + radius;
        let qy = p[1].abs() - b[1] + radius;
        let outer = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt();
        return qx.max(qy).min(0.0) + outer - radius;
    }

    // An arc crosses a midline, so no per-quadrant (or any single-corner)
    // selection can be exact: two over-half arcs on opposite corners have
    // overlapping governing regions.
    let d_tl = sd_rounded_corner(p, b, [-1.0, -1.0], r[0]);
    let d_tr = sd_rounded_corner(p, b, [1.0, -1.0], r[1]);
    let d_br = sd_rounded_corner(p, b, [1.0, 1.0], r[2]);
    let d_bl = sd_rounded_corner(p, b, [-1.0, 1.0], r[3]);
    d_tl.max(d_tr).max(d_br).max(d_bl)
}

/// Iñigo Quilez's cubic smooth-corner SDF in normalized rotated UV space.
///
/// Mirror of `sdf_corner_cubic` in `sdf.wgsl`. The curve is the cubic
/// `c(t) = (t³ − 3t² + 2) / 3`, t ∈ [0, 1], which is C² at both endpoints
/// (curvature → 0). Bisection locates the parameter whose tangent is
/// perpendicular to the query vector, then distance is taken to the chord
/// between the two final bracket samples.
///
/// Reference: <https://iquilezles.org/articles/roundedboxes/>
fn sdf_corner_cubic(uv: [f32; 2]) -> f32 {
    let mut ta: f32 = 0.0;
    let mut tb: f32 = 1.0;
    for _ in 0..12 {
        let t = 0.5 * (ta + tb);
        let c = (t * t * (t - 3.0) + 2.0) / 3.0;
        let dc = t * (t - 2.0);
        let y = (uv[0] - t) + (uv[1] - c) * dc;
        if y > 0.0 {
            ta = t;
        } else {
            tb = t;
        }
    }
    let ca = (ta * ta * (ta - 3.0) + 2.0) / 3.0;
    let cb = (tb * tb * (tb - 3.0) + 2.0) / 3.0;
    let qa = [ta, ca];
    let qb = [tb, cb];
    let pa = [uv[0] - qa[0], uv[1] - qa[1]];
    let di = [qb[0] - qa[0], qb[1] - qa[1]];
    let denom = (di[0] * di[0] + di[1] * di[1]).max(1e-20);
    let h = (pa[0] * di[0] + pa[1] * di[1]) / denom;
    let h = h.clamp(0.0, 1.0);
    let rx = pa[0] - di[0] * h;
    let ry = pa[1] - di[1] * h;
    let length = (rx * rx + ry * ry).sqrt();
    let sign = (pa[1] * di[0] - pa[0] * di[1]).signum();
    length * sign
}

/// Signed distance to a rounded rectangle with corner smoothing (squircle).
///
/// Mirror of `sd_rounded_box_smooth` in `sdf.wgsl`. Uses the Iñigo Quilez
/// cubic smooth-corner SDF combined with an edge-extension factor
/// `K(s) = 1 + 0.88·s` — K(0.6) = 1.528 gives continuous G2+ squircle
/// squircle. The cubic curve has zero curvature at both tangent points, so
/// the SDF is C² across the flat-to-corner junction.
///
/// Parameters:
/// - `p`: point relative to element center
/// - `b`: half-extents (half width, half height)
/// - `r`: corner radii `[top-left, top-right, bottom-right, bottom-left]`
/// - `smoothing`: 0.0 = circular arc, 0.6 = continuous squircle, 1.0 = maximally smooth
pub fn sd_rounded_box_smooth(p: [f32; 2], b: [f32; 2], r: [f32; 4], smoothing: f32) -> f32 {
    if smoothing <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    let mut radii = r;
    if p[0] > 0.0 {
        radii = [radii[1], radii[0], radii[3], radii[2]];
    }
    if p[1] > 0.0 {
        radii = [radii[3], radii[2], radii[1], radii[0]];
    }
    let radius = radii[0];

    if radius <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    let edge_extension = 1.0 + smoothing * 0.88;
    let half_min = b[0].min(b[1]);
    let big_r = (radius * edge_extension).min(half_min.max(1e-4));

    let qx = p[0].abs() - b[0] + big_r;
    let qy = p[1].abs() - b[1] + big_r;

    // Outside the corner box: standard rounded-box SDF parameterized by big_r.
    if qx.min(qy) < 0.0 {
        let qmx = qx.max(0.0);
        let qmy = qy.max(0.0);
        let outer = (qmx * qmx + qmy * qmy).sqrt();
        return qx.max(qy).min(0.0) + outer - big_r;
    }

    // Inside the corner box: rotate 45° + normalize by big_r so the cubic
    // fits the unit UV rect, evaluate, then undo by R / sqrt(2).
    let uv = [(qx - qy).abs() / big_r, (qx + qy - big_r) / big_r];
    let d_uv = sdf_corner_cubic(uv);
    d_uv * big_r * std::f32::consts::FRAC_1_SQRT_2
}

/// Signed distance to an ellipse, exact: an outline ring or shadow spread grown
/// from it keeps its width all the way round.
///
/// Mirror of `sd_ellipse` in `sdf.wgsl`. The nearest boundary point is found by
/// Newton steps on its angle, kept as a unit vector that each step rotates
/// (Inigo Quilez's iterative ellipse distance). Parameters:
/// - `p`: point relative to element center
/// - `ab`: semi-axes `[a, b]` (half width, half height)
pub fn sd_ellipse(p: [f32; 2], ab: [f32; 2]) -> f32 {
    let [a, b] = ab;
    if a <= 0.0 || b <= 0.0 {
        return p[0].hypot(p[1]);
    }
    if a == b {
        return p[0].hypot(p[1]) - a;
    }
    let (px, py) = (p[0].abs(), p[1].abs());
    // Start at the end of the axis the point is nearer, by the sign of
    // a(px - a) - b(py - b).
    let (mut c, mut s): (f32, f32) = if a * (px - a) < b * (py - b) {
        (0.01, 1.0)
    } else {
        (1.0, 0.01)
    };
    let length = c.hypot(s);
    (c, s) = (c / length, s / length);
    // Eight steps hold the error under 1e-4 px from aspect 1 to 300 (the
    // `ellipse_distance_is_exact` test); six still leave 0.03 px at 40:1.
    for _ in 0..8 {
        let (ux, uy) = (a * c, b * s);
        let (vx, vy) = (-a * s, b * c);
        let (dx, dy) = (px - ux, py - uy);
        let along = dx * vx + dy * vy;
        let reach = dx * ux + dy * uy + vx * vx + vy * vy;
        let across = (reach * reach - along * along).max(0.0).sqrt();
        (c, s) = (
            (c * across - s * along) / reach,
            (s * across + c * along) / reach,
        );
    }
    let distance = (px - a * c).hypot(py - b * s);
    if (px / a).powi(2) + (py / b).powi(2) > 1.0 {
        distance
    } else {
        -distance
    }
}

/// Signed distance to a 2D box (axis-aligned, no rounding).
///
/// Mirror of `sd_box_2d` in `sdf.wgsl`. Parameters:
/// - `p`: point relative to box center
/// - `b`: half-extents (half width, half height)
pub fn sd_box_2d(p: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = p[0].abs() - b[0];
    let dy = p[1].abs() - b[1];
    let outer = (dx.max(0.0) * dx.max(0.0) + dy.max(0.0) * dy.max(0.0)).sqrt();
    outer + dx.max(dy).min(0.0)
}

/// Signed distance to a line segment with configurable end caps.
///
/// Mirror of `sd_line` in `sdf.wgsl`. Parameters:
/// - `p`: point to evaluate
/// - `start`: line start point
/// - `end`: line end point
/// - `half_width`: half the line thickness
/// - `cap_style`: 0 = round, 1 = square, 2 = flat (butt)
pub fn sd_line(
    p: [f32; 2],
    start: [f32; 2],
    end: [f32; 2],
    half_width: f32,
    cap_style: i32,
) -> f32 {
    let pa = [p[0] - start[0], p[1] - start[1]];
    let ba = [end[0] - start[0], end[1] - start[1]];
    let ba_len_sq = ba[0] * ba[0] + ba[1] * ba[1];
    if ba_len_sq < 0.0001 {
        return (pa[0] * pa[0] + pa[1] * pa[1]).sqrt() - half_width;
    }
    let h = (pa[0] * ba[0] + pa[1] * ba[1]) / ba_len_sq;

    match cap_style {
        0 => {
            // Round caps
            let h_clamped = h.clamp(0.0, 1.0);
            let dx = pa[0] - ba[0] * h_clamped;
            let dy = pa[1] - ba[1] * h_clamped;
            (dx * dx + dy * dy).sqrt() - half_width
        }
        1 => {
            // Square caps
            let line_len = ba_len_sq.sqrt();
            let extend = half_width / line_len;
            let h_clamped = h.clamp(-extend, 1.0 + extend);
            let closest = [start[0] + ba[0] * h_clamped, start[1] + ba[1] * h_clamped];
            let perp_dist = ((p[0] - closest[0]).powi(2) + (p[1] - closest[1]).powi(2)).sqrt();
            let along = (h - 0.5) * line_len;
            let half_total_len = line_len * 0.5 + half_width;
            sd_box_2d([along, perp_dist - half_width], [half_total_len, 0.0])
        }
        2 => {
            // Flat caps
            if !(0.0..=1.0).contains(&h) {
                return 1e10;
            }
            let dx = pa[0] - ba[0] * h;
            let dy = pa[1] - ba[1] * h;
            (dx * dx + dy * dy).sqrt() - half_width
        }
        _ => {
            // Default: same as round caps
            let h_clamped = h.clamp(0.0, 1.0);
            let dx = pa[0] - ba[0] * h_clamped;
            let dy = pa[1] - ba[1] * h_clamped;
            (dx * dx + dy * dy).sqrt() - half_width
        }
    }
}

/// Signed distance to a general polygon (winding number based).
///
/// Mirror of `sd_polygon_general` in `sdf.wgsl`. Parameters:
/// - `p`: point relative to polygon center
/// - `v`: slice of vertex positions
/// - `n`: number of active vertices (must be >= 3)
pub fn sd_polygon_general(p: [f32; 2], v: &[[f32; 2]], n: usize) -> f32 {
    if n < 3 {
        return 1e10;
    }

    // Distance to closest edge (squared)
    let dx0 = p[0] - v[0][0];
    let dy0 = p[1] - v[0][1];
    let mut d = dx0 * dx0 + dy0 * dy0;

    // Winding number sign
    let mut s = 1.0_f32;

    let mut j = n - 1;
    for i in 0..n {
        // Edge from v[j] to v[i]
        let ex = v[j][0] - v[i][0];
        let ey = v[j][1] - v[i][1];
        let wx = p[0] - v[i][0];
        let wy = p[1] - v[i][1];

        // Distance to edge segment
        let dot_we = wx * ex + wy * ey;
        let dot_ee = ex * ex + ey * ey;
        let t = (dot_we / dot_ee).clamp(0.0, 1.0);
        let bx = wx - ex * t;
        let by = wy - ey * t;
        d = d.min(bx * bx + by * by);

        // Winding number contribution
        let c0 = p[1] >= v[i][1];
        let c1 = p[1] < v[j][1];
        let c2 = ex * wy > ey * wx;
        if (c0 && c1 && c2) || (!c0 && !c1 && !c2) {
            s = -s;
        }

        j = i;
    }

    s * d.sqrt()
}

/// Signed distance to a polygon with per-vertex corner rounding.
///
/// Mirror of `sd_polygon_rounded` in `sdf.wgsl`. Parameters:
/// - `p`: point relative to polygon center
/// - `v`: slice of vertex positions
/// - `r`: slice of per-vertex radii (in the same coordinate space as vertices)
/// - `n`: number of active vertices
///
/// For each vertex with `r[i] > 0`, the sharp corner is replaced by a circular
/// arc of radius `r[i]`. The arc center is computed at the intersection of the
/// two adjacent edges each inset by `r[i]`, producing tangent-continuous
/// transitions between straight edges and arcs.
pub fn sd_polygon_rounded(p: [f32; 2], v: &[[f32; 2]], r: &[f32], n: usize) -> f32 {
    let mut base_dist = sd_polygon_general(p, v, n);

    for i in 0..n {
        if r[i] <= 0.0 {
            continue;
        }

        let prev = (i + n - 1) % n;
        let next = (i + 1) % n;

        // Directions from vertex i toward its neighbors
        let dp = [v[prev][0] - v[i][0], v[prev][1] - v[i][1]];
        let dn = [v[next][0] - v[i][0], v[next][1] - v[i][1]];
        let lp = (dp[0] * dp[0] + dp[1] * dp[1]).sqrt();
        let ln = (dn[0] * dn[0] + dn[1] * dn[1]).sqrt();
        if lp < 1e-6 || ln < 1e-6 {
            continue;
        }
        let dp_n = [dp[0] / lp, dp[1] / lp];
        let dn_n = [dn[0] / ln, dn[1] / ln];

        // Interior angle at this vertex
        let cos_theta = dp_n[0] * dn_n[0] + dp_n[1] * dn_n[1];
        let sin_half = ((1.0 - cos_theta) * 0.5).max(0.0).sqrt();
        if sin_half < 1e-4 {
            continue; // Near-straight angle, rounding has no visible effect
        }
        let cos_half = ((1.0 + cos_theta) * 0.5).max(0.0).sqrt().max(1e-6);

        // Clamp the radius so the tangent points stay on the vertex's share of
        // each adjacent edge: the edge split between its two endpoints in
        // proportion to their radii, so two equal corners take half each and
        // a sharp neighbour (a callout's pointer base) leaves the whole edge
        // to this one. tangent_offset = ri * cos_half / sin_half.
        let share = |length: f32, neighbour: f32| {
            let neighbour = neighbour.max(0.0);
            if r[i] + neighbour > 0.0 {
                length * r[i] / (r[i] + neighbour)
            } else {
                length * 0.5
            }
        };
        let max_tangent = share(lp, r[prev]).min(share(ln, r[next]));
        let ri = r[i].min(max_tangent * sin_half / cos_half);

        // Arc center: vertex offset inward along the angle bisector
        let bx = dp_n[0] + dn_n[0];
        let by = dp_n[1] + dn_n[1];
        let bis_len = (bx * bx + by * by).sqrt();
        if bis_len < 1e-6 {
            continue;
        }
        let offset = ri / sin_half;
        let cx = v[i][0] + (bx / bis_len) * offset;
        let cy = v[i][1] + (by / bis_len) * offset;

        // Corner region test: p must be closer to the vertex than
        // the tangent point on BOTH adjacent edges.
        // Tangent offset = r / tan(θ/2).
        let tangent_offset = ri * cos_half / sin_half;

        let wx = p[0] - v[i][0];
        let wy = p[1] - v[i][1];
        let proj_prev = wx * dp_n[0] + wy * dp_n[1];
        let proj_next = wx * dn_n[0] + wy * dn_n[1];

        if proj_prev < tangent_offset && proj_next < tangent_offset {
            let dx = p[0] - cx;
            let dy = p[1] - cy;
            let arc_dist = (dx * dx + dy * dy).sqrt() - ri;
            base_dist = base_dist.max(arc_dist);
        }
    }

    base_dist
}

/// Signed distance to a flat-capped polyline segment from `a` to `b` with
/// stroke half-width `half_width`.
///
/// Mirror of `sd_polyline_segment` in `common.wgsl`.
#[inline]
pub fn sd_polyline_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2], half_width: f32) -> f32 {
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
    let mx = p[0] - 0.5 * (a[0] + b[0]);
    let my = p[1] - 0.5 * (a[1] + b[1]);
    let qx = (mx * tx + my * ty).abs() - 0.5 * len;
    let qy = (mx * nx + my * ny).abs() - half_width;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    qx.max(qy).min(0.0) + outside
}

/// Signed distance to the join primitive at interior polyline vertex `v`,
/// connecting incoming segment direction `t_in` (length `len_in`) to outgoing
/// segment direction `t_out` (length `len_out`).
///
/// - `join`: `0` = Miter (falls back to Bevel past `miter_limit`), `1` = Round,
///   `2` = Bevel.
///
/// Mirror of `sd_polyline_join` in `common.wgsl`.
#[allow(clippy::too_many_arguments)]
pub fn sd_polyline_join(
    p: [f32; 2],
    v: [f32; 2],
    t_in: [f32; 2],
    len_in: f32,
    t_out: [f32; 2],
    len_out: f32,
    half_width: f32,
    join: u32,
    miter_limit: f32,
) -> f32 {
    let w = [p[0] - v[0], p[1] - v[1]];
    let d_back1 = -(w[0] * t_in[0] + w[1] * t_in[1]) - len_in;
    let d_back2 = (w[0] * t_out[0] + w[1] * t_out[1]) - len_out;
    let d_back = d_back1.max(d_back2);

    let cross = t_in[0] * t_out[1] - t_in[1] * t_out[0];
    let dot_t = (t_in[0] * t_out[0] + t_in[1] * t_out[1]).clamp(-1.0, 1.0);

    // Straight continuation: adjacent segments already meet flush.
    if cross.abs() < 1e-5 && dot_t >= 0.0 {
        return 1e10;
    }

    // Round join: disk of radius half_width clamped to adjacent segment lengths.
    if join == 1 {
        let r = (w[0] * w[0] + w[1] * w[1]).sqrt() - half_width;
        return r.max(d_back);
    }

    // 180-degree reversal: Miter (exceeds limit) and Bevel both cap flat, which
    // the flat-capped segments already produce.
    let cos_half = ((1.0 + dot_t) * 0.5).max(0.0).sqrt();
    if cos_half < 1e-4 {
        return 1e10;
    }

    // Outward normals on the convex side of the bend.
    let s = if cross >= 0.0 { 1.0_f32 } else { -1.0_f32 };
    let u_in = [s * t_in[1], -s * t_in[0]];
    let u_out = [s * t_out[1], -s * t_out[0]];

    let bx_raw = u_in[0] + u_out[0];
    let by_raw = u_in[1] + u_out[1];
    let b_len = (bx_raw * bx_raw + by_raw * by_raw).sqrt();
    if b_len < 1e-6 {
        return 1e10;
    }
    let b = [bx_raw / b_len, by_raw / b_len];

    let w_u_in = w[0] * u_in[0] + w[1] * u_in[1];
    let w_u_out = w[0] * u_out[0] + w[1] * u_out[1];
    let d1 = w_u_in - half_width;
    let d2 = w_u_out - half_width;
    let d_in1 = -w_u_in - half_width;
    let d_in2 = -w_u_out - half_width;
    let d_bounds = d_in1.max(d_in2).max(d_back);

    let use_miter = join == 0 && (1.0 / cos_half) <= miter_limit;
    if use_miter {
        let d_planes = d1.max(d2).max(d_bounds);
        if d_planes <= 0.0 {
            return d_planes;
        }
        let miter_dist = half_width / cos_half;
        let q = [w[0] - b[0] * miter_dist, w[1] - b[1] * miter_dist];
        let past_in = -(q[0] * t_in[0] + q[1] * t_in[1]) <= 0.0;
        let past_out = (q[0] * t_out[0] + q[1] * t_out[1]) <= 0.0;
        if past_in && past_out {
            let tip_dist = (q[0] * q[0] + q[1] * q[1]).sqrt();
            return tip_dist.max(d_planes);
        }
        return d_planes;
    }

    // Bevel join (explicit JoinStyle::Bevel or Miter past miter_limit).
    let c_bevel = half_width * cos_half;
    let d_b = (w[0] * b[0] + w[1] * b[1]) - c_bevel;
    let d_planes = d1.max(d2).max(d_b).max(d_bounds);
    if d_planes <= 0.0 {
        return d_planes;
    }
    let a_pt = [u_in[0] * half_width, u_in[1] * half_width];
    let b_pt = [u_out[0] * half_width, u_out[1] * half_width];
    let ab = [b_pt[0] - a_pt[0], b_pt[1] - a_pt[1]];
    let wa = [w[0] - a_pt[0], w[1] - a_pt[1]];
    let ab_len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if ab_len2 > 1e-12 {
        ((wa[0] * ab[0] + wa[1] * ab[1]) / ab_len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rx = wa[0] - ab[0] * t;
    let ry = wa[1] - ab[1] * t;
    let d_bevel_seg = (rx * rx + ry * ry).sqrt();
    d_bevel_seg.max(d_planes)
}

/// Signed distance to an open polyline with flat end caps and analytical joins.
///
/// Mirror of `sd_polyline` in `sdf.wgsl` and `material.wgsl`. Parameters:
/// - `p`: point relative to element center (in pixel space)
/// - `pts`: centerline points in the same coordinate space (must have `len >= 2`)
/// - `half_width`: half the stroke width in the same coordinate space
/// - `join`: `0` = Miter, `1` = Round, `2` = Bevel
/// - `miter_limit`: maximum outer miter-to-half-width ratio before beveling
pub fn sd_polyline(
    p: [f32; 2],
    pts: &[[f32; 2]],
    half_width: f32,
    join: u32,
    miter_limit: f32,
) -> f32 {
    if pts.len() < 2 || half_width <= 0.0 {
        return 1e10;
    }

    let mut d = 1e10_f32;
    let mut has_prev = false;
    let mut prev_t = [1.0_f32, 0.0];
    let mut prev_len = 0.0_f32;

    for i in 0..(pts.len() - 1) {
        let a = pts[i];
        let b = pts[i + 1];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            continue;
        }
        let t = [dx / len, dy / len];
        d = d.min(sd_polyline_segment(p, a, b, half_width));
        if has_prev {
            d = d.min(sd_polyline_join(
                p,
                a,
                prev_t,
                prev_len,
                t,
                len,
                half_width,
                join,
                miter_limit,
            ));
        }
        prev_t = t;
        prev_len = len;
        has_prev = true;
    }

    d
}

// ============================================================================
// Gaussian-blurred coverage (box-shadow math)
// ============================================================================
//
// A `box-shadow` is the Gaussian blur of the (rounded) border-box silhouette.
// For a straight edge that blur has a closed form — the error function — and
// the same machine generalises: antialiasing is just a Gaussian edge at
// σ ≈ ½ px. The functions below are mirrored in `sdf.wgsl` (where `erf` has no
// builtin and uses the same A&S 7.1.26 polynomial) and exercised against a
// brute-force 2-D convolution in the tests.

/// Error function, Abramowitz & Stegun 7.1.26 polynomial approximation.
///
/// Maximum absolute error ≤ 1.5e-7 over all `x`. `erf` is odd, so negative
/// inputs reflect the non-negative branch. Mirror of `erf` in `sdf.wgsl`.
pub fn erf(x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();

    const P: f32 = 0.327_591_1;
    const A1: f32 = 0.254_829_6;
    const A2: f32 = -0.284_496_74;
    const A3: f32 = 1.421_413_7;
    const A4: f32 = -1.453_152;
    const A5: f32 = 1.061_405_4;

    let t = 1.0 / (1.0 + P * x);
    // Horner form of (a1·t + a2·t² + a3·t³ + a4·t⁴ + a5·t⁵).
    let poly = ((((A5 * t + A4) * t + A3) * t + A2) * t + A1) * t;
    sign * (1.0 - poly * (-x * x).exp())
}

/// Complementary error function `1 − erf(x)`. Mirror of `erfc` in `sdf.wgsl`.
pub fn erfc(x: f32) -> f32 {
    1.0 - erf(x)
}

/// Coverage in `[0, 1]` of a Gaussian-blurred half-plane at signed distance `d`
/// (negative inside the covered half-plane, positive outside), blurred with
/// standard deviation `sigma`.
///
/// Exact for a straight edge; excellent wherever the local curvature radius is
/// large relative to `sigma`. `gaussian_coverage(d, 0.5)` reproduces a ½-pixel
/// antialiased edge; raising `sigma` turns the *same* function into a soft
/// shadow edge. This is the general fallback for ellipse / polygon / arbitrary
/// shapes, where no closed form exists. Mirror of `gaussian_coverage` in
/// `sdf.wgsl`.
pub fn gaussian_coverage(d: f32, sigma: f32) -> f32 {
    if sigma <= 0.0 {
        // Degenerate blur collapses to a hard step at the boundary.
        return if d <= 0.0 { 1.0 } else { 0.0 };
    }
    0.5 * erfc(d / (sigma * std::f32::consts::SQRT_2))
}

/// 1-D Gaussian probability density at `x` with standard deviation `sigma`.
fn gaussian_pdf(x: f32, sigma: f32) -> f32 {
    let g = (-(x * x) / (2.0 * sigma * sigma)).exp();
    g / (TAU.sqrt() * sigma)
}

/// Coverage in `[0, 1]` of a Gaussian-blurred *rounded* rectangle at `point`
/// (relative to the box centre): Evan Wallace's "Fast Rounded Rectangle
/// Shadows" generalized to per-corner radii — exact `erf` over each row's
/// x-interval, 4-sample midpoint integration in y across the ±3σ band.
///
/// `half_size` is half the box extent; `radii` are the corner radii
/// `[top-left, top-right, bottom-right, bottom-left]`, CSS-normalized
/// ([`crate::math::normalize_corner_radii`]) — a single radius may still
/// exceed half the box, so arcs may cross the horizontal midline. Every
/// horizontal row of the (convex) shape is an interval whose two ends are
/// each governed by exactly one feature selected by `y` alone (see
/// `rounded_box_row_extent`), so the per-row extent — and therefore this
/// coverage — is exact for any legal radii, uniform or not, over-half or not.
///
/// This is the exact path the renderer uses for rounded rects, where the
/// half-plane assumption of [`gaussian_coverage`] errs near tight corners.
/// Mirror of `rounded_box_shadow` in `sdf.wgsl`.
pub fn rounded_box_shadow(
    half_size: [f32; 2],
    point: [f32; 2],
    sigma: f32,
    radii: [f32; 4],
) -> f32 {
    if sigma <= 0.0 {
        return if sd_rounded_box(point, half_size, radii) <= 0.0 {
            1.0
        } else {
            0.0
        };
    }

    // Integrate the x-extent of the rounded box, weighted by the y-Gaussian,
    // over the ±3σ band intersected with the box's vertical span.
    let low = point[1] - half_size[1];
    let high = point[1] + half_size[1];
    let start = (-3.0 * sigma).clamp(low, high);
    let end = (3.0 * sigma).clamp(low, high);
    let step = (end - start) / 4.0;
    if step <= 0.0 {
        return 0.0;
    }

    let mut y = start + step * 0.5;
    let mut value = 0.0;
    for _ in 0..4 {
        value += rounded_box_shadow_x(point[0], point[1] - y, sigma, radii, half_size)
            * gaussian_pdf(y, sigma)
            * step;
        y += step;
    }
    value
}

/// Exact (erf-closed-form) coverage of one horizontal slice of the rounded
/// box at vertical offset `y`, blurred in x by `sigma`. The slice is the
/// interval `[−left, right]` where each side's extent comes from its own two
/// corners, so left/right need not be symmetric. Helper for
/// [`rounded_box_shadow`]; mirror of `rounded_box_shadow_x` in `sdf.wgsl`.
fn rounded_box_shadow_x(x: f32, y: f32, sigma: f32, radii: [f32; 4], half_size: [f32; 2]) -> f32 {
    let left = rounded_box_row_extent(y, half_size, radii[0], radii[3]);
    let right = rounded_box_row_extent(y, half_size, radii[1], radii[2]);
    let inv = std::f32::consts::FRAC_1_SQRT_2 / sigma; // √0.5 / σ
    let lo = 0.5 + 0.5 * erf((x - right) * inv);
    let hi = 0.5 + 0.5 * erf((x + left) * inv);
    hi - lo
}

/// Distance from the box's vertical centreline to one side's boundary at row
/// `y` (positive down). By convexity the row's end on a given side is governed
/// by exactly one feature, selected by `y` alone: the top arc above its
/// side-edge tangent (`C_top.y = r_top − hy`), the straight side edge between
/// the two tangents, the bottom arc below (`C_bot.y = hy − r_bot`). CSS
/// normalization (`r_top + r_bot ≤ 2·hy`) keeps the tangent ys ordered, so
/// the selection is total and stays exact when an arc crosses the horizontal
/// midline (over-half radii).
///
/// In the straight-edge band the extent is written `hx − r + √(r²)` rather
/// than plainly `hx`: that keeps every branch on the identical expression the
/// pre-per-corner uniform closed form used, so uniform radii reproduce it
/// bit-for-bit (existing goldens pin those bytes). Mirror of
/// `rounded_box_row_extent` in `sdf.wgsl`.
fn rounded_box_row_extent(y: f32, half_size: [f32; 2], r_top: f32, r_bottom: f32) -> f32 {
    let top_tangent = r_top - half_size[1];
    let bottom_tangent = half_size[1] - r_bottom;
    let (r, delta) = if y <= top_tangent {
        (r_top, y - top_tangent)
    } else if y >= bottom_tangent {
        (r_bottom, y - bottom_tangent)
    } else if y < 0.0 {
        (r_top, 0.0)
    } else {
        (r_bottom, 0.0)
    };
    half_size[0] - r + (r * r - delta * delta).max(0.0).sqrt()
}

/// CSS `box-shadow` spread applied to one corner radius (css-backgrounds-3
/// "shadow shape"): the radius follows the silhouette, growing (outer
/// shadows) or shrinking (inset shadows) by `growth`. A radius smaller than a
/// positive growth grows by less — `growth · (1 + (r/growth − 1)³)` — so a
/// nearly-sharp corner stays nearly sharp instead of inflating into a
/// quarter-circle of the full spread. Shrinking needs no such rule: the cubic
/// multiplier followed by the zero clamp is algebraically the plain clamp, so
/// `max(r + growth, 0)` covers every non-growing case. Mirror of
/// `spread_corner_radius` in `sdf.wgsl`.
pub fn spread_corner_radius(radius: f32, growth: f32) -> f32 {
    if growth > 0.0 && radius < growth {
        let t = radius / growth - 1.0;
        radius + growth * (1.0 + t * t * t)
    } else {
        (radius + growth).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

    const EPS: f32 = 0.01;

    fn cw_dir(angle: f32) -> [f32; 2] {
        [angle.sin(), -angle.cos()]
    }

    fn point_on_arc(angle: f32, radius: f32) -> [f32; 2] {
        let d = cw_dir(angle);
        [d[0] * radius, d[1] * radius]
    }

    fn assert_approx(actual: f32, expected: f32, tolerance: f32, msg: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{msg}: expected {expected:.4}, got {actual:.4} (tol {tolerance})"
        );
    }

    fn assert_inside(val: f32, msg: &str) {
        assert!(val < -EPS, "{msg}: expected inside (< 0), got {val:.4}");
    }

    fn assert_outside(val: f32, msg: &str) {
        assert!(val > EPS, "{msg}: expected outside (> 0), got {val:.4}");
    }

    fn assert_boundary(val: f32, msg: &str) {
        assert_approx(val, 0.0, 1.0, msg);
    }

    // ====================================================================
    // 1. Boundary points return SDF ≈ 0
    // ====================================================================

    #[test]
    fn arc_boundary_at_outer_radius() {
        // 90° arc starting at top, outer edge midway through sweep
        let d = sd_arc(point_on_arc(FRAC_PI_4, 50.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_boundary(d, "outer radius at mid-sweep");
    }

    #[test]
    fn arc_boundary_at_inner_radius() {
        // Ring: inner edge midway through sweep
        let d = sd_arc(point_on_arc(FRAC_PI_4, 37.5), 0.0, FRAC_PI_2, 37.5, 50.0);
        assert_boundary(d, "inner radius at mid-sweep");
    }

    #[test]
    fn arc_boundary_at_cap_endpoint() {
        // Point on the cap at start_angle, at mid_r
        let mid_r = (0.0 + 50.0) / 2.0;
        let d = sd_arc(point_on_arc(0.0, mid_r), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_boundary(d, "cap at start_angle");
    }

    #[test]
    fn arc_boundary_at_cap_end() {
        // Point on the cap at start_angle + sweep, at mid_r
        let mid_r = 25.0;
        let d = sd_arc(point_on_arc(FRAC_PI_2, mid_r), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_boundary(d, "cap at end_angle");
    }

    // ====================================================================
    // 2. Interior points return SDF < 0
    // ====================================================================

    #[test]
    fn arc_inside_center_of_pie() {
        // Center of a quarter pie (mid-sweep, mid-radius)
        let d = sd_arc(point_on_arc(FRAC_PI_4, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_inside(d, "center of quarter pie");
    }

    #[test]
    fn arc_inside_ring() {
        // Center of a 270° ring (mid-sweep, mid-radius)
        let mid_r = (37.5 + 50.0) / 2.0;
        let d = sd_arc(
            point_on_arc(FRAC_PI_2, mid_r),
            0.0,
            3.0 * FRAC_PI_2,
            37.5,
            50.0,
        );
        assert_inside(d, "inside 270° ring");
    }

    #[test]
    fn arc_inside_wide_arc() {
        // A 270° arc: test point at 100° from start (well within sweep)
        let angle = 100.0_f32.to_radians();
        let d = sd_arc(
            point_on_arc(angle, 40.0),
            0.0,
            270.0_f32.to_radians(),
            30.0,
            50.0,
        );
        assert_inside(d, "inside 270° arc at 100°");
    }

    // ====================================================================
    // 3. Exterior points return SDF > 0
    // ====================================================================

    #[test]
    fn arc_outside_past_sweep() {
        // Point past the end of a 90° arc (at 135°)
        let d = sd_arc(
            point_on_arc(135.0_f32.to_radians(), 25.0),
            0.0,
            FRAC_PI_2,
            0.0,
            50.0,
        );
        assert_outside(d, "past sweep end");
    }

    #[test]
    fn arc_outside_before_start() {
        // Point before the start of a 90° arc (at 315° = -45°)
        let d = sd_arc(
            point_on_arc(315.0_f32.to_radians(), 25.0),
            0.0,
            FRAC_PI_2,
            0.0,
            50.0,
        );
        assert_outside(d, "before sweep start");
    }

    #[test]
    fn arc_outside_beyond_outer_radius() {
        // Mid-sweep but far beyond outer radius
        let d = sd_arc(point_on_arc(FRAC_PI_4, 80.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_outside(d, "beyond outer radius");
    }

    #[test]
    fn arc_outside_inside_hole() {
        // Inside the hole of a ring
        let d = sd_arc(point_on_arc(FRAC_PI_4, 10.0), 0.0, FRAC_PI_2, 37.5, 50.0);
        assert_outside(d, "inside ring hole");
    }

    #[test]
    fn arc_outside_origin() {
        // Origin should be outside a ring
        let d = sd_arc([0.0, 0.0], 0.0, FRAC_PI_2, 37.5, 50.0);
        assert_outside(d, "origin outside ring");
    }

    // ====================================================================
    // 4. Angular boundary correctness for various sweep sizes
    //    This is the class of bug the sign error caused.
    // ====================================================================

    /// For any sweep angle, a point JUST inside the sweep boundary should be
    /// inside, and a point JUST outside should be outside.
    fn check_angular_boundary(sweep_deg: f32, inner_r: f32, outer_r: f32) {
        let sweep = sweep_deg.to_radians();
        let mid_r = (inner_r + outer_r) / 2.0;
        let start = 0.0_f32;

        // Point 2° inside the end boundary
        let inside_angle = start + sweep - 2.0_f32.to_radians();
        let d_in = sd_arc(
            point_on_arc(inside_angle, mid_r),
            start,
            sweep,
            inner_r,
            outer_r,
        );
        assert!(
            d_in < 0.0,
            "sweep={sweep_deg}°: 2° inside end boundary should be negative, got {d_in:.4}"
        );

        // Point 5° outside the end boundary
        let outside_angle = start + sweep + 5.0_f32.to_radians();
        let d_out = sd_arc(
            point_on_arc(outside_angle, mid_r),
            start,
            sweep,
            inner_r,
            outer_r,
        );
        assert!(
            d_out > 0.0,
            "sweep={sweep_deg}°: 5° past end boundary should be positive, got {d_out:.4}"
        );

        // Point 2° inside the start boundary
        let inside_start = start + 2.0_f32.to_radians();
        let d_in_s = sd_arc(
            point_on_arc(inside_start, mid_r),
            start,
            sweep,
            inner_r,
            outer_r,
        );
        assert!(
            d_in_s < 0.0,
            "sweep={sweep_deg}°: 2° inside start boundary should be negative, got {d_in_s:.4}"
        );

        // Point 5° before the start boundary
        let before_start = start - 5.0_f32.to_radians();
        let d_out_s = sd_arc(
            point_on_arc(before_start, mid_r),
            start,
            sweep,
            inner_r,
            outer_r,
        );
        assert!(
            d_out_s > 0.0,
            "sweep={sweep_deg}°: 5° before start boundary should be positive, got {d_out_s:.4}"
        );
    }

    #[test]
    fn angular_boundary_30_deg_pie() {
        check_angular_boundary(30.0, 0.0, 50.0);
    }

    #[test]
    fn angular_boundary_90_deg_pie() {
        check_angular_boundary(90.0, 0.0, 50.0);
    }

    #[test]
    fn angular_boundary_180_deg_ring() {
        check_angular_boundary(180.0, 30.0, 50.0);
    }

    #[test]
    fn angular_boundary_270_deg_ring() {
        check_angular_boundary(270.0, 37.5, 50.0);
    }

    #[test]
    fn angular_boundary_350_deg_ring() {
        check_angular_boundary(350.0, 35.0, 50.0);
    }

    // ====================================================================
    // 5. SDF continuity at angular boundary (no jumps)
    //    Walk across the cap edge and check the SDF doesn't jump.
    // ====================================================================

    #[test]
    fn sdf_continuous_across_cap() {
        let sweep = 270.0_f32.to_radians();
        let start = 0.0_f32;
        let inner_r = 37.5;
        let outer_r = 50.0;
        let mid_r = (inner_r + outer_r) / 2.0;

        // Walk from 2° inside to 2° outside the end boundary
        let boundary_angle = start + sweep;
        let steps = 100;
        let range = 4.0_f32.to_radians(); // ±2° around boundary
        let mut prev = None;

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let angle = boundary_angle - range / 2.0 + range * t;
            let p = point_on_arc(angle, mid_r);
            let d = sd_arc(p, start, sweep, inner_r, outer_r);

            if let Some(prev_d) = prev {
                let jump: f32 = d - prev_d;
                assert!(
                    jump.abs() < 2.0,
                    "SDF discontinuity at step {i}: prev={prev_d:.4}, curr={d:.4}, jump={jump:.4}"
                );
            }
            prev = Some(d);
        }
    }

    #[test]
    fn sdf_continuous_across_cap_small_sweep() {
        let sweep = 30.0_f32.to_radians();
        let start = 0.0_f32;
        let outer_r = 50.0;
        let mid_r = 25.0;

        let boundary_angle = start + sweep;
        let steps = 100;
        let range = 4.0_f32.to_radians();
        let mut prev = None;

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let angle = boundary_angle - range / 2.0 + range * t;
            let p = point_on_arc(angle, mid_r);
            let d = sd_arc(p, start, sweep, 0.0, outer_r);

            if let Some(prev_d) = prev {
                let jump: f32 = d - prev_d;
                assert!(
                    jump.abs() < 2.0,
                    "SDF discontinuity at step {i}: prev={prev_d:.4}, curr={d:.4}, jump={jump:.4}"
                );
            }
            prev = Some(d);
        }
    }

    // ====================================================================
    // 6. Full circle special case
    // ====================================================================

    #[test]
    fn full_circle_ring() {
        let d_center = sd_arc([0.0, 0.0], 0.0, TAU, 37.5, 50.0);
        assert_outside(d_center, "center of full ring");

        let d_mid = sd_arc([0.0, -43.75], 0.0, TAU, 37.5, 50.0);
        assert_inside(d_mid, "on midline of full ring");

        let d_outer = sd_arc([0.0, -50.0], 0.0, TAU, 37.5, 50.0);
        assert_boundary(d_outer, "outer edge of full ring");
    }

    // ====================================================================
    // 7. Non-zero start angles
    // ====================================================================

    #[test]
    fn arc_with_offset_start() {
        // 90° arc starting at 90° (right), sweeping to 180° (bottom)
        let mid_r = 25.0;
        // Point at 135° (mid-sweep) at mid_r — should be inside
        let d_in = sd_arc(
            point_on_arc(135.0_f32.to_radians(), mid_r),
            FRAC_PI_2,
            FRAC_PI_2,
            0.0,
            50.0,
        );
        assert_inside(d_in, "inside offset arc");

        // Point at 45° (before start) — should be outside
        let d_out = sd_arc(
            point_on_arc(45.0_f32.to_radians(), mid_r),
            FRAC_PI_2,
            FRAC_PI_2,
            0.0,
            50.0,
        );
        assert_outside(d_out, "before offset arc start");
    }

    #[test]
    fn arc_with_negative_start() {
        // Arc from -45° to +45° (centered on top)
        let mid_r = 25.0;
        let d_in = sd_arc(point_on_arc(0.0, mid_r), -FRAC_PI_4, FRAC_PI_2, 0.0, 50.0);
        assert_inside(d_in, "inside negative-start arc at 0°");

        let d_out = sd_arc(point_on_arc(PI, mid_r), -FRAC_PI_4, FRAC_PI_2, 0.0, 50.0);
        assert_outside(d_out, "bottom of negative-start arc");
    }

    // ====================================================================
    // 8. Symmetry: SDF should be symmetric about the arc's center axis
    // ====================================================================

    #[test]
    fn arc_symmetric_about_center() {
        let sweep = FRAC_PI_2;
        let start = 0.0_f32;
        let mid_angle = start + sweep / 2.0;
        let mid_r = 25.0;

        // Two points equidistant from center axis, inside the sweep
        let offset = 10.0_f32.to_radians();
        let p1 = point_on_arc(mid_angle + offset, mid_r);
        let p2 = point_on_arc(mid_angle - offset, mid_r);

        let d1 = sd_arc(p1, start, sweep, 0.0, 50.0);
        let d2 = sd_arc(p2, start, sweep, 0.0, 50.0);

        assert_approx(d1, d2, 0.01, "symmetric points should have equal SDF");
    }

    #[test]
    fn arc_round_caps_extend_endpoints_smoothly() {
        let start = 0.0_f32;
        let sweep = 0.75 * TAU;
        let inner_r = 35.0;
        let outer_r = 50.0;
        let mid_r = (inner_r + outer_r) * 0.5;
        let half_t = (outer_r - inner_r) * 0.5;

        // With flat caps, the endpoint at mid_r is on the boundary (d == 0).
        // With round caps, it is the center of the semicircular cap (d == -half_t).
        let endpoint = point_on_arc(sweep, mid_r);
        assert_boundary(
            sd_arc_capped(endpoint, start, sweep, inner_r, outer_r, false),
            "flat cap endpoint",
        );
        assert_approx(
            sd_arc_capped(endpoint, start, sweep, inner_r, outer_r, true),
            -half_t,
            0.01,
            "round cap center",
        );

        // Tip of the semicircular cap (half_t past the endpoint along the tangent)
        // must sit on the boundary (d == 0).
        // At angle = 270° (-X axis), clockwise tangent is -Y (upward).
        let tip = [endpoint[0], endpoint[1] - half_t];
        assert_boundary(
            sd_arc_capped(tip, start, sweep, inner_r, outer_r, true),
            "round cap tip",
        );

        // Continuity across the angular boundary ray at sweep (1-Lipschitz:
        // moving `mid_r * eps` past the cap center raises SDF by `mid_r * eps`).
        let eps = 0.002_f32;
        let just_in = sd_arc_capped(
            point_on_arc(sweep - eps, mid_r),
            start,
            sweep,
            inner_r,
            outer_r,
            true,
        );
        let just_out = sd_arc_capped(
            point_on_arc(sweep + eps, mid_r),
            start,
            sweep,
            inner_r,
            outer_r,
            true,
        );
        assert_approx(just_in, -half_t, 0.01, "round cap just inside endpoint");
        assert_approx(
            just_out,
            mid_r * eps - half_t,
            0.01,
            "round cap just outside endpoint",
        );

        // Zero sweep must stay outside everywhere (no phantom opposite-pole dot).
        assert_outside(
            sd_arc_capped([0.0, mid_r], 0.0, 0.0, inner_r, outer_r, true),
            "zero sweep opposite pole",
        );
    }

    // ====================================================================
    // sd_rounded_box tests
    // ====================================================================

    #[test]
    fn rounded_box_center_inside() {
        let d = sd_rounded_box([0.0, 0.0], [50.0, 30.0], [10.0, 10.0, 10.0, 10.0]);
        assert_inside(d, "center of rounded box");
    }

    #[test]
    fn rounded_box_edge_midpoints_boundary() {
        let b = [50.0, 30.0];
        let r = [10.0, 10.0, 10.0, 10.0];
        // Right edge midpoint
        let d_right = sd_rounded_box([50.0, 0.0], b, r);
        assert_boundary(d_right, "right edge midpoint");
        // Left edge midpoint
        let d_left = sd_rounded_box([-50.0, 0.0], b, r);
        assert_boundary(d_left, "left edge midpoint");
        // Top edge midpoint
        let d_top = sd_rounded_box([0.0, -30.0], b, r);
        assert_boundary(d_top, "top edge midpoint");
        // Bottom edge midpoint
        let d_bottom = sd_rounded_box([0.0, 30.0], b, r);
        assert_boundary(d_bottom, "bottom edge midpoint");
    }

    #[test]
    fn rounded_box_corner_at_radius_center() {
        // Top-left corner: the rounding center is at (-b.x + r, -b.y + r).
        // A point on the circle at 45° from that center should be on the boundary.
        let b = [50.0, 30.0];
        let r_val = 10.0;
        let r = [r_val; 4];
        let cx = -b[0] + r_val;
        let cy = -b[1] + r_val;
        let angle = std::f32::consts::FRAC_PI_4;
        let px = cx - r_val * angle.cos();
        let py = cy - r_val * angle.sin();
        let d = sd_rounded_box([px, py], b, r);
        assert_boundary(d, "corner at radius center");
    }

    #[test]
    fn rounded_box_well_outside() {
        let d = sd_rounded_box([100.0, 100.0], [50.0, 30.0], [10.0, 10.0, 10.0, 10.0]);
        assert_outside(d, "point well outside rounded box");
    }

    #[test]
    fn rounded_box_uniform_radii() {
        let b = [40.0, 40.0];
        let r = [15.0; 4];
        // Center inside
        let d_center = sd_rounded_box([0.0, 0.0], b, r);
        assert_inside(d_center, "center with uniform radii");
        // Edge
        let d_edge = sd_rounded_box([40.0, 0.0], b, r);
        assert_boundary(d_edge, "edge with uniform radii");
    }

    #[test]
    fn rounded_box_zero_radii_sharp() {
        let b = [50.0, 30.0];
        let r = [0.0; 4];
        // Mid-edge should be boundary
        let d_right = sd_rounded_box([50.0, 0.0], b, r);
        assert_boundary(d_right, "sharp box right edge");
        // Corner should be boundary
        let d_corner = sd_rounded_box([50.0, 30.0], b, r);
        assert_boundary(d_corner, "sharp box corner");
    }

    #[test]
    fn rounded_box_per_corner_different_radii() {
        // top-left=5, top-right=10, bottom-right=15, bottom-left=20
        let b = [50.0, 40.0];
        let r = [5.0, 10.0, 15.0, 20.0];
        // Center should be inside
        let d_center = sd_rounded_box([0.0, 0.0], b, r);
        assert_inside(d_center, "center with per-corner radii");
        // Right edge midpoint (y=0) should still be on boundary
        let d_right = sd_rounded_box([50.0, 0.0], b, r);
        assert_boundary(d_right, "right edge with per-corner radii");
        // Top edge midpoint should be on boundary
        let d_top = sd_rounded_box([0.0, -40.0], b, r);
        assert_boundary(d_top, "top edge with per-corner radii");
    }

    // ====================================================================
    // sd_rounded_box over-half radii (CSS general path) tests
    // ====================================================================

    /// Every CSS boundary sample must sit at SDF 0, and probes offset along
    /// the sample normals must read the true distance to the boundary. Ground
    /// truth is brute force: nearest distance to a densely sampled boundary
    /// polyline, built from the CSS geometry with no SDF involved. Probes
    /// stay within ±2 px of the boundary — the near field the fix claims
    /// exact and the field every consumer (fill AA, borders, clips) reads.
    fn assert_boundary_exact(b: [f32; 2], r: [f32; 4]) {
        let dense = css_rounded_box_boundary(b, r, 256);
        let distance_to_boundary = |p: [f32; 2]| -> f32 {
            dense
                .iter()
                .map(|s| (p[0] - s.point[0]).hypot(p[1] - s.point[1]))
                .fold(f32::INFINITY, f32::min)
        };

        for sample in css_rounded_box_boundary(b, r, 16) {
            let p = sample.point;
            let n = sample.outward_normal;
            let d = sd_rounded_box(p, b, r);
            assert!(
                d.abs() < 1e-3,
                "boundary point {p:?} of b={b:?} r={r:?} read {d}, expected 0"
            );
            for eps in [0.5_f32, 2.0] {
                // Convexity puts +eps·normal outside and −eps·normal inside
                // (probe depths stay below every fixture's half-thickness).
                for sign in [1.0_f32, -1.0] {
                    let probe = [p[0] + sign * eps * n[0], p[1] + sign * eps * n[1]];
                    let expected = sign * distance_to_boundary(probe);
                    let actual = sd_rounded_box(probe, b, r);
                    assert!(
                        (actual - expected).abs() < 0.02,
                        "probe at {probe:?} (b={b:?} r={r:?}) read {actual}, \
                         boundary polyline says {expected}"
                    );
                }
            }
        }
    }

    /// The gel shine band: CSS radii [22.16, 22.16, 5.54, 5.54] on 258 × 27.7.
    /// The top arcs cross the horizontal midline and meet the bottom arcs
    /// tangentially on the fully-consumed side edges.
    #[test]
    fn rounded_box_gel_shine_over_half_boundary() {
        assert_boundary_exact([129.0, 13.85], [22.16, 22.16, 5.54, 5.54]);
    }

    /// Opposite over-half corners ([28, 0, 28, 0] on 40 × 30): both big arcs
    /// cross both midlines, and their governing regions overlap — the case
    /// where any single-corner radius selection breaks down.
    #[test]
    fn rounded_box_diagonal_over_half_boundary() {
        assert_boundary_exact([20.0, 15.0], [28.0, 0.0, 28.0, 0.0]);
    }

    /// Tall-narrow shape with arcs over half the *width*: the same bug in the
    /// other axis.
    #[test]
    fn rounded_box_tall_narrow_over_half_boundary() {
        assert_boundary_exact([10.0, 60.0], [18.0, 2.0, 2.0, 18.0]);
    }

    /// Regression pin for the overlapping-governing-region failure: near the
    /// top-left arc at a point that lies below and right of *both* big-arc
    /// centers, a tangent-split selection picks bottom-right and reads the
    /// interior depth of the wrong circle (−19.5 instead of −1.04 here).
    #[test]
    fn rounded_box_overlapping_wedges_regression() {
        let b = [20.0_f32, 15.0];
        let r = [28.0_f32, 0.0, 28.0, 0.0];
        let p = [0.5_f32, -12.9];
        // Ground truth: distance to the top-left corner circle,
        // center (-b.x + r_tl, -b.y + r_tl), radius r_tl.
        let center = [-b[0] + r[0], -b[1] + r[0]];
        let expected = ((p[0] - center[0]).powi(2) + (p[1] - center[1]).powi(2)).sqrt() - r[0];
        let d = sd_rounded_box(p, b, r);
        assert!(
            (d - expected).abs() < 1e-3,
            "near the tl arc: got {d}, expected {expected}"
        );
    }

    /// Interior points are exact on the general path: the gel band's center
    /// is governed by the top/bottom edges, not the over-half arcs.
    #[test]
    fn rounded_box_over_half_interior_exact() {
        let d = sd_rounded_box([0.0, 0.0], [129.0, 13.85], [22.16, 22.16, 5.54, 5.54]);
        assert_approx(d, -13.85, 1e-3, "gel band center depth");
    }

    /// Legal radii (every radius ≤ half the box in both axes) must take the
    /// classic quadrant formula bit-for-bit — the byte-neutrality contract
    /// the golden corpus relies on.
    #[test]
    fn rounded_box_legal_radii_bit_exact_quadrant_formula() {
        let quadrant_formula = |p: [f32; 2], b: [f32; 2], r: [f32; 4]| -> f32 {
            let mut radii = r;
            if p[0] > 0.0 {
                radii = [radii[1], radii[0], radii[3], radii[2]];
            }
            if p[1] > 0.0 {
                radii = [radii[3], radii[2], radii[1], radii[0]];
            }
            let radius = radii[0];
            let qx = p[0].abs() - b[0] + radius;
            let qy = p[1].abs() - b[1] + radius;
            let outer = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt();
            qx.max(qy).min(0.0) + outer - radius
        };

        let b = [50.0, 30.0];
        let r = [5.0, 10.0, 15.0, 20.0];
        for ix in -12..=12 {
            for iy in -8..=8 {
                let p = [ix as f32 * 5.0, iy as f32 * 5.0];
                let expected = quadrant_formula(p, b, r);
                let actual = sd_rounded_box(p, b, r);
                assert!(
                    actual == expected,
                    "legal radii diverged from quadrant formula at {p:?}: {actual} vs {expected}"
                );
            }
        }
    }

    // ====================================================================
    // sd_rounded_box_smooth tests
    // ====================================================================

    #[test]
    fn rounded_box_smooth_zero_matches_standard() {
        let b = [50.0, 30.0];
        let r = [10.0, 10.0, 10.0, 10.0];
        let points = [[0.0, 0.0], [50.0, 0.0], [25.0, 15.0], [60.0, 40.0]];
        for p in &points {
            let standard = sd_rounded_box(*p, b, r);
            let smooth = sd_rounded_box_smooth(*p, b, r, 0.0);
            assert_approx(
                smooth,
                standard,
                0.001,
                &format!("smoothing=0 should match standard at ({}, {})", p[0], p[1]),
            );
        }
    }

    #[test]
    fn rounded_box_smooth_squircle() {
        let b = [50.0, 50.0];
        let r = [0.0; 4];
        let smoothing = 0.6;
        // Center should be inside
        let d_center = sd_rounded_box_smooth([0.0, 0.0], b, r, smoothing);
        assert_inside(d_center, "squircle center inside");
        // Edge midpoint (50, 0) should be near boundary
        let d_edge = sd_rounded_box_smooth([50.0, 0.0], b, r, smoothing);
        assert_boundary(d_edge, "squircle edge midpoint boundary");
    }

    #[test]
    fn rounded_box_smooth_superellipse() {
        let b = [50.0, 50.0];
        let r = [0.0; 4];
        let smoothing = 1.0;
        // Center inside
        let d_center = sd_rounded_box_smooth([0.0, 0.0], b, r, smoothing);
        assert_inside(d_center, "superellipse center inside");
        // Point well beyond should be outside
        let d_out = sd_rounded_box_smooth([70.0, 0.0], b, r, smoothing);
        assert_outside(d_out, "superellipse point beyond boundary");
    }

    // ====================================================================
    // sd_ellipse tests
    // ====================================================================

    #[test]
    fn ellipse_center_inside() {
        let d = sd_ellipse([0.0, 0.0], [50.0, 30.0]);
        assert_inside(d, "center of ellipse");
    }

    #[test]
    fn ellipse_semi_axis_boundary() {
        // Point on semi-major axis (a=50)
        let d_a = sd_ellipse([50.0, 0.0], [50.0, 30.0]);
        assert_boundary(d_a, "semi-major axis boundary");
        // Point on semi-minor axis (b=30)
        let d_b = sd_ellipse([0.0, 30.0], [50.0, 30.0]);
        assert_boundary(d_b, "semi-minor axis boundary");
    }

    #[test]
    fn ellipse_circle_case() {
        // Circle: equal axes, distance should match expected
        let r = 40.0;
        let d_surface = sd_ellipse([40.0, 0.0], [r, r]);
        assert_boundary(d_surface, "circle surface");
        let d_inside = sd_ellipse([20.0, 0.0], [r, r]);
        assert_inside(d_inside, "circle inside");
        let d_outside = sd_ellipse([60.0, 0.0], [r, r]);
        assert_outside(d_outside, "circle outside");
    }

    #[test]
    fn ellipse_wide_major_axis_boundary() {
        // Wide ellipse (a >> b): point on major axis boundary
        let d = sd_ellipse([100.0, 0.0], [100.0, 20.0]);
        assert_boundary(d, "wide ellipse major axis boundary");
    }

    #[test]
    fn ellipse_outside_positive() {
        let d = sd_ellipse([80.0, 0.0], [50.0, 30.0]);
        assert_outside(d, "outside ellipse");
    }

    /// The distance from `p` to the nearest point of the ellipse, signed, by
    /// brute force: a dense walk of the quarter boundary, refined by ternary
    /// search around the nearest sample.
    fn ellipse_distance_brute_force(p: [f32; 2], [a, b]: [f32; 2]) -> f64 {
        let (px, py) = (f64::from(p[0].abs()), f64::from(p[1].abs()));
        let (a, b) = (f64::from(a), f64::from(b));
        let to = |t: f64| (px - a * t.cos()).hypot(py - b * t.sin());
        let samples = 4000;
        let step = std::f64::consts::FRAC_PI_2 / f64::from(samples);
        let nearest = (0..=samples)
            .map(|i| step * f64::from(i))
            .min_by(|&s, &t| to(s).total_cmp(&to(t)))
            .unwrap_or(0.0);
        let (mut lo, mut hi) = (nearest - step, nearest + step);
        for _ in 0..80 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if to(m1) < to(m2) {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        let distance = to(0.5 * (lo + hi)).min(to(nearest));
        if (px / a).powi(2) + (py / b).powi(2) > 1.0 {
            distance
        } else {
            -distance
        }
    }

    /// Exact everywhere, inside and out, from a near-circle to 300:1: an
    /// approximation that is exact only along one axis gives an outline ring
    /// the aspect ratio's width along the other.
    #[test]
    fn ellipse_distance_is_exact() {
        for ab in [
            [60.0, 40.0],
            [40.0, 60.0],
            [50.0, 49.0],
            [100.0, 20.0],
            [200.0, 5.0],
            [5.0, 200.0],
            [300.0, 1.0],
        ] {
            for ix in -40..=40 {
                for iy in -40..=40 {
                    let p = [
                        ab[0] * 1.6 * ix as f32 / 40.0,
                        ab[1] * 1.6 * iy as f32 / 40.0 + 0.37,
                    ];
                    let got = sd_ellipse(p, ab);
                    let want = ellipse_distance_brute_force(p, ab);
                    assert!(
                        (f64::from(got) - want).abs() < 1e-3,
                        "ellipse {ab:?} at {p:?}: {got} where the nearest point is {want}"
                    );
                }
            }
        }
    }

    // ====================================================================
    // sd_line tests
    // ====================================================================

    // --- Round caps (cap_style = 0) ---

    #[test]
    fn line_round_midpoint_perpendicular_boundary() {
        // Horizontal line from (0,0) to (100,0), half_width=5
        // Point at (50, 5) should be at boundary (perpendicular distance = half_width)
        let d = sd_line([50.0, 5.0], [0.0, 0.0], [100.0, 0.0], 5.0, 0);
        assert_boundary(d, "round cap: perpendicular at half_width");
    }

    #[test]
    fn line_round_center_inside() {
        // Point on the center of the line
        let d = sd_line([50.0, 0.0], [0.0, 0.0], [100.0, 0.0], 5.0, 0);
        assert_inside(d, "round cap: center of line");
    }

    #[test]
    fn line_round_beyond_half_width_outside() {
        // Point at perpendicular distance > half_width
        let d = sd_line([50.0, 10.0], [0.0, 0.0], [100.0, 0.0], 5.0, 0);
        assert_outside(d, "round cap: beyond half_width perpendicular");
    }

    #[test]
    fn line_round_cap_beyond_endpoint() {
        // Beyond the endpoint at half_width distance → boundary
        // End at (100,0), point at (105, 0) with half_width=5 → distance=0
        let d = sd_line([105.0, 0.0], [0.0, 0.0], [100.0, 0.0], 5.0, 0);
        assert_boundary(d, "round cap: beyond endpoint at half_width");
    }

    // --- Square caps (cap_style = 1) ---

    #[test]
    fn line_square_midpoint_perpendicular_boundary() {
        let d = sd_line([50.0, 5.0], [0.0, 0.0], [100.0, 0.0], 5.0, 1);
        assert_boundary(d, "square cap: perpendicular at half_width");
    }

    #[test]
    fn line_square_center_on_line() {
        // The square cap SDF uses sd_box_2d with b.y=0, modeling the
        // rectangular boundary. Points on the line center are at distance
        // half_width from the boundary (the surface is at perp_dist = half_width).
        let d = sd_line([50.0, 0.0], [0.0, 0.0], [100.0, 0.0], 5.0, 1);
        assert_approx(
            d,
            5.0,
            0.1,
            "square cap: center at half_width from boundary",
        );
    }

    #[test]
    fn line_square_beyond_half_width_outside() {
        let d = sd_line([50.0, 10.0], [0.0, 0.0], [100.0, 0.0], 5.0, 1);
        assert_outside(d, "square cap: beyond half_width perpendicular");
    }

    // --- Flat caps (cap_style = 2) ---

    #[test]
    fn line_flat_midpoint_perpendicular_boundary() {
        let d = sd_line([50.0, 5.0], [0.0, 0.0], [100.0, 0.0], 5.0, 2);
        assert_boundary(d, "flat cap: perpendicular at half_width");
    }

    #[test]
    fn line_flat_center_inside() {
        let d = sd_line([50.0, 0.0], [0.0, 0.0], [100.0, 0.0], 5.0, 2);
        assert_inside(d, "flat cap: center of line");
    }

    #[test]
    fn line_flat_beyond_half_width_outside() {
        let d = sd_line([50.0, 10.0], [0.0, 0.0], [100.0, 0.0], 5.0, 2);
        assert_outside(d, "flat cap: beyond half_width perpendicular");
    }

    #[test]
    fn line_flat_beyond_endpoint_huge() {
        // Flat caps: beyond endpoint should return 1e10
        let d = sd_line([110.0, 0.0], [0.0, 0.0], [100.0, 0.0], 5.0, 2);
        assert!(
            d > 1e9,
            "flat cap: beyond endpoint should return very large value, got {d:.4}"
        );
    }

    // --- Degenerate line (start == end) ---

    #[test]
    fn line_degenerate_circle() {
        // When start == end, should behave like a circle of radius half_width
        let d_boundary = sd_line([5.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0, 0);
        assert_boundary(d_boundary, "degenerate line: boundary at half_width");
        let d_inside = sd_line([2.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0, 0);
        assert_inside(d_inside, "degenerate line: inside circle");
        let d_outside = sd_line([10.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0, 0);
        assert_outside(d_outside, "degenerate line: outside circle");
    }

    // ====================================================================
    // sd_polygon_general tests
    // ====================================================================

    fn triangle() -> Vec<[f32; 2]> {
        vec![[0.0, -50.0], [43.3, 25.0], [-43.3, 25.0]]
    }

    fn square_verts() -> Vec<[f32; 2]> {
        vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]]
    }

    fn hexagon() -> Vec<[f32; 2]> {
        (0..6)
            .map(|i| {
                let angle = i as f32 * TAU / 6.0 - FRAC_PI_2;
                [50.0 * angle.cos(), 50.0 * angle.sin()]
            })
            .collect()
    }

    #[test]
    fn polygon_triangle_center_inside() {
        let v = triangle();
        let d = sd_polygon_general([0.0, 0.0], &v, 3);
        assert_inside(d, "triangle center");
    }

    #[test]
    fn polygon_triangle_vertex_boundary() {
        let v = triangle();
        let d = sd_polygon_general([0.0, -50.0], &v, 3);
        assert_boundary(d, "triangle vertex");
    }

    #[test]
    fn polygon_triangle_edge_midpoint_boundary() {
        let v = triangle();
        // Midpoint of edge v0→v1
        let mx = (v[0][0] + v[1][0]) / 2.0;
        let my = (v[0][1] + v[1][1]) / 2.0;
        let d = sd_polygon_general([mx, my], &v, 3);
        assert_boundary(d, "triangle edge midpoint");
    }

    #[test]
    fn polygon_triangle_outside() {
        let v = triangle();
        let d = sd_polygon_general([100.0, 0.0], &v, 3);
        assert_outside(d, "triangle outside");
    }

    #[test]
    fn polygon_square_center_inside() {
        let v = square_verts();
        let d = sd_polygon_general([0.0, 0.0], &v, 4);
        assert_inside(d, "square center");
    }

    #[test]
    fn polygon_square_edge_boundary() {
        let v = square_verts();
        let d = sd_polygon_general([50.0, 0.0], &v, 4);
        assert_boundary(d, "square right edge");
    }

    #[test]
    fn polygon_square_corner_boundary() {
        let v = square_verts();
        let d = sd_polygon_general([50.0, 50.0], &v, 4);
        assert_boundary(d, "square corner");
    }

    #[test]
    fn polygon_square_outside() {
        let v = square_verts();
        let d = sd_polygon_general([80.0, 0.0], &v, 4);
        assert_outside(d, "square outside");
    }

    #[test]
    fn polygon_hexagon_center_inside() {
        let v = hexagon();
        let d = sd_polygon_general([0.0, 0.0], &v, 6);
        assert_inside(d, "hexagon center");
    }

    #[test]
    fn polygon_hexagon_vertex_boundary() {
        let v = hexagon();
        let d = sd_polygon_general(v[0], &v, 6);
        assert_boundary(d, "hexagon vertex");
    }

    #[test]
    fn polygon_hexagon_outside() {
        let v = hexagon();
        let d = sd_polygon_general([80.0, 0.0], &v, 6);
        assert_outside(d, "hexagon outside");
    }

    #[test]
    fn polygon_degenerate_n_less_than_3() {
        let v = vec![[0.0, 0.0], [10.0, 0.0]];
        let d = sd_polygon_general([5.0, 0.0], &v, 2);
        assert!(d > 1e9, "n<3 should return very large value, got {d}");
    }

    #[test]
    fn polygon_winding_sign_inside_outside() {
        // A point inside a convex polygon should be negative regardless of winding
        let v_ccw = square_verts();
        let d_in = sd_polygon_general([0.0, 0.0], &v_ccw, 4);
        assert_inside(d_in, "inside CCW square");
        let d_out = sd_polygon_general([80.0, 0.0], &v_ccw, 4);
        assert_outside(d_out, "outside CCW square");

        // CW winding
        let v_cw: Vec<[f32; 2]> = v_ccw.iter().rev().copied().collect();
        let d_in_cw = sd_polygon_general([0.0, 0.0], &v_cw, 4);
        assert_inside(d_in_cw, "inside CW square");
        let d_out_cw = sd_polygon_general([80.0, 0.0], &v_cw, 4);
        assert_outside(d_out_cw, "outside CW square");
    }

    // ====================================================================
    // sd_polygon_rounded tests
    // ====================================================================

    #[test]
    fn polygon_rounded_zero_radii_matches_general() {
        let v = triangle();
        let r = vec![0.0; 3];
        let points = [[0.0, 0.0], [100.0, 0.0]];
        for p in &points {
            let general = sd_polygon_general(*p, &v, 3);
            let rounded = sd_polygon_rounded(*p, &v, &r, 3);
            assert_approx(
                rounded,
                general,
                0.001,
                &format!("zero radii at ({}, {})", p[0], p[1]),
            );
        }
    }

    #[test]
    fn polygon_rounded_corner_pushes_outward() {
        let v = square_verts();
        let r = vec![10.0; 4];
        // Near a corner, rounding should make the distance >= general
        let near_corner = [48.0, 48.0];
        let general = sd_polygon_general(near_corner, &v, 4);
        let rounded = sd_polygon_rounded(near_corner, &v, &r, 4);
        assert!(
            rounded >= general - 0.01,
            "rounded >= general near corner: general={general:.4}, rounded={rounded:.4}"
        );
    }

    #[test]
    fn polygon_rounded_edge_midpoint_unaffected() {
        let v = square_verts();
        let r = vec![10.0; 4];
        // Edge midpoint far from corners should be unaffected
        let edge_mid = [50.0, 0.0];
        let general = sd_polygon_general(edge_mid, &v, 4);
        let rounded = sd_polygon_rounded(edge_mid, &v, &r, 4);
        assert_approx(
            rounded,
            general,
            0.1,
            "edge midpoint unaffected by rounding",
        );
    }

    #[test]
    fn polygon_rounded_center_inside() {
        let v = square_verts();
        let r = vec![15.0; 4];
        let d = sd_polygon_rounded([0.0, 0.0], &v, &r, 4);
        assert_inside(d, "rounded square center");
    }

    /// A rounded vertex between two sharp ones takes the whole of each edge:
    /// a 10 × 12 pointer's tip, rounded by 4 px, needs 9.6 px of edges 13 px
    /// long, so it keeps its radius, where half of each edge would clamp it
    /// to 2.7 px. The rounded tip ends r/sin(α) − r short of the sharp one.
    #[test]
    fn polygon_rounded_vertex_beside_sharp_ones_takes_the_whole_edge() {
        let v = [[-5.0, -12.0], [5.0, -12.0], [0.0, 0.0]];
        let r = [0.0, 0.0, 4.0];
        let sin_half = (5.0_f32 / 13.0).asin().sin();
        let end = -(4.0 / sin_half - 4.0);
        assert_approx(
            sd_polygon_rounded([0.0, end], &v, &r, 3),
            0.0,
            1e-3,
            "rounded tip ends at its full radius",
        );
    }
}

/// Build a 7-vertex callout polygon (Edge::Bottom) in element-local coords
/// centered at origin, matching the shader's coordinate system.
#[cfg(all(test, not(target_arch = "wasm32")))]
fn callout_bottom(width: f32, height: f32, corner_radius_frac: f32) -> (Vec<[f32; 2]>, Vec<f32>) {
    let ph = 0.1_f32;
    let pw = 0.12_f32;
    let pos = 0.5_f32;
    let half_pw = pw / 2.0;
    let inset = 1.0 - ph;

    let half_w = width / 2.0;
    let half_h = height / 2.0;

    // Normalized vertices → element-local coords
    let verts_norm: [[f32; 2]; 7] = [
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, inset],
        [pos + half_pw, inset],
        [pos, 1.0],
        [pos - half_pw, inset],
        [0.0, inset],
    ];
    let verts: Vec<[f32; 2]> = verts_norm
        .iter()
        .map(|v| [v[0] * width - half_w, v[1] * height - half_h])
        .collect();

    // Radii scaled same as shader: stored_frac * min(width, height)
    let scale = width.min(height);
    let r = corner_radius_frac * scale;
    let apex_r = corner_radius_frac * 0.5 * scale;
    let radii = vec![r, r, r, 0.0, apex_r, 0.0, r];

    (verts, radii)
}

/// A boundary sample of the CSS rounded box, built independently from the SDF.
#[cfg(test)]
struct BoundarySample {
    point: [f32; 2],
    outward_normal: [f32; 2],
}

/// Boundary samples of the CSS rounded box: each corner's quarter arc between
/// its two tangent points (parametrized directly from the circle geometry)
/// plus the straight edge remnants, `steps + 1` samples per piece. Radii must
/// be CSS-normalized so adjacent arcs never overlap.
#[cfg(test)]
fn css_rounded_box_boundary(b: [f32; 2], r: [f32; 4], steps: usize) -> Vec<BoundarySample> {
    use std::f32::consts::FRAC_PI_2;

    // (outward sign x, outward sign y, radius) in [tl, tr, br, bl] order.
    let corners = [
        (-1.0_f32, -1.0_f32, r[0]),
        (1.0, -1.0, r[1]),
        (1.0, 1.0, r[2]),
        (-1.0, 1.0, r[3]),
    ];

    let mut samples = Vec::new();
    for (sx, sy, radius) in corners {
        let center = [sx * (b[0] - radius), sy * (b[1] - radius)];
        // t = 0 is the vertical-edge-facing tangent (normal straight up/down),
        // t = π/2 the horizontal one; the arc spans the quarter in between.
        for i in 0..=steps {
            let t = FRAC_PI_2 * i as f32 / steps as f32;
            let normal = [sx * t.sin(), sy * t.cos()];
            samples.push(BoundarySample {
                point: [
                    center[0] + radius * normal[0],
                    center[1] + radius * normal[1],
                ],
                outward_normal: normal,
            });
        }
    }

    // Straight remnants between adjacent tangent points (skipped when the
    // edge is fully consumed): (from, to, outward normal).
    let edge_remnants = [
        // top: x from tl tangent to tr tangent
        (
            [-b[0] + r[0], -b[1]],
            [b[0] - r[1], -b[1]],
            [0.0_f32, -1.0_f32],
        ),
        // right: y from tr tangent to br tangent
        ([b[0], -b[1] + r[1]], [b[0], b[1] - r[2]], [1.0, 0.0]),
        // bottom: x from bl tangent to br tangent
        ([-b[0] + r[3], b[1]], [b[0] - r[2], b[1]], [0.0, 1.0]),
        // left: y from tl tangent to bl tangent
        ([-b[0], -b[1] + r[0]], [-b[0], b[1] - r[3]], [-1.0, 0.0]),
    ];
    for (from, to, normal) in edge_remnants {
        if from[0] < to[0] || from[1] < to[1] {
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                samples.push(BoundarySample {
                    point: [
                        from[0] + (to[0] - from[0]) * t,
                        from[1] + (to[1] - from[1]) * t,
                    ],
                    outward_normal: normal,
                });
            }
        }
    }
    samples
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Points on polygon edges that are beyond the rounding zone must
        /// remain on the boundary (SDF ≈ 0) after rounding.  Rounding should
        /// only curve the corner itself, never carve into straight edges.
        ///
        /// This catches the class of bug where the rounding algorithm
        /// incorrectly displaces edge points (e.g. using a circle centered
        /// at the vertex instead of the proper inset arc center).
        #[test]
        fn rounding_preserves_straight_edges(
            half_size in 30.0_f32..100.0,
            radius in 2.0_f32..20.0,
            edge in 0u32..4,
            t in 0.0_f32..1.0,
        ) {
            prop_assume!(radius < half_size * 0.4);

            let v = vec![
                [-half_size, -half_size],
                [half_size, -half_size],
                [half_size, half_size],
                [-half_size, half_size],
            ];
            let r = vec![radius; 4];

            // Sample a point on the edge
            let i = edge as usize;
            let j = (i + 1) % 4;
            let p = [
                v[i][0] + t * (v[j][0] - v[i][0]),
                v[i][1] + t * (v[j][1] - v[i][1]),
            ];

            // Distance to nearest vertex
            let dist_start = ((p[0] - v[i][0]).powi(2) + (p[1] - v[i][1]).powi(2)).sqrt();
            let dist_end = ((p[0] - v[j][0]).powi(2) + (p[1] - v[j][1]).powi(2)).sqrt();
            let min_dist = dist_start.min(dist_end);

            // Only test points comfortably beyond the arc zone.
            // For a 90° corner the arc extends R along each edge from the vertex,
            // so points with min_dist > R should be on the straight edge.
            if min_dist > radius * 1.5 {
                let sdf = sd_polygon_rounded(p, &v, &r, 4);
                prop_assert!(
                    sdf.abs() < 0.5,
                    "Edge point at ({:.1}, {:.1}) should be on boundary (SDF ≈ 0) \
                    but got {:.4}. Nearest vertex dist: {:.1}, radius: {:.1}",
                    p[0], p[1], sdf, min_dist, radius
                );
            }
        }

        /// Points well inside the polygon must remain inside after rounding.
        #[test]
        fn rounding_preserves_interior(
            half_size in 30.0_f32..100.0,
            radius in 2.0_f32..15.0,
            px in -0.5_f32..0.5,
            py in -0.5_f32..0.5,
        ) {
            prop_assume!(radius < half_size * 0.4);

            let v = vec![
                [-half_size, -half_size],
                [half_size, -half_size],
                [half_size, half_size],
                [-half_size, half_size],
            ];
            let r = vec![radius; 4];

            // Point in the inner 50% of the polygon
            let p = [px * half_size, py * half_size];

            let sdf = sd_polygon_rounded(p, &v, &r, 4);
            prop_assert!(
                sdf < 0.0,
                "Interior point ({:.1}, {:.1}) should be inside (SDF < 0) but got {:.4}",
                p[0], p[1], sdf
            );
        }

        /// For a callout polygon, the four rectangle corners have rounding
        /// applied. Points on the top edge (far from corners) must remain
        /// on the boundary.
        #[test]
        fn callout_rounding_preserves_rect_edges(
            width in 80.0_f32..200.0,
            height in 40.0_f32..150.0,
            cr_frac in 0.05_f32..0.2,
            t in 0.15_f32..0.85, // stay away from corners
        ) {
            let (verts, radii) = super::callout_bottom(width, height, cr_frac);
            let effective_r = cr_frac * width.min(height);

            // Point on the top edge: v[0] to v[1]
            let p = [
                verts[0][0] + t * (verts[1][0] - verts[0][0]),
                verts[0][1],
            ];

            // Verify we're far enough from the corner vertices
            let dist_v0 = ((p[0] - verts[0][0]).powi(2) + (p[1] - verts[0][1]).powi(2)).sqrt();
            let dist_v1 = ((p[0] - verts[1][0]).powi(2) + (p[1] - verts[1][1]).powi(2)).sqrt();
            let min_dist = dist_v0.min(dist_v1);

            if min_dist > effective_r * 1.5 {
                let sdf = sd_polygon_rounded(p, &verts, &radii, 7);
                prop_assert!(
                    sdf.abs() < 1.0,
                    "Callout top edge at ({:.1}, {:.1}) should be on boundary (SDF ≈ 0) \
                    but got {:.4}. Nearest vertex: {:.1}, effective radius: {:.1}",
                    p[0], p[1], sdf, min_dist, effective_r
                );
            }
        }

        // ================================================================
        // sd_rounded_box property tests
        // ================================================================

        /// sd_rounded_box must never return NaN for reasonable inputs.
        #[test]
        fn rounded_box_never_nan(
            px in -200.0_f32..200.0,
            py in -200.0_f32..200.0,
            hx in 1.0_f32..100.0,
            hy in 1.0_f32..100.0,
            r0 in 0.0_f32..50.0,
            r1 in 0.0_f32..50.0,
            r2 in 0.0_f32..50.0,
            r3 in 0.0_f32..50.0,
        ) {
            let d = sd_rounded_box([px, py], [hx, hy], [r0, r1, r2, r3]);
            prop_assert!(!d.is_nan(), "sd_rounded_box returned NaN for p=({px},{py}), half=({hx},{hy}), r=({r0},{r1},{r2},{r3})");
            prop_assert!(!d.is_infinite(), "sd_rounded_box returned Inf for p=({px},{py}), half=({hx},{hy}), r=({r0},{r1},{r2},{r3})");
        }

        /// The center of any non-degenerate rounded box must be inside (SDF < 0).
        /// Radii are scaled as fractions of min(hx,hy) to avoid degenerate shapes.
        #[test]
        fn rounded_box_center_is_inside(
            hx in 1.0_f32..100.0,
            hy in 1.0_f32..100.0,
            r0f in 0.0_f32..0.99,
            r1f in 0.0_f32..0.99,
            r2f in 0.0_f32..0.99,
            r3f in 0.0_f32..0.99,
        ) {
            let max_r = hx.min(hy);
            let d = sd_rounded_box([0.0, 0.0], [hx, hy], [r0f*max_r, r1f*max_r, r2f*max_r, r3f*max_r]);
            prop_assert!(d < 0.0, "center should be inside, got {d:.4} for half=({hx},{hy})");
        }

        /// sd_rounded_box with uniform radii must be symmetric: f(x,y) == f(-x,y).
        #[test]
        fn rounded_box_x_symmetry(
            px in 0.1_f32..200.0,
            py in -200.0_f32..200.0,
            hx in 1.0_f32..100.0,
            hy in 1.0_f32..100.0,
            r in 0.0_f32..50.0,
        ) {
            let d_pos = sd_rounded_box([px, py], [hx, hy], [r, r, r, r]);
            let d_neg = sd_rounded_box([-px, py], [hx, hy], [r, r, r, r]);
            prop_assert!(
                (d_pos - d_neg).abs() < 1e-5,
                "x-symmetry broken: f({px},{py})={d_pos:.6} vs f({},{py})={d_neg:.6}",
                -px
            );
        }

        /// sd_rounded_box with uniform radii must be symmetric: f(x,y) == f(x,-y).
        #[test]
        fn rounded_box_y_symmetry(
            px in -200.0_f32..200.0,
            py in 0.1_f32..200.0,
            hx in 1.0_f32..100.0,
            hy in 1.0_f32..100.0,
            r in 0.0_f32..50.0,
        ) {
            let d_pos = sd_rounded_box([px, py], [hx, hy], [r, r, r, r]);
            let d_neg = sd_rounded_box([px, -py], [hx, hy], [r, r, r, r]);
            prop_assert!(
                (d_pos - d_neg).abs() < 1e-5,
                "y-symmetry broken: f({px},{py})={d_pos:.6} vs f({px},{})={d_neg:.6}",
                -py
            );
        }

        /// Any CSS-normalized radii — including over-half arcs — put every
        /// independently-constructed boundary point at SDF ≈ 0. This ties
        /// `normalize_corner_radii` to the general path of `sd_rounded_box`:
        /// whatever normalization emits, the SDF renders exactly.
        #[test]
        fn rounded_box_normalized_boundary_is_zero(
            hx in 1.0_f32..100.0,
            hy in 1.0_f32..100.0,
            r0 in 0.0_f32..250.0,
            r1 in 0.0_f32..250.0,
            r2 in 0.0_f32..250.0,
            r3 in 0.0_f32..250.0,
        ) {
            let r = crate::math::normalize_corner_radii(
                [r0, r1, r2, r3],
                2.0 * hx,
                2.0 * hy,
            );
            for sample in css_rounded_box_boundary([hx, hy], r, 16) {
                let d = sd_rounded_box(sample.point, [hx, hy], r);
                prop_assert!(
                    d.abs() < 1e-2,
                    "boundary point {:?} of b=({hx},{hy}) r={r:?} read {d}",
                    sample.point
                );
            }
        }

        // ================================================================
        // sd_ellipse property tests
        // ================================================================

        /// sd_ellipse must report center as inside for any non-degenerate ellipse.
        #[test]
        fn ellipse_center_is_inside(
            ax in 1.0_f32..100.0,
            ay in 1.0_f32..100.0,
        ) {
            let d = sd_ellipse([0.0, 0.0], [ax, ay]);
            prop_assert!(d < 0.0, "ellipse center should be inside, got {d:.4} for axes=({ax},{ay})");
        }

        /// sd_ellipse must be symmetric in all four quadrants.
        #[test]
        fn ellipse_four_quadrant_symmetry(
            px in 0.1_f32..200.0,
            py in 0.1_f32..200.0,
            ax in 1.0_f32..100.0,
            ay in 1.0_f32..100.0,
        ) {
            let d_pp = sd_ellipse([px, py], [ax, ay]);
            let d_np = sd_ellipse([-px, py], [ax, ay]);
            let d_pn = sd_ellipse([px, -py], [ax, ay]);
            let d_nn = sd_ellipse([-px, -py], [ax, ay]);
            prop_assert!(
                (d_pp - d_np).abs() < 1e-5,
                "ellipse symmetry broken: (+,+)={d_pp:.6} vs (-,+)={d_np:.6}"
            );
            prop_assert!(
                (d_pp - d_pn).abs() < 1e-5,
                "ellipse symmetry broken: (+,+)={d_pp:.6} vs (+,-)={d_pn:.6}"
            );
            prop_assert!(
                (d_pp - d_nn).abs() < 1e-5,
                "ellipse symmetry broken: (+,+)={d_pp:.6} vs (-,-)={d_nn:.6}"
            );
        }

        /// When half_size = [r, r], sd_ellipse should match sqrt(x^2+y^2) - r exactly.
        #[test]
        fn ellipse_circle_matches_exact(
            px in -100.0_f32..100.0,
            py in -100.0_f32..100.0,
            r in 5.0_f32..50.0,
        ) {
            let d = sd_ellipse([px, py], [r, r]);
            let exact = (px * px + py * py).sqrt() - r;
            prop_assert!(
                (d - exact).abs() < 0.01,
                "circle case: sd_ellipse={d:.4} vs exact={exact:.4} at ({px},{py}) r={r}"
            );
        }

        // ================================================================
        // sd_arc property tests
        // ================================================================

        /// sd_arc must never return NaN for valid angle ranges and radii.
        #[test]
        fn arc_never_nan(
            px in -200.0_f32..200.0,
            py in -200.0_f32..200.0,
            start in 0.0_f32..TAU,
            sweep in 0.1_f32..TAU,
            inner in 0.1_f32..50.0,
            thickness in 0.1_f32..50.0,
        ) {
            let outer = inner + thickness;
            let d = sd_arc([px, py], start, sweep, inner, outer);
            prop_assert!(!d.is_nan(), "sd_arc returned NaN at ({px},{py}) start={start} sweep={sweep} r=({inner},{outer})");
            prop_assert!(!d.is_infinite(), "sd_arc returned Inf at ({px},{py}) start={start} sweep={sweep} r=({inner},{outer})");
        }

        /// A point at the midpoint of the ring within the sweep angle must be inside.
        #[test]
        fn arc_midpoint_is_inside(
            start in 0.0_f32..TAU,
            sweep in 0.2_f32..(TAU - 0.01),
            inner in 0.1_f32..40.0,
            thickness in 2.0_f32..40.0,
        ) {
            let outer = inner + thickness;
            let mid_r = (inner + outer) / 2.0;
            let mid_angle = start + sweep / 2.0;
            // Point at mid-radius, mid-sweep (clockwise from top convention)
            let p = [mid_r * mid_angle.sin(), -mid_r * mid_angle.cos()];
            let d = sd_arc(p, start, sweep, inner, outer);
            prop_assert!(
                d < 0.0,
                "arc midpoint should be inside, got {d:.4} at start={start:.2} sweep={sweep:.2} r=({inner:.1},{outer:.1})"
            );
        }

        /// Round-capped arcs never return NaN/Inf and contain the flat-capped arc.
        #[test]
        fn arc_round_caps_superset_of_flat(
            px in -200.0_f32..200.0,
            py in -200.0_f32..200.0,
            start in 0.0_f32..TAU,
            sweep in 0.1_f32..TAU,
            inner in 0.1_f32..50.0,
            thickness in 0.1_f32..50.0,
        ) {
            let outer = inner + thickness;
            let d_flat = sd_arc_capped([px, py], start, sweep, inner, outer, false);
            let d_round = sd_arc_capped([px, py], start, sweep, inner, outer, true);
            prop_assert!(!d_round.is_nan() && !d_round.is_infinite());
            prop_assert!(
                d_round <= d_flat + 1e-3,
                "round cap ({d_round:.4}) should not shrink past flat ({d_flat:.4})"
            );
        }

        // ================================================================
        // sd_line property tests
        // ================================================================

        /// sd_line must never return NaN for any of the 3 cap styles.
        #[test]
        fn line_never_nan(
            px in -200.0_f32..200.0,
            py in -200.0_f32..200.0,
            sx in -100.0_f32..100.0,
            sy in -100.0_f32..100.0,
            ex in -100.0_f32..100.0,
            ey in -100.0_f32..100.0,
            hw in 0.1_f32..50.0,
            cap in 0i32..3,
        ) {
            let d = sd_line([px, py], [sx, sy], [ex, ey], hw, cap);
            prop_assert!(!d.is_nan(), "sd_line returned NaN cap={cap} at ({px},{py}) line=({sx},{sy})->({ex},{ey}) hw={hw}");
        }

        /// The midpoint of a non-degenerate line must be inside (for round and flat caps).
        #[test]
        fn line_midpoint_is_inside(
            sx in -100.0_f32..100.0,
            sy in -100.0_f32..100.0,
            ex in -100.0_f32..100.0,
            ey in -100.0_f32..100.0,
            hw in 1.0_f32..50.0,
            cap in 0i32..3,
        ) {
            let dx = ex - sx;
            let dy = ey - sy;
            // Require non-degenerate line
            prop_assume!(dx * dx + dy * dy > 1.0);
            // Skip square caps (cap=1) which use a box distance model
            prop_assume!(cap != 1);

            let mid = [(sx + ex) / 2.0, (sy + ey) / 2.0];
            let d = sd_line(mid, [sx, sy], [ex, ey], hw, cap);
            prop_assert!(
                d < 0.0,
                "line midpoint should be inside, got {d:.4} cap={cap} line=({sx},{sy})->({ex},{ey}) hw={hw}"
            );
        }

        // ================================================================
        // sd_polygon_general property tests
        // ================================================================

        /// sd_polygon_general must never return NaN for a valid regular polygon.
        #[test]
        fn polygon_general_never_nan(
            px in -200.0_f32..200.0,
            py in -200.0_f32..200.0,
            n in 3u32..9,
            radius in 10.0_f32..100.0,
            rotation in 0.0_f32..TAU,
        ) {
            let n = n as usize;
            let verts: Vec<[f32; 2]> = (0..n)
                .map(|i| {
                    let angle = rotation + i as f32 * TAU / n as f32;
                    [radius * angle.cos(), radius * angle.sin()]
                })
                .collect();
            let d = sd_polygon_general([px, py], &verts, n);
            prop_assert!(!d.is_nan(), "sd_polygon_general returned NaN for {n}-gon at ({px},{py})");
            prop_assert!(!d.is_infinite(), "sd_polygon_general returned Inf for {n}-gon at ({px},{py})");
        }

        /// The centroid of a regular convex polygon (at origin) must be inside.
        #[test]
        fn polygon_general_centroid_inside(
            n in 3u32..9,
            radius in 10.0_f32..100.0,
            rotation in 0.0_f32..TAU,
        ) {
            let n = n as usize;
            let verts: Vec<[f32; 2]> = (0..n)
                .map(|i| {
                    let angle = rotation + i as f32 * TAU / n as f32;
                    [radius * angle.cos(), radius * angle.sin()]
                })
                .collect();
            let d = sd_polygon_general([0.0, 0.0], &verts, n);
            prop_assert!(d < 0.0, "centroid of {n}-gon should be inside, got {d:.4}");
        }

        /// Points far outside (3x radius) a regular polygon must have SDF > 0.
        #[test]
        fn polygon_general_far_outside(
            n in 3u32..9,
            radius in 10.0_f32..50.0,
            rotation in 0.0_f32..TAU,
            angle in 0.0_f32..TAU,
        ) {
            let n = n as usize;
            let verts: Vec<[f32; 2]> = (0..n)
                .map(|i| {
                    let a = rotation + i as f32 * TAU / n as f32;
                    [radius * a.cos(), radius * a.sin()]
                })
                .collect();
            let far_r = radius * 3.0;
            let p = [far_r * angle.cos(), far_r * angle.sin()];
            let d = sd_polygon_general(p, &verts, n);
            prop_assert!(d > 0.0, "point at 3x radius should be outside {n}-gon, got {d:.4}");
        }
    }
}

#[cfg(test)]
mod shadow_math_tests {
    use super::*;

    /// erf against a high-precision reference table (values from `erf` to 7 dp).
    #[test]
    fn erf_matches_reference() {
        let cases = [
            (0.0_f32, 0.0_f32),
            (0.25, 0.276_326_4),
            (0.5, 0.520_499_9),
            (1.0, 0.842_700_8),
            (1.5, 0.966_105_1),
            (2.0, 0.995_322_3),
            (3.0, 0.999_977_9),
        ];
        for (x, want) in cases {
            assert!(
                (erf(x) - want).abs() < 1.5e-6,
                "erf({x}) = {} want {want}",
                erf(x)
            );
            // Oddness.
            assert!((erf(-x) + want).abs() < 1.5e-6, "erf({}) sign", -x);
        }
    }

    #[test]
    fn erfc_is_one_minus_erf() {
        for &x in &[-2.0_f32, -0.5, 0.0, 0.3, 1.7] {
            assert!((erfc(x) - (1.0 - erf(x))).abs() < 1e-7);
        }
    }

    #[test]
    fn coverage_is_half_at_edge_and_symmetric() {
        for &sigma in &[0.5_f32, 1.0, 4.0, 20.0] {
            assert!((gaussian_coverage(0.0, sigma) - 0.5).abs() < 1e-6);
            for &d in &[0.1_f32, 1.0, 3.3, 12.0] {
                // Coverage of opposite signs partitions unity.
                let sum = gaussian_coverage(d, sigma) + gaussian_coverage(-d, sigma);
                assert!((sum - 1.0).abs() < 1e-6, "σ={sigma} d={d} sum={sum}");
            }
        }
    }

    #[test]
    fn coverage_is_monotonic_and_saturates() {
        let sigma = 3.0;
        // Deep inside → fully covered; far outside → uncovered.
        assert!(gaussian_coverage(-10.0 * sigma, sigma) > 0.999_999);
        assert!(gaussian_coverage(10.0 * sigma, sigma) < 1e-6);
        let mut prev = gaussian_coverage(-30.0, sigma);
        let mut d = -29.0;
        while d <= 30.0 {
            let c = gaussian_coverage(d, sigma);
            assert!(c <= prev + 1e-7, "coverage must be non-increasing in d");
            prev = c;
            d += 1.0;
        }
    }

    #[test]
    fn coverage_degenerate_sigma_is_hard_step() {
        assert_eq!(gaussian_coverage(-0.01, 0.0), 1.0);
        assert_eq!(gaussian_coverage(0.0, 0.0), 1.0);
        assert_eq!(gaussian_coverage(0.01, 0.0), 0.0);
    }

    /// Brute-force coverage: numerically convolve the (rounded) box indicator
    /// with a separable 2-D Gaussian. Normalised by the sampled weight so the
    /// finite ±window doesn't bias the result. `sd_rounded_box` is exact for
    /// any CSS-normalized radii (including over-half), so its sign is the
    /// ground-truth membership test.
    fn brute_force_shadow(
        half_size: [f32; 2],
        point: [f32; 2],
        sigma: f32,
        radii: [f32; 4],
    ) -> f32 {
        let r = 4.0 * sigma;
        let n = 160usize;
        let step = (2.0 * r) / n as f32;
        let mut acc = 0.0;
        let mut wsum = 0.0;
        for i in 0..n {
            let dx = -r + (i as f32 + 0.5) * step;
            for j in 0..n {
                let dy = -r + (j as f32 + 0.5) * step;
                let w = gaussian_pdf(dx, sigma) * gaussian_pdf(dy, sigma);
                let sample = [point[0] - dx, point[1] - dy];
                let inside = if sd_rounded_box(sample, half_size, radii) <= 0.0 {
                    1.0
                } else {
                    0.0
                };
                acc += w * inside;
                wsum += w;
            }
        }
        acc / wsum
    }

    /// The uniform-radius closed form exactly as it existed before the
    /// per-corner generalization (Wallace's original symmetric slice). The
    /// degeneracy test below pins the general path to this bit-for-bit.
    fn legacy_uniform_shadow(half_size: [f32; 2], point: [f32; 2], sigma: f32, corner: f32) -> f32 {
        fn slice_x(x: f32, y: f32, sigma: f32, corner: f32, half_size: [f32; 2]) -> f32 {
            let delta = (half_size[1] - corner - y.abs()).min(0.0);
            let curved = half_size[0] - corner + (corner * corner - delta * delta).max(0.0).sqrt();
            let inv = std::f32::consts::FRAC_1_SQRT_2 / sigma;
            let lo = 0.5 + 0.5 * erf((-curved + x) * inv);
            let hi = 0.5 + 0.5 * erf((curved + x) * inv);
            hi - lo
        }
        if sigma <= 0.0 {
            return if sd_rounded_box(point, half_size, [corner; 4]) <= 0.0 {
                1.0
            } else {
                0.0
            };
        }
        let low = point[1] - half_size[1];
        let high = point[1] + half_size[1];
        let start = (-3.0 * sigma).clamp(low, high);
        let end = (3.0 * sigma).clamp(low, high);
        let step = (end - start) / 4.0;
        if step <= 0.0 {
            return 0.0;
        }
        let mut y = start + step * 0.5;
        let mut value = 0.0;
        for _ in 0..4 {
            value += slice_x(point[0], point[1] - y, sigma, corner, half_size)
                * gaussian_pdf(y, sigma)
                * step;
            y += step;
        }
        value
    }

    #[test]
    fn rounded_box_shadow_center_and_far() {
        // Box large relative to σ, so the centre is essentially fully covered
        // (Wallace truncates the y-integral at ±3σ, capping the interior at
        // ~0.997) and a point far past the edge has no shadow.
        let hs = [80.0, 60.0];
        assert!(rounded_box_shadow(hs, [0.0, 0.0], 5.0, [12.0; 4]) > 0.99);
        assert!(rounded_box_shadow(hs, [400.0, 0.0], 5.0, [12.0; 4]) < 1e-4);
    }

    #[test]
    fn rounded_box_shadow_uniform_degenerates_bit_exactly() {
        // Uniform radii must reproduce the pre-per-corner closed form
        // *bit-for-bit* — the existing golden images pin those bytes. The
        // general row-extent selection is arranged so every branch evaluates
        // the identical float expressions; this test is what keeps that true.
        let hs = [50.0, 30.0];
        for &sigma in &[0.0_f32, 0.5, 3.0, 8.0, 16.0] {
            for &corner in &[0.0_f32, 4.0, 10.0, 25.0, 30.0] {
                for py in -5..=5 {
                    for px in -5..=5 {
                        let point = [px as f32 * 14.0, py as f32 * 9.0];
                        let got = rounded_box_shadow(hs, point, sigma, [corner; 4]);
                        let want = legacy_uniform_shadow(hs, point, sigma, corner);
                        assert_eq!(
                            got.to_bits(),
                            want.to_bits(),
                            "σ={sigma} corner={corner} p={point:?}: general {got:e} vs legacy {want:e}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn rounded_box_shadow_matches_brute_force() {
        // Sweep σ, corner radius, and sample points spanning interior, edge,
        // corner band, and exterior.
        let hs = [50.0, 30.0];
        for &sigma in &[3.0_f32, 8.0, 16.0] {
            for &corner in &[0.0_f32, 10.0, 25.0] {
                for &point in &[
                    [0.0, 0.0],
                    [50.0, 0.0],
                    [0.0, 30.0],
                    [50.0, 30.0],   // corner
                    [62.0, 38.0],   // just outside the corner
                    [-44.0, -26.0], // interior near opposite corner
                    [70.0, 0.0],    // outside on the long axis
                ] {
                    let got = rounded_box_shadow(hs, point, sigma, [corner; 4]);
                    let want = brute_force_shadow(hs, point, sigma, [corner; 4]);
                    assert!(
                        (got - want).abs() < 0.02,
                        "σ={sigma} corner={corner} p={point:?}: closed-form {got:.4} vs brute {want:.4}"
                    );
                }
            }
        }
    }

    #[test]
    fn rounded_box_shadow_per_corner_matches_brute_force() {
        // Per-corner geometries the uniform closed form could never express:
        // mixed radii, strongly asymmetric pairs, the over-half gel-shine
        // band (top arcs cross the horizontal midline), and opposite
        // over-half corners. Each is checked against the 2-D convolution at
        // points spanning every corner, the edges, and the exterior.
        let geometries: &[([f32; 2], [f32; 4])] = &[
            ([50.0, 30.0], [5.0, 10.0, 15.0, 20.0]),
            ([50.0, 30.0], [5.0, 40.0, 5.0, 40.0]),
            ([129.0, 13.85], [22.16, 22.16, 5.54, 5.54]), // gel shine, over-half
            ([20.0, 15.0], [28.0, 0.0, 28.0, 0.0]),       // opposite over-half
        ];
        for &(hs, radii) in geometries {
            // Probe each corner, each edge midpoint, the centre, and points
            // just outside — scaled to the box so every geometry is covered.
            let probes = [
                [0.0, 0.0],
                [-hs[0], -hs[1]],
                [hs[0], -hs[1]],
                [hs[0], hs[1]],
                [-hs[0], hs[1]],
                [-hs[0], 0.0],
                [hs[0], 0.0],
                [0.0, -hs[1]],
                [0.0, hs[1]],
                [hs[0] * 1.3, hs[1] * 1.3],
                [-hs[0] * 0.8, -hs[1] * 0.4],
            ];
            for &sigma in &[2.0_f32, 5.0, 12.0] {
                for &point in &probes {
                    let got = rounded_box_shadow(hs, point, sigma, radii);
                    let want = brute_force_shadow(hs, point, sigma, radii);
                    assert!(
                        (got - want).abs() < 0.02,
                        "σ={sigma} radii={radii:?} hs={hs:?} p={point:?}: \
                         closed-form {got:.4} vs brute {want:.4}"
                    );
                }
            }
        }
    }

    #[test]
    fn rounded_box_shadow_zero_sigma_is_hard_per_corner_silhouette() {
        // σ=0 collapses to the exact SDF sign — with the *per-corner* shape,
        // not a uniform approximation. On the [28,0,28,0] diagonal box the
        // point (−16, −13) is outside the tl arc but inside the uniform-tl
        // box, so this fails if the degenerate path drops the per-corner
        // radii.
        let hs = [20.0, 15.0];
        let radii = [28.0, 0.0, 28.0, 0.0];
        assert_eq!(rounded_box_shadow(hs, [-16.0, -13.0], 0.0, radii), 0.0);
        assert_eq!(rounded_box_shadow(hs, [0.0, 0.0], 0.0, radii), 1.0);
        assert_eq!(rounded_box_shadow(hs, [19.0, -14.0], 0.0, radii), 1.0); // sharp tr
    }

    #[test]
    fn spread_corner_radius_grows_shrinks_and_eases() {
        // Linear growth once the radius covers the spread.
        assert_eq!(spread_corner_radius(20.0, 5.0), 25.0);
        // Continuous at r == growth.
        assert!((spread_corner_radius(10.0, 10.0) - 20.0).abs() < 1e-6);
        // A sharp corner stays sharp under any growth.
        assert_eq!(spread_corner_radius(0.0, 10.0), 0.0);
        // The css-backgrounds-3 cubic between: r=5, growth=10 →
        // 5 + 10·(1 + (0.5 − 1)³) = 13.75.
        assert!((spread_corner_radius(5.0, 10.0) - 13.75).abs() < 1e-6);
        // Shrinking is the plain clamp.
        assert_eq!(spread_corner_radius(4.0, -10.0), 0.0);
        assert_eq!(spread_corner_radius(20.0, -5.0), 15.0);
        assert_eq!(spread_corner_radius(0.0, -3.0), 0.0);
        // Monotone in r across the eased span, so adjacent corners never
        // invert their ordering under spread.
        let mut prev = spread_corner_radius(0.0, 12.0);
        for i in 1..=24 {
            let next = spread_corner_radius(i as f32, 12.0);
            assert!(next >= prev, "not monotone at r={i}");
            prev = next;
        }
    }
}
