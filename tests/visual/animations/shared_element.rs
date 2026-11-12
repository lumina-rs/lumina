//! Shared-element transitions: hero morphs across a rebuild and a screen push.
//!
//! Frames of the card → detail morph, rendered through
//! `render_clipped_view_tree` (the path with the rounded morph clip and the
//! shared-element phase) while `update_shared_transition` drives the spring
//! as the frame loop does.
//!
//! The flight is public: `SharedElementMorph::sample` at the transition's
//! progress gives the container's rect, corners and background, and the
//! rect-maps that carry each endpoint's frozen content onto it. So each frame
//! is checked against it: outside the container only the page shows (the
//! live destination stays hidden), and inside, clear of text, the two
//! endpoints' own backgrounds cross-fade over the container. Fixtures carry
//! text so the text lanes morph too; how the scaled, cross-fading labels look
//! is for review.

use std::cmp::Ordering;

use lumina::Space;
use lumina::api::TransitionContent;
use lumina::layout::{
    FrozenFragment, LayerTransform, MorphFrame, Rect, SharedElementMorph, SharedElementSnapshot,
};

use super::*;

const HERO_W: u32 = 320;
const HERO_H: u32 = 240;
const HERO_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.09,
    b: 0.11,
    a: 1.0,
};
/// Slow enough that ten frames at 20 fps sweep the whole flight.
const HERO_SPRING: Transition = Transition::spring(Duration::from_millis(500), 0.0);

fn card_page() -> Color {
    Color::srgb(0.16, 0.13, 0.19)
}

fn detail_page() -> Color {
    Color::rgb(26, 41, 38)
}

/// The old route: a small red rounded card with a label, top-left.
fn hero_card_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(card_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(110.0)
                        .height(52.0)
                        .background(Color::srgb(0.85, 0.25, 0.25))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(10.0))
                })
                .child(
                    View::new()
                        .text("Card")
                        .font_size(15.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// The new route: a wide blue square-cornered header with a larger label,
/// lower down.
fn hero_detail_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(detail_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(100.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(300.0)
                        .height(120.0)
                        .background(Color::srgb(0.20, 0.35, 0.85))
                        .padding(Space::Px(14.0))
                })
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                ),
        )
}

fn hero_ctx() -> HeadlessContext {
    let config = HeadlessConfig::new(HERO_W, HERO_H).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("context")
}

fn hero_layout(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let measurer = ctx
        .compositor_mut()
        .text_renderer_mut()
        .expect("text renderer");
    tree.compute_layout_with_text(HERO_W as f32, HERO_H as f32, measurer)
        .expect("layout");
}

/// Generates `tree`'s scene into its fragment cache, as the frame loop does
/// each frame.
fn warm_cache(ctx: &HeadlessContext, tree: &mut ViewTree) {
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );
}

/// A tree showing `from`, mid-rebuild to `to` with a shared-element
/// transition armed, in the state a live app is in one frame after the
/// rebuild: the destination's content bound.
fn hero_rebuild(ctx: &mut HeadlessContext, from: View, to: View) -> ViewTree {
    let mut tree = ViewTree::new(from).expect("tree");
    hero_layout(ctx, &mut tree);
    warm_cache(ctx, &mut tree);

    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(to).expect("set_root");
    hero_layout(ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, HERO_CLEAR)
        .expect("warm render");
    warm_cache(ctx, &mut tree);
    tree
}

/// A tree whose screen pushes from `outgoing` to `incoming`, the hero
/// auto-matched between them.
fn hero_push(ctx: &mut HeadlessContext, outgoing: View, incoming: View) -> ViewTree {
    use lumina::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

    let mut outgoing = ViewTree::new(outgoing).expect("outgoing tree");
    hero_layout(ctx, &mut outgoing);
    let mut incoming = ViewTree::new(incoming).expect("incoming tree");
    hero_layout(ctx, &mut incoming);
    let mut main = ViewTree::new(View::new().with_style(|s| {
        s.background(push_ground())
            .width_percent(100.0)
            .height_percent(100.0)
    }))
    .expect("main tree");
    hero_layout(ctx, &mut main);

    main.begin_screen_transition(ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        HERO_SPRING,
    ));
    assert!(
        main.shared_transition().is_some(),
        "screen push should auto-match the tagged hero"
    );
    main
}

