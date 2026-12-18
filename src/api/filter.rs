//! Post-processing colour filters — the CSS `filter` colour-operation family.
//!
//! A [`Filter`] is one CSS-style colour operation (`brightness`, `contrast`,
//! `saturate`, `grayscale`, `sepia`, `hue-rotate`, `invert`) or an explicit
//! [`ColorMatrix`]. Every one of these is a per-pixel **affine** transform of the
//! `[R, G, B, A]` vector, so an entire chain of them folds into a single 4×4
//! matrix + bias and runs in **one** GPU pass — that is what
//! [`FilterChain::to_color_matrix`] computes.
//!
//! Spatial filters — [`Filter::Blur`], [`Filter::ProgressiveBlur`], and
//! [`Filter::DropShadow`] — live in this enum but are *markers*: they sample
//! neighbouring pixels and need their own render-to-texture passes, so they have
//! no colour-matrix form.
//! [`FilterChain::segments`] splits a mixed chain into folded colour runs (one
//! matrix pass each) and individual spatial passes; the layer-filter pipeline
//! (Phase B) executes them. This module owns the colour-matrix maths and the
//! segmentation — the spatial GPU passes live in the pipeline.
//!
//! # Order
//!
//! Filters apply left-to-right, exactly like CSS. `filter: brightness(2)
//! invert(1)` brightens *then* inverts; [`Filter::then`] and
//! [`FilterChain::to_color_matrix`] compose in that order.
//!
//! # Colour space and clamping
//!
//! Per the CSS Filter Effects spec the operations are defined in linearRGB.
//! Lumina already renders in linear light, so the matrix is applied there
//! directly. The GPU pass clamps the final result to `[0, 1]`; intermediate
//! values are intentionally left **unclamped** by [`ColorMatrix::apply`] so that
//! a folded chain matches sequential per-filter application.
//!
//! The luminance basis for `saturate`/`grayscale`/`hue-rotate` is the Rec.601
//! `(0.213, 0.715, 0.072)` weighting — the constants used by the SVG
//! `feColorMatrix` `saturate`/`hueRotate` primitives — applied consistently so
//! `grayscale(a) == saturate(1 - a)` holds exactly.

use std::hash::{Hash, Hasher};

use crate::api::Color;

/// A single post-processing colour filter.
///
/// Each variant is one CSS `filter` colour operation. Combine them with
/// [`Filter::then`] into a [`FilterChain`], which folds the whole list into one
/// [`ColorMatrix`] for a single-pass GPU apply.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Filter {
    /// Brightness. `1.0` unchanged, `0.0` black, `2.0` double. CSS `brightness()`.
    Brightness(f32),
    /// Contrast about mid-grey. `1.0` unchanged, `0.0` flat grey. CSS `contrast()`.
    Contrast(f32),
    /// Saturation. `1.0` unchanged, `0.0` greyscale, `>1` vivid. CSS `saturate()`.
    Saturate(f32),
    /// Greyscale amount. `0.0` original, `1.0` fully grey. CSS `grayscale()`.
    Grayscale(f32),
    /// Sepia amount. `0.0` original, `1.0` full sepia. CSS `sepia()`.
    Sepia(f32),
    /// Hue rotation, in degrees. CSS `hue-rotate()`.
    HueRotate(f32),
    /// Inversion amount. `0.0` original, `1.0` fully inverted. CSS `invert()`.
    Invert(f32),
    /// An explicit colour matrix, for effects the named operations don't cover.
    ColorMatrix(ColorMatrix),
    /// Gaussian blur of the element's own content. The value is the CSS
    /// `filter: blur(r)` radius in px, which **is** the Gaussian σ (per the CSS
    /// Filter Effects spec). Spatial — needs its own render pass, has no
    /// colour-matrix form; executed by the layer-filter pipeline (Phase B).
    Blur(f32),
    /// Drop shadow of the element's content alpha: blur the alpha, offset it,
    /// tint with `color`, composite under the content. `blur` is the CSS blur
    /// radius (σ = blur/2, the box-shadow convention `drop-shadow` inherits).
    /// Spatial (Phase C).
    DropShadow {
        /// Shadow offset `[x, y]` in px.
        offset: [f32; 2],
        /// CSS blur radius in px (σ = blur/2).
        blur: f32,
        /// Shadow tint.
        color: Color,
    },
    /// Blur whose radius varies across the element: sharp where the
    /// [`BlurRamp`] reads 0, a Gaussian-equivalent σ of `sigma` px where it
    /// reads 1, continuous in between. Enables a progressive blur scrim under a
    /// toolbar, or the fold-transition blur that softens toward a moving line.
    /// Spatial; runs as a mip pyramid over the layer plus a per-pixel
    /// level-of-detail resolve, so its cost does not depend on `sigma`.
    ProgressiveBlur {
        /// Gaussian-equivalent σ in px at ramp value 1 (clamped to
        /// [`MAX_PROGRESSIVE_SIGMA`] by [`Filter::progressive_blur`]).
        sigma: f32,
        /// Where across the element the blur ramps from sharp to soft.
        ramp: BlurRamp,
    },
}

/// Upper bound on [`Filter::ProgressiveBlur`]'s `sigma`, in logical px. Level 7
/// of the eight-level pyramid reaches roughly this radius at scale 1; larger
/// values would clamp to the top level and stop growing.
pub const MAX_PROGRESSIVE_SIGMA: f32 = 64.0;

/// Where across an element a [`Filter::ProgressiveBlur`] ramps from sharp (0)
/// to its full `sigma` (1).
///
/// Coordinates are fractions of the element's layout box — `[0, 0]` is the
/// top-left corner, `[1, 1]` the bottom-right — so a ramp authored once reads
/// the same on every size. The spatial-padding halo around the box extrapolates
/// the ramp and clamps it, so blur that spills past the edge keeps the edge's
/// value.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum BlurRamp {
    /// Ramp value = the pixel's projection onto the `from → to` segment,
    /// clamped to `[0, 1]`: 0 at `from` and everything behind it, 1 at `to` and
    /// everything beyond.
    Linear {
        /// The sharp end.
        from: [f32; 2],
        /// The fully blurred end.
        to: [f32; 2],
    },
    /// Ramp value = `(distance from center − inner) / (outer − inner)`,
    /// clamped — sharp inside `inner`, fully blurred outside `outer`. Radii are
    /// fractions of the element's longer side, so rings are circles.
    Radial {
        /// Ring centre, as a fraction of the element box.
        center: [f32; 2],
        /// Radius inside which the content is sharp.
        inner: f32,
        /// Radius beyond which the blur is at its full `sigma`.
        outer: f32,
    },
}

