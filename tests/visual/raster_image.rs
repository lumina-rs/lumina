//! `View::raster_image`: encoded bytes on a view, decoded and uploaded by the
//! headless image resolve pass, rendered through the ViewTree scene path.
//!
//! The fixture is a small synthetic PNG (a red-to-blue gradient with a white
//! disc, a green block, and a dark band along the bottom). Each scene is
//! predicted on the CPU from the decoded fixture: where CSS `object-fit`
//! puts the image, each pixel is the texture filtered bilinearly in linear
//! light at the pixel's centre, clamped at the texture's edge; elsewhere it
//! is the fill behind the image. Every scene also goes to review under its
//! old golden's name.

use crate::common::frame::{Frame, linear_rgb, over, srgb_byte};
use crate::common::rounded_rect::RoundedRect;
use crate::common::silhouette::CLEAR_OF_EDGE;
use lumina::api::{Color, FlexDirection, ImageFit, View, srgb_u8_to_linear};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;
use lumina::{Radius, Space};

const FIXTURE_PNG: &[u8] = include_bytes!("../fixtures/images/gradient_shapes.png");
const BACKGROUND: Color = Color::rgb(24, 26, 32);

/// The fixture's texels, in linear light.
struct Texture {
    width: u32,
    height: u32,
    texels: Vec<[f32; 3]>,
}

impl Texture {
    fn fixture() -> Self {
        let image = image::load_from_memory(FIXTURE_PNG)
            .expect("the fixture decodes")
            .to_rgb8();
        let (width, height) = image.dimensions();
        let texels = image
            .pixels()
            .map(|pixel| pixel.0.map(srgb_u8_to_linear))
            .collect();
        Self {
            width,
            height,
            texels,
        }
    }

    fn texel(&self, x: i64, y: i64) -> [f32; 3] {
        let x = x.clamp(0, i64::from(self.width) - 1) as usize;
        let y = y.clamp(0, i64::from(self.height) - 1) as usize;
        self.texels[y * self.width as usize + x]
    }

