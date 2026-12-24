//! A frame that serves a scroll container from its cached texture keeps the
//! records of the edited text inside it — click-to-position's rows, the IME
//! anchor, the layout assistive technology reads — exactly as a fresh render
//! of the same frame would.

#![allow(clippy::expect_used)]

use crate::api::text_content::{CaretInfo, SelectionInfo, TextEditInfo};
use crate::api::{Color, Overflow, View};
use crate::layout::{InteractionContext, Rect, ViewTree};
use crate::testing::CompositorTestHarness;

const W: u32 = 200;
const H: u32 = 150;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;
const REBUILD: u64 = 1;

/// A cached scroller of text rows with an edited field among them, its caret
/// after "fi".
fn tree() -> ViewTree {
    let row = |i: usize| {
        View::new()
            .key(format!("row-{i}"))
            .text(format!("Row {i}"))
            .font_size(14.0)
            .with_style(|s| s.width(150.0).height(25.0).background(Color::BLUE))
    };
    let field = View::new()
        .key("field")
        .role(crate::a11y::Role::TextField)
        .with_style(|s| s.width(150.0).height(25.0).background(Color::WHITE))
        .child(
            View::new()
                .key("field-text")
                .text("field")
                .font_size(14.0)
                .text_edit_info(Some(TextEditInfo {
                    caret: Some(CaretInfo {
                        byte_offset: 2,
                        color: Color::BLACK,
                        width: 2.0,
                        corner_radius: 1.0,
                        height_padding: 2.0,
                    }),
                    selection: Some(SelectionInfo {
                        anchor: 1,
                        active: 4,
                        color: Color::BLUE.with_alpha(0.3),
                    }),
                }))
                .with_style(|s| s.width(150.0).height(25.0)),
        );
    let scroller = View::new()
        .key("scroller")
        .with_style(|s| {
            s.width(150.0)
                .height(100.0)
                .column()
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true)
        })
        .children((0..3).map(row))
        .child(field)
        .children((3..10).map(row));
    let root = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0))
        .child(scroller);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

/// Draws `tree` with the content layers in `cached` served from their
/// textures, as a frame loop does.
fn draw(
    harness: &mut CompositorTestHarness,
    tree: &mut ViewTree,
    cached: &std::collections::HashSet<String>,
) -> crate::layout::SceneOutput {
    let scene = tree.generate_clipped_scene_with_cache(&InteractionContext::new(), 1.0, cached);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.clone());
    harness
        .render_clipped_groups_cached(
            &scene.quad_groups,
            CLEAR,
            REBUILD,
            &scene.scroll_containers,
            true,
        )
        .expect("the frame draws");
    scene
}

/// What the frame recorded of the field's text: its hit-test origin, its
/// caret, its selection endpoints, and its layout for assistive technology.
struct TextRecords {
    hit_origin: Option<[f32; 2]>,
    caret: Option<Rect>,
    ime_selection: Option<(Rect, Rect)>,
    keyed_selection: Option<(Rect, Rect)>,
    layout: Option<crate::a11y::text_layout::EditTextLayout>,
}

fn records(harness: &CompositorTestHarness) -> TextRecords {
    let compositor = harness.compositor();
    let id = crate::a11y::PublishedNodeId::for_key(None, "field-text");
    TextRecords {
        hit_origin: compositor
            .text_hit_caches()
            .get("field-text")
            .map(|cache| cache.text_origin),
        caret: compositor.ime_caret_rect(),
        ime_selection: compositor.ime_selection_rects(),
        keyed_selection: compositor.text_selection_endpoints("field-text"),
        layout: compositor.edit_text_layouts().get(&id).cloned(),
    }
}

