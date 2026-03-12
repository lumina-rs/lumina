//! Color representation with HDR support.

use bytemuck::{Pod, Zeroable};

/// Precomputed sRGB-to-linear lookup table for u8 [0..255].
/// Each entry is `srgb_to_linear(i / 255.0)` computed at full f64 precision.
/// 1 KB (256 × 4 bytes).
const SRGB_TO_LINEAR_LUT: [f32; 256] = [
    0.0, 0.0003035269835, 0.0006070539671, 0.0009105809506,
    0.001214107934, 0.001517634918, 0.001821161901, 0.002124688885,
    0.002428215868, 0.002731742852, 0.003035269835, 0.003346535764,
    0.003676507324, 0.004024717018, 0.004391442037, 0.004776953481,
    0.005181516702, 0.005605391624, 0.006048833023, 0.006512090793,
    0.006995410187, 0.007499032043, 0.008023192985, 0.008568125618,
    0.009134058702, 0.00972121732, 0.01032982303, 0.01096009401,
    0.01161224518, 0.01228648836, 0.01298303234, 0.01370208305,
    0.0144438436, 0.01520851442, 0.01599629337, 0.01680737575,
    0.01764195449, 0.01850022013, 0.01938236096, 0.02028856306,
    0.02121901038, 0.02217388479, 0.02315336618, 0.02415763245,
    0.02518685963, 0.02624122189, 0.02732089164, 0.0284260395,
    0.02955683444, 0.03071344373, 0.03189603307, 0.03310476657,
    0.03433980681, 0.03560131488, 0.0368894504, 0.0382043716,
    0.03954623528, 0.04091519691, 0.04231141062, 0.04373502926,
    0.04518620439, 0.04666508634, 0.04817182423, 0.04970656598,
    0.05126945837, 0.05286064702, 0.05448027644, 0.05612849005,
    0.05780543019, 0.05951123816, 0.06124605423, 0.06301001765,
    0.06480326669, 0.06662593864, 0.06847816984, 0.0703600957,
    0.07227185068, 0.07421356838, 0.07618538148, 0.07818742181,
    0.08021982031, 0.08228270713, 0.08437621154, 0.08650046204,
    0.08865558629, 0.09084171118, 0.09305896285, 0.09530746663,
    0.09758734714, 0.09989872825, 0.1022417331, 0.1046164841,
    0.107023103, 0.1094617108, 0.1119324278, 0.1144353738,
    0.1169706678, 0.119538428, 0.1221387722, 0.1247718176,
    0.1274376804, 0.1301364767, 0.1328683216, 0.1356333297,
    0.138431615, 0.1412632911, 0.1441284709, 0.1470272665,
    0.1499597898, 0.152926152, 0.1559264637, 0.1589608351,
    0.1620293756, 0.1651321945, 0.1682694002, 0.1714411007,
    0.1746474037, 0.177888416, 0.1811642442, 0.1844749945,
    0.1878207723, 0.1912016827, 0.1946178304, 0.1980693196,
    0.2015562538, 0.2050787364, 0.2086368701, 0.2122307574,
    0.2158605001, 0.2195261997, 0.2232279573, 0.2269658735,
    0.2307400485, 0.2345505822, 0.2383975738, 0.2422811225,
    0.2462013267, 0.2501582847, 0.2541520943, 0.2581828529,
    0.2622506575, 0.2663556048, 0.270497791, 0.2746773121,
    0.2788942635, 0.2831487404, 0.2874408377, 0.2917706498,
    0.2961382708, 0.3005437944, 0.3049873141, 0.3094689228,
    0.3139887134, 0.3185467781, 0.3231432091, 0.3277780981,
    0.3324515363, 0.337163615, 0.3419144249, 0.3467040564,
    0.3515325995, 0.3564001441, 0.3613067798, 0.3662525956,
    0.3712376805, 0.376262123, 0.3813260114, 0.3864294338,
    0.3915724777, 0.3967552307, 0.4019777798, 0.4072402119,
    0.4125426135, 0.4178850708, 0.42326767, 0.4286904966,
    0.4341536362, 0.4396571738, 0.4452011945, 0.4507857828,
    0.4564110232, 0.4620769997, 0.4677837961, 0.4735314961,
    0.4793201831, 0.4851499401, 0.4910208498, 0.4969329951,
    0.502886458, 0.5088813209, 0.5149176654, 0.5209955732,
    0.5271151257, 0.533276404, 0.539479489, 0.5457244614,
    0.5520114015, 0.5583403896, 0.5647115057, 0.5711248295,
    0.5775804404, 0.5840784179, 0.5906188409, 0.5972017884,
    0.6038273389, 0.6104955708, 0.6172065624, 0.6239603917,
    0.6307571363, 0.637596874, 0.644479682, 0.6514056374,
    0.6583748173, 0.6653872983, 0.672443157, 0.6795424696,
    0.6866853124, 0.6938717613, 0.7011018919, 0.7083757799,
    0.7156935005, 0.7230551289, 0.7304607401, 0.7379104088,
    0.7454042095, 0.7529422168, 0.7605245047, 0.7681511472,
    0.7758222183, 0.7835377915, 0.7912979403, 0.799102738,
    0.8069522577, 0.8148465722, 0.8227857544, 0.8307698768,
    0.8387990117, 0.8468732315, 0.8549926081, 0.8631572135,
    0.8713671192, 0.8796223969, 0.8879231179, 0.8962693534,
    0.9046611744, 0.9130986518, 0.9215818563, 0.9301108584,
    0.9386857285, 0.9473065367, 0.9559733532, 0.9646862479,
    0.9734452904, 0.9822505503, 0.9911020971, 1.0,
];