impl BlurRamp {
    /// Sharp along the bottom edge, fully blurred along the top — the ramp for
    /// content under a toolbar at the top of a surface.
    pub const fn vertical() -> Self {
        BlurRamp::Linear {
            from: [0.5, 1.0],
            to: [0.5, 0.0],
        }
    }

    /// Sharp along the left edge, fully blurred along the right.
    pub const fn horizontal() -> Self {
        BlurRamp::Linear {
            from: [0.0, 0.5],
            to: [1.0, 0.5],
        }
    }

    /// A linear ramp from the sharp point `from` to the blurred point `to`.
    pub const fn linear(from: [f32; 2], to: [f32; 2]) -> Self {
        BlurRamp::Linear { from, to }
    }

    /// A radial ramp: sharp within `inner` of `center`, blurred beyond `outer`.
    pub const fn radial(center: [f32; 2], inner: f32, outer: f32) -> Self {
        BlurRamp::Radial {
            center,
            inner,
            outer,
        }
    }

    /// Folds the ramp's shape and parameters into `hasher` (floats by bit
    /// pattern), for the same cache-identity purpose as [`Filter::hash_params`].
    pub fn hash_params(&self, hasher: &mut impl Hasher) {
        std::mem::discriminant(self).hash(hasher);
        match self {
            BlurRamp::Linear { from, to } => {
                for v in from.iter().chain(to) {
                    v.to_bits().hash(hasher);
                }
            }
            BlurRamp::Radial {
                center,
                inner,
                outer,
            } => {
                for v in center {
                    v.to_bits().hash(hasher);
                }
                inner.to_bits().hash(hasher);
                outer.to_bits().hash(hasher);
            }
        }
    }

    /// Interpolates two ramps of the same shape field-wise; ramps of different
    /// shapes have no in-between and snap at the midpoint.
    pub(crate) fn lerp(a: &Self, b: &Self, t: f32) -> Self {
        fn mix(a: f32, b: f32, t: f32) -> f32 {
            a + (b - a) * t
        }
        fn mix2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
            [mix(a[0], b[0], t), mix(a[1], b[1], t)]
        }
        match (a, b) {
            (BlurRamp::Linear { from: f0, to: t0 }, BlurRamp::Linear { from: f1, to: t1 }) => {
                BlurRamp::Linear {
                    from: mix2(*f0, *f1, t),
                    to: mix2(*t0, *t1, t),
                }
            }
            (
                BlurRamp::Radial {
                    center: c0,
                    inner: i0,
                    outer: o0,
                },
                BlurRamp::Radial {
                    center: c1,
                    inner: i1,
                    outer: o1,
                },
            ) => BlurRamp::Radial {
                center: mix2(*c0, *c1, t),
                inner: mix(*i0, *i1, t),
                outer: mix(*o0, *o1, t),
            },
            _ => {
                if t < 0.5 {
                    *a
                } else {
                    *b
                }
            }
        }
    }
}

impl Filter {
    /// A [`ProgressiveBlur`](Filter::ProgressiveBlur) reaching `sigma` px at the
    /// ramp's blurred end, with `sigma` clamped to `[0, MAX_PROGRESSIVE_SIGMA]`.
    pub fn progressive_blur(sigma: f32, ramp: BlurRamp) -> Self {
        Filter::ProgressiveBlur {
            sigma: sigma.clamp(0.0, MAX_PROGRESSIVE_SIGMA),
            ramp,
        }
    }

    /// The [`ColorMatrix`] this filter represents, or `None` for a spatial op
    /// ([`Blur`](Filter::Blur), [`ProgressiveBlur`](Filter::ProgressiveBlur),
    /// [`DropShadow`](Filter::DropShadow)), which has no colour-matrix form.
    pub fn as_color_matrix(self) -> Option<ColorMatrix> {
        Some(match self {
            Filter::Brightness(v) => ColorMatrix::brightness(v),
            Filter::Contrast(v) => ColorMatrix::contrast(v),
            Filter::Saturate(v) => ColorMatrix::saturate(v),
            Filter::Grayscale(v) => ColorMatrix::grayscale(v),
            Filter::Sepia(v) => ColorMatrix::sepia(v),
            Filter::HueRotate(deg) => ColorMatrix::hue_rotate(deg),
            Filter::Invert(v) => ColorMatrix::invert(v),
            Filter::ColorMatrix(m) => m,
            Filter::Blur(_) | Filter::ProgressiveBlur { .. } | Filter::DropShadow { .. } => {
                return None;
            }
        })
    }

    /// Whether this is a spatial op (needs its own render pass) — a
    /// [`Blur`](Filter::Blur), [`ProgressiveBlur`](Filter::ProgressiveBlur), or
    /// [`DropShadow`](Filter::DropShadow).
    pub fn is_spatial(self) -> bool {
        matches!(
            self,
            Filter::Blur(_) | Filter::ProgressiveBlur { .. } | Filter::DropShadow { .. }
        )
    }

    /// Gaussian σ in px for a spatial op, or `None` for a colour op. The CSS σ
    /// convention, stated once: `blur(r)` → σ = r (the `filter: blur` radius is
    /// the std-dev); `drop-shadow` `blur` → σ = blur/2 (the box-shadow blur
    /// convention `drop-shadow` inherits). A progressive blur reports its
    /// full-ramp σ.
    pub fn sigma(self) -> Option<f32> {
        match self {
            Filter::Blur(r) => Some(r),
            Filter::ProgressiveBlur { sigma, .. } => Some(sigma),
            Filter::DropShadow { blur, .. } => Some(blur / 2.0),
            Filter::Brightness(_)
            | Filter::Contrast(_)
            | Filter::Saturate(_)
            | Filter::Grayscale(_)
            | Filter::Sepia(_)
            | Filter::HueRotate(_)
            | Filter::Invert(_)
            | Filter::ColorMatrix(_) => None,
        }
    }

