//! The gel button, reassembled — the plan's end-to-end parity proof (§6).
//!
//! The Aqua gel button was the capabilities probe that motivated both
//! primitives: a **stacked box-shadow** (two outer + two inset, one with
//! spread; focus adds a fifth) and a **layer filter** (the top shine blurred
//! 1px, the bottom glow blurred 3px, both clipped by the pill's
//! `overflow: hidden` — the clip applies to the *already-blurred* result).
//! This file builds the whole button from the public `View`/`Style` API — no
//! hand-built quads — walks it through the real scene generation, and renders
//! it through the compositor: every §6 table row exercised in one image, plus
//! the z-band contract — the shine's `z-index: 2` lifts it *above* the label,
//! so the blurred gloss washes the glyph tops exactly as Aqua's did.
//!
//! Faithful to the reference implementation (`font-size: 3rem`, so 1em = 48px;
//! every length below is the CSS value × 48):
//!
//! ```css
//! body   { background: repeating-linear-gradient(#F0F0F0, #F0F0F0 4px, #FFF 4px, #FFF 8px); }
//! button { height: 1.75em; border-radius: 1000px; overflow: hidden; }
//! button.primary {
//!   background: linear-gradient(rgba(0,65,184,.625), rgba(45,115,199,.625), rgba(33,160,196,.625));
//!   box-shadow: 0 .375em .5em rgba(0,0,0,.3),
//!               0 .125em .125em rgba(0,78,187,.5),
//!               inset 0 .25em .5em rgba(0,17,49,.8),
//!               inset 0 .375em .5em .25em rgba(0,78,187,.75);
//! }
//! button.primary:focus { box-shadow: /* …above… */, 0 0 .5em rgba(52,106,227,.5); }
//! button:before { /* top shine */ height: 33%; top: 5%; width: calc(100% - .875em);
//!                 background: linear-gradient(rgba(255,255,255,.9), rgba(255,255,255,.3));
//!                 border-radius: 2em 2em .5em .5em; filter: blur(1px); z-index: 2; }
//! button:after  { /* bottom glow */ height: 33%; bottom: 10%; width: calc(100% - 1.25em);
//!                 background: linear-gradient(rgba(255,255,255,.2), rgba(255,255,255,.5));
//!                 border-radius: .75em; filter: blur(3px); }
//! button span   { letter-spacing: .0375em; -webkit-text-stroke: .025em #000;
//!                 text-shadow: 0 .25em .2em rgba(30,77,161,.5); } /* default black ink */
//! ```
//!
//! Whether the whole reads as Aqua's has no oracle short of a person looking
//! beside the reference, so the resting button goes to review in both blend
//! spaces. The tests hold what can be stated: the gloss stays inside the
//! pill, focus adds a glow outside it and nothing within, and gamma
//! compositing keeps the translucent body saturated.

use lumina::api::{Color, Filter, Overflow, TextAlign, TextValign, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::sdf::sd_rounded_box;
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};
use lumina::{Gradient, Radius, Shadow};

/// 1em in px — the reference's `font-size: 3rem`.
const EM: f32 = 48.0;
/// Button box: width fits "Save" + `padding: 0 2em`; height is the CSS 1.75em.
const BTN_W: f32 = 300.0;
const BTN_H: f32 = 1.75 * EM; // 84
/// Canvas: the button plus room for the drop shadow (offset .375em + blur .5em).
const W: u32 = 344;
const H: u32 = 152;

/// How far a pixel centre must sit from the pill's edge for the pill to cover
/// it fully or not at all: the coverage estimator's reach, 0.64 px, and room
/// for the GPU's distance to differ from the CPU's.
const CLEAR_OF_EDGE: f32 = 0.75;

/// Signed distance from pixel `(x, y)`'s centre to the pill's edge, negative
/// inside. The canvas centres the button, and its 1000 px radius scales to
/// half its height.
fn pill_distance(x: u32, y: u32) -> f32 {
    let p = [
        x as f32 + 0.5 - W as f32 / 2.0,
        y as f32 + 0.5 - H as f32 / 2.0,
    ];
    sd_rounded_box(p, [BTN_W / 2.0, BTN_H / 2.0], [BTN_H / 2.0; 4])
}

