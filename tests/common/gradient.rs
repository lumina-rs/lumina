//! What a gradient paints, worked out on the CPU from what `Gradient`
//! documents rather than from the shader.
//!
//! A position in the box is given box-normalised, `(0, 0)` at the top-left
//! corner and `(1, 1)` at the bottom-right, the space a gradient's centre and
//! radii are given in. Colours are linear light with straight alpha, as a
//! stop holds them.

use lumina::backend::gradients::{ColorSpace, GradientDefinition, GradientTile, GradientType};

/// The `t` a linear gradient puts at `(u, v)` on a box of `size` `[width, height]`:
/// CSS's screen-space gradient line through the box centre (`t = 0.5`) along
/// `(cos(angle), sin(angle))`, scaled by `|W·cos| + |H·sin|` so the starting
/// and ending corners land at `0` and `1`.
pub fn linear_t(gradient: &GradientDefinition, u: f32, v: f32, size: [f32; 2]) -> f32 {
    assert_eq!(gradient.gradient_type, GradientType::Linear);
    let angle = gradient.params0[0];
    let (sin, cos) = angle.sin_cos();
    let [w, h] = size;
    let dx = (u - 0.5) * w;
    let dy = (v - 0.5) * h;
    let line_len = (w * cos).abs() + (h * sin).abs();
    (dx * cos + dy * sin) / line_len.max(0.0001) + 0.5
}

/// The `t` a radial gradient puts at `(u, v)`: the distance from its centre in
/// units of its radii, so `t = 1` is the ellipse the radii describe.
pub fn radial_t(gradient: &GradientDefinition, u: f32, v: f32) -> f32 {
    assert_eq!(gradient.gradient_type, GradientType::Radial);
    let [cx, cy, rx, ry] = gradient.params0;
    let [fx, fy, _, _] = gradient.params1;
    let rx = rx.max(0.001);
    let ry = ry.max(0.001);
    let px = (u - cx) / rx;
    let py = (v - cy) / ry;
    let mut f_x = (fx - cx) / rx;
    let mut f_y = (fy - cy) / ry;
    let f_len_sq = f_x * f_x + f_y * f_y;
    if f_len_sq < 1e-10 {
        return px.hypot(py);
    }
    if f_len_sq > 0.998_001 {
        let s = 0.999 / f_len_sq.sqrt();
        f_x *= s;
        f_y *= s;
    }
    let a = 1.0 - (f_x * f_x + f_y * f_y);
    let dx = px - f_x;
    let dy = py - f_y;
    let df = dx * f_x + dy * f_y;
    let disc = (df * df + a * (dx * dx + dy * dy)).max(0.0);
    (df + disc.sqrt()) / a
}

/// The `t` a conic gradient puts at `(u, v)` on a box of `size` `[width, height]`:
/// the angle clockwise on screen from its start angle (measured from 3 o'clock,
/// y pointing down) as a fraction of a turn, in `[0, 1)`.
pub fn conic_t(gradient: &GradientDefinition, u: f32, v: f32, size: [f32; 2]) -> f32 {
    assert_eq!(gradient.gradient_type, GradientType::Conic);
    let [cx, cy, start, _] = gradient.params0;
    let [w, h] = size;
    let tau = std::f32::consts::TAU;
    (((v - cy) * h).atan2((u - cx) * w) - start).rem_euclid(tau) / tau
}

/// The colour `gradient` paints at `t`, after its tile mode: straight alpha
/// in linear light.
pub fn sample(gradient: &GradientDefinition, t: f32) -> [f32; 4] {
    let stops = &gradient.stops;
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return [0.0; 4];
    };
    if stops.len() == 1 {
        return rgba(first.color);
    }

    // The pattern a repeating or mirrored gradient tiles is its stops' run,
    // which ends at the last stop.
    let period = last.position;
    let t = match gradient.tile_mode {
        GradientTile::Clamp => t.clamp(0.0, 1.0),
        GradientTile::Repeat => period * (t / period).rem_euclid(1.0),
        // SVG `spreadMethod="reflect"`: every other period runs backward.
        GradientTile::Mirror => {
            let cycles = t / period;
            let along = cycles.rem_euclid(1.0);
            let backward = cycles.floor().rem_euclid(2.0) == 1.0;
            period * if backward { 1.0 - along } else { along }
        }
        other => unreachable!("unsupported GradientTile: {other:?}"),
    };

    // The span `t` lies in starts at the last stop at or before it; past
    // either end, the end stops' colours hold.
    let lower = stops[..stops.len() - 1]
        .iter()
        .rposition(|stop| t >= stop.position)
        .unwrap_or(0);
    let (from, to) = (stops[lower], stops[lower + 1]);
    let span = to.position - from.position;
    let along = if span > 0.0 {
        ((t - from.position) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    mix(
        gradient.color_space,
        rgba(from.color),
        rgba(to.color),
        along.powf(to.easing),
    )
}

/// `from` mixed toward `to` by `t` in `space`. Alpha always mixes linearly:
/// it is coverage, never encoded.
pub fn mix(space: ColorSpace, from: [f32; 4], to: [f32; 4], t: f32) -> [f32; 4] {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let alpha = lerp(from[3], to[3]);
    let rgb = match space {
        ColorSpace::LinearSrgb => [0, 1, 2].map(|i| lerp(from[i], to[i])),
        ColorSpace::Srgb => [0, 1, 2].map(|i| decode(lerp(encode(from[i]), encode(to[i])))),
        ColorSpace::Oklab => {
            let (a, b) = (oklab(rgb(from)), oklab(rgb(to)));
            linear_from_oklab([0, 1, 2].map(|i| lerp(a[i], b[i]))).map(|c| c.clamp(0.0, 1.0))
        }
        other => unreachable!("unsupported ColorSpace: {other:?}"),
    };
    [rgb[0], rgb[1], rgb[2], alpha]
}

fn rgba(color: lumina::api::Color) -> [f32; 4] {
    [
        color.linear_r(),
        color.linear_g(),
        color.linear_b(),
        color.alpha(),
    ]
}

fn rgb(color: [f32; 4]) -> [f32; 3] {
    [color[0], color[1], color[2]]
}

/// The sRGB transfer function (IEC 61966-2-1).
fn encode(linear: f32) -> f32 {
    let c = linear.max(0.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn decode(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear sRGB to Oklab, by Björn Ottosson's published matrices.
fn oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn linear_from_oklab([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ]
}