/// The main tree's own background, under both screens.
fn push_ground() -> Color {
    Color::srgb(0.08, 0.09, 0.11)
}

/// The page beside a hero riding a push at `progress`: the incoming screen
/// slides in from the trailing edge over the outgoing one, which dims by up
/// to 8% beneath it. `None` on the seam between them.
fn push_page(progress: f32) -> impl Fn(u32) -> Option<Color> {
    let seam = HERO_W as f32 * (1.0 - progress);
    let alpha = 1.0 - 0.08 * progress;
    let (page, ground) = (card_page(), push_ground());
    let mix = |a: f32, b: f32| a * alpha + b * (1.0 - alpha);
    let outgoing = Color::linear(
        mix(page.r, ground.r),
        mix(page.g, ground.g),
        mix(page.b, ground.b),
        1.0,
    );
    move |x: u32| {
        let px = x as f32 + 0.5;
        if px < seam - 1.0 {
            Some(outgoing)
        } else if px > seam + 1.0 {
            Some(detail_page())
        } else {
            None
        }
    }
}

/// One frame of a flight: what `tree` drew and the morph it drew it from.
struct HeroFrame {
    pixels: Vec<u8>,
    progress: f32,
    morph: SharedElementMorph,
}

impl HeroFrame {
    /// Renders `tree` and reads its flight.
    fn render(ctx: &mut HeadlessContext, tree: &ViewTree) -> Self {
        let pixels = ctx
            .render_clipped_view_tree(tree, HERO_CLEAR)
            .expect("render");
        let transition = tree
            .shared_transition()
            .expect("a shared-element transition is in flight");
        Self {
            pixels,
            progress: transition.progress,
            morph: transition.morphs.first().expect("the hero matched").clone(),
        }
    }

    fn sample(&self) -> MorphFrame {
        self.morph.sample(self.progress)
    }
}

/// Ticks the shared-element (and any screen) transition and renders
/// `FRAME_COUNT` frames, collecting each for review under `name`.
fn hero_frames(ctx: &mut HeadlessContext, tree: &mut ViewTree, name: &str) -> Vec<HeroFrame> {
    let dt = 1.0 / FPS;
    (0..FRAME_COUNT)
        .map(|frame| {
            tree.update_screen_transition(dt);
            tree.update_shared_transition(dt);
            let hero = HeroFrame::render(ctx, tree);
            capture(
                &format!("animations/{name}_{frame:02}"),
                &hero.pixels,
                HERO_W,
                HERO_H,
            )
            .expect("capture");
            hero
        })
        .collect()
}