#[test]
fn a_served_layer_keeps_the_records_of_the_edited_text_inside_it() {
    let empty = std::collections::HashSet::new();

    // Rendered at rest, then served scrolled 20 px.
    let mut served =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let mut served_tree = tree();
    draw(&mut served, &mut served_tree, &empty);
    let at_rest = records(&served);
    assert!(
        at_rest.hit_origin.is_some()
            && at_rest.caret.is_some()
            && at_rest.ime_selection.is_some()
            && at_rest.keyed_selection.is_some()
            && at_rest.layout.is_some()
    );
    let (rest_start, rest_end) = at_rest.ime_selection.expect("selection endpoints at rest");
    assert!(
        rest_start.x < rest_end.x,
        "start handle must sit left of end handle"
    );

    served_tree.set_scroll_offset_by_key("scroller", 0.0, -20.0);
    let cached = served
        .compositor()
        .valid_content_layer_keys_for_frame(&served_tree, 1.0, REBUILD);
    assert!(
        cached.contains("scroller"),
        "the scroll is served from the texture"
    );
    let scene = draw(&mut served, &mut served_tree, &cached);
    assert!(
        scene.text.iter().all(|text| text.edit_info.is_none()),
        "the served frame walks none of the field's text"
    );

    // The same frame rendered fresh.
    let mut fresh =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let mut fresh_tree = tree();
    fresh_tree.set_scroll_offset_by_key("scroller", 0.0, -20.0);
    draw(&mut fresh, &mut fresh_tree, &empty);

    let served_rec = records(&served);
    let fresh_rec = records(&fresh);
    // Serving a cached layer shifts recorded positions as `(base + offset) - scroll`
    // while a fresh render computes `(base - scroll) + offset`, which can differ by
    // 1 ULP (~4e-6 px) when crossing a power-of-two f32 exponent boundary (e.g. 64.0).
    const EPS: f32 = 1e-4;
    let assert_rect_near = |a: Rect, b: Rect, what: &str| {
        assert!(
            (a.x - b.x).abs() <= EPS
                && (a.y - b.y).abs() <= EPS
                && (a.width - b.width).abs() <= EPS
                && (a.height - b.height).abs() <= EPS,
            "{what}: served {a:?} != fresh {b:?}"
        );
    };
    let (so, fo) = (
        served_rec.hit_origin.expect("served hit origin"),
        fresh_rec.hit_origin.expect("fresh hit origin"),
    );
    assert!(
        (so[0] - fo[0]).abs() <= EPS && (so[1] - fo[1]).abs() <= EPS,
        "click-to-position rows: served {so:?} != fresh {fo:?}"
    );
    assert_rect_near(
        served_rec.caret.expect("served caret"),
        fresh_rec.caret.expect("fresh caret"),
        "the IME anchor",
    );
    let (ss, se) = served_rec.ime_selection.expect("served IME selection");
    let (fs, fe) = fresh_rec.ime_selection.expect("fresh IME selection");
    assert_rect_near(ss, fs, "IME selection start");
    assert_rect_near(se, fe, "IME selection end");
    let (ks, ke) = served_rec.keyed_selection.expect("served keyed selection");
    let (fks, fke) = fresh_rec.keyed_selection.expect("fresh keyed selection");
    assert_rect_near(ks, fks, "keyed selection start");
    assert_rect_near(ke, fke, "keyed selection end");
    assert_eq!(served_rec.ime_selection, served_rec.keyed_selection);
    let sl = served_rec.layout.expect("served layout");
    let fl = fresh_rec.layout.expect("fresh layout");
    assert_eq!(sl.text, fl.text, "layout text");
    assert_eq!(sl.selection, fl.selection, "layout selection");
    assert_eq!(sl.runs.len(), fl.runs.len(), "layout run count");
    for (sr, fr) in sl.runs.iter().zip(fl.runs.iter()) {
        assert_eq!(sr.row, fr.row, "run row");
        assert_eq!(sr.rtl, fr.rtl, "run direction");
        assert_eq!(sr.bytes, fr.bytes, "run bytes");
        assert_eq!(sr.chars, fr.chars, "run chars");
        assert_eq!(sr.ends_in_break, fr.ends_in_break, "run break");
        assert_rect_near(sr.bounds, fr.bounds, "the layout a screen reader reads");
    }
    assert_eq!(
        served_rec.hit_origin.map(|origin| origin[1]),
        at_rest.hit_origin.map(|origin| origin[1] - 20.0),
        "moved with the scroll"
    );
    assert_eq!(
        served_rec.ime_selection.map(|(s, e)| (s.y, e.y)),
        Some((rest_start.y - 20.0, rest_end.y - 20.0)),
        "selection endpoints moved with the scroll"
    );
}