/// Converts a single sRGB u8 component to linear space.
///
/// Uses a precomputed lookup table — exact for every possible u8 input,
/// zero runtime cost beyond an array index.
#[inline]
pub const fn srgb_u8_to_linear(v: u8) -> f32 {
    SRGB_TO_LINEAR_LUT[v as usize]
}

/// A color in linear sRGB space with alpha.
///
/// Uses f32 components to support HDR values (brightness > 1.0).
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct Color {
    /// Red component (0.0 - 1.0+)
    pub r: f32,
    /// Green component (0.0 - 1.0+)
    pub g: f32,
    /// Blue component (0.0 - 1.0+)
    pub b: f32,
    /// Alpha component (0.0 - 1.0)
    pub a: f32,
}

impl Color {
    /// Transparent black
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    /// Opaque black
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    /// Opaque white
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);
    /// Opaque red
    pub const RED: Self = Self::new(1.0, 0.0, 0.0, 1.0);
    /// Opaque green
    pub const GREEN: Self = Self::new(0.0, 1.0, 0.0, 1.0);
    /// Opaque blue
    pub const BLUE: Self = Self::new(0.0, 0.0, 1.0, 1.0);

    /// Creates a new color from linear sRGB components.
    #[inline]
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Creates an opaque color from linear RGB float components (0.0-1.0).
    ///
    /// Values are in **linear** sRGB space. If you have gamma-space values
    /// (e.g., from a hex color picker), use [`from_hex`](Self::from_hex) instead.
    #[inline]
    pub const fn from_linear_rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    /// Creates a color from linear RGBA float components (0.0-1.0).
    ///
    /// Values are in **linear** sRGB space. If you have gamma-space values
    /// (e.g., from a hex color picker), use [`from_hex`](Self::from_hex)
    /// with [`with_alpha`](Self::with_alpha) instead.
    #[inline]
    pub const fn from_linear_rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Creates a color from sRGB u8 components (0-255).
    ///
    /// Automatically converts from gamma-space sRGB to linear space.
    #[inline]
    pub const fn from_srgb_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: a as f32 / 255.0,
        }
    }

    /// Creates an opaque color from a hex value (0xRRGGBB).
    ///
    /// Automatically converts from gamma-space sRGB to linear space.
    /// This is the recommended way to define palette colors.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// const ACCENT: Color = Color::from_hex(0x007AFF);
    /// const TINT: Color = Color::from_hex(0x007AFF).with_alpha(0.5);
    /// ```
    #[inline]
    pub const fn from_hex(hex: u32) -> Self {
        let r = ((hex >> 16) & 0xFF) as u8;
        let g = ((hex >> 8) & 0xFF) as u8;
        let b = (hex & 0xFF) as u8;
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: 1.0,
        }
    }

    /// Returns this color with a new alpha value.
    #[inline]
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Linear interpolation between two colors.
    ///
    /// Interpolates each RGBA component independently.
    ///
    /// # Arguments
    ///
    /// * `other` - The target color to interpolate towards
    /// * `t` - Interpolation factor (0.0 = self, 1.0 = other)
    ///
    /// # Examples
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// let red = Color::RED;
    /// let blue = Color::BLUE;
    ///
    /// // Halfway between red and blue
    /// let purple = red.lerp(blue, 0.5);
    /// assert!((purple.r - 0.5).abs() < 0.001);
    /// assert!((purple.b - 0.5).abs() < 0.001);
    /// ```
    #[inline]
    pub fn lerp(self, other: Color, t: f32) -> Color {
        Color {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::BLACK
    }
}