/// Signed distance from `(px, py)` to a rounded rect with corner radii
/// `[top-left, top-right, bottom-right, bottom-left]`; negative inside.
fn rounded_rect_distance(rect: Rect, radii: [f32; 4], px: f32, py: f32) -> f32 {
    let (dx, dy) = (
        px - (rect.x + rect.width / 2.0),
        py - (rect.y + rect.height / 2.0),
    );
    let radius = match (dx >= 0.0, dy >= 0.0) {
        (false, false) => radii[0],
        (true, false) => radii[1],
        (true, true) => radii[2],
        (false, true) => radii[3],
    };
    let qx = dx.abs() - rect.width / 2.0 + radius;
    let qy = dy.abs() - rect.height / 2.0 + radius;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

/// Where an endpoint's text runs land under its rect-map, as `[x0, y0, x1,
/// y1]`. Glyphs scale with the map's vertical factor.
fn text_rects(fragment: &FrozenFragment, map: &LayerTransform) -> Vec<[f32; 4]> {
    fragment
        .text
        .iter()
        .map(|text| {
            let mut mapped = text.clone();
            map.apply_text(&mut mapped);
            let glyph_scale = map.scale[1];
            [
                mapped.x,
                mapped.y,
                mapped.x + text.width * glyph_scale,
                mapped.y + text.height * glyph_scale,
            ]
        })
        .collect()
}

/// Where an endpoint's content quads (all but its own background) land under
/// its rect-map, as `[x0, y0, x1, y1]`, wide enough for any rotation.
fn content_rects(end: &SharedElementSnapshot, map: &LayerTransform) -> Vec<[f32; 4]> {
    let own = |quad: &Quad| {
        quad.size == [end.bounds.width, end.bounds.height]
            && quad.position[..2] == [end.bounds.x, end.bounds.y]
    };
    end.fragment
        .quads
        .iter()
        .filter(|quad| !own(quad))
        .map(|quad| {
            let mut mapped = quad.clone();
            map.apply_quad(&mut mapped);
            let [w, h] = mapped.size;
            let (cx, cy) = (mapped.position[0] + w / 2.0, mapped.position[1] + h / 2.0);
            let reach = w.hypot(h) / 2.0;
            [cx - reach, cy - reach, cx + reach, cy + reach]
        })
        .collect()
}

fn inside([x0, y0, x1, y1]: [f32; 4], px: f32, py: f32) -> bool {
    px > x0 && px < x1 && py > y0 && py < y1
}

/// The colour inside the container clear of text. Each endpoint's content
/// flattens into its own layer; the two layers sum at their cross-fade
/// weights (`plus-lighter`) and cover the container by as much as that sum,
/// so where both endpoints' opaque backgrounds lie the container is hidden
/// and the weights alone mix them.
fn hero_interior(hero: &HeroFrame) -> Color {
    let sample = hero.sample();
    let (from, to) = (sample.from_xform.opacity, sample.to_xform.opacity);
    let (f, t, c) = (
        hero.morph.from.background,
        hero.morph.to.background,
        sample.background,
    );
    let mix = |f: f32, t: f32, c: f32| from * f + to * t + (1.0 - from - to) * c;
    Color::linear(
        mix(f.r, t.r, c.r),
        mix(f.g, t.g, c.g),
        mix(f.b, t.b, c.b),
        1.0,
    )
}

/// Checks a hero frame against its flight: every pixel more than a pixel
/// outside the container is `page(x)` (`None` where the page itself is
/// mid-edge), and every pixel more than a pixel inside it, clear of the
/// endpoints' text and content and of the corners their backgrounds round, is
/// [`hero_interior`]. Returns how many pixels inside each endpoint's text
/// differ visibly from the interior: the labels' ink.
fn assert_hero_frame(
    hero: &HeroFrame,
    page: &dyn Fn(u32) -> Option<Color>,
    what: &str,
) -> [usize; 2] {
    let sample = hero.sample();
    let texts = [
        text_rects(&hero.morph.from.fragment, &sample.from_xform),
        text_rects(&hero.morph.to.fragment, &sample.to_xform),
    ];
    let skipped: Vec<[f32; 4]> = texts
        .iter()
        .flatten()
        .copied()
        .chain(content_rects(&hero.morph.from, &sample.from_xform))
        .chain(content_rects(&hero.morph.to, &sample.to_xform))
        .map(|[x0, y0, x1, y1]| [x0 - 3.0, y0 - 3.0, x1 + 3.0, y1 + 3.0])
        .collect();
    // An endpoint's background keeps its own corner radii under its map, and
    // the container clips it to the container's: leave every corner, out to
    // the largest of those radii, to the pixels' coverage.
    let corner = hero
        .morph
        .from
        .corner_radii
        .into_iter()
        .chain(hero.morph.to.corner_radii)
        .chain(sample.corner_radii)
        .fold(0.0_f32, f32::max)
        + 1.0;
    let rect = sample.rect;
    let interior = encode(hero_interior(hero));

    let mut ink = [0; 2];
    for y in 0..HERO_H {
        for x in 0..HERO_W {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let actual = rgb(&hero.pixels, HERO_W, x, y);
            let distance = rounded_rect_distance(rect, sample.corner_radii, px, py);
            if distance > 1.0 {
                if let Some(page) = page(x) {
                    assert!(
                        near(actual, encode(page), 1),
                        "{what}: pixel ({x}, {y}) outside the container is {actual:?}, the page \
                         {:?}",
                        encode(page)
                    );
                }
                continue;
            }
            if distance > -1.0 {
                continue;
            }
            for (lane, rects) in texts.iter().enumerate() {
                if rects.iter().any(|&r| inside(r, px, py)) && !near(actual, interior, 16) {
                    ink[lane] += 1;
                }
            }
            let in_corner = (px < rect.x + corner || px > rect.x + rect.width - corner)
                && (py < rect.y + corner || py > rect.y + rect.height - corner);
            if in_corner || skipped.iter().any(|&r| inside(r, px, py)) {
                continue;
            }
            assert!(
                near(actual, interior, 2),
                "{what}: pixel ({x}, {y}) inside the container is {actual:?}, the cross-fade \
                 {interior:?}"
            );
        }
    }
    ink
}

/// While both endpoints show, both labels carry ink.
fn assert_both_labels_ink(hero: &HeroFrame, ink: [usize; 2], what: &str) {
    let sample = hero.sample();
    for (lane, alpha) in [sample.from_xform.opacity, sample.to_xform.opacity]
        .into_iter()
        .enumerate()
    {
        if alpha > 0.2 {
            assert!(
                ink[lane] > 20,
                "{what}: the {} label shows {} inked pixels at opacity {alpha}",
                ["card", "detail"][lane],
                ink[lane]
            );
        }
    }
}

/// The frame with everything but the container's inside, more than a pixel
/// in from its outline, blacked out.
fn within_container(hero: &HeroFrame) -> Vec<u8> {
    let sample = hero.sample();
    let mut pixels = hero.pixels.clone();
    for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (
            (i as u32 % HERO_W) as f32 + 0.5,
            (i as u32 / HERO_W) as f32 + 0.5,
        );
        if rounded_rect_distance(sample.rect, sample.corner_radii, x, y) > -1.0 {
            pixel.copy_from_slice(&[0, 0, 0, 255]);
        }
    }
    pixels
}