    /// The bilinear sample at `(u, v)`, in texels (texel `i` spans `i..i +
    /// 1`), clamped to the edge, and how far a GPU's sample can sit from it.
    ///
    /// A texture unit weighs the taps with 8 fractional bits per axis, so
    /// each weight can be off by up to 1/256 and the sample by 1/128 of the
    /// spread between its taps. A pixel whose centre lands on texel centres
    /// has whole weights and no error.
    fn sample(&self, u: f32, v: f32) -> ([f32; 3], f32) {
        let (x, y) = (u - 0.5, v - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let taps = [
            self.texel(x0, y0),
            self.texel(x0 + 1, y0),
            self.texel(x0, y0 + 1),
            self.texel(x0 + 1, y0 + 1),
        ];
        let weights = [
            (1.0 - fx) * (1.0 - fy),
            fx * (1.0 - fy),
            (1.0 - fx) * fy,
            fx * fy,
        ];
        let color = [0, 1, 2].map(|c| taps.iter().zip(weights).map(|(t, w)| t[c] * w).sum());
        let exact = fx == 0.0 && fy == 0.0;
        let spread = (0..3)
            .map(|c| {
                let (lo, hi) = taps.iter().fold((f32::MAX, f32::MIN), |(lo, hi), t| {
                    (lo.min(t[c]), hi.max(t[c]))
                });
                hi - lo
            })
            .fold(0.0, f32::max);
        (color, if exact { 0.0 } else { spread / 128.0 })
    }
}

/// Where `object-fit` puts a `texture` in a `[x, y, width, height]` box, as
/// `[x, y, width, height]`: centred, scaled to cover the box, to fit inside
/// it, to fill it, or to fit inside it without growing.
fn fitted(fit: ImageFit, [x, y, width, height]: [f32; 4], texture: &Texture) -> [f32; 4] {
    let (tw, th) = (texture.width as f32, texture.height as f32);
    let (sx, sy) = (width / tw, height / th);
    let (sx, sy) = match fit {
        ImageFit::Cover => (sx.max(sy), sx.max(sy)),
        ImageFit::Contain => (sx.min(sy), sx.min(sy)),
        ImageFit::Fill => (sx, sy),
        ImageFit::ScaleDown => (sx.min(sy).min(1.0), sx.min(sy).min(1.0)),
    };
    let (iw, ih) = (tw * sx, th * sy);
    [x + (width - iw) / 2.0, y + (height - ih) / 2.0, iw, ih]
}

/// The texture as drawn into the image rect `[x, y, width, height]`, at
/// pixel `(px, py)`: its sample and allowance, or `None` past the image.
fn drawn(
    texture: &Texture,
    [x, y, width, height]: [f32; 4],
    px: u32,
    py: u32,
) -> Option<([f32; 3], f32)> {
    let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
    let inside = (x..=x + width).contains(&cx) && (y..=y + height).contains(&cy);
    inside.then(|| {
        texture.sample(
            (cx - x) * texture.width as f32 / width,
            (cy - y) * texture.height as f32 / height,
        )
    })
}

/// Asserts each pixel `predict` gives a linear colour and an allowance for
/// stores that colour: its byte lies between those of the colour less and
/// plus the allowance, give or take a level of rounding.
fn assert_draws(frame: &Frame, what: &str, predict: impl Fn(u32, u32) -> Option<([f32; 3], f32)>) {
    let (mut checked, mut wrong, mut worst) = (0usize, 0usize, None);
    for (x, y) in frame.coordinates() {
        let Some((color, allowance)) = predict(x, y) else {
            continue;
        };
        checked += 1;
        let got = frame.at(x, y);
        let off = (0..3)
            .map(|c| {
                let lo = srgb_byte(color[c] - allowance).saturating_sub(1);
                let hi = srgb_byte(color[c] + allowance).saturating_add(1);
                lo.saturating_sub(got[c]).max(got[c].saturating_sub(hi))
            })
            .max()
            .unwrap_or(0);
        if off > 0 {
            wrong += 1;
            if worst.is_none_or(|(_, _, _, _, worst_off)| off > worst_off) {
                worst = Some((x, y, got, color.map(srgb_byte), off));
            }
        }
    }
    assert!(checked > 0, "{what}: the prediction covers no pixel");
    if let Some((x, y, got, want, off)) = worst {
        panic!(
            "{what}: {wrong} of {checked} pixels differ from the prediction; worst ({x}, {y}) \
             stores {got:?} where {want:?} belongs ({off} levels past its allowance)"
        );
    }
}

fn context(width: u32, height: u32) -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(width, height).with_text(),
    ))
    .expect("headless context")
}

/// Lays out `root` in the context's frame and resolves its images.
fn tree(ctx: &mut HeadlessContext, root: View) -> ViewTree {
    let (width, height) = ctx.dimensions();
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    ctx.resolve_images(&mut tree, 1.0);
    tree
}

/// The 96×64 fixture decoded, uploaded and drawn at 2× in a 192×128 box
/// with 12 px corners: inside the corners it is the texture magnified,
/// outside them the background.
#[test]
#[ignore = "requires GPU backend"]
fn a_decoded_png_draws_as_its_texels() {
    let (width, height) = (240, 160);
    let mut ctx = context(width, height);
    let root = View::new()
        .with_style(move |s| {
            s.width(width as f32)
                .height(height as f32)
                .padding(Space::Px(16.0))
                .background(BACKGROUND)
        })
        .child(
            View::new()
                .raster_image(FIXTURE_PNG)
                .with_style(|s| s.width(192.0).height(128.0).corner_radius(Radius::Px(12.0))),
        );
    let tree = tree(&mut ctx, root);
    let pixels = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("frame renders");
    let frame = Frame::new(pixels, width, height);
    frame.capture("raster_image/decoded_png");

    let texture = Texture::fixture();
    let rect = [16.0, 16.0, 192.0, 128.0];
    let clip = RoundedRect::uniform(rect, 12.0);
    assert_draws(&frame, "a decoded PNG at 2×", |x, y| {
        let d = clip.distance(x, y);
        if d < -CLEAR_OF_EDGE {
            drawn(&texture, rect, x, y)
        } else if d > CLEAR_OF_EDGE {
            Some((linear_rgb(BACKGROUND), 0.0))
        } else {
            None
        }
    });
}