impl From<[f32; 4]> for Color {
    #[inline]
    fn from(rgba: [f32; 4]) -> Self {
        Self {
            r: rgba[0],
            g: rgba[1],
            b: rgba[2],
            a: rgba[3],
        }
    }
}

impl From<Color> for [f32; 4] {
    #[inline]
    fn from(color: Color) -> Self {
        [color.r, color.g, color.b, color.a]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference implementation for verifying LUT correctness.
    fn srgb_to_linear(srgb: f32) -> f32 {
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    }

    #[test]
    fn lut_matches_runtime_conversion() {
        for i in 0..=255u8 {
            let lut_value = srgb_u8_to_linear(i);
            let runtime_value = srgb_to_linear(i as f32 / 255.0);
            assert!(
                (lut_value - runtime_value).abs() < 1e-6,
                "Mismatch at {i}: LUT={lut_value}, runtime={runtime_value}"
            );
        }
    }

    #[test]
    fn lut_boundary_values() {
        assert_eq!(srgb_u8_to_linear(0), 0.0);
        assert_eq!(srgb_u8_to_linear(255), 1.0);
    }

    #[test]
    fn const_from_hex_compiles() {
        const RED: Color = Color::from_hex(0xFF0000);
        assert!((RED.r - 1.0).abs() < 1e-6);
        assert!(RED.g.abs() < 1e-6);
        assert!(RED.b.abs() < 1e-6);
        assert!((RED.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn const_from_hex_with_alpha_compiles() {
        const TINT: Color = Color::from_hex(0x007AFF).with_alpha(0.5);
        assert!((TINT.a - 0.5).abs() < 1e-6);
    }

    #[test]
    fn const_from_srgb_u8_compiles() {
        const WHITE: Color = Color::from_srgb_u8(255, 255, 255, 255);
        assert!((WHITE.r - 1.0).abs() < 1e-6);
        assert!((WHITE.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn from_hex_matches_from_srgb_u8() {
        let hex = Color::from_hex(0x6E6E73);
        let u8s = Color::from_srgb_u8(0x6E, 0x6E, 0x73, 255);
        assert!((hex.r - u8s.r).abs() < 1e-6);
        assert!((hex.g - u8s.g).abs() < 1e-6);
        assert!((hex.b - u8s.b).abs() < 1e-6);
    }

    #[test]
    fn from_linear_rgb_is_identity() {
        let c = Color::from_linear_rgb(0.5, 0.3, 0.1);
        assert!((c.r - 0.5).abs() < 1e-6);
        assert!((c.g - 0.3).abs() < 1e-6);
        assert!((c.b - 0.1).abs() < 1e-6);
        assert!((c.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn from_linear_rgba_is_identity() {
        let c = Color::from_linear_rgba(0.5, 0.3, 0.1, 0.7);
        assert!((c.r - 0.5).abs() < 1e-6);
        assert!((c.g - 0.3).abs() < 1e-6);
        assert!((c.b - 0.1).abs() < 1e-6);
        assert!((c.a - 0.7).abs() < 1e-6);
    }
}
