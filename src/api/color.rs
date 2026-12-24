//! Color representation with wide-gamut Display P3 and HDR support.
//!
//! Colors are stored internally in **linear extended sRGB** (BT.709 primaries,
//! D65 white point) — correct for GPU blending, interpolation, wide-gamut
//! Display P3 (which sits seamlessly in extended linear sRGB using slightly
//! negative or `> 1.0` channels), HDR, and compositing math. The primary
//! constructors accept **sRGB** values (what design tools, hex codes, and CSS
//! use) and convert automatically. For wide-gamut Display P3 colors, use
//! [`Color::display_p3`], [`Color::display_p3_alpha`], or
//! [`Color::linear_display_p3`].
//!
//! # Quick start
//!
//! ```
//! use lumina::Color;
//!
//! // From hex (recommended for palette colors)
//! const ACCENT: Color = Color::hex(0x007AFF);
//!
//! // From sRGB u8 (always unambiguous — u8 is always sRGB)
//! const GRAY: Color = Color::rgb(128, 128, 128);
//!
//! // From sRGB float (for values from design tools that normalize to 0–1)
//! let tint = Color::srgb(0.5, 0.3, 0.8);
//!
//! // Wide-gamut Display P3 (reaches full P3 saturation on wide-gamut surfaces)
//! let vivid_red = Color::display_p3(1.0, 0.0, 0.0);
//! ```
//!
//! For GPU/compositor internals that operate in linear space, use [`Color::linear`]
//! or [`Color::linear_rgb`].

use bytemuck::{Pod, Zeroable};

/// Output color gamut requested for a renderer surface.
///
/// Defaults to [`ColorGamut::Srgb`], which renders directly to an sRGB
/// swapchain with no intermediate pass. Opt into [`ColorGamut::DisplayP3`]
/// via [`RendererConfig::with_color_gamut`](crate::RendererConfig::with_color_gamut),
/// [`AppLoop::color_gamut`](crate::app_loop::AppLoop::color_gamut), or
/// `lumina_ui::AppBuilder::color_gamut` to negotiate a wide-gamut SDR
/// swapchain without enabling the `hdr` feature.
///
/// When [`ColorGamut::DisplayP3`] is active, the compositor renders in linear
/// extended sRGB (`Rgba16Float`) so wide-gamut colors produced by
/// [`Color::display_p3`] survive blending, shadows, blurs, and Oklab gradients
/// unclipped, and a lightweight final resolve pass maps the frame into Display
/// P3 primaries while keeping existing sRGB colors and images color-accurate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ColorGamut {
    /// Standard sRGB gamut (BT.709 primaries, D65 white point). Default.
    #[default]
    Srgb,
    /// Wide-gamut Display P3 SDR (P3 primaries, D65 white point, sRGB transfer
    /// function).
    ///
    /// Negotiates `SurfaceColorSpace::DisplayP3` on Metal, Vulkan/Wayland
    /// (when advertised by the driver/compositor), and WebGPU — preferring
    /// 10-bit `Rgb10a2Unorm` on opaque surfaces for band-free wide-gamut
    /// gradients and 8-bit sRGB views on transparent or WebGPU surfaces. On
    /// DX12 (where DXGI exposes wide gamut through scRGB rather than a
    /// dedicated P3 swapchain color space), negotiates `Rgba16Float` with
    /// `SurfaceColorSpace::ExtendedSrgbLinear` and clamps output to the SDR
    /// Display P3 gamut cube. Falls back cleanly to [`ColorGamut::Srgb`] on
    /// sRGB-only surfaces.
    DisplayP3,
}

impl ColorGamut {
    /// Whether this gamut extends beyond standard sRGB.
    #[inline]
    pub const fn is_wide(self) -> bool {
        !matches!(self, Self::Srgb)
    }
}

