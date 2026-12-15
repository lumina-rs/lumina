//! A frame that serves a scroll container from its cached texture keeps the
//! records of the edited text inside it — click-to-position's rows, the IME
//! anchor, the layout assistive technology reads — exactly as a fresh render
//! of the same frame would.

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
    assert_eq!(
        served_rec.hit_origin, fresh_rec.hit_origin,
        "click-to-position rows"
    );
    assert_eq!(served_rec.caret, fresh_rec.caret, "the IME anchor");
    assert_eq!(
        served_rec.ime_selection, fresh_rec.ime_selection,
        "IME selection endpoints"
    );
    assert_eq!(
        served_rec.keyed_selection, fresh_rec.keyed_selection,
        "keyed selection endpoints"
    );
    assert_eq!(served_rec.ime_selection, served_rec.keyed_selection);
    assert_eq!(
        served_rec.layout, fresh_rec.layout,
        "the layout a screen reader reads"
    );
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