    /// Folds this filter's parameters into `hasher` (floats by bit pattern).
    ///
    /// `Filter` can't derive [`Hash`] because it carries `f32`s, but cache
    /// invalidation needs a stable structural hash (e.g. an animating `blur` on an
    /// ancestor must invalidate a descendant's cached layer tag). The match is
    /// exhaustive, so a new variant forces an update here rather than silently
    /// hashing to a stale value.
    pub fn hash_params(&self, hasher: &mut impl Hasher) {
        std::mem::discriminant(self).hash(hasher);
        match self {
            Filter::Brightness(v)
            | Filter::Contrast(v)
            | Filter::Saturate(v)
            | Filter::Grayscale(v)
            | Filter::Sepia(v)
            | Filter::HueRotate(v)
            | Filter::Invert(v)
            | Filter::Blur(v) => v.to_bits().hash(hasher),
            Filter::ColorMatrix(m) => {
                for row in &m.matrix {
                    for c in row {
                        c.to_bits().hash(hasher);
                    }
                }
                for o in &m.offset {
                    o.to_bits().hash(hasher);
                }
            }
            Filter::DropShadow {
                offset,
                blur,
                color,
            } => {
                for o in offset {
                    o.to_bits().hash(hasher);
                }
                blur.to_bits().hash(hasher);
                for c in [color.r, color.g, color.b, color.a] {
                    c.to_bits().hash(hasher);
                }
            }
            Filter::ProgressiveBlur { sigma, ramp } => {
                sigma.to_bits().hash(hasher);
                ramp.hash_params(hasher);
            }
        }
    }

    /// Begin a chain: apply `self`, then `next`.
    pub fn then(self, next: Filter) -> FilterChain {
        FilterChain::new(self).then(next)
    }

    /// Greyed-and-dimmed look for disabled UI: `grayscale(0.8) brightness(0.7)`.
    pub fn disabled() -> FilterChain {
        Filter::Grayscale(0.8).then(Filter::Brightness(0.7))
    }

    /// Warm, slightly-crushed cinematic grade.
    pub fn cinematic() -> FilterChain {
        Filter::Contrast(1.15)
            .then(Filter::Saturate(1.2))
            .then(Filter::Sepia(0.1))
    }

    /// Accessibility high-contrast boost.
    pub fn high_contrast() -> FilterChain {
        Filter::Contrast(1.5).then(Filter::Saturate(1.3))
    }
}

/// An ordered list of [`Filter`]s, applied left-to-right (CSS order).
///
/// Construct it with [`Filter::then`], [`FilterChain::new`], or
/// `From<Filter>` / `From<Vec<Filter>>`. The whole chain folds into one
/// [`ColorMatrix`] via [`FilterChain::to_color_matrix`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilterChain {
    filters: Vec<Filter>,
    /// Color space every op in the chain runs in — the analogue of SVG
    /// `color-interpolation-filters: linearRGB | sRGB`. `Linear` (the
    /// default, matching the SVG spec default) averages light; `Srgb`
    /// convolves gamma-encoded values for browser-parity output. Colour is
    /// encoded before alpha premultiplies it, as a browser's layer holds it,
    /// so a layer of one colour filters the same in either space: the two
    /// differ only where colours meet.
    pub filter_space: crate::backend::BlendSpace,
}

impl FilterChain {
    /// A chain with a single filter.
    pub fn new(first: Filter) -> Self {
        Self {
            filters: vec![first],
            filter_space: crate::backend::BlendSpace::Linear,
        }
    }

    /// An empty chain — a no-op that folds to [`ColorMatrix::identity`].
    pub const fn empty() -> Self {
        Self {
            filters: Vec::new(),
            filter_space: crate::backend::BlendSpace::Linear,
        }
    }

    /// Append `next`, applied after everything already in the chain.
    #[must_use]
    pub fn then(mut self, next: Filter) -> Self {
        self.filters.push(next);
        self
    }

    /// Sets the color space the whole chain runs in (SVG
    /// `color-interpolation-filters`). See the field docs on
    /// [`filter_space`](Self::filter_space).
    #[must_use]
    pub fn filter_space(mut self, space: crate::backend::BlendSpace) -> Self {
        self.filter_space = space;
        self
    }

    /// The filters, in apply order.
    pub fn filters(&self) -> &[Filter] {
        &self.filters
    }

    /// True when the chain holds no filters.
    pub fn is_empty(&self) -> bool {
        self.filters.is_empty()
    }

    /// Fold the chain's **colour** operations into one [`ColorMatrix`].
    ///
    /// Composes left-to-right (the first filter is applied first). Spatial ops
    /// ([`Filter::Blur`], [`Filter::DropShadow`]) have no colour-matrix form and
    /// are skipped, so this is the chain's net colour grade — exact for an
    /// all-colour chain (the whole-frame output filter); for a chain that also
    /// contains spatial ops use [`segments`](Self::segments) to apply it
    /// faithfully. An empty (or all-spatial) chain folds to
    /// [`ColorMatrix::identity`].
    pub fn to_color_matrix(&self) -> ColorMatrix {
        self.filters.iter().fold(ColorMatrix::identity(), |acc, f| {
            match f.as_color_matrix() {
                Some(m) => acc.then(&m),
                None => acc,
            }
        })
    }

    /// Whether the chain contains a spatial op ([`Filter::Blur`],
    /// [`Filter::ProgressiveBlur`], [`Filter::DropShadow`]).
    pub fn has_spatial(&self) -> bool {
        self.filters.iter().any(|f| f.is_spatial())
    }