/// The card → detail morph across a rebuild: the red rounded card grows
/// into the blue square header, its silhouette continuous (radius 14 → 0,
/// background red → blue) while "Card" fades out and "Detail" fades in. The
/// hidden live destination never draws, so outside the container only the
/// detail page shows.
#[test]
#[ignore = "requires GPU backend"]
fn shared_element_morphs_the_card_into_the_header() {
    let mut ctx = hero_ctx();
    let mut tree = hero_rebuild(&mut ctx, hero_card_route(), hero_detail_route());
    let frames = hero_frames(&mut ctx, &mut tree, "shared_element_morph");

    let mut flown = 0.0;
    for (frame, hero) in frames.iter().enumerate() {
        assert!(hero.progress > flown, "frame {frame}: the flight stalls");
        flown = hero.progress;
        let what = format!("morph frame {frame}");
        let ink = assert_hero_frame(hero, &|_| Some(detail_page()), &what);
        assert_both_labels_ink(hero, ink, &what);
    }
    assert!(flown > 0.95, "ten frames sweep the flight: {flown}");
}

/// The paragraph both relayout endpoints carry: long enough to wrap to many
/// lines in the narrow card and two in the wide header.
const HERO_PARA: &str = "A shared element morph that reflows its paragraph line by line";

/// Line height of [`HERO_PARA`].
const HERO_PARA_LINE: f32 = 20.0;

/// Padding inside the relayout hero at both endpoints.
const HERO_RELAYOUT_PADDING: f32 = 12.0;

/// Relayout old route: a narrow card whose paragraph wraps to many lines.
fn hero_relayout_card_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(card_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .transition_content(TransitionContent::Relayout)
                .with_style(|s| {
                    s.width(120.0)
                        .background(Color::srgb(0.85, 0.25, 0.25))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(HERO_RELAYOUT_PADDING))
                        .column()
                })
                .child(hero_paragraph()),
        )
}

/// Relayout new route: a wide header whose same paragraph wraps to two lines.
fn hero_relayout_detail_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(detail_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(90.0)))
        .child(
            View::new()
                .transition_id("hero")
                .transition_content(TransitionContent::Relayout)
                .with_style(|s| {
                    s.width(300.0)
                        .background(Color::srgb(0.20, 0.35, 0.85))
                        .padding(Space::Px(HERO_RELAYOUT_PADDING))
                        .column()
                })
                .child(hero_paragraph()),
        )
}

fn hero_paragraph() -> View {
    View::new()
        .text(HERO_PARA)
        .wrap()
        .font_size(15.0)
        .line_height(HERO_PARA_LINE)
        .text_color(Color::WHITE)
}

/// How many lines an endpoint's relaid paragraph wraps to, and its widest.
fn paragraph_lines(fragment: &FrozenFragment) -> (u32, f32) {
    let text = fragment
        .text
        .iter()
        .find(|text| text.text == HERO_PARA)
        .expect("the endpoint carries the paragraph");
    ((text.height / HERO_PARA_LINE).round() as u32, text.width)
}

