//! A filter layer whose chain changes nothing draws its subtree as is.
//!
//! A filtered subtree renders into a layer of its own, runs its chain there,
//! and composites the result back into the frame. With every filter in the
//! chain an identity, the layer must reproduce the subtree drawn directly:
//! same place, same edges, same alpha. Every hop into and out of the layer
//! converts between logical and device pixels, which scale 1 cannot catch,
//! so each scene runs at 1×, 1.5× and 2×.
//!
//! The comparison allows two levels per channel: the layer stores its content
//! once before compositing it, and that quantisation is the only difference
//! an identity chain is entitled to. A misplaced, rescaled or doubly
//! premultiplied layer misses by far more.

use lumina::api::{Color, Filter, FilterChain, Position, Style, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::{HeadlessConfig, HeadlessContext, Overflow, Radius};

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 300.0;
const SCALES: [f32; 3] = [1.0, 1.5, 2.0];
const TOLERANCE: u8 = 2;
const DEBUG_DIR: &str = "target/golden-debug/filter_identity";
/// The key of the filtered view in every scene.
const KEY: &str = "filtered";

const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.08,
    b: 0.1,
    a: 1.0,
};

/// The identity chains: one folded colour pass, and one spatial pass with a
/// padded layer.
fn identity_chains() -> [(&'static str, FilterChain); 2] {
    [
        ("colour", FilterChain::new(Filter::Brightness(1.0))),
        (
            "spatial",
            FilterChain::new(Filter::DropShadow {
                offset: [3.0, 4.0],
                blur: 6.0,
                color: Color::TRANSPARENT,
            }),
        ),
    ]
}

/// A window-sized root that clips, as every app's scroll viewport does, over
/// stripes that show any misplaced or mis-blended pixel.
fn root(children: Vec<View>) -> View {
    let stripes = (0..8).map(|i| {
        let shade = if i % 2 == 0 { 0.8 } else { 0.3 };
        View::new().style(
            Style::new()
                .width(WIDTH / 8.0)
                .height(HEIGHT)
                .background(Color::srgb(shade, 0.5, 1.0 - shade)),
        )
    });
    View::new()
        .style(
            Style::new()
                .width(WIDTH)
                .height(HEIGHT)
                .row()
                .overflow(Overflow::Hidden),
        )
        .children(stripes.chain(children).collect::<Vec<_>>())
}

/// The view under test at `(left, top)`: a rounded, bordered, shadowed card
/// with a label and an inset painted over its surface, filtered by `chain`.
fn card(left: f32, top: f32, background: Color, chain: Option<&FilterChain>) -> View {
    let mut style = Style::new()
        .position(Position::Absolute)
        .left(left)
        .top(top)
        .width(160.0)
        .height(90.0)
        .corner_radius(Radius::Px(14.0))
        .border(2.0, Color::WHITE)
        .shadow(8.0, Color::BLACK.with_alpha(0.5), [0.0, 3.0])
        .background(background)
        .text_color(Color::WHITE);
    if let Some(chain) = chain {
        style = style.filter(chain.clone());
    }
    View::new()
        .key(KEY)
        .style(style)
        .child(View::new().text("Filtered").font_size(15.0))
        .child(
            View::new().style(
                Style::new()
                    .position(Position::Absolute)
                    .left(100.5)
                    .top(50.25)
                    .width(40.0)
                    .height(24.0)
                    .corner_radius(Radius::Px(5.0))
                    .background(Color::srgb(0.95, 0.8, 0.2)),
            ),
        )
}

fn red() -> Color {
    Color::srgb(0.85, 0.15, 0.15)
}

/// The card at a fractional position, over the stripes.
fn on_stripes(chain: Option<&FilterChain>) -> View {
    root(vec![card(40.5, 30.25, red(), chain)])
}

/// The card crossing the corner of a rounded clip, which cuts its layer. Its
/// label stays inside: text reaching the arc is cut at the clip's bounding
/// rect when drawn directly, which is not what this scene is about.
fn in_rounded_clip(chain: Option<&FilterChain>) -> View {
    root(vec![
        View::new()
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .left(120.25)
                    .top(70.5)
                    .width(200.0)
                    .height(150.0)
                    .corner_radius(Radius::Px(30.0))
                    .overflow(Overflow::Hidden),
            )
            .child(card(100.0, 100.0, red(), chain)),
    ])
}

/// A translucent card, whose layer carries alpha into the composite.
fn translucent(chain: Option<&FilterChain>) -> View {
    root(vec![card(
        90.75,
        60.5,
        Color::srgb(0.1, 0.3, 0.9).with_alpha(0.55),
        chain,
    )])
}

/// A context at `scale` and `scene` laid out in it.
fn laid_out(scale: f32, scene: View) -> (HeadlessContext, ViewTree) {
    let physical = |logical: f32| (logical * scale).ceil() as u32;
    let config = HeadlessConfig::new(physical(WIDTH), physical(HEIGHT)).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");
    ctx.compositor_mut().set_scale_factor(scale);
    let mut tree = ViewTree::new(scene).expect("tree");
    tree.set_scale_factor(scale);
    ctx.layout_view_tree(&mut tree, WIDTH, HEIGHT, 0.0)
        .expect("layout");
    (ctx, tree)
}

/// Renders `scene` with each identity chain on [`KEY`] and without a filter,
/// at every scale, and asserts the filtered frames are the unfiltered one.
fn assert_identity_chains_change_nothing(name: &str, scene: fn(Option<&FilterChain>) -> View) {
    for scale in SCALES {
        let (mut ctx, direct_tree) = laid_out(scale, scene(None));
        let direct = ctx
            .render_clipped_view_tree(&direct_tree, CLEAR)
            .expect("direct render");
        for (chain_name, chain) in identity_chains() {
            let mut tree = ViewTree::new(scene(Some(&chain))).expect("tree");
            tree.set_scale_factor(scale);
            ctx.layout_view_tree(&mut tree, WIDTH, HEIGHT, 0.0)
                .expect("layout");
            let layered = tree
                .generate_clipped_scene_uncached(&InteractionContext::new(), 0.0)
                .quad_groups
                .iter()
                .filter_map(|group| group.filter.as_ref())
                .any(|filter| !filter.is_fade());
            assert!(layered, "{name}: the {chain_name} chain drew no layer");
            let filtered = ctx
                .render_clipped_view_tree(&tree, CLEAR)
                .expect("filtered render");
            crate::common::assert_renders_agree(
                &format!("{name}_{chain_name}_{scale}x"),
                ("direct", &direct),
                ("filtered", &filtered),
                ctx.dimensions(),
                TOLERANCE,
                DEBUG_DIR,
            );
        }
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn an_identity_filter_draws_its_subtree_as_is() {
    assert_identity_chains_change_nothing("on_stripes", on_stripes);
}

#[test]
#[ignore = "requires GPU backend"]
fn an_identity_filter_cut_by_a_rounded_clip_draws_its_subtree_as_is() {
    assert_identity_chains_change_nothing("in_rounded_clip", in_rounded_clip);
}

#[test]
#[ignore = "requires GPU backend"]
fn an_identity_filter_over_translucency_draws_its_subtree_as_is() {
    assert_identity_chains_change_nothing("translucent", translucent);
}