/// The renders' pixels with everything on one side of the pill's edge
/// blacked out: `inside` keeps the pixels the pill fully covers, otherwise
/// those it does not reach.
fn keep(pixels: &[u8], inside: bool) -> Vec<u8> {
    let mut kept = pixels.to_vec();
    for (i, pixel) in kept.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let d = pill_distance(i as u32 % W, i as u32 / W);
        let keeps = if inside {
            d < -CLEAR_OF_EDGE
        } else {
            d > CLEAR_OF_EDGE
        };
        if !keeps {
            pixel.fill(0);
        }
    }
    kept
}

/// Which gel button to draw.
#[derive(Clone, Copy)]
struct Gel {
    /// `:focus`: the fifth, focus-glow shadow on the stack. CSS `:focus` is
    /// exactly "one more `Shadow`"; nothing else changes.
    focused: bool,
    /// The top shine and bottom glow.
    gloss: bool,
}

const RESTING: Gel = Gel {
    focused: false,
    gloss: true,
};

/// The gel button as a `View` subtree, straight from the CSS reference.
fn gel_button(gel: Gel) -> View {
    // The four resting shadows: two outer (drop + tight blue), two inset
    // (dark top crease + wider blue bloom with spread). Em values × 48.
    let mut shadows = vec![
        Shadow {
            offset: [0.0, 0.375 * EM],
            blur: 0.5 * EM,
            spread: 0.0,
            color: Color::rgba(0, 0, 0, 77),
            inset: false,
        },
        Shadow {
            offset: [0.0, 0.125 * EM],
            blur: 0.125 * EM,
            spread: 0.0,
            color: Color::rgba(0, 78, 187, 128),
            inset: false,
        },
        Shadow {
            offset: [0.0, 0.25 * EM],
            blur: 0.5 * EM,
            spread: 0.0,
            color: Color::rgba(0, 17, 49, 204),
            inset: true,
        },
        Shadow {
            offset: [0.0, 0.375 * EM],
            blur: 0.5 * EM,
            spread: 0.25 * EM,
            color: Color::rgba(0, 78, 187, 191),
            inset: true,
        },
    ];
    if gel.focused {
        shadows.push(Shadow {
            offset: [0.0, 0.0],
            blur: 0.5 * EM,
            spread: 0.0,
            color: Color::rgba(52, 106, 227, 128),
            inset: false,
        });
    }

    // `:before` — the top shine: height 33%, top 5%, width 100% − .875em,
    // centred. The true CSS radii `2em 2em .5em .5em` (96, 96, 24, 24):
    // the border-radius overlap rule scales them to [22.2, 22.2, 5.5, 5.5]
    // on the 27.7px band — top arcs taller than half the band, meeting the
    // bottom arcs tangentially on the fully-consumed side edges. The engine
    // normalizes at lowering, so the raw CSS values go in as written.
    let shine_h = 0.33 * BTN_H; // 27.7
    let shine_w = BTN_W - 0.875 * EM; // 258
    let shine = View::new().with_style(|s| {
        s.absolute()
            .top(0.05 * BTN_H)
            .left((BTN_W - shine_w) / 2.0)
            .width(shine_w)
            .height(shine_h)
            .corner_radii([
                Radius::Px(2.0 * EM),
                Radius::Px(2.0 * EM),
                Radius::Px(0.5 * EM),
                Radius::Px(0.5 * EM),
            ])
            .inline_gradient(
                Gradient::linear(90.0)
                    .stop(Color::rgba(255, 255, 255, 230), 0.0)
                    .stop(Color::rgba(255, 255, 255, 77), 1.0)
                    .build(),
            )
            .filter(Filter::Blur(1.0))
            // z-index: 2 — the shine washes the top of the glyphs.
            .z_index(2.0)
    });

    // `:after` — the bottom glow: height 33%, bottom 10%, width 100% − 1.25em.
    // The uniform .75em radius (36) overflows the band; the overlap rule
    // scales it to half the band height → capsule ends.
    let glow_h = 0.33 * BTN_H;
    let glow_w = BTN_W - 1.25 * EM; // 240
    let glow = View::new().with_style(|s| {
        s.absolute()
            .top(BTN_H - 0.10 * BTN_H - glow_h)
            .left((BTN_W - glow_w) / 2.0)
            .width(glow_w)
            .height(glow_h)
            .corner_radius(Radius::Px(0.75 * EM))
            .inline_gradient(
                Gradient::linear(90.0)
                    .stop(Color::rgba(255, 255, 255, 51), 0.0)
                    .stop(Color::rgba(255, 255, 255, 128), 1.0)
                    .build(),
            )
            .filter(Filter::Blur(3.0))
    });

    // The label: default button ink (black), tracked .0375em, with the
    // primary variant's blue-tinted shadow (0 .25em .2em), and the CSS
    // `.025em #000` stroke. `-webkit-text-stroke` is centered on the glyph
    // edge while our outline grows outward only, so the 1.2px CSS stroke maps
    // to 0.6px outside — a subtle fattening of the black ink.
    let button = View::new()
        .with_style(|s| {
            s.width(BTN_W)
                .height(BTN_H)
                // border-radius: 1000px — the pill idiom, as written; the
                // overlap rule scales it to half the button height.
                .corner_radius(Radius::Px(1000.0))
                // overflow: hidden clips the blurred shine/glow to the pill —
                // filter first, ancestor clip second.
                .overflow(Overflow::Hidden)
                .inline_gradient(
                    Gradient::linear(90.0)
                        .stop(Color::rgba(0, 65, 184, 159), 0.0)
                        .stop(Color::rgba(45, 115, 199, 159), 0.5)
                        .stop(Color::rgba(33, 160, 196, 159), 1.0)
                        .build(),
                )
                .box_shadow(shadows)
        })
        .text("Save")
        .font_size(EM)
        .text_color(Color::BLACK)
        .text_align(TextAlign::Center)
        .text_valign(TextValign::Center)
        .letter_spacing(0.0375 * EM)
        .text_outline(Color::BLACK, 0.025 * EM / 2.0)
        .text_blur_shadow(Color::rgba(30, 77, 161, 128), [0.0, 0.25 * EM], 0.2 * EM);
    if gel.gloss {
        button.child(shine).child(glow)
    } else {
        button
    }
}

