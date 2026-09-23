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
//! Two stored goldens pin the composited bytes (regenerate with
//! `UPDATE_GOLDEN=1`): the resting button and the `:focus` state (the fifth,
//! glow shadow pushed onto the same stack — nothing else changes).

use lumina::api::{Color, Filter, Overflow, TextAlign, TextValign, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{Gradient, Radius, Shadow};

/// 1em in px — the reference's `font-size: 3rem`.
const EM: f32 = 48.0;
/// Button box: width fits "Save" + `padding: 0 2em`; height is the CSS 1.75em.
const BTN_W: f32 = 300.0;
const BTN_H: f32 = 1.75 * EM; // 84
/// Canvas: the button plus room for the drop shadow (offset .375em + blur .5em).
const W: u32 = 344;
const H: u32 = 152;

/// The gel button as a `View` subtree, straight from the CSS reference.
/// `focused` pushes the fifth (focus-glow) shadow onto the stack — CSS
/// `:focus` is exactly "one more `Shadow`", nothing else changes.
fn gel_button(focused: bool) -> View {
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
    if focused {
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
    View::new()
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
        .text_blur_shadow(Color::rgba(30, 77, 161, 128), [0.0, 0.25 * EM], 0.2 * EM)
        .child(shine)
        .child(glow)
}

/// Renders the gel over the body pinstripe and compares against `golden_name`.
fn render_gel(golden_name: &str, focused: bool) {
    render_gel_in(golden_name, focused, wgpu::TextureFormat::Rgba8UnormSrgb);
}

/// Same fixture with an explicit render format — a raw UNORM format selects
/// gamma-sRGB compositing (`BlendSpace::of_format`), the browser behavior
/// the reference screenshot was captured under.
fn render_gel_in(golden_name: &str, focused: bool, format: wgpu::TextureFormat) {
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
        .child(gel_button(focused));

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
    let result = harness
        .render_clipped_groups_and_compare(golden_name, &scene.quad_groups, wgpu::Color::WHITE)
        .expect("render gel");

    assert!(
        result.matches,
        "{golden_name} regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );
}

/// The resting gel button: gradient pill, four stacked shadows, blurred shine
/// and glow clipped by the pill, stroked black label with a blue-tinted shadow.
#[test]
#[ignore = "requires GPU backend"]
fn golden_gel_button() {
    render_gel("gel/gel_button", false);
}

/// The same resting button composited in gamma sRGB — the browser-parity
/// mode. Its body saturation and shine translucency match the reference
/// browser screenshot instead of linear light's washed-out rendering
/// (§7.3 item 11: body over white reads (96,136,211), not (168,174,215)).
#[test]
#[ignore = "requires GPU backend"]
fn golden_gel_button_srgb() {
    render_gel_in(
        "gel/gel_button_srgb",
        false,
        wgpu::TextureFormat::Rgba8Unorm,
    );
}

/// `:focus` — the same button with the fifth shadow (a soft blue outer glow)
/// pushed onto the stack.
#[test]
#[ignore = "requires GPU backend"]
fn golden_gel_button_focus() {
    render_gel("gel/gel_button_focus", true);
}