/// One box of `fit` showing the fixture over a gray fill, so the bars that
/// `Contain` and `ScaleDown` leave read as the view's own background.
fn fit_box(fit: ImageFit, w: f32, h: f32) -> View {
    View::new()
        .raster_image(FIXTURE_PNG)
        .image_fit(fit)
        .with_style(move |s| s.width(w).height(h).background(BAR))
}

const BAR: Color = Color::rgb(90, 94, 104);
const FITS: [ImageFit; 4] = [
    ImageFit::Cover,
    ImageFit::Contain,
    ImageFit::Fill,
    ImageFit::ScaleDown,
];

/// A row of the four fit modes at one box size.
fn fit_row(w: f32, h: f32) -> View {
    let mut row = View::new().with_style(|s| s.gap(Space::Px(12.0)));
    for fit in FITS {
        row = row.child(fit_box(fit, w, h));
    }
    row
}

/// The 96×64 fixture under every `ImageFit`, in boxes narrower than the image
/// (100×100: cover crops the sides, contain letterboxes, scale-down shows it
/// at natural size) and wider than it (160×64: cover crops top and bottom,
/// contain pillarboxes, scale-down equals contain at exactly 1×). Each box
/// shows the texture where `object-fit` puts it and its gray fill in the
/// bars beside it.
#[test]
#[ignore = "requires GPU backend"]
fn every_image_fit_places_the_image_as_css_does() {
    let (width, height) = (700, 200);
    let mut ctx = context(width, height);
    let root = View::new()
        .with_style(move |s| {
            s.width(width as f32)
                .height(height as f32)
                .flex_direction(FlexDirection::Column)
                .padding(Space::Px(12.0))
                .gap(Space::Px(12.0))
                .background(BACKGROUND)
        })
        .child(fit_row(100.0, 100.0))
        .child(fit_row(160.0, 64.0));
    let tree = tree(&mut ctx, root);
    let pixels = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("frame renders");
    let frame = Frame::new(pixels, width, height);
    frame.capture("raster_image/fit_modes");

    let texture = Texture::fixture();
    let boxes: Vec<(ImageFit, [f32; 4])> = [(12.0, [100.0, 100.0]), (124.0, [160.0, 64.0])]
        .into_iter()
        .flat_map(|(y, [w, h])| {
            FITS.into_iter()
                .enumerate()
                .map(move |(i, fit)| (fit, [12.0 + i as f32 * (w + 12.0), y, w, h]))
        })
        .collect();
    assert_draws(&frame, "image fit", |x, y| {
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let Some(&(fit, rect)) = boxes.iter().find(|(_, [bx, by, bw, bh])| {
            (*bx..bx + bw).contains(&cx) && (*by..by + bh).contains(&cy)
        }) else {
            return Some((linear_rgb(BACKGROUND), 0.0));
        };
        drawn(&texture, fitted(fit, rect, &texture), x, y).or(Some((linear_rgb(BAR), 0.0)))
    });
}

