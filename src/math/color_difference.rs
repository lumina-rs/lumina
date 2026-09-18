//! Perceptual colour difference: sRGB → CIELAB and the CIEDE2000 metric.
//!
//! Used by the fit report to score a rendered frame against a reference
//! frame in units that track human judgement — a ΔE₀₀ of 1 is about one
//! just-noticeable difference, 2–3 is visible side by side, 5+ is a
//! different colour.

/// A colour in CIELAB, D65 white, as produced by [`Lab::from_srgb`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lab {
    /// Lightness, 0 (black) to 100 (diffuse white).
    pub l: f32,
    /// Green–red axis.
    pub a: f32,
    /// Blue–yellow axis.
    pub b: f32,
}

impl Lab {
    /// Converts sRGB-encoded components in `0.0..=1.0` to CIELAB.
    pub fn from_srgb(r: f32, g: f32, b: f32) -> Self {
        let lr = srgb_to_linear(r);
        let lg = srgb_to_linear(g);
        let lb = srgb_to_linear(b);
        let x = 0.412_456_4 * lr + 0.357_576_1 * lg + 0.180_437_5 * lb;
        let y = 0.212_672_9 * lr + 0.715_152_2 * lg + 0.072_175 * lb;
        let z = 0.019_333_9 * lr + 0.119_192 * lg + 0.950_304_1 * lb;
        Self::from_xyz(x, y, z)
    }

    /// Converts 8-bit sRGB components to CIELAB.
    pub fn from_srgb8(r: u8, g: u8, b: u8) -> Self {
        Self::from_srgb(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        )
    }

    fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        const XN: f32 = 0.950_47;
        const YN: f32 = 1.0;
        const ZN: f32 = 1.088_83;
        let fx = lab_f(x / XN);
        let fy = lab_f(y / YN);
        let fz = lab_f(z / ZN);
        Self {
            l: 116.0 * fy - 16.0,
            a: 500.0 * (fx - fy),
            b: 200.0 * (fy - fz),
        }
    }
}