/// A text-heavy hero opted into per-frame relayout: both endpoints re-lay
/// their paragraph out inside the interpolated box every frame (tick →
/// layout → render), so it reflows line by line as the box widens instead of
/// stretching two frozen copies. The container still morphs (red rounded →
/// blue square).
#[test]
#[ignore = "requires GPU backend"]
fn relayout_hero_reflows_its_paragraph_as_the_box_widens() {
    let mut ctx = hero_ctx();
    let mut tree = hero_rebuild(
        &mut ctx,
        hero_relayout_card_route(),
        hero_relayout_detail_route(),
    );

    let dt = 1.0 / FPS;
    let mut lines = [u32::MAX; 2];
    for frame in 0..FRAME_COUNT {
        // Relayout heroes reflow at the layout tail, so the sequence needs the
        // per-frame layout a cross-fade can skip.
        tree.update_shared_transition(dt);
        hero_layout(&mut ctx, &mut tree);
        let hero = HeroFrame::render(&mut ctx, &tree);
        capture(
            &format!("animations/shared_element_relayout_{frame:02}"),
            &hero.pixels,
            HERO_W,
            HERO_H,
        )
        .expect("capture");

        let what = format!("relayout frame {frame}");
        let inner = hero.sample().rect.width - 2.0 * HERO_RELAYOUT_PADDING;
        for (lane, end) in [&hero.morph.from, &hero.morph.to].into_iter().enumerate() {
            let (count, widest) = paragraph_lines(&end.fragment);
            assert!(
                count <= lines[lane],
                "{what}: endpoint {lane} rewraps to more lines ({count}) as the box widens"
            );
            // The scratch tree lays out at the box's exact width and rounds
            // its edges to whole pixels, as every layout does.
            assert!(
                widest <= inner + 1.0,
                "{what}: endpoint {lane}'s {widest} px paragraph overflows the {inner} px box"
            );
            lines[lane] = count;
        }
        assert_eq!(
            paragraph_lines(&hero.morph.from.fragment).0,
            paragraph_lines(&hero.morph.to.fragment).0,
            "{what}: the endpoints, alike inside, wrap alike"
        );
        assert_hero_frame(&hero, &|_| Some(detail_page()), &what);
    }
    assert_eq!(
        lines,
        [2, 2],
        "the paragraph ends on the header's two lines"
    );
}

/// The hero riding a screen push: both screens slide on the hero's spring
/// (the outgoing one parallaxing and dimming beneath) while the card flies
/// from the outgoing screen's layout to the incoming one's, above both, with
/// both live copies hidden. The flight is the rebuild morph's, pixel for
/// pixel, inside the container.
#[test]
#[ignore = "requires GPU backend"]
fn shared_element_rides_a_screen_push() {
    let mut ctx = hero_ctx();
    let mut tree = hero_push(&mut ctx, hero_card_route(), hero_detail_route());
    let frames = hero_frames(&mut ctx, &mut tree, "shared_element_push");

    let mut morph_ctx = hero_ctx();
    let mut morph_tree = hero_rebuild(&mut morph_ctx, hero_card_route(), hero_detail_route());
    let dt = 1.0 / FPS;
    for (frame, hero) in frames.iter().enumerate() {
        let what = format!("push frame {frame}");
        let ink = assert_hero_frame(hero, &push_page(hero.progress), &what);
        assert_both_labels_ink(hero, ink, &what);

        morph_tree.update_shared_transition(dt);
        let morph = HeroFrame::render(&mut morph_ctx, &morph_tree);
        assert_eq!(
            morph.progress, hero.progress,
            "{what}: the push flies the rebuild's spring"
        );
        compare_renders(
            &format!("animations/shared_element_push_{frame:02}_flight"),
            &within_container(&morph),
            &within_container(hero),
            HERO_W,
            HERO_H,
            Fuzz::EXACT,
        )
        .expect("the hero flies as it does across a rebuild");
    }
}

/// The shadowed old route: an elevated white card on a warm light page,
/// light so the elevation is what shows.
fn hero_card_route_shadowed() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.92, 0.91, 0.89))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(110.0)
                        .height(52.0)
                        .background(Color::srgb(0.99, 0.98, 0.97))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(10.0))
                        .shadow(10.0, Color::rgb(26, 20, 15).with_alpha(0.45), [0.0, 5.0])
                })
                .child(
                    View::new()
                        .text("Card")
                        .font_size(15.0)
                        .text_color(Color::srgb(0.15, 0.13, 0.11)),
                ),
        )
}