    /// Whether the chain contains a [`Filter::ProgressiveBlur`], whose resolve
    /// samples a mip pyramid — the layer's scratch targets must then carry mip
    /// levels.
    pub fn needs_pyramid(&self) -> bool {
        self.filters
            .iter()
            .any(|f| matches!(f, Filter::ProgressiveBlur { .. }))
    }

    /// Split the chain into executable [`FilterSegment`]s: maximal runs of
    /// consecutive colour ops fold into one [`FilterSegment::Color`] matrix, and
    /// each spatial op becomes its own segment, in order. This is what the
    /// layer-filter executor walks — one GPU pass per segment.
    pub fn segments(&self) -> Vec<FilterSegment> {
        let mut out: Vec<FilterSegment> = Vec::new();
        let mut run: Option<ColorMatrix> = None;
        for &f in &self.filters {
            let spatial = match f {
                Filter::Blur(sigma) => FilterSegment::Blur(sigma),
                Filter::ProgressiveBlur { sigma, ramp } => {
                    FilterSegment::ProgressiveBlur { sigma, ramp }
                }
                Filter::DropShadow {
                    offset,
                    blur,
                    color,
                } => FilterSegment::DropShadow {
                    offset,
                    blur,
                    color,
                },
                Filter::Brightness(_)
                | Filter::Contrast(_)
                | Filter::Saturate(_)
                | Filter::Grayscale(_)
                | Filter::Sepia(_)
                | Filter::HueRotate(_)
                | Filter::Invert(_)
                | Filter::ColorMatrix(_) => {
                    if let Some(m) = f.as_color_matrix() {
                        run = Some(run.map_or(m, |acc| acc.then(&m)));
                    }
                    continue;
                }
            };
            // Spatial op: flush the colour run, then emit this op's segment.
            if let Some(acc) = run.take() {
                out.push(FilterSegment::Color(acc));
            }
            out.push(spatial);
        }
        if let Some(acc) = run.take() {
            out.push(FilterSegment::Color(acc));
        }
        out
    }

    /// Per-side padding `[left, top, right, bottom]` (px) the chain's spatial ops
    /// add around the content box, so a layer RTT reserves halo room and nothing
    /// is clipped by its own edge. Colour ops add none; spatial ops compound in
    /// order — a blur grows every side by 3σ, and a drop-shadow grows every side
    /// by 3σ plus its offset on the side the shadow moves toward. The blurred
    /// coverage the shadow samples is computed in the same RTT, so even the side
    /// the shadow moves *away* from needs the full 3σ of blur working room —
    /// padding it by only `3σ − offset` truncates the shadow's near-edge soft
    /// ramp into a hard cut (visible wherever the content above it is
    /// translucent). The pixel allocator rounds up and adds a small
    /// bilinear-sampling guard on top (see the GPU `ExpandedRect`).
    pub fn spatial_padding(&self) -> [f32; 4] {
        let (mut l, mut t, mut r, mut b) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for &f in &self.filters {
            match f {
                Filter::Blur(sigma) | Filter::ProgressiveBlur { sigma, .. } => {
                    let h = 3.0 * sigma.max(0.0);
                    l += h;
                    t += h;
                    r += h;
                    b += h;
                }
                Filter::DropShadow { offset, blur, .. } => {
                    let h = 3.0 * (blur.max(0.0) / 2.0);
                    let [ox, oy] = offset;
                    l += h + (-ox).max(0.0);
                    r += h + ox.max(0.0);
                    t += h + (-oy).max(0.0);
                    b += h + oy.max(0.0);
                }
                Filter::Brightness(_)
                | Filter::Contrast(_)
                | Filter::Saturate(_)
                | Filter::Grayscale(_)
                | Filter::Sepia(_)
                | Filter::HueRotate(_)
                | Filter::Invert(_)
                | Filter::ColorMatrix(_) => {}
            }
        }
        [l, t, r, b]
    }

    /// Folds the chain's structure (length + each filter's params) into `hasher`.
    /// Used by the scene cache to detect an inherited-filter change on an ancestor
    /// of a keyed subtree; see [`Filter::hash_params`].
    pub fn hash_params(&self, hasher: &mut impl Hasher) {
        self.filters.len().hash(hasher);
        for f in &self.filters {
            f.hash_params(hasher);
        }
        (self.filter_space as u32).hash(hasher);
    }
}

/// One executable stage of a segmented [`FilterChain`] (see
/// [`FilterChain::segments`]): a folded colour run is one
/// [`Color`](FilterSegment::Color) matrix pass; each spatial op is its own pass.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum FilterSegment {
    /// A maximal run of consecutive colour ops, folded into one matrix.
    Color(ColorMatrix),
    /// CSS `blur(σ)` — separable Gaussian; the stored value is σ in px.
    Blur(f32),
    /// [`Filter::ProgressiveBlur`] — mip pyramid plus per-pixel LOD resolve.
    ProgressiveBlur {
        /// Gaussian-equivalent σ in px at ramp value 1.
        sigma: f32,
        /// Where the blur ramps from sharp to soft.
        ramp: BlurRamp,
    },
    /// CSS `drop-shadow` — content-alpha shadow; σ = `blur`/2.
    DropShadow {
        /// Shadow offset `[x, y]` in px.
        offset: [f32; 2],
        /// CSS blur radius in px (σ = blur/2).
        blur: f32,
        /// Shadow tint.
        color: Color,
    },
}

impl From<Filter> for FilterChain {
    fn from(f: Filter) -> Self {
        FilterChain::new(f)
    }
}

impl From<Vec<Filter>> for FilterChain {
    fn from(filters: Vec<Filter>) -> Self {
        Self {
            filters,
            filter_space: crate::backend::BlendSpace::Linear,
        }
    }
}

/// A 4×4 colour transform plus a bias, acting on a linear `[R, G, B, A]` vector.
///
/// `out = matrix · in + offset`, **unclamped** (the GPU pass clamps to `[0, 1]`).
/// Row-major: `matrix[i]` holds the weights producing output channel `i`, so
/// `matrix[i][j]` is the contribution of input channel `j` to output channel `i`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorMatrix {
    /// Row-major 4×4 coefficients; `matrix[i][j]` weights input `j` into output `i`.
    pub matrix: [[f32; 4]; 4],
    /// Bias added after the matrix multiply, per output channel.
    pub offset: [f32; 4],
}