/// Precomputed sRGB-to-linear lookup table for u8 [0..255].
/// Each entry is `srgb_to_linear(i / 255.0)` computed at full f64 precision.
/// 1 KB (256 × 4 bytes).
#[allow(clippy::excessive_precision)]
const SRGB_TO_LINEAR_LUT: [f32; 256] = [
    0.0,
    0.0003035269835,
    0.0006070539671,
    0.0009105809506,
    0.001214107934,
    0.001517634918,
    0.001821161901,
    0.002124688885,
    0.002428215868,
    0.002731742852,
    0.003035269835,
    0.003346535764,
    0.003676507324,
    0.004024717018,
    0.004391442037,
    0.004776953481,
    0.005181516702,
    0.005605391624,
    0.006048833023,
    0.006512090793,
    0.006995410187,
    0.007499032043,
    0.008023192985,
    0.008568125618,
    0.009134058702,
    0.00972121732,
    0.01032982303,
    0.01096009401,
    0.01161224518,
    0.01228648836,
    0.01298303234,
    0.01370208305,
    0.0144438436,
    0.01520851442,
    0.01599629337,
    0.01680737575,
    0.01764195449,
    0.01850022013,
    0.01938236096,
    0.02028856306,
    0.02121901038,
    0.02217388479,
    0.02315336618,
    0.02415763245,
    0.02518685963,
    0.02624122189,
    0.02732089164,
    0.0284260395,
    0.02955683444,
    0.03071344373,
    0.03189603307,
    0.03310476657,
    0.03433980681,
    0.03560131488,
    0.0368894504,
    0.0382043716,
    0.03954623528,
    0.04091519691,
    0.04231141062,
    0.04373502926,
    0.04518620439,
    0.04666508634,
    0.04817182423,
    0.04970656598,
    0.05126945837,
    0.05286064702,
    0.05448027644,
    0.05612849005,
    0.05780543019,
    0.05951123816,
    0.06124605423,
    0.06301001765,
    0.06480326669,
    0.06662593864,
    0.06847816984,
    0.0703600957,
    0.07227185068,
    0.07421356838,
    0.07618538148,
    0.07818742181,
    0.08021982031,
    0.08228270713,
    0.08437621154,
    0.08650046204,
    0.08865558629,
    0.09084171118,
    0.09305896285,
    0.09530746663,
    0.09758734714,
    0.09989872825,
    0.1022417331,
    0.1046164841,
    0.107023103,
    0.1094617108,
    0.1119324278,
    0.1144353738,
    0.1169706678,
    0.119538428,
    0.1221387722,
    0.1247718176,
    0.1274376804,
    0.1301364767,
    0.1328683216,
    0.1356333297,
    0.138431615,
    0.1412632911,
    0.1441284709,
    0.1470272665,
    0.1499597898,
    0.152926152,
    0.1559264637,
    0.1589608351,
    0.1620293756,
    0.1651321945,
    0.1682694002,
    0.1714411007,
    0.1746474037,
    0.177888416,
    0.1811642442,
    0.1844749945,
    0.1878207723,
    0.1912016827,
    0.1946178304,
    0.1980693196,
    0.2015562538,
    0.2050787364,
    0.2086368701,
    0.2122307574,
    0.2158605001,
    0.2195261997,
    0.2232279573,
    0.2269658735,
    0.2307400485,
    0.2345505822,
    0.2383975738,
    0.2422811225,
    0.2462013267,
    0.2501582847,
    0.2541520943,
    0.2581828529,
    0.2622506575,
    0.2663556048,
    0.270497791,
    0.2746773121,
    0.2788942635,
    0.2831487404,
    0.2874408377,
    0.2917706498,
    0.2961382708,
    0.3005437944,
    0.3049873141,
    0.3094689228,
    0.3139887134,
    0.3185467781,
    0.3231432091,
    0.3277780981,
    0.3324515363,
    0.337163615,
    0.3419144249,
    0.3467040564,
    0.3515325995,
    0.3564001441,
    0.3613067798,
    0.3662525956,
    0.3712376805,
    0.376262123,
    0.3813260114,
    0.3864294338,
    0.3915724777,
    0.3967552307,
    0.4019777798,
    0.4072402119,
    0.4125426135,
    0.4178850708,
    0.42326767,
    0.4286904966,
    0.4341536362,
    0.4396571738,
    0.4452011945,
    0.4507857828,
    0.4564110232,
    0.4620769997,
    0.4677837961,
    0.4735314961,
    0.4793201831,
    0.4851499401,
    0.4910208498,
    0.4969329951,
    0.502886458,
    0.5088813209,
    0.5149176654,
    0.5209955732,
    0.5271151257,
    0.533276404,
    0.539479489,
    0.5457244614,
    0.5520114015,
    0.5583403896,
    0.5647115057,
    0.5711248295,
    0.5775804404,
    0.5840784179,
    0.5906188409,
    0.5972017884,
    0.6038273389,
    0.6104955708,
    0.6172065624,
    0.6239603917,
    0.6307571363,
    0.637596874,
    0.644479682,
    0.6514056374,
    0.6583748173,
    0.6653872983,
    0.672443157,
    0.6795424696,
    0.6866853124,
    0.6938717613,
    0.7011018919,
    0.7083757799,
    0.7156935005,
    0.7230551289,
    0.7304607401,
    0.7379104088,
    0.7454042095,
    0.7529422168,
    0.7605245047,
    0.7681511472,
    0.7758222183,
    0.7835377915,
    0.7912979403,
    0.799102738,
    0.8069522577,
    0.8148465722,
    0.8227857544,
    0.8307698768,
    0.8387990117,
    0.8468732315,
    0.8549926081,
    0.8631572135,
    0.8713671192,
    0.8796223969,
    0.8879231179,
    0.8962693534,
    0.9046611744,
    0.9130986518,
    0.9215818563,
    0.9301108584,
    0.9386857285,
    0.9473065367,
    0.9559733532,
    0.9646862479,
    0.9734452904,
    0.9822505503,
    0.9911020971,
    1.0,
];

/// Converts a single sRGB u8 component to linear space.
///
/// Uses a precomputed lookup table — exact for every possible u8 input,
/// zero runtime cost beyond an array index.
#[inline]
pub const fn srgb_u8_to_linear(v: u8) -> f32 {
    SRGB_TO_LINEAR_LUT[v as usize]
}