fn shadowed_detail_page() -> Color {
    Color::rgb(224, 230, 235)
}

/// The shadowed new route: a wide floating header with a larger, cooler
/// shadow on a cool light page.
fn hero_detail_route_shadowed() -> View {
    View::new()
        .with_style(|s| {
            s.background(shadowed_detail_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(100.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(300.0)
                        .height(120.0)
                        .background(Color::srgb(0.97, 0.98, 1.0))
                        .padding(Space::Px(14.0))
                        .shadow(28.0, Color::srgba(0.05, 0.08, 0.2, 0.35), [0.0, 14.0])
                })
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::rgb(26, 31, 51)),
                ),
        )
}

/// An elevated hero casts one shadow, the container's, interpolated from
/// the card's (blur 10, offset 5) to the header's (blur 28, offset 14): the
/// endpoints' own silhouette shadows are stripped, so nothing darkens twice.
/// Outside the container each frame equals the page with a single quad of
/// the container's geometry casting the sampled shadow.
#[test]
#[ignore = "requires GPU backend"]
fn shared_element_casts_one_interpolated_shadow() {
    let mut ctx = hero_ctx();
    let mut tree = hero_rebuild(
        &mut ctx,
        hero_card_route_shadowed(),
        hero_detail_route_shadowed(),
    );
    let frames = hero_frames(&mut ctx, &mut tree, "shared_element_shadow");

    for (frame, hero) in frames.iter().enumerate() {
        let what = format!("shadow frame {frame}");
        let sample = hero.sample();
        assert_eq!(sample.box_shadows.len(), 1, "{what}: one shadow");
        let page = Quad::new()
            .at(0.0, 0.0)
            .size(HERO_W as f32, HERO_H as f32)
            .color(shadowed_detail_page());
        let mut container = Quad::new()
            .at(sample.rect.x, sample.rect.y)
            .size(sample.rect.width, sample.rect.height)
            .color(sample.background)
            .corner_radii(sample.corner_radii);
        container.style.box_shadows = sample.box_shadows.clone();
        let quads = [page, container];
        let cast = ctx
            .frame(HERO_CLEAR)
            .quads(&quads)
            .render()
            .expect("render");
        let outside = |pixels: &[u8]| {
            let mut pixels = pixels.to_vec();
            for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (
                    (i as u32 % HERO_W) as f32 + 0.5,
                    (i as u32 / HERO_W) as f32 + 0.5,
                );
                if rounded_rect_distance(sample.rect, sample.corner_radii, x, y) <= 1.0 {
                    pixel.copy_from_slice(&[0, 0, 0, 255]);
                }
            }
            pixels
        };
        compare_renders(
            &format!("animations/shared_element_shadow_{frame:02}_outside"),
            &outside(&cast),
            &outside(&hero.pixels),
            HERO_W,
            HERO_H,
            Fuzz::EXACT,
        )
        .expect("outside the container, one quad casts the shadow");
        assert_hero_frame(hero, &|_| None, &what);
    }
}