/// Rec.601 luminance weights — the SVG `feColorMatrix` `saturate`/`hueRotate`
/// constants, used consistently so `grayscale(a) == saturate(1 - a)`.
const LUMA: [f32; 3] = [0.213, 0.715, 0.072];

impl ColorMatrix {
    /// The identity transform (no change).
    pub fn identity() -> Self {
        Self {
            matrix: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    /// CSS `brightness(amount)` — scales RGB by `amount`, leaves alpha.
    pub fn brightness(amount: f32) -> Self {
        Self {
            matrix: [
                [amount, 0.0, 0.0, 0.0],
                [0.0, amount, 0.0, 0.0],
                [0.0, 0.0, amount, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    /// CSS `contrast(amount)` — scales RGB about mid-grey (`0.5`).
    pub fn contrast(amount: f32) -> Self {
        let bias = (1.0 - amount) * 0.5;
        Self {
            matrix: [
                [amount, 0.0, 0.0, 0.0],
                [0.0, amount, 0.0, 0.0],
                [0.0, 0.0, amount, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [bias, bias, bias, 0.0],
        }
    }

    /// CSS `saturate(amount)` — `0.0` greyscale, `1.0` unchanged, `>1` vivid.
    pub fn saturate(amount: f32) -> Self {
        Self::saturation(LUMA, amount)
    }

    /// CSS `grayscale(amount)` — `0.0` original, `1.0` fully grey.
    ///
    /// Equivalent to `saturate(1 - amount)`; shares the same luminance basis.
    pub fn grayscale(amount: f32) -> Self {
        Self::saturation(LUMA, 1.0 - amount)
    }

    /// Shared saturate/greyscale matrix for a luminance basis and saturation `s`.
    ///
    /// `s = 1` is identity; `s = 0` projects every channel onto the luminance of
    /// the input (full greyscale).
    fn saturation(luma: [f32; 3], s: f32) -> Self {
        let [lr, lg, lb] = luma;
        let is = 1.0 - s;
        Self {
            matrix: [
                [lr * is + s, lg * is, lb * is, 0.0],
                [lr * is, lg * is + s, lb * is, 0.0],
                [lr * is, lg * is, lb * is + s, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    /// CSS `sepia(amount)` — `0.0` original, `1.0` full sepia tone.
    pub fn sepia(amount: f32) -> Self {
        let s = amount;
        let is = 1.0 - s;
        Self {
            matrix: [
                [is + s * 0.393, s * 0.769, s * 0.189, 0.0],
                [s * 0.349, is + s * 0.686, s * 0.168, 0.0],
                [s * 0.272, s * 0.534, is + s * 0.131, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    /// CSS `hue-rotate(degrees)` — rotates hue about the luminance axis.
    pub fn hue_rotate(degrees: f32) -> Self {
        let rad = degrees.to_radians();
        let (sin, cos) = rad.sin_cos();
        let [lr, lg, lb] = LUMA;
        Self {
            matrix: [
                [
                    lr + cos * (1.0 - lr) - sin * lr,
                    lg - cos * lg - sin * lg,
                    lb - cos * lb + sin * (1.0 - lb),
                    0.0,
                ],
                [
                    lr - cos * lr + sin * 0.143,
                    lg + cos * (1.0 - lg) + sin * 0.140,
                    lb - cos * lb - sin * 0.283,
                    0.0,
                ],
                [
                    lr - cos * lr - sin * (1.0 - lr),
                    lg - cos * lg + sin * lg,
                    lb + cos * (1.0 - lb) + sin * lb,
                    0.0,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    /// CSS `invert(amount)` — `0.0` original, `1.0` fully inverted.
    pub fn invert(amount: f32) -> Self {
        let s = 1.0 - 2.0 * amount;
        Self {
            matrix: [
                [s, 0.0, 0.0, 0.0],
                [0.0, s, 0.0, 0.0],
                [0.0, 0.0, s, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [amount, amount, amount, 0.0],
        }
    }

    /// Compose two transforms: the result applies `self` first, then `next`.
    ///
    /// `self.then(&next).apply(c) == next.apply(self.apply(c))` for all `c`.
    #[must_use]
    pub fn then(&self, next: &ColorMatrix) -> ColorMatrix {
        // next ∘ self:  m = next.m · self.m,  b = next.m · self.b + next.b.
        let matrix = mat_mul(&next.matrix, &self.matrix);
        let shifted = mat_vec(&next.matrix, &self.offset);
        ColorMatrix {
            matrix,
            offset: [
                shifted[0] + next.offset[0],
                shifted[1] + next.offset[1],
                shifted[2] + next.offset[2],
                shifted[3] + next.offset[3],
            ],
        }
    }

    /// Apply this transform to a linear RGBA colour, **unclamped**.
    ///
    /// The GPU pass clamps to `[0, 1]`; this returns the raw affine result so a
    /// folded chain matches sequential application exactly.
    #[must_use]
    pub fn apply(&self, rgba: [f32; 4]) -> [f32; 4] {
        let m = mat_vec(&self.matrix, &rgba);
        [
            m[0] + self.offset[0],
            m[1] + self.offset[1],
            m[2] + self.offset[2],
            m[3] + self.offset[3],
        ]
    }

    /// True iff this is **exactly** the identity transform.
    ///
    /// A cheap guard for skipping a no-op GPU pass when a caller passes a literal
    /// neutral filter (`brightness(1.0)`, `saturate(1.0)`, `invert(0.0)`, …),
    /// each of which constructs identity exactly. It is not a test for
    /// *mathematical* no-ops: a folded chain that cancels only to within float
    /// error is not recognised, which is harmless — the pass simply runs.
    pub fn is_identity(&self) -> bool {
        *self == Self::identity()
    }
}

impl Default for ColorMatrix {
    fn default() -> Self {
        Self::identity()
    }
}

/// 4×4 · 4×4 row-major matrix product.
#[inline]
fn mat_mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[i][k] * b[k][j];
            }
            *cell = sum;
        }
    }
    out
}

/// 4×4 · 4-vector row-major product.
#[inline]
fn mat_vec(a: &[[f32; 4]; 4], v: &[f32; 4]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        let mut sum = 0.0;
        for k in 0..4 {
            sum += a[i][k] * v[k];
        }
        *slot = sum;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-5;

    fn approx(a: [f32; 4], b: [f32; 4]) -> bool {
        (0..4).all(|i| (a[i] - b[i]).abs() <= EPS)
    }

    fn approx_matrix(a: &ColorMatrix, b: &ColorMatrix) -> bool {
        let m = (0..4).all(|i| (0..4).all(|j| (a.matrix[i][j] - b.matrix[i][j]).abs() <= EPS));
        let o = (0..4).all(|i| (a.offset[i] - b.offset[i]).abs() <= EPS);
        m && o
    }

    #[test]
    fn identity_is_a_no_op() {
        let c = [0.2, 0.5, 0.9, 0.7];
        assert!(approx(ColorMatrix::identity().apply(c), c));
        assert!(ColorMatrix::identity().is_identity());
    }

    #[test]
    fn neutral_arguments_produce_exact_identity() {
        // These constructors must hit identity exactly so the render path can
        // skip a no-op pass via `is_identity`.
        assert!(ColorMatrix::brightness(1.0).is_identity());
        assert!(ColorMatrix::contrast(1.0).is_identity());
        assert!(ColorMatrix::saturate(1.0).is_identity());
        assert!(ColorMatrix::grayscale(0.0).is_identity());
        assert!(ColorMatrix::sepia(0.0).is_identity());
        assert!(ColorMatrix::invert(0.0).is_identity());
    }

    #[test]
    fn hue_rotate_zero_and_full_turn_are_near_identity() {
        // A zero / full-circle rotation must leave colours unchanged. Whether it
        // lands on *exact* identity is platform float happenstance, so assert the
        // numerically-meaningful property rather than bit-equality.
        assert!(approx_matrix(
            &ColorMatrix::hue_rotate(0.0),
            &ColorMatrix::identity()
        ));
        assert!(approx_matrix(
            &ColorMatrix::hue_rotate(360.0),
            &ColorMatrix::identity()
        ));
    }

    #[test]
    fn brightness_scales_rgb_not_alpha() {
        let out = ColorMatrix::brightness(2.0).apply([0.3, 0.1, 0.4, 0.5]);
        assert!(approx(out, [0.6, 0.2, 0.8, 0.5]));
    }

    #[test]
    fn contrast_zero_collapses_to_mid_grey() {
        let out = ColorMatrix::contrast(0.0).apply([0.1, 0.9, 0.4, 1.0]);
        assert!(approx(out, [0.5, 0.5, 0.5, 1.0]));
    }

    #[test]
    fn invert_full_flips_rgb() {
        let out = ColorMatrix::invert(1.0).apply([0.2, 0.4, 0.6, 1.0]);
        assert!(approx(out, [0.8, 0.6, 0.4, 1.0]));
        // Half-invert lands on grey regardless of input.
        let half = ColorMatrix::invert(0.5).apply([0.2, 0.9, 0.1, 1.0]);
        assert!(approx(half, [0.5, 0.5, 0.5, 1.0]));
    }

    #[test]
    fn grayscale_full_equals_zero_saturation() {
        // Same luminance basis ⇒ exactly equal matrices.
        assert_eq!(ColorMatrix::grayscale(1.0), ColorMatrix::saturate(0.0));
    }

    #[test]
    fn grayscale_full_yields_equal_channels_at_luma() {
        let c = [0.2, 0.5, 0.9, 1.0];
        let out = ColorMatrix::grayscale(1.0).apply(c);
        let luma = LUMA[0] * c[0] + LUMA[1] * c[1] + LUMA[2] * c[2];
        assert!(approx(out, [luma, luma, luma, 1.0]));
    }

    #[test]
    fn saturate_above_one_pushes_away_from_grey() {
        // A red-ish pixel gets redder; green/blue dip below their input.
        let c = [0.6, 0.3, 0.3, 1.0];
        let out = ColorMatrix::saturate(2.0).apply(c);
        assert!(out[0] > c[0]);
        assert!(out[1] < c[1] && out[2] < c[2]);
    }

    #[test]
    fn sepia_full_warms_a_white_pixel() {
        let out = ColorMatrix::sepia(1.0).apply([1.0, 1.0, 1.0, 1.0]);
        // Sum of the sepia rows: classic warm tan, R > G > B.
        assert!(out[0] > out[1] && out[1] > out[2]);
        assert!(approx(
            out,
            [
                0.393 + 0.769 + 0.189,
                0.349 + 0.686 + 0.168,
                0.272 + 0.534 + 0.131,
                1.0,
            ]
        ));
    }

    #[test]
    fn hue_rotate_preserves_luminance_of_grey() {
        // Rotating a grey pixel's hue does nothing (it has no hue).
        let grey = [0.4, 0.4, 0.4, 1.0];
        let out = ColorMatrix::hue_rotate(90.0).apply(grey);
        assert!(approx(out, grey));
    }

    #[test]
    fn then_matches_sequential_application_for_noncommuting_filters() {
        // brightness then invert ≠ invert then brightness — a real ordering probe.
        let bright = ColorMatrix::brightness(2.0);
        let invert = ColorMatrix::invert(1.0);
        let c = [0.3, 0.0, 0.0, 1.0];

        let sequential = invert.apply(bright.apply(c));
        let folded = bright.then(&invert).apply(c);
        assert!(approx(folded, sequential));
        assert!(approx(folded, [0.4, 1.0, 1.0, 1.0]));

        // The reverse order is genuinely different.
        let reverse = bright.apply(invert.apply(c));
        assert!(!approx(sequential, reverse));
    }

    #[test]
    fn three_way_composition_is_associative_in_apply() {
        let a = ColorMatrix::brightness(1.3);
        let b = ColorMatrix::sepia(0.6);
        let d = ColorMatrix::contrast(1.4);
        let c = [0.25, 0.55, 0.8, 1.0];

        let sequential = d.apply(b.apply(a.apply(c)));
        let folded = a.then(&b).then(&d).apply(c);
        assert!(approx(folded, sequential));
    }

    #[test]
    fn chain_folds_in_css_order() {
        let chain = Filter::Brightness(2.0).then(Filter::Invert(1.0));
        let m = chain.to_color_matrix();
        let c = [0.3, 0.0, 0.0, 1.0];
        assert!(approx(m.apply(c), [0.4, 1.0, 1.0, 1.0]));
    }

    #[test]
    fn single_filter_chain_equals_its_matrix() {
        let chain = FilterChain::new(Filter::Sepia(0.7));
        assert_eq!(chain.to_color_matrix(), ColorMatrix::sepia(0.7));
        assert_eq!(
            Filter::Sepia(0.7).as_color_matrix().unwrap(),
            ColorMatrix::sepia(0.7)
        );
    }

    #[test]
    fn empty_chain_folds_to_identity() {
        assert!(FilterChain::empty().is_empty());
        assert!(FilterChain::empty().to_color_matrix().is_identity());
    }

    #[test]
    fn chain_construction_apis_agree() {
        let from_then = Filter::Brightness(1.2)
            .then(Filter::Contrast(1.1))
            .then(Filter::Saturate(1.3));
        let from_vec: FilterChain = vec![
            Filter::Brightness(1.2),
            Filter::Contrast(1.1),
            Filter::Saturate(1.3),
        ]
        .into();
        let from_single: FilterChain = Filter::Brightness(1.2).into();

        assert_eq!(from_then.filters().len(), 3);
        assert_eq!(from_then, from_vec);
        assert_eq!(from_then.to_color_matrix(), from_vec.to_color_matrix());
        assert_eq!(from_single, FilterChain::new(Filter::Brightness(1.2)));
    }

    #[test]
    fn presets_build_expected_chains() {
        assert_eq!(Filter::disabled().filters().len(), 2);
        assert_eq!(Filter::cinematic().filters().len(), 3);
        assert_eq!(Filter::high_contrast().filters().len(), 2);
        // A real preset is not a no-op.
        assert!(!Filter::disabled().to_color_matrix().is_identity());
    }

    #[test]
    fn explicit_color_matrix_filter_round_trips() {
        let m = ColorMatrix::sepia(0.4).then(&ColorMatrix::brightness(0.9));
        assert_eq!(Filter::ColorMatrix(m).as_color_matrix().unwrap(), m);
    }

    // ---- spatial ops, segmentation, bounds (Phase B0) -----------------------

    #[test]
    fn spatial_ops_have_no_colour_matrix_and_carry_sigma() {
        let blur = Filter::Blur(4.0);
        assert!(blur.is_spatial());
        assert!(blur.as_color_matrix().is_none());
        assert_eq!(blur.sigma(), Some(4.0)); // filter: blur(r) → σ = r

        let ds = Filter::DropShadow {
            offset: [2.0, 3.0],
            blur: 8.0,
            color: Color::srgb(0.0, 0.0, 0.0),
        };
        assert!(ds.is_spatial());
        assert!(ds.as_color_matrix().is_none());
        assert_eq!(ds.sigma(), Some(4.0)); // drop-shadow blur → σ = blur/2

        // Colour ops are not spatial and have no σ.
        assert!(!Filter::Sepia(0.5).is_spatial());
        assert_eq!(Filter::Sepia(0.5).sigma(), None);
    }

    #[test]
    fn segments_fold_colour_runs_and_split_spatial_in_order() {
        // brightness contrast | blur | grayscale  →  [Color(b·c), Blur, Color(g)]
        let chain = Filter::Brightness(1.2)
            .then(Filter::Contrast(1.1))
            .then(Filter::Blur(3.0))
            .then(Filter::Grayscale(1.0));
        let segs = chain.segments();
        assert_eq!(segs.len(), 3);
        let folded = ColorMatrix::brightness(1.2).then(&ColorMatrix::contrast(1.1));
        assert_eq!(segs[0], FilterSegment::Color(folded));
        assert_eq!(segs[1], FilterSegment::Blur(3.0));
        assert_eq!(segs[2], FilterSegment::Color(ColorMatrix::grayscale(1.0)));
    }

    #[test]
    fn segments_handle_edges_runs_and_empties() {
        // All colour → one folded segment equal to the chain's colour matrix.
        let colour = Filter::Brightness(1.2).then(Filter::Sepia(0.3));
        assert_eq!(
            colour.segments(),
            vec![FilterSegment::Color(colour.to_color_matrix())]
        );
        // Consecutive spatial ops stay separate; leading/trailing spatial work.
        let chain = FilterChain::from(vec![
            Filter::Blur(1.0),
            Filter::Blur(2.0),
            Filter::Invert(1.0),
        ]);
        assert_eq!(
            chain.segments(),
            vec![
                FilterSegment::Blur(1.0),
                FilterSegment::Blur(2.0),
                FilterSegment::Color(ColorMatrix::invert(1.0)),
            ]
        );
        // Empty chain → no segments.
        assert!(FilterChain::empty().segments().is_empty());
    }

    #[test]
    fn to_color_matrix_skips_spatial_and_has_spatial_detects_it() {
        // The colour grade ignores the interleaved blur (whole-frame path).
        let chain = Filter::Brightness(2.0)
            .then(Filter::Blur(5.0))
            .then(Filter::Invert(1.0));
        assert!(chain.has_spatial());
        let expect = ColorMatrix::brightness(2.0).then(&ColorMatrix::invert(1.0));
        assert_eq!(chain.to_color_matrix(), expect);

        let pure = Filter::Sepia(0.5).then(Filter::Contrast(1.2));
        assert!(!pure.has_spatial());
    }

    #[test]
    fn spatial_padding_grows_bounds_per_op() {
        // Pure colour → no padding.
        assert_eq!(
            Filter::Grayscale(1.0)
                .then(Filter::Invert(1.0))
                .spatial_padding(),
            [0.0, 0.0, 0.0, 0.0]
        );
        // blur(σ=3) grows every side by 3σ = 9.
        assert_eq!(
            FilterChain::new(Filter::Blur(3.0)).spatial_padding(),
            [9.0, 9.0, 9.0, 9.0]
        );
        // Stacked blurs compound additively.
        assert_eq!(
            Filter::Blur(3.0).then(Filter::Blur(1.0)).spatial_padding(),
            [12.0, 12.0, 12.0, 12.0]
        );
        // drop-shadow offset (10,0), blur 4 → σ=2, 3σ=6: every side keeps the
        // full 3σ of blur working room (the blurred coverage is computed in the
        // same RTT), and the offset adds only to the side the shadow moves
        // toward: right 6+10=16, left/top/bottom 6. Order is [l, t, r, b].
        let ds = FilterChain::new(Filter::DropShadow {
            offset: [10.0, 0.0],
            blur: 4.0,
            color: Color::srgb(0.0, 0.0, 0.0),
        });
        assert_eq!(ds.spatial_padding(), [6.0, 6.0, 16.0, 6.0]);
        // A zero-offset drop-shadow expands symmetrically, like a blur of σ=blur/2.
        let centered = FilterChain::new(Filter::DropShadow {
            offset: [0.0, 0.0],
            blur: 6.0,
            color: Color::srgb(0.0, 0.0, 0.0),
        });
        assert_eq!(centered.spatial_padding(), [9.0, 9.0, 9.0, 9.0]);
    }

    #[test]
    fn hash_params_is_stable_and_distinguishing() {
        use std::collections::hash_map::DefaultHasher;

        fn h(f: Filter) -> u64 {
            let mut hasher = DefaultHasher::new();
            f.hash_params(&mut hasher);
            hasher.finish()
        }

        // Same params hash equal; differing params (or variant) hash differently.
        assert_eq!(h(Filter::Blur(3.0)), h(Filter::Blur(3.0)));
        assert_ne!(h(Filter::Blur(3.0)), h(Filter::Blur(3.5)));
        assert_ne!(
            h(Filter::Blur(3.0)),
            h(Filter::Brightness(3.0)),
            "discriminant distinguishes same-payload variants"
        );

        // A chain folds its members in; changing any member changes the hash.
        fn hc(c: &FilterChain) -> u64 {
            let mut hasher = DefaultHasher::new();
            c.hash_params(&mut hasher);
            hasher.finish()
        }
        let base = Filter::Blur(2.0).then(Filter::Brightness(1.2));
        let changed = Filter::Blur(2.0).then(Filter::Brightness(1.3));
        assert_eq!(hc(&base), hc(&base.clone()));
        assert_ne!(hc(&base), hc(&changed));
    }

    #[test]
    fn progressive_blur_is_its_own_spatial_segment_with_blur_padding() {
        let ramp = BlurRamp::vertical();
        let chain = Filter::Brightness(1.2)
            .then(Filter::progressive_blur(8.0, ramp))
            .then(Filter::Blur(2.0));
        let segments = chain.segments();
        assert_eq!(segments.len(), 3);
        assert!(matches!(segments[0], FilterSegment::Color(_)));
        assert_eq!(
            segments[1],
            FilterSegment::ProgressiveBlur { sigma: 8.0, ramp }
        );
        assert_eq!(segments[2], FilterSegment::Blur(2.0));
        assert!(chain.has_spatial());
        assert!(chain.needs_pyramid());
        assert!(!FilterChain::new(Filter::Blur(2.0)).needs_pyramid());
        // 3σ per side for the progressive blur, plus the trailing blur's 3σ.
        assert_eq!(chain.spatial_padding(), [30.0; 4]);
        assert_eq!(Filter::progressive_blur(8.0, ramp).sigma(), Some(8.0));
        assert!(
            Filter::progressive_blur(8.0, ramp)
                .as_color_matrix()
                .is_none()
        );
    }

    #[test]
    fn progressive_blur_sigma_is_clamped() {
        let too_big = Filter::progressive_blur(1000.0, BlurRamp::horizontal());
        assert_eq!(too_big.sigma(), Some(MAX_PROGRESSIVE_SIGMA));
        let negative = Filter::progressive_blur(-3.0, BlurRamp::horizontal());
        assert_eq!(negative.sigma(), Some(0.0));
    }

    #[test]
    fn progressive_blur_hash_sees_the_ramp() {
        fn hc(c: &FilterChain) -> u64 {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            c.hash_params(&mut h);
            h.finish()
        }
        let a = FilterChain::new(Filter::progressive_blur(8.0, BlurRamp::vertical()));
        let b = FilterChain::new(Filter::progressive_blur(8.0, BlurRamp::horizontal()));
        let c = FilterChain::new(Filter::progressive_blur(
            8.0,
            BlurRamp::radial([0.5, 0.5], 0.2, 0.8),
        ));
        assert_eq!(hc(&a), hc(&a.clone()));
        assert_ne!(hc(&a), hc(&b));
        assert_ne!(hc(&a), hc(&c));
    }

    #[test]
    fn ramps_of_one_shape_blend_field_wise_and_mixed_shapes_snap() {
        let a = BlurRamp::linear([0.0, 0.0], [1.0, 0.0]);
        let b = BlurRamp::linear([0.0, 1.0], [1.0, 1.0]);
        assert_eq!(
            BlurRamp::lerp(&a, &b, 0.25),
            BlurRamp::linear([0.0, 0.25], [1.0, 0.25])
        );
        let r0 = BlurRamp::radial([0.5, 0.5], 0.0, 1.0);
        let r1 = BlurRamp::radial([0.5, 0.5], 0.4, 0.6);
        assert_eq!(
            BlurRamp::lerp(&r0, &r1, 0.5),
            BlurRamp::radial([0.5, 0.5], 0.2, 0.8)
        );
        assert_eq!(BlurRamp::lerp(&a, &r0, 0.4), a);
        assert_eq!(BlurRamp::lerp(&a, &r0, 0.6), r0);
    }
}