/// A raster image at half opacity through every channel that can fade it,
/// beside the same image unfaded: `Style::opacity`, `subtree_opacity`, a
/// `NodeTransform` inside a clipped parent (the per-quad arm) and one on an
/// unclipped keyed view (the flattened-layer arm). Opacity is an instance
/// field the shader applies after the texture mix, so the unfaded image is
/// its texels and each faded one is half its texels over the blue behind it,
/// all four routes alike.
#[test]
#[ignore = "requires GPU backend"]
fn raster_image_fades_under_every_opacity_channel() {
    use lumina::{NodeTransform, Overflow};

    const FADE_W: u32 = 560;
    const FADE_H: u32 = 88;
    const BOX_W: f32 = 96.0;
    const PAD: f32 = 12.0;
    const GAP: f32 = 12.0;
    let blue = Color::rgb(0, 0, 255);

    let mut ctx = context(FADE_W, FADE_H);
    let image = || {
        View::new()
            .raster_image(FIXTURE_PNG)
            .with_style(|s| s.width(BOX_W).height(64.0))
    };
    let root = View::new()
        .with_style(move |s| {
            s.width(FADE_W as f32)
                .height(FADE_H as f32)
                .padding(Space::Px(PAD))
                .gap(Space::Px(GAP))
                .background(blue)
        })
        .child(image())
        .child(image().with_style(|s| s.opacity(0.5)))
        .child(image().with_style(|s| s.subtree_opacity(0.5)))
        .child(
            View::new()
                .with_style(|s| s.width(BOX_W).height(64.0).overflow(Overflow::Hidden))
                .child(image().key("clipped")),
        )
        .child(image().key("flattened"));
    let mut tree = tree(&mut ctx, root);
    for key in ["clipped", "flattened"] {
        assert!(tree.set_node_transform_by_key(
            key,
            NodeTransform {
                opacity: 0.5,
                ..NodeTransform::default()
            },
        ));
    }
    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("frame renders");
    let frame = Frame::new(pixels, FADE_W, FADE_H);
    frame.capture("raster_image/opacity_channels");

    // Each box's image lies on whole pixels at 1:1, so every pixel is one
    // texel.
    let texture = Texture::fixture();
    let origin = |i: u32| (PAD as u32 + i * (BOX_W + GAP) as u32, PAD as u32);
    let in_box = |i: u32, x: u32, y: u32| {
        let (bx, by) = origin(i);
        (bx..bx + texture.width).contains(&x) && (by..by + texture.height).contains(&y)
    };
    let texel = |i: u32, x: u32, y: u32| {
        let (bx, by) = origin(i);
        texture.texel(i64::from(x - bx), i64::from(y - by))
    };
    assert_draws(
        &frame,
        "the unfaded image and the blue around it",
        |x, y| {
            if in_box(0, x, y) {
                Some((texel(0, x, y), 0.0))
            } else {
                (!(1..5).any(|i| in_box(i, x, y))).then_some((linear_rgb(blue), 0.0))
            }
        },
    );
    for (i, route) in [
        (1, "Style::opacity"),
        (2, "subtree_opacity"),
        (3, "a NodeTransform on the clipped arm"),
        (4, "a NodeTransform on the flattened arm"),
    ] {
        assert_draws(&frame, &format!("the image faded by {route}"), |x, y| {
            in_box(i, x, y).then(|| (over(linear_rgb(blue), texel(i, x, y), 0.5), 0.0))
        });
    }
}

/// A template icon fades through `Style::opacity` exactly like a raster
/// image: the template branch multiplies the tint's alpha by the stencil, and
/// the instance opacity applies once after it, so a tinted icon at 0.5 is
/// half the tint over the backdrop, not a quarter.
#[test]
#[ignore = "requires GPU backend"]
#[cfg(feature = "svg")]
fn template_image_fades_under_opacity() {
    const ICON_W: u32 = 160;
    const ICON_H: u32 = 72;
    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
        <rect width='16' height='16' fill='#ffffff'/></svg>";
    let (tint, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));

    let mut ctx = context(ICON_W, ICON_H);
    let icon = move |opacity: f32| {
        View::new()
            .svg_image(SVG, true)
            .with_style(move |s| s.width(48.0).height(48.0).background(tint).opacity(opacity))
    };
    let root = View::new()
        .with_style(move |s| {
            s.width(ICON_W as f32)
                .height(ICON_H as f32)
                .padding(Space::Px(12.0))
                .gap(Space::Px(12.0))
                .background(blue)
        })
        .child(icon(1.0))
        .child(icon(0.5));
    let tree = tree(&mut ctx, root);
    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("frame renders");
    let frame = Frame::new(pixels, ICON_W, ICON_H);
    frame.capture("raster_image/template_opacity");

    let in_icon =
        |left: u32, x: u32, y: u32| (left..left + 48).contains(&x) && (12..60).contains(&y);
    frame.assert_stores(1, "tinted icons over blue", |x, y| {
        Some(if in_icon(12, x, y) {
            linear_rgb(tint)
        } else if in_icon(72, x, y) {
            over(linear_rgb(blue), linear_rgb(tint), 0.5)
        } else {
            linear_rgb(blue)
        })
    });
}