/// An isolated sum whose layers hold one content and weigh 1 between them is
/// that content, to within a level: a label both ends of a cross-fade share
/// holds still through it. The ramp spans every level of each channel, and
/// the weights include an uneven split a flight passes through.
///
/// Not byte for byte: each layer flattens into 8-bit sRGB scratch that the
/// GPU reads back to within half a level (`common::filter::srgb_read_error`),
/// and the half-float sum rounds by under a thirtieth of a level per layer.
/// That keeps even ten layers within 0.9 of a level of the content's byte,
/// which an encode good to 0.6 of a level stores as the byte or one beside
/// it. A read on the edge of its byte's interval lands either side: an RTX
/// 5090 reads byte 251 as the very value its encode splits 250 from 251 at.
///
/// The sums of three and of ten layers are what an 8-bit sum fails: it
/// rounds again after every layer it adds, which two layers keep within a
/// level but three take to two levels and ten to six.
#[test]
#[ignore = "requires GPU backend"]
fn an_isolated_sum_of_one_content_is_that_content() {
    use lumina::layout::{ClippedQuadGroup, IsolatedLayer};

    const W: u32 = 256;
    const H: u32 = 16;
    let ramp = || {
        Quad::new()
            .at(0.0, 0.0)
            .size(W as f32, H as f32)
            .gradient(Color::BLACK, Color::rgb(255, 200, 120))
            .gradient_angle_degrees(0.0)
    };
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    let plain = harness
        .render_clipped_groups(
            &[ClippedQuadGroup {
                quads: vec![ramp()],
                ..Default::default()
            }],
            wgpu::Color::BLACK,
        )
        .expect("render");

    let layer = |id: u64, weight: f32, last: bool| ClippedQuadGroup {
        quads: vec![ramp()],
        isolated_layer: Some(IsolatedLayer {
            sum: 1,
            id,
            bounds: [0.0, 0.0, W as f32, H as f32],
            corner_radii: [0.0; 4],
            weight,
            last,
        }),
        ..Default::default()
    };
    let two_layers =
        [0.1, 0.25, 0.381_203_1, 0.5, 0.75].map(|weight: f32| vec![weight, 1.0 - weight]);
    let more_layers = [vec![1.0 / 3.0; 3], vec![0.1; 10]];
    for weights in two_layers.into_iter().chain(more_layers) {
        let last = weights.len() - 1;
        let layers: Vec<_> = weights
            .iter()
            .enumerate()
            .map(|(i, &weight)| layer(i as u64 + 1, weight, i == last))
            .collect();
        let summed = harness
            .render_clipped_groups(&layers, wgpu::Color::BLACK)
            .expect("render");
        let name = match weights.as_slice() {
            [first, _] => format!("animations/isolated_sum_of_one_content_{first}"),
            _ => format!(
                "animations/isolated_sum_of_{}_layers_of_one_content",
                weights.len()
            ),
        };
        capture(&name, &summed, W, H).expect("capture");
        let within_a_level = Fuzz {
            max_difference: 1,
            max_pixels: (W * H) as usize,
        };
        compare_renders(&name, &plain, &summed, W, H, within_a_level)
            .expect("a sum of one content is that content");
    }
}

/// Navigating back mid-flight turns the hero around where it is. Three ticks
/// into the card → detail flight, the back navigation's first frame, drawn
/// before any scene is regenerated, shows the container and both contents
/// exactly where they were: no snap to rest, and no hole where the carried
/// content must already be bound. The flight was still heading for the detail
/// when it turned and a retargeted spring keeps its velocity, so the box
/// coasts one more frame outward, then flies back toward the card.
#[test]
#[ignore = "requires GPU backend"]
fn reversed_hero_turns_back_where_it_is() {
    let mut ctx = hero_ctx();
    let mut tree = hero_rebuild(&mut ctx, hero_card_route(), hero_detail_route());
    let dt = 1.0 / FPS;
    for _ in 0..3 {
        tree.update_shared_transition(dt);
    }
    // The flight's third frame, as `shared_element_morph` draws it.
    let before = HeroFrame::render(&mut ctx, &tree);
    assert_hero_frame(&before, &|_| Some(detail_page()), "reversal: before");

    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(hero_card_route()).expect("set_root");
    hero_layout(&mut ctx, &mut tree);
    let turned = HeroFrame::render(&mut ctx, &tree);
    capture(
        "animations/shared_element_reversal_01",
        &turned.pixels,
        HERO_W,
        HERO_H,
    )
    .expect("capture");
    assert_eq!(
        turned.sample().rect,
        before.sample().rect,
        "the reversed flight starts from the box where it was"
    );
    // The reversal adds the flight's two layers in the opposite order, and a
    // half-float sum agrees with itself across orders to a twentieth of a
    // level: one only where a value lies on a rounding tie, here a few of the
    // labels' anti-aliased edge pixels. A snap or a hole moves thousands of
    // pixels by many levels.
    let reordered = Fuzz {
        max_difference: 1,
        max_pixels: 100,
    };
    compare_renders(
        "animations/shared_element_reversal_01",
        &within_container(&before),
        &within_container(&turned),
        HERO_W,
        HERO_H,
        reordered,
    )
    .expect("the reversal shows the flight as it was");
    assert_hero_frame(&turned, &|_| Some(card_page()), "reversal frame 1");

    let mut last = turned.sample();
    for frame in 2..6 {
        tree.update_shared_transition(dt);
        let hero = HeroFrame::render(&mut ctx, &tree);
        capture(
            &format!("animations/shared_element_reversal_{frame:02}"),
            &hero.pixels,
            HERO_W,
            HERO_H,
        )
        .expect("capture");
        let what = format!("reversal frame {frame}");
        assert_hero_frame(&hero, &|_| Some(card_page()), &what);
        let sample = hero.sample();
        let widths = sample.rect.width.total_cmp(&last.rect.width);
        let heights = sample.rect.height.total_cmp(&last.rect.height);
        let radii = sample.corner_radii[0].total_cmp(&last.corner_radii[0]);
        if frame == 2 {
            // 50 ms on, a 500 ms spring that turned at this speed is still
            // 2% of the flight past where it turned; from rest it would
            // already be 7% of it back.
            assert_eq!(
                (widths, heights, radii),
                (Ordering::Greater, Ordering::Greater, Ordering::Less),
                "{what}: the box coasts outward on the velocity it turned with"
            );
        } else {
            assert_eq!(
                (widths, heights, radii),
                (Ordering::Less, Ordering::Less, Ordering::Greater),
                "{what}: the box shrinks and rounds toward the card"
            );
        }
        last = sample;
    }
}