/// Converts an sRGB float component (0.0–1.0) to linear space.
///
/// Follows the IEC 61966-2-1 standard sRGB transfer function.
#[inline]
pub(crate) fn srgb_f32_to_linear(s: f32) -> f32 {
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a linear component to an sRGB float component: the inverse of
/// [`srgb_f32_to_linear`], on the same curve, so values outside 0.0–1.0
/// come back as they went in.
#[inline]
pub(crate) fn linear_to_srgb_f32(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// A color in linear extended sRGB space with alpha.
///
/// Stored in **linear extended sRGB** (BT.709 primaries, D65 white point) for
/// correct GPU blending, interpolation, wide-gamut Display P3, and HDR.
/// Construct with [`hex`](Self::hex), [`rgb`](Self::rgb), [`srgb`](Self::srgb),
/// or [`display_p3`](Self::display_p3) for automatic conversion. Use
/// [`linear`](Self::linear) only for values already in linear extended sRGB
/// (GPU readback, physical light, interpolation results).
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[repr(C)]
pub struct Color {
    /// Red component in linear extended sRGB (0.0–1.0 for sRGB, outside for Display P3 / HDR)
    r: f32,
    /// Green component in linear extended sRGB (0.0–1.0 for sRGB, outside for Display P3 / HDR)
    g: f32,
    /// Blue component in linear extended sRGB (0.0–1.0 for sRGB, outside for Display P3 / HDR)
    b: f32,
    /// Alpha component (0.0 - 1.0)
    a: f32,
}

impl Color {
    /// Transparent black
    pub const TRANSPARENT: Self = Self::linear(0.0, 0.0, 0.0, 0.0);
    /// Opaque black
    pub const BLACK: Self = Self::linear(0.0, 0.0, 0.0, 1.0);
    /// Opaque white
    pub const WHITE: Self = Self::linear(1.0, 1.0, 1.0, 1.0);
    /// Opaque red
    pub const RED: Self = Self::linear(1.0, 0.0, 0.0, 1.0);
    /// Opaque green
    pub const GREEN: Self = Self::linear(0.0, 1.0, 0.0, 1.0);
    /// Opaque blue
    pub const BLUE: Self = Self::linear(0.0, 0.0, 1.0, 1.0);

    // ── Primary constructors: sRGB ──────────────────────────────────────

    /// Opaque color from hex value (0xRRGGBB).
    ///
    /// Converts from sRGB to linear automatically. The recommended way to
    /// define palette colors.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// const ACCENT: Color = Color::hex(0x007AFF);
    /// const TINT: Color = Color::hex(0x007AFF).with_alpha(0.5);
    /// ```
    #[inline]
    pub const fn hex(value: u32) -> Self {
        let r = ((value >> 16) & 0xFF) as u8;
        let g = ((value >> 8) & 0xFF) as u8;
        let b = (value & 0xFF) as u8;
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: 1.0,
        }
    }

    /// Opaque color from sRGB u8 components (0–255).
    ///
    /// The type signature makes the color space unambiguous — u8 is always sRGB.
    /// Uses a lookup table for zero-cost `const` conversion.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// const GRAY: Color = Color::rgb(128, 128, 128);
    /// ```
    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: 1.0,
        }
    }

    /// Color from sRGB u8 components with alpha (0–255).
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// const OVERLAY: Color = Color::rgba(0, 0, 0, 128); // 50% black
    /// ```
    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: a as f32 / 255.0,
        }
    }

    /// Opaque color from sRGB float components (0.0–1.0).
    ///
    /// For values from design tools that normalize colors to 0–1.
    /// Not `const` — requires the sRGB transfer function (`powf`).
    /// For `const` contexts, use [`rgb`](Self::rgb) with u8 values or [`hex`](Self::hex).
    ///
    /// **Do not pass another [`Color`]'s linear channels**
    /// ([`linear_r`](Self::linear_r), [`to_linear_rgba`](Self::to_linear_rgba))
    /// here — those are already linear, so passing them to `srgb`
    /// double-gamma-decodes them (crushing dark colors to black). Use
    /// [`linear_rgb`](Self::linear_rgb), [`darken`](Self::darken),
    /// [`lighten`](Self::lighten), or [`lerp`](Self::lerp) when deriving from
    /// an existing `Color`.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// let tint = Color::srgb(0.5, 0.3, 0.8);
    /// ```
    #[inline]
    pub fn srgb(r: f32, g: f32, b: f32) -> Self {
        Self {
            r: srgb_f32_to_linear(r),
            g: srgb_f32_to_linear(g),
            b: srgb_f32_to_linear(b),
            a: 1.0,
        }
    }

    /// Color from sRGB float components with alpha (0.0–1.0).
    ///
    /// Alpha is linear (not gamma-encoded), consistent with CSS and design tools.
    /// Not `const` — requires the sRGB transfer function (`powf`).
    ///
    /// **Do not pass another [`Color`]'s linear channels**
    /// ([`linear_r`](Self::linear_r), [`to_linear_rgba`](Self::to_linear_rgba))
    /// here — those are already linear. Use [`linear`](Self::linear),
    /// [`darken`](Self::darken), [`lighten`](Self::lighten), or
    /// [`lerp`](Self::lerp) when deriving from an existing `Color`.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// let overlay = Color::srgba(0.0, 0.0, 0.0, 0.5); // 50% black
    /// ```
    #[inline]
    pub fn srgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self {
            r: srgb_f32_to_linear(r),
            g: srgb_f32_to_linear(g),
            b: srgb_f32_to_linear(b),
            a,
        }
    }

    // ── Primary constructors: Display P3 ────────────────────────────────

    /// Opaque color from Display P3 float components (0.0–1.0, sRGB transfer
    /// function — matching CSS `color(display-p3 r g b)` and Apple's Display P3).
    ///
    /// Converts into Lumina's linear extended sRGB working space with no loss
    /// of saturation. Out-of-sRGB colors carry slightly negative or `> 1.0`
    /// linear sRGB channels, which render at full wide-gamut saturation on a
    /// [`ColorGamut::DisplayP3`] or HDR surface and clip cleanly to sRGB on an
    /// sRGB surface.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// let p3_red = Color::display_p3(1.0, 0.0, 0.0);
    /// assert!(!p3_red.is_in_srgb_gamut());
    /// assert!(p3_red.is_in_display_p3_gamut());
    /// ```
    #[inline]
    pub fn display_p3(r: f32, g: f32, b: f32) -> Self {
        Self::display_p3_alpha(r, g, b, 1.0)
    }

    /// Color from Display P3 float components (0.0–1.0, sRGB transfer
    /// function) with linear alpha (0.0–1.0).
    ///
    /// Matches CSS `color(display-p3 r g b / a)`.
    #[inline]
    pub fn display_p3_alpha(r: f32, g: f32, b: f32, a: f32) -> Self {
        let [lr, lg, lb] = crate::math::color_gamut::decode_display_p3([r, g, b]);
        Self {
            r: lr,
            g: lg,
            b: lb,
            a,
        }
    }

    /// Color from linear Display P3 components with linear alpha.
    ///
    /// `const`-compatible (uses only the linear Display P3 → linear sRGB
    /// matrix, with no `powf`), making it suitable for `const` wide-gamut
    /// palettes.
    #[inline]
    pub const fn linear_display_p3(r: f32, g: f32, b: f32, a: f32) -> Self {
        let [lr, lg, lb] = crate::math::color_gamut::linear_p3_to_linear_srgb([r, g, b]);
        Self {
            r: lr,
            g: lg,
            b: lb,
            a,
        }
    }

    // ── Secondary constructors: linear ──────────────────────────────────

    /// Color from linear sRGB components.
    ///
    /// Use this when you genuinely have linear values — from GPU readback,
    /// physical light calculations, interpolated results, or compositor internals.
    ///
    /// Most users should prefer [`srgb`](Self::srgb), [`rgb`](Self::rgb),
    /// or [`hex`](Self::hex) instead.
    #[inline]
    pub const fn linear(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Opaque color from linear sRGB components.
    #[inline]
    pub const fn linear_rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    /// Creates a color from a linear sRGB array `[r, g, b, a]`.
    #[inline]
    pub const fn from_linear_array(rgba: [f32; 4]) -> Self {
        Self {
            r: rgba[0],
            g: rgba[1],
            b: rgba[2],
            a: rgba[3],
        }
    }

    // ── Modifiers ───────────────────────────────────────────────────────

    /// Returns this color with a new alpha value.
    #[inline]
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Darkens this color by mixing its linear RGB channels toward black by
    /// `amount` (`0.0` = unchanged, `1.0` = black), preserving alpha.
    ///
    /// `amount` is clamped to `0.0..=1.0`. Operates in linear space rather than
    /// re-encoding through sRGB, avoiding double-gamma darkening.
    #[inline]
    pub fn darken(self, amount: f32) -> Self {
        let factor = 1.0 - amount.clamp(0.0, 1.0);
        Self {
            r: self.r * factor,
            g: self.g * factor,
            b: self.b * factor,
            a: self.a,
        }
    }

    /// Lightens this color by mixing its linear RGB channels toward white by
    /// `amount` (`0.0` = unchanged, `1.0` = white), preserving alpha.
    ///
    /// `amount` is clamped to `0.0..=1.0`. HDR channels already above `1.0`
    /// are left untouched rather than pulled downward.
    #[inline]
    pub fn lighten(self, amount: f32) -> Self {
        let t = amount.clamp(0.0, 1.0);
        Self {
            r: self.r + (1.0 - self.r).max(0.0) * t,
            g: self.g + (1.0 - self.g).max(0.0) * t,
            b: self.b + (1.0 - self.b).max(0.0) * t,
            a: self.a,
        }
    }

    // ── Queries ──────────────────────────────────────────────────────────

    /// Alpha component (`0.0` = fully transparent, `1.0` = opaque).
    ///
    /// Alpha is always linear (identical in sRGB and linear color spaces).
    #[inline]
    pub const fn alpha(self) -> f32 {
        self.a
    }

    /// Linear red component (`0.0`–`1.0`, or `> 1.0` for HDR).
    ///
    /// For human-facing sRGB values, use [`to_srgba`](Self::to_srgba) or
    /// [`to_rgba8`](Self::to_rgba8).
    #[inline]
    pub const fn linear_r(self) -> f32 {
        self.r
    }

    /// Linear green component (`0.0`–`1.0`, or `> 1.0` for HDR).
    ///
    /// For human-facing sRGB values, use [`to_srgba`](Self::to_srgba) or
    /// [`to_rgba8`](Self::to_rgba8).
    #[inline]
    pub const fn linear_g(self) -> f32 {
        self.g
    }

    /// Linear blue component (`0.0`–`1.0`, or `> 1.0` for HDR).
    ///
    /// For human-facing sRGB values, use [`to_srgba`](Self::to_srgba) or
    /// [`to_rgba8`](Self::to_rgba8).
    #[inline]
    pub const fn linear_b(self) -> f32 {
        self.b
    }

    /// Linear sRGB components and alpha `[r, g, b, a]`, suitable for GPU
    /// buffers, physical light math, and linear compositing.
    ///
    /// For human-facing sRGB values, use [`to_srgba`](Self::to_srgba) or
    /// [`to_rgba8`](Self::to_rgba8).
    #[inline]
    pub const fn to_linear_rgba(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// WCAG 2.1 relative luminance.
    ///
    /// Assumes RGB components are already in linear space (which `Color` guarantees).
    /// Returns a value in `[0.0, 1.0]` for standard colors.
    ///
    /// Uses `mul_add` for single-rounding precision.
    #[inline]
    pub fn luminance(self) -> f32 {
        (0.2126_f32).mul_add(self.r, (0.7152_f32).mul_add(self.g, 0.0722 * self.b))
    }

    // ── Encoders: sRGB ──────────────────────────────────────────────────

    /// The sRGB float components and alpha `[r, g, b, a]`: the inverse of
    /// [`srgba`](Self::srgba), for showing a colour where people read one (a
    /// hex field, a colour picker) or handing it to an sRGB API.
    ///
    /// Channels outside 0.0–1.0 (HDR, out-of-gamut mixes) are encoded on the
    /// same curve rather than clamped, so they round-trip through
    /// [`srgba`](Self::srgba).
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// let [r, g, b, a] = Color::srgba(0.5, 0.3, 0.8, 0.25).to_srgba();
    /// assert!((r - 0.5).abs() < 1e-5 && (g - 0.3).abs() < 1e-5 && (b - 0.8).abs() < 1e-5);
    /// assert_eq!(a, 0.25);
    /// ```
    #[inline]
    pub fn to_srgba(self) -> [f32; 4] {
        [
            linear_to_srgb_f32(self.r),
            linear_to_srgb_f32(self.g),
            linear_to_srgb_f32(self.b),
            self.a,
        ]
    }

    /// The sRGB bytes `[r, g, b, a]`: the inverse of [`rgba`](Self::rgba),
    /// each channel clamped to 0.0–1.0 and rounded to the nearest byte. A
    /// colour built from bytes gives them back.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// assert_eq!(Color::hex(0x0066FF).to_rgba8(), [0x00, 0x66, 0xFF, 0xFF]);
    /// ```
    #[inline]
    pub fn to_rgba8(self) -> [u8; 4] {
        self.to_srgba()
            .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    // ── Encoders: Display P3 ────────────────────────────────────────────

    /// Linear Display P3 components and alpha `[r, g, b, a]`.
    ///
    /// Exact `const` inverse of [`linear_display_p3`](Self::linear_display_p3).
    #[inline]
    pub const fn to_linear_display_p3(self) -> [f32; 4] {
        let [r, g, b] =
            crate::math::color_gamut::linear_srgb_to_linear_p3([self.r, self.g, self.b]);
        [r, g, b, self.a]
    }

    /// Display P3 float components (sRGB transfer function) and linear alpha
    /// `[r, g, b, a]`: the inverse of [`display_p3_alpha`](Self::display_p3_alpha).
    ///
    /// Channels outside `0.0..=1.0` (HDR or out-of-P3 values) are encoded on
    /// the same unclamped curve as [`to_srgba`](Self::to_srgba) so they
    /// round-trip cleanly.
    ///
    /// ```
    /// use lumina::Color;
    ///
    /// let [r, g, b, a] = Color::display_p3_alpha(1.0, 0.2, 0.1, 0.5).to_display_p3();
    /// assert!((r - 1.0).abs() < 1e-5 && (g - 0.2).abs() < 1e-5 && (b - 0.1).abs() < 1e-5);
    /// assert_eq!(a, 0.5);
    /// ```
    #[inline]
    pub fn to_display_p3(self) -> [f32; 4] {
        let [r, g, b, a] = self.to_linear_display_p3();
        [
            linear_to_srgb_f32(r),
            linear_to_srgb_f32(g),
            linear_to_srgb_f32(b),
            a,
        ]
    }

    /// Whether this color lies inside the standard SDR sRGB gamut (`[0, 1]^3`
    /// in linear sRGB, within a `1e-5` floating-point rounding tolerance).
    #[inline]
    pub fn is_in_srgb_gamut(self) -> bool {
        const EPS: f32 = 1e-5;
        let in_unit = |c: f32| (-EPS..=1.0 + EPS).contains(&c);
        in_unit(self.r) && in_unit(self.g) && in_unit(self.b)
    }

    /// Whether this color lies inside the SDR Display P3 gamut (`[0, 1]^3`
    /// in linear Display P3, within a `1e-5` floating-point rounding
    /// tolerance).
    #[inline]
    pub fn is_in_display_p3_gamut(self) -> bool {
        const EPS: f32 = 1e-5;
        let [r, g, b, _] = self.to_linear_display_p3();
        let in_unit = |c: f32| (-EPS..=1.0 + EPS).contains(&c);
        in_unit(r) && in_unit(g) && in_unit(b)
    }

    // ── Interpolation ───────────────────────────────────────────────────

    /// Linear interpolation between two colors.
    ///
    /// Interpolates between two colors in premultiplied-alpha space.
    ///
    /// Straight-alpha lerp produces wrong results when the two colors
    /// differ in alpha — the RGB channels bleed through at intermediate
    /// values (e.g. transparent-black → semi-transparent-white flashes
    /// visible gray). Premultiplied interpolation weights RGB by alpha,
    /// so invisible colors contribute no visible color to the mix.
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
    /// assert!((purple.linear_r() - 0.5).abs() < 0.001);
    /// assert!((purple.linear_b() - 0.5).abs() < 0.001);
    /// ```
    #[inline]
    pub fn lerp(self, other: Color, t: f32) -> Color {
        // Convert to premultiplied alpha
        let (pr0, pg0, pb0) = (self.r * self.a, self.g * self.a, self.b * self.a);
        let (pr1, pg1, pb1) = (other.r * other.a, other.g * other.a, other.b * other.a);

        // Lerp in premultiplied space
        let a = self.a + (other.a - self.a) * t;
        let pr = pr0 + (pr1 - pr0) * t;
        let pg = pg0 + (pg1 - pg0) * t;
        let pb = pb0 + (pb1 - pb0) * t;

        // Convert back to straight alpha
        if a > 1e-6 {
            let inv_a = 1.0 / a;
            Color {
                r: pr * inv_a,
                g: pg * inv_a,
                b: pb * inv_a,
                a,
            }
        } else {
            Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }
        }
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::BLACK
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

    /// Reference implementation for verifying conversions.
    fn srgb_to_linear_ref(srgb: f32) -> f32 {
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    }

    #[test]
    fn every_byte_round_trips() {
        for v in 0..=255u8 {
            let w = 255 - v;
            assert_eq!(Color::rgba(v, w, v / 2, w).to_rgba8(), [v, w, v / 2, w]);
        }
    }

    #[test]
    fn to_srgba_inverts_srgba_past_both_ends() {
        for s in [-0.2, 0.0, 0.02, 0.04045, 0.3, 0.5, 1.0, 1.5] {
            let [r, g, b, a] = Color::srgba(s, s, s, 0.4).to_srgba();
            for c in [r, g, b] {
                assert!((c - s).abs() < 1e-5, "{s} came back as {c}");
            }
            assert_eq!(a, 0.4);
        }
    }

    #[test]
    fn to_rgba8_clamps_and_rounds() {
        let mut previous = 0;
        for i in 0..=1000 {
            let [byte, ..] = Color::linear(i as f32 / 1000.0, 0.0, 0.0, 1.0).to_rgba8();
            assert!(
                byte >= previous,
                "linear {i}/1000 encodes below its predecessor"
            );
            previous = byte;
        }
        // Either side of the mid-grey rounding boundary (linear 0.214 is sRGB 0.5).
        assert_eq!(
            Color::linear(0.2122, 0.2158, 0.0, 1.0).to_rgba8(),
            [127, 128, 0, 255]
        );
        assert_eq!(
            Color::linear(2.0, -0.5, srgb_u8_to_linear(100), 1.5).to_rgba8(),
            [255, 0, 100, 255],
            "out-of-range channels clamp"
        );
    }

    #[test]
    fn lut_matches_runtime_conversion() {
        for i in 0..=255u8 {
            let lut_value = srgb_u8_to_linear(i);
            let runtime_value = srgb_to_linear_ref(i as f32 / 255.0);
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

    // ── hex ─────────────────────────────────────────────────────────────

    #[test]
    fn hex_converts_srgb_to_linear() {
        const RED: Color = Color::hex(0xFF0000);
        assert!((RED.r - 1.0).abs() < 1e-6);
        assert!(RED.g.abs() < 1e-6);
        assert!(RED.b.abs() < 1e-6);
        assert!((RED.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn hex_with_alpha() {
        const TINT: Color = Color::hex(0x007AFF).with_alpha(0.5);
        assert!((TINT.a - 0.5).abs() < 1e-6);
    }

    // ── rgb / rgba ──────────────────────────────────────────────────────

    #[test]
    fn rgb_converts_srgb_to_linear() {
        let c = Color::rgb(128, 128, 128);
        let expected = srgb_u8_to_linear(128);
        assert!((c.r - expected).abs() < 1e-6);
        assert!((c.g - expected).abs() < 1e-6);
        assert!((c.b - expected).abs() < 1e-6);
        assert!((c.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn rgba_converts_srgb_to_linear() {
        const WHITE: Color = Color::rgba(255, 255, 255, 255);
        assert!((WHITE.r - 1.0).abs() < 1e-6);
        assert!((WHITE.a - 1.0).abs() < 1e-6);

        const HALF_ALPHA: Color = Color::rgba(255, 255, 255, 128);
        assert!((HALF_ALPHA.a - 128.0 / 255.0).abs() < 1e-6);
    }

    // ── srgb / srgba ────────────────────────────────────────────────────

    #[test]
    fn srgb_converts_to_linear() {
        let c = Color::srgb(0.5, 0.5, 0.5);
        let expected = srgb_f32_to_linear(0.5);
        assert!((c.r - expected).abs() < 1e-6);
        assert!((c.g - expected).abs() < 1e-6);
        assert!((c.b - expected).abs() < 1e-6);
        assert!((c.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn srgba_converts_rgb_but_not_alpha() {
        let c = Color::srgba(0.5, 0.5, 0.5, 0.7);
        let expected = srgb_f32_to_linear(0.5);
        assert!((c.r - expected).abs() < 1e-6);
        assert!((c.a - 0.7).abs() < 1e-6); // alpha stays linear
    }

    #[test]
    fn srgb_boundary_values_match_linear() {
        let black = Color::srgb(0.0, 0.0, 0.0);
        assert_eq!(black.r, 0.0);

        let white = Color::srgb(1.0, 1.0, 1.0);
        assert!((white.r - 1.0).abs() < 1e-6);
    }

    #[test]
    fn srgb_f32_matches_u8_lut() {
        for i in 0..=255u8 {
            let from_f32 = srgb_f32_to_linear(i as f32 / 255.0);
            let from_lut = srgb_u8_to_linear(i);
            assert!(
                (from_f32 - from_lut).abs() < 1e-5,
                "Mismatch at {i}: f32={from_f32}, LUT={from_lut}"
            );
        }
    }

    // ── linear / linear_rgb ─────────────────────────────────────────────

    #[test]
    fn linear_is_identity() {
        let c = Color::linear(0.5, 0.3, 0.1, 0.7);
        assert!((c.r - 0.5).abs() < 1e-6);
        assert!((c.g - 0.3).abs() < 1e-6);
        assert!((c.b - 0.1).abs() < 1e-6);
        assert!((c.a - 0.7).abs() < 1e-6);
    }

    #[test]
    fn linear_rgb_is_identity() {
        let c = Color::linear_rgb(0.5, 0.3, 0.1);
        assert!((c.r - 0.5).abs() < 1e-6);
        assert!((c.g - 0.3).abs() < 1e-6);
        assert!((c.b - 0.1).abs() < 1e-6);
        assert!((c.a - 1.0).abs() < 1e-6);
    }

    // ── from_linear_array ───────────────────────────────────────────────

    #[test]
    fn from_linear_array_is_identity() {
        let c = Color::from_linear_array([0.2, 0.4, 0.6, 0.8]);
        assert!((c.r - 0.2).abs() < 1e-6);
        assert!((c.g - 0.4).abs() < 1e-6);
        assert!((c.b - 0.6).abs() < 1e-6);
        assert!((c.a - 0.8).abs() < 1e-6);
    }

    // ── Cross-constructor consistency ───────────────────────────────────

    #[test]
    fn hex_matches_rgba() {
        let hex = Color::hex(0x6E6E73);
        let u8s = Color::rgba(0x6E, 0x6E, 0x73, 255);
        assert!((hex.r - u8s.r).abs() < 1e-6);
        assert!((hex.g - u8s.g).abs() < 1e-6);
        assert!((hex.b - u8s.b).abs() < 1e-6);
    }

    #[test]
    fn named_constants_are_correct() {
        assert_eq!(Color::BLACK, Color::linear(0.0, 0.0, 0.0, 1.0));
        assert_eq!(Color::WHITE, Color::linear(1.0, 1.0, 1.0, 1.0));
        assert_eq!(Color::RED, Color::linear(1.0, 0.0, 0.0, 1.0));
        assert_eq!(Color::GREEN, Color::linear(0.0, 1.0, 0.0, 1.0));
        assert_eq!(Color::BLUE, Color::linear(0.0, 0.0, 1.0, 1.0));
        assert_eq!(Color::TRANSPARENT, Color::linear(0.0, 0.0, 0.0, 0.0));
    }

    // ── luminance ────────────────────────────────────────────────────────

    #[test]
    fn luminance_black_is_zero() {
        assert_eq!(Color::BLACK.luminance(), 0.0);
    }

    #[test]
    fn luminance_white_is_one() {
        assert!((Color::WHITE.luminance() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn luminance_green_dominates() {
        // Green has the highest coefficient (0.7152)
        assert!(Color::GREEN.luminance() > Color::RED.luminance());
        assert!(Color::GREEN.luminance() > Color::BLUE.luminance());
    }

    #[test]
    fn luminance_coefficients_correct() {
        // Pure channels should return their individual coefficients
        assert!((Color::RED.luminance() - 0.2126).abs() < 1e-6);
        assert!((Color::GREEN.luminance() - 0.7152).abs() < 1e-6);
        assert!((Color::BLUE.luminance() - 0.0722).abs() < 1e-6);
    }

    // ── lerp (premultiplied alpha) ──────────────────────────────────────

    #[test]
    fn lerp_opaque_colors_interpolates_rgb() {
        let r = Color::RED.lerp(Color::BLUE, 0.5);
        assert!((r.r - 0.5).abs() < 1e-6);
        assert!(r.g.abs() < 1e-6);
        assert!((r.b - 0.5).abs() < 1e-6);
        assert!((r.a - 1.0).abs() < 1e-6);
    }

    #[test]
    fn lerp_endpoints() {
        let a = Color::srgb(0.2, 0.4, 0.8);
        let b = Color::srgb(0.9, 0.1, 0.3);

        let at_zero = a.lerp(b, 0.0);
        assert!((at_zero.r - a.r).abs() < 1e-6);
        assert!((at_zero.g - a.g).abs() < 1e-6);
        assert!((at_zero.b - a.b).abs() < 1e-6);

        let at_one = a.lerp(b, 1.0);
        assert!((at_one.r - b.r).abs() < 1e-6);
        assert!((at_one.g - b.g).abs() < 1e-6);
        assert!((at_one.b - b.b).abs() < 1e-6);
    }

    #[test]
    fn lerp_transparent_to_semitransparent_no_rgb_bleed() {
        // This is the exact case that breaks with straight-alpha lerp:
        // TRANSPARENT is (0,0,0,0), white overlay is (1,1,1,0.06).
        // Straight lerp at t=0.5 gives (0.5, 0.5, 0.5, 0.03) — visible gray.
        // Premultiplied lerp should keep the result white-tinted, not gray.
        let transparent = Color::TRANSPARENT;
        let white_overlay = Color::linear(1.0, 1.0, 1.0, 0.06);

        let mid = transparent.lerp(white_overlay, 0.5);

        // Alpha should be halfway: 0.03
        assert!((mid.a - 0.03).abs() < 1e-6);

        // RGB should be white (1,1,1), NOT gray — the transparent endpoint
        // has no visible color, so it shouldn't pull RGB toward black.
        assert!(
            mid.r > 0.99,
            "Expected white (r≈1.0), got r={} — RGB bled through transparent black",
            mid.r
        );
        assert!(
            mid.g > 0.99,
            "Expected white (g≈1.0), got g={} — RGB bled through transparent black",
            mid.g
        );
        assert!(
            mid.b > 0.99,
            "Expected white (b≈1.0), got b={} — RGB bled through transparent black",
            mid.b
        );
    }

    #[test]
    fn lerp_transparent_to_semitransparent_black_overlay() {
        // Light-theme case: transparent → black with low alpha.
        let transparent = Color::TRANSPARENT;
        let black_overlay = Color::linear(0.0, 0.0, 0.0, 0.04);

        let mid = transparent.lerp(black_overlay, 0.5);

        assert!((mid.a - 0.02).abs() < 1e-6);
        // Both endpoints have black RGB in premultiplied space (0*0=0, 0*0.04≈0),
        // so result should be black.
        assert!(mid.r < 0.01);
        assert!(mid.g < 0.01);
        assert!(mid.b < 0.01);
    }

    #[test]
    fn lerp_between_two_transparent_colors() {
        // Fully transparent to fully transparent should stay transparent.
        let a = Color::TRANSPARENT;
        let b = Color::linear(1.0, 0.0, 0.0, 0.0); // transparent red

        let mid = a.lerp(b, 0.5);
        assert!(mid.a < 1e-6);
    }

    #[test]
    fn lerp_semitransparent_to_opaque() {
        // A semi-transparent red fading to opaque blue.
        let a = Color::linear(1.0, 0.0, 0.0, 0.5);
        let b = Color::BLUE; // (0, 0, 1, 1)

        let mid = a.lerp(b, 0.5);

        // Alpha: lerp(0.5, 1.0, 0.5) = 0.75
        assert!((mid.a - 0.75).abs() < 1e-6);

        // Premultiplied: a_pm = (0.5, 0, 0), b_pm = (0, 0, 1)
        // mid_pm = (0.25, 0, 0.5), divide by a=0.75 → (0.333, 0, 0.667)
        assert!((mid.r - 1.0 / 3.0).abs() < 1e-4);
        assert!(mid.g.abs() < 1e-6);
        assert!((mid.b - 2.0 / 3.0).abs() < 1e-4);
    }

    #[test]
    fn darken_and_lighten_scale_linear_channels_and_preserve_alpha() {
        let dark_bg = Color::hex(0x0E0E13);
        let darkened = dark_bg.darken(0.35);
        assert!((darkened.r - dark_bg.r * 0.65).abs() < 1e-6);
        assert!((darkened.g - dark_bg.g * 0.65).abs() < 1e-6);
        assert!((darkened.b - dark_bg.b * 0.65).abs() < 1e-6);
        assert_eq!(darkened.a, 1.0);
        // Must not crush dark sRGB colors to #010101 via double-gamma decode.
        let [r8, g8, b8, _] = darkened.to_rgba8();
        assert!(
            r8 >= 8 && g8 >= 8 && b8 >= 11,
            "darkened #0E0E13 should stay near #09090D, got ({r8}, {g8}, {b8})"
        );

        let translucent = Color::srgba(0.4, 0.6, 0.8, 0.35);
        assert_eq!(translucent.darken(0.5).a, 0.35);
        assert_eq!(translucent.lighten(0.5).a, 0.35);
        assert_eq!(translucent.darken(0.0), translucent);
        assert_eq!(translucent.lighten(0.0), translucent);
        assert_eq!(translucent.darken(1.5), Color::BLACK.with_alpha(0.35));
        assert_eq!(translucent.lighten(1.5), Color::WHITE.with_alpha(0.35));

        // HDR channel stays >= its value under lighten.
        let hdr = Color::linear(2.0, 0.5, 0.25, 1.0);
        let lit = hdr.lighten(0.5);
        assert_eq!(lit.r, 2.0);
        assert!((lit.g - 0.75).abs() < 1e-6);
        assert!((lit.b - 0.625).abs() < 1e-6);
    }

    // ── Display P3 ──────────────────────────────────────────────────────

    #[test]
    fn display_p3_round_trips_and_preserves_alpha() {
        let cases = [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.95, 0.25, 0.1, 0.6],
            [0.15, 0.85, 0.65, 0.25],
        ];
        for [r, g, b, a] in cases {
            let color = Color::display_p3_alpha(r, g, b, a);
            let out = color.to_display_p3();
            assert!((out[0] - r).abs() < 1e-5, "r: {r} -> {}", out[0]);
            assert!((out[1] - g).abs() < 1e-5, "g: {g} -> {}", out[1]);
            assert!((out[2] - b).abs() < 1e-5, "b: {b} -> {}", out[2]);
            assert_eq!(out[3], a);
        }
    }

    #[test]
    fn linear_display_p3_is_const_and_inverts() {
        const P3_RED: Color = Color::linear_display_p3(1.0, 0.0, 0.0, 0.75);
        let [r, g, b, a] = P3_RED.to_linear_display_p3();
        assert!((r - 1.0).abs() < 1e-5);
        assert!(g.abs() < 1e-5);
        assert!(b.abs() < 1e-5);
        assert_eq!(a, 0.75);
        assert!(!P3_RED.is_in_srgb_gamut());
        assert!(P3_RED.is_in_display_p3_gamut());
    }

    #[test]
    fn display_p3_gamut_predicates_classify_srgb_p3_and_hdr() {
        // sRGB colors are inside both sRGB and Display P3.
        for c in [
            Color::BLACK,
            Color::WHITE,
            Color::RED,
            Color::GREEN,
            Color::BLUE,
            Color::hex(0x007AFF),
        ] {
            assert!(c.is_in_srgb_gamut(), "{c:?} should be in sRGB");
            assert!(c.is_in_display_p3_gamut(), "{c:?} should be in Display P3");
        }
        // Pure Display P3 primaries sit outside sRGB but inside Display P3.
        for c in [
            Color::display_p3(1.0, 0.0, 0.0),
            Color::display_p3(0.0, 1.0, 0.0),
            Color::display_p3(0.0, 0.0, 1.0),
        ] {
            assert!(!c.is_in_srgb_gamut(), "{c:?} should be outside sRGB");
            assert!(c.is_in_display_p3_gamut(), "{c:?} should be in Display P3");
        }
        // Bright HDR color sits outside both SDR gamuts.
        let hdr = Color::linear(2.0, 2.0, 2.0, 1.0);
        assert!(!hdr.is_in_srgb_gamut());
        assert!(!hdr.is_in_display_p3_gamut());
    }

    #[test]
    fn color_gamut_default_and_wide_classification() {
        assert_eq!(ColorGamut::default(), ColorGamut::Srgb);
        assert!(!ColorGamut::Srgb.is_wide());
        assert!(ColorGamut::DisplayP3.is_wide());
    }
}