#[test]
fn overlay_edit_caret_renders_above_opaque_modal_surface() {
    use crate::api::Position;

    let main_root = View::new().with_style(|s| {
        s.width_percent(100.0)
            .height_percent(100.0)
            .background(Color::BLUE)
    });
    let mut tree = ViewTree::new(main_root).expect("main tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");

    let overlay_root = View::new()
        .with_style(|s| s.width_percent(100.0).height_percent(100.0))
        .child(
            View::new()
                .key("modal-editor")
                .with_style(|s| {
                    s.position(Position::Absolute)
                        .left(20.0)
                        .top(20.0)
                        .width(160.0)
                        .height(80.0)
                        .padding_vh(crate::api::Space::Px(12.0), crate::api::Space::Px(12.0))
                        .background(Color::BLACK)
                })
                .child(
                    View::new()
                        .key("modal-editor-text")
                        .text("hello world")
                        .font_size(16.0)
                        .text_color(Color::WHITE)
                        .text_edit_info(Some(TextEditInfo {
                            caret: Some(CaretInfo {
                                byte_offset: 3,
                                color: Color::rgb(255, 0, 0),
                                width: 4.0,
                                corner_radius: 0.0,
                                height_padding: 2.0,
                            }),
                            selection: None,
                        }))
                        .with_style(|s| s.width(136.0).height(24.0)),
                ),
        );
    let mut overlay_tree = ViewTree::new(overlay_root).expect("overlay tree");
    overlay_tree
        .compute_layout(W as f32, H as f32)
        .expect("overlay layout");

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let empty = std::collections::HashSet::new();
    let interaction = InteractionContext::new();
    let main_scene = tree.generate_clipped_scene_with_cache(&interaction, 1.0, &empty);
    let overlay_scene = overlay_tree.generate_clipped_scene_with_cache(&interaction, 1.0, &empty);

    let mut groups = main_scene.quad_groups;
    for mut group in overlay_scene.quad_groups {
        group.overlay_index = Some(0);
        group.call_order = 1;
        groups.push(group);
    }
    harness
        .compositor_mut()
        .queue_positioned_text(main_scene.text);
    harness.compositor_mut().queue_overlay_text_ordered(
        overlay_scene.text,
        Some("modal"),
        Some(0),
        1,
    );
    harness
        .render_clipped_groups_cached(&groups, CLEAR, REBUILD, &main_scene.scroll_containers, true)
        .expect("the frame draws");

    let caret_rect = harness
        .compositor()
        .ime_caret_rect()
        .expect("overlay editor must file ime_caret_rect");
    let pixels = harness.read_pixels();

    let x0 = (caret_rect.x.floor() as i32 - 3).clamp(0, W as i32 - 1) as u32;
    let x1 = ((caret_rect.x + caret_rect.width).ceil() as i32 + 3).clamp(0, W as i32) as u32;
    let y0 = (caret_rect.y.floor() as i32 - 2).clamp(0, H as i32 - 1) as u32;
    let y1 = ((caret_rect.y + caret_rect.height).ceil() as i32 + 2).clamp(0, H as i32) as u32;

    let mut red_pixels = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * W + x) * 4) as usize;
            let [r, g, b, _a] = [
                pixels[idx],
                pixels[idx + 1],
                pixels[idx + 2],
                pixels[idx + 3],
            ];
            if r > 200 && g < 50 && b < 50 {
                red_pixels += 1;
            }
        }
    }
    assert!(
        red_pixels >= 8,
        "expected bright red caret pixels on top of opaque overlay surface inside {caret_rect:?}, found {red_pixels}"
    );
}