fn lab_f(t: f32) -> f32 {
    const DELTA: f32 = 6.0 / 29.0;
    if t > DELTA * DELTA * DELTA {
        t.cbrt()
    } else {
        t / (3.0 * DELTA * DELTA) + 4.0 / 29.0
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// CIEDE2000 colour difference between two CIELAB colours.
///
/// Implements Sharma, Wu & Dalal (2005), including the hue-rotation term,
/// with the parametric weights kL = kC = kH = 1.
pub fn ciede2000(a: Lab, b: Lab) -> f32 {
    let (l1, a1, b1) = (f64::from(a.l), f64::from(a.a), f64::from(a.b));
    let (l2, a2, b2) = (f64::from(b.l), f64::from(b.a), f64::from(b.b));

    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let c_bar = (c1 + c2) / 2.0;
    let c_bar7 = c_bar.powi(7);
    let g = 0.5 * (1.0 - (c_bar7 / (c_bar7 + 25f64.powi(7))).sqrt());

    let a1p = (1.0 + g) * a1;
    let a2p = (1.0 + g) * a2;
    let c1p = a1p.hypot(b1);
    let c2p = a2p.hypot(b2);
    let h1p = hue_angle(b1, a1p);
    let h2p = hue_angle(b2, a2p);

    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh_angle = if c1p * c2p == 0.0 {
        0.0
    } else {
        let d = h2p - h1p;
        if d.abs() <= 180.0 {
            d
        } else if d > 180.0 {
            d - 360.0
        } else {
            d + 360.0
        }
    };
    let dh = 2.0 * (c1p * c2p).sqrt() * (dh_angle.to_radians() / 2.0).sin();

    let l_bar = (l1 + l2) / 2.0;
    let cp_bar = (c1p + c2p) / 2.0;
    let hp_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else {
        let sum = h1p + h2p;
        if (h1p - h2p).abs() <= 180.0 {
            sum / 2.0
        } else if sum < 360.0 {
            (sum + 360.0) / 2.0
        } else {
            (sum - 360.0) / 2.0
        }
    };

    let t = 1.0 - 0.17 * (hp_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hp_bar).to_radians().cos()
        + 0.32 * (3.0 * hp_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hp_bar - 63.0).to_radians().cos();

    let l_bar_sq = (l_bar - 50.0).powi(2);
    let sl = 1.0 + 0.015 * l_bar_sq / (20.0 + l_bar_sq).sqrt();
    let sc = 1.0 + 0.045 * cp_bar;
    let sh = 1.0 + 0.015 * cp_bar * t;

    let d_theta = 30.0 * (-((hp_bar - 275.0) / 25.0).powi(2)).exp();
    let cp_bar7 = cp_bar.powi(7);
    let rc = 2.0 * (cp_bar7 / (cp_bar7 + 25f64.powi(7))).sqrt();
    let rt = -(2.0 * d_theta).to_radians().sin() * rc;

    let tl = dl / sl;
    let tc = dc / sc;
    let th = dh / sh;
    ((tl * tl + tc * tc + th * th + rt * tc * th).sqrt()) as f32
}

/// Hue angle in degrees, `0.0..360.0`, zero for an achromatic colour.
fn hue_angle(b: f64, a: f64) -> f64 {
    if a == 0.0 && b == 0.0 {
        return 0.0;
    }
    let h = b.atan2(a).to_degrees();
    if h < 0.0 { h + 360.0 } else { h }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(l: f32, a: f32, b: f32) -> Lab {
        Lab { l, a, b }
    }

    /// Pairs from Sharma, Wu & Dalal's published test data, chosen to
    /// exercise every branch: hue wrap-around, the achromatic special case,
    /// the blue-region rotation term, and near-identical colours.
    #[test]
    fn matches_published_ciede2000_pairs() {
        let cases = [
            ((50.0, 2.6772, -79.7751), (50.0, 0.0, -82.7485), 2.0425),
            ((50.0, 3.1571, -77.2803), (50.0, 0.0, -82.7485), 2.8615),
            ((50.0, 2.5, 0.0), (50.0, 0.0, -2.5), 4.3065),
            ((50.0, 2.5, 0.0), (73.0, 25.0, -18.0), 27.1492),
            ((50.0, 2.5, 0.0), (50.0, 3.2592, 0.335), 1.0),
            ((50.0, -1.0, 2.0), (50.0, 0.0, 0.0), 2.3669),
            ((50.0, 2.5, 0.0), (50.0, 0.0, -2.5), 4.3065),
            (
                (60.2574, -34.0099, 36.2677),
                (60.4626, -34.1751, 39.4387),
                1.2644,
            ),
            ((2.0776, 0.0795, -1.135), (0.9033, -0.0636, -0.5514), 0.9082),
            ((50.0, 2.4900, -0.0010), (50.0, -2.4900, 0.0012), 7.2195),
            ((50.0, -0.0010, 2.4900), (50.0, 0.0009, -2.4900), 4.8045),
        ];
        for ((l1, a1, b1), (l2, a2, b2), expected) in cases {
            let got = ciede2000(lab(l1, a1, b1), lab(l2, a2, b2));
            assert!(
                (got - expected).abs() < 1e-3,
                "({l1},{a1},{b1}) vs ({l2},{a2},{b2}): got {got}, expected {expected}"
            );
        }
    }

    #[test]
    fn is_symmetric_and_zero_on_identity() {
        let x = lab(35.0, 20.0, -40.0);
        let y = lab(60.0, -15.0, 25.0);
        assert_eq!(ciede2000(x, x), 0.0);
        assert!((ciede2000(x, y) - ciede2000(y, x)).abs() < 1e-5);
    }

    #[test]
    fn srgb_endpoints_map_to_lab_endpoints() {
        let white = Lab::from_srgb8(255, 255, 255);
        assert!((white.l - 100.0).abs() < 0.01, "{white:?}");
        assert!(white.a.abs() < 0.01 && white.b.abs() < 0.01, "{white:?}");
        let black = Lab::from_srgb8(0, 0, 0);
        assert!(black.l.abs() < 1e-4 && black.a.abs() < 1e-4 && black.b.abs() < 1e-4);
        let red = Lab::from_srgb8(255, 0, 0);
        assert!(
            (red.l - 53.24).abs() < 0.1 && red.a > 75.0 && red.b > 60.0,
            "{red:?}"
        );
        let mid_gray = Lab::from_srgb8(119, 119, 119);
        assert!((mid_gray.l - 50.0).abs() < 0.5, "{mid_gray:?}");
    }
}