/// Renders the gel over the body pinstripe in linear light.
fn render_gel(gel: Gel) -> Vec<u8> {
    render_gel_in(gel, wgpu::TextureFormat::Rgba8UnormSrgb)
}

/// Same fixture with an explicit render format — a raw UNORM format selects
/// gamma-sRGB compositing (`BlendSpace::of_format`), the browser behavior
/// the reference screenshot was captured under.
fn render_gel_in(gel: Gel, format: wgpu::TextureFormat) -> Vec<u8> {
    let config = lumina::backend::headless::HeadlessConfig::new(W, H).format(format);
    let mut harness = pollster::block_on(CompositorTestHarness::with_config_and_text(
        config,
        "tests/golden",
    ))
    .expect("create harness");

    // body { background: repeating-linear-gradient(#F0F0F0 0 4px, #FFF 4px 8px) }
    // — an 8px pattern with hard stops, repeated down the canvas.
    let stripe = 8.0 / H as f32;
    let root = View::new()
        .with_style(|s| {
            s.width(W as f32).height(H as f32).center().inline_gradient(
                Gradient::linear(90.0)
                    .stop(Color::rgb(0xF0, 0xF0, 0xF0), 0.0)
                    .stop(Color::rgb(0xF0, 0xF0, 0xF0), stripe / 2.0)
                    .stop(Color::WHITE, stripe / 2.0)
                    .stop(Color::WHITE, stripe)
                    .repeating()
                    .build(),
            )
        })
        .child(gel_button(gel));

    let mut tree = ViewTree::new(root).expect("tree");
    {
        // Real text measurement, so TextAlign::Center centres the label from
        // its shaped width instead of a zero fallback.
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(W as f32, H as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
        .expect("render gel")
}

/// The resting gel button: gradient pill, four stacked shadows, blurred shine
/// and glow clipped by the pill, stroked black label with a blue-tinted
/// shadow. The gloss sits inside the pill, blur and all, so past the pill's
/// edge the button draws the same frame without it. (The reference's gloss
/// never reaches the edge, so the clip itself is
/// `layer_filter::filter_blur_is_cut_by_a_clipping_ancestor`'s to show.)
#[test]
#[ignore = "requires GPU backend"]
fn gel_button_keeps_its_gloss_inside_the_pill() {
    let glossed = render_gel(RESTING);
    capture("gel/gel_button", &glossed, W, H).expect("capture");
    let bare = render_gel(Gel {
        gloss: false,
        ..RESTING
    });
    compare_renders(
        "gel/gloss_outside_the_pill",
        &keep(&bare, false),
        &keep(&glossed, false),
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("the gloss draws nothing past the pill");
    let inside = compare_renders(
        "gel/gloss_inside_the_pill",
        &keep(&bare, true),
        &keep(&glossed, true),
        W,
        H,
        Fuzz::EXACT,
    );
    assert!(inside.is_err(), "the gloss draws nothing inside the pill");
}

/// The same resting button composited in gamma sRGB, the browser-parity
/// mode: the target stores colours encoded and blends them as stored, so the
/// translucent body keeps the saturation linear light washes out (§7.3 item
/// 11: body over white reads (96,136,211), not (168,174,215)).
#[test]
#[ignore = "requires GPU backend"]
fn gel_button_in_gamma_keeps_its_body_saturated() {
    let gamma = render_gel_in(RESTING, wgpu::TextureFormat::Rgba8Unorm);
    capture("gel/gel_button_srgb", &gamma, W, H).expect("capture");
    let linear = render_gel(RESTING);

    // The canvas's top-left corner, beyond every shadow's reach, holds the
    // pinstripe's #F0F0F0 and white rows as their own bytes: a gamma target
    // stores colours encoded.
    for (y, stripe) in [(1, 0xF0), (5, 0xFF)] {
        let i = (y * W * 4) as usize + 4;
        assert_eq!(
            gamma[i..i + 3],
            [stripe; 3],
            "the pinstripe at row {y} in gamma"
        );
    }

    // 20 px into the pill at mid-height: body, clear of the label and gloss.
    let saturation = |pixels: &[u8]| {
        let i = ((H / 2 * W + 42) * 4) as usize;
        let rgb = &pixels[i..i + 3];
        rgb.iter().max().unwrap_or(&0) - rgb.iter().min().unwrap_or(&0)
    };
    assert!(
        saturation(&gamma) > saturation(&linear) + 20,
        "the body's saturation is {} in gamma and {} in linear light",
        saturation(&gamma),
        saturation(&linear)
    );
}

/// `:focus` pushes a fifth shadow, a soft blue glow, onto the stack. Outer
/// shadows paint only outside the pill, so inside it focus changes nothing,
/// and beside it the glow turns the background blue.
#[test]
#[ignore = "requires GPU backend"]
fn gel_focus_glows_outside_the_pill_only() {
    let resting = render_gel(RESTING);
    let focused = render_gel(Gel {
        focused: true,
        ..RESTING
    });
    capture("gel/gel_button_focus", &focused, W, H).expect("capture");
    compare_renders(
        "gel/focus_inside_the_pill",
        &keep(&resting, true),
        &keep(&focused, true),
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("focus changes nothing inside the pill");

    // 6 px beside the pill at mid-height, either side.
    let blueness = |pixels: &[u8], x: u32| {
        let i = ((H / 2 * W + x) * 4) as usize;
        i32::from(pixels[i + 2]) - i32::from(pixels[i])
    };
    let (left, right) = ((W - BTN_W as u32) / 2 - 6, (W + BTN_W as u32) / 2 + 5);
    for x in [left, right] {
        assert!(
            blueness(&focused, x) > blueness(&resting, x) + 5,
            "beside the pill at x = {x}, focus leaves blue minus red at {} (resting {})",
            blueness(&focused, x),
            blueness(&resting, x)
        );
    }
}