/// The card route with a continuously rotating accent bar inside the hero:
/// the live content whose advance through the flight is the claim under
/// test. 0.75 rev/s at 20 fps turns the bar 13.5° a frame.
fn hero_card_route_live() -> View {
    View::new()
        .with_style(|s| {
            s.background(card_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(110.0)
                        .height(52.0)
                        .background(Color::srgb(0.85, 0.25, 0.25))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(10.0))
                        .row()
                        .gap(Space::Px(8.0))
                })
                .child(hero_bar(22.0, 6.0))
                .child(
                    View::new()
                        .text("Card")
                        .font_size(15.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// The detail route with the same rotating bar, larger, in the header.
fn hero_detail_route_live() -> View {
    View::new()
        .with_style(|s| {
            s.background(detail_page())
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(100.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(300.0)
                        .height(120.0)
                        .background(Color::srgb(0.20, 0.35, 0.85))
                        .padding(Space::Px(14.0))
                        .row()
                        .gap(Space::Px(12.0))
                })
                .child(hero_bar(40.0, 10.0))
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// Revolutions per second of the bars inside the live heroes.
const HERO_BAR_SPEED: f32 = 0.75;

/// A white `width × height` bar turning at [`HERO_BAR_SPEED`].
fn hero_bar(width: f32, height: f32) -> View {
    View::new()
        .with_style(|s| {
            s.width(width)
                .height(height)
                .background(Color::WHITE)
                .corner_radius(Radius::Px(height / 2.0))
        })
        .animate(ContinuousAnimation::Rotate(HERO_BAR_SPEED))
}

/// Animated content inside a hero riding a screen push stays live: the bars
/// in both endpoints keep turning through the flight, the outgoing one not
/// frozen at its last frame and the incoming one not stuttering. Each frame
/// draws the bars where the flight's fragments carry them, at the angle the
/// flight's clock implies.
#[test]
#[ignore = "requires GPU backend"]
fn live_hero_content_keeps_animating_through_a_push() {
    let mut ctx = hero_ctx();
    let mut tree = hero_push(&mut ctx, hero_card_route_live(), hero_detail_route_live());
    let frames = hero_frames(&mut ctx, &mut tree, "shared_element_live_push");

    for (frame, hero) in frames.iter().enumerate() {
        let what = format!("live push frame {frame}");
        for (end, size) in [
            (&hero.morph.from, [22.0, 6.0]),
            (&hero.morph.to, [40.0, 10.0]),
        ] {
            let bar = end
                .fragment
                .quads
                .iter()
                .find(|quad| quad.size == size)
                .expect("the endpoint carries its bar");
            // The flight's clock starts at the freeze and runs by the frames'
            // dt, so each endpoint's bar has turned as far as its own clock.
            let angle = TAU * (HERO_BAR_SPEED * (frame + 1) as f32 / FPS).fract();
            assert!(
                (bar.style.rotation - angle).abs() < 1e-5,
                "{what}: the {size:?} bar is at {} rad, the clock at {angle}",
                bar.style.rotation
            );
        }
        let ink = assert_hero_frame(hero, &push_page(hero.progress), &what);
        assert_both_labels_ink(hero, ink, &what);
    }
}
