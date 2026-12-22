use super::*;

#[cfg(test)]
mod wrapped_text_measurement_refresh {
    use crate::api::design::Space;
    use crate::api::{Style, View};
    use crate::layout::{TextMeasurer, ViewTree};

    /// Wrapping-aware mock: unbounded → one long line; bounded → wraps into
    /// ceil(intrinsic / max_width) lines of `line_height` each.
    struct WrappingMeasurer;
    impl TextMeasurer for WrappingMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            let intrinsic = text.len() as f32 * font_size * 0.6;
            match max_width {
                Some(w) if intrinsic > w => {
                    let lines = (intrinsic / w).ceil();
                    (w, lines * line_height)
                }
                _ => (intrinsic, line_height),
            }
        }
    }

    /// A wrapped 258 px sentence in a 200 px column takes two lines; the raw
    /// default and `truncate` keep one; a line cap holds it to one; and an
    /// unconstrained wrapped run (a hugging row) stays one line with no
    /// width to wrap against.
    #[test]
    fn wrap_breaks_lines_and_truncate_keeps_one() {
        // 43 chars * 10px * 0.6 = 258 px intrinsic → two lines in 200 px.
        let sentence = "the quick brown fox jumps over the lazy dog";
        let layout_height = |view: View, container: Style| {
            let id = view.id();
            let root = View::new().style(container).child(view);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout_with_text(800.0, 600.0, &mut WrappingMeasurer)
                .expect("layout");
            tree.get_bounds(id).expect("bounds").height
        };
        let bounded = || Style::new().column().width(200.0).height(600.0);
        let wrapped = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        assert_eq!(layout_height(wrapped, bounded()), 30.0, "two lines");

        let raw = View::new().text(sentence).font_size(10.0).line_height(15.0);
        assert_eq!(layout_height(raw, bounded()), 30.0, "raw text wraps too");

        let truncated = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .truncate();
        assert_eq!(layout_height(truncated, bounded()), 15.0, "one line");

        let capped = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .max_lines(1);
        assert_eq!(layout_height(capped, bounded()), 15.0, "capped to one line");

        let hugging = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let row = Style::new()
            .row()
            .height(600.0)
            .align(crate::api::AlignItems::Start);
        assert_eq!(layout_height(hugging, row), 15.0, "no bound, one line");
    }

    /// A wrapped run that flex shrinks inside a row is measured for height
    /// at the width it ended up with, so its box grows with its lines
    /// instead of painting a second line over the row below.
    #[test]
    fn a_shrunk_wrapped_run_in_a_row_grows_with_its_lines() {
        let sentence = "the quick brown fox jumps over the lazy dog"; // 258 px
        let text = View::new()
            .text(sentence)
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let text_id = text.id();
        let row = View::new()
            .style(
                Style::new()
                    .row()
                    .gap(Space::Px(0.0))
                    .width(300.0)
                    .align(crate::api::AlignItems::Start),
            )
            .child(View::new().style(Style::new().width(150.0).flex_shrink(0.0)))
            .child(text);
        let mut tree = ViewTree::new(row).expect("tree");
        tree.compute_layout_with_text(800.0, 600.0, &mut WrappingMeasurer)
            .expect("layout");
        let bounds = tree.get_bounds(text_id).expect("bounds");
        assert_eq!(bounds.width, 150.0, "shrunk to the leftover width");
        assert_eq!(bounds.height, 30.0, "two lines at that width");
    }

    #[test]
    fn stored_measurement_reflects_the_wrapped_size() {
        // 40 chars * 10px * 0.6 = 240 intrinsic, wrapped into a 100px box →
        // 3 lines of 15. The renderer's alignment reads the stored
        // measurement, so it must describe the wrapped run, not the
        // unbounded single line the sizing pre-pass measured.
        let text = View::new()
            .key("msg")
            .text("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let root = View::new()
            .style(Style::new().column().width(100.0).height(300.0))
            .child(text);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut m = WrappingMeasurer;
        tree.compute_layout_with_text(100.0, 300.0, &mut m)
            .expect("layout");

        let id = tree.find_view_by_key("msg").expect("msg");
        let (w, h) = tree.get_text_measurement(id).expect("measured");
        assert!(w <= 100.5, "stored width reflects the wrap box, got {w}");
        assert_eq!(h, 45.0, "stored height covers all three wrapped lines");
        // And the laid-out box agrees with the refreshed measurement.
        let bounds = tree.get_bounds(id).expect("bounds");
        assert_eq!(bounds.height, 45.0);
    }

    #[test]
    fn widening_the_box_restores_the_intrinsic_measurement() {
        // The same 240px run laid out narrow (wraps to 3 lines), wide (fits
        // on one), then narrow again. Each relayout must judge wrapping
        // against the intrinsic width, not the previous frame's wrapped one:
        // a stale 100px "stored width" would read as fitting a 300px box and
        // leave the three-line height in place.
        let text = View::new()
            .key("msg")
            .text("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let root = View::new()
            .style(Style::new().column().width_percent(100.0).height(300.0))
            .child(text);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut m = WrappingMeasurer;
        let id = tree.find_view_by_key("msg").expect("msg");

        let intrinsic = 40.0 * 10.0 * 0.6;

        for (viewport, expected) in [
            (100.0, (100.0, 45.0)),
            (300.0, (intrinsic, 15.0)),
            (100.0, (100.0, 45.0)),
        ] {
            tree.compute_layout_with_text(viewport, 300.0, &mut m)
                .expect("layout");
            assert_eq!(
                tree.get_text_measurement(id).expect("measured"),
                expected,
                "measurement at viewport {viewport}"
            );
            assert_eq!(tree.get_bounds(id).expect("bounds").height, expected.1);
        }
    }

    #[test]
    fn text_that_fits_keeps_its_intrinsic_measurement() {
        let text = View::new()
            .key("short")
            .text("hi")
            .font_size(10.0)
            .line_height(15.0)
            .wrap();
        let root = View::new()
            .style(Style::new().column().width(100.0).height(300.0))
            .child(text);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut m = WrappingMeasurer;
        tree.compute_layout_with_text(100.0, 300.0, &mut m)
            .expect("layout");

        let id = tree.find_view_by_key("short").expect("short");
        let (w, h) = tree.get_text_measurement(id).expect("measured");
        assert_eq!(
            (w, h),
            (12.0, 15.0),
            "unwrapped run keeps its intrinsic size"
        );
    }
}

// === Scroll ancestor queries (keyboard avoidance / reveal) ===

mod scroll_ancestors {
    use super::*;

    fn scroll_style(w: f32, h: f32) -> Style {
        Style::new().overflow(Overflow::Scroll).width(w).height(h)
    }

    #[test]
    fn nested_containers_come_nearest_first() {
        let field = View::new()
            .key("field")
            .style(Style::new().width(100.0).height(30.0));
        let inner = View::new()
            .key("inner-viewport")
            .style(scroll_style(200.0, 100.0))
            .child(field);
        // A plain (non-scroll) keyed ancestor between the two must be skipped.
        let middle = View::new().key("plain-wrapper").child(inner);
        let outer = View::new()
            .key("outer-viewport")
            .style(scroll_style(300.0, 200.0))
            .child(middle);
        let mut tree = ViewTree::new(View::new().child(outer)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let ancestors = tree.scroll_ancestors_of_key("field");
        let keys: Vec<&str> = ancestors.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["inner-viewport", "outer-viewport"]);
        for (_, bounds) in &ancestors {
            assert!(bounds.width > 0.0 && bounds.height > 0.0);
        }
    }

    #[test]
    fn scrollable_view_is_not_its_own_ancestor() {
        let inner = View::new()
            .key("inner-viewport")
            .style(scroll_style(200.0, 100.0));
        let outer = View::new()
            .key("outer-viewport")
            .style(scroll_style(300.0, 200.0))
            .child(inner);
        let mut tree = ViewTree::new(View::new().child(outer)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let ancestors = tree.scroll_ancestors_of_key("inner-viewport");
        let keys: Vec<&str> = ancestors.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["outer-viewport"]);
    }

    #[test]
    fn unkeyed_scroll_containers_are_skipped() {
        let field = View::new()
            .key("field")
            .style(Style::new().width(100.0).height(30.0));
        // Scrollable but anonymous — adjustments can't be routed to it.
        let anonymous = View::new().style(scroll_style(200.0, 100.0)).child(field);
        let keyed = View::new()
            .key("keyed-viewport")
            .style(scroll_style(300.0, 200.0))
            .child(anonymous);
        let mut tree = ViewTree::new(View::new().child(keyed)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let ancestors = tree.scroll_ancestors_of_key("field");
        let keys: Vec<&str> = ancestors.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["keyed-viewport"]);
    }

    #[test]
    fn unknown_key_returns_empty() {
        let tree = ViewTree::new(View::new()).expect("tree");
        assert!(tree.scroll_ancestors_of_key("nope").is_empty());
    }

    #[test]
    fn view_without_scroll_ancestors_returns_empty() {
        let field = View::new()
            .key("field")
            .style(Style::new().width(100.0).height(30.0));
        let mut tree = ViewTree::new(View::new().child(field)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");
        assert!(tree.scroll_ancestors_of_key("field").is_empty());
    }
}

mod grid_layout {
    use super::*;
    use crate::api::design::Space;
    use crate::api::{GridTrack, RepeatCount, TrackBound};

    /// The motivating grid behavior: the auto-fill column count derives from
    /// the **container's** laid-out width — here constrained by a sidebar —
    /// not the viewport, and it re-resolves on every layout pass.
    #[test]
    fn auto_fill_column_count_follows_container_width() {
        let sidebar = View::new().style(Style::new().width(300.0).height_percent(100.0));
        let mut grid = View::new().key("grid").style(
            Style::new()
                .flex_grow(1.0)
                .height_percent(100.0)
                .grid_columns([GridTrack::repeat(
                    RepeatCount::AutoFill,
                    vec![GridTrack::minmax(
                        TrackBound::Px(280.0),
                        TrackBound::Fr(1.0),
                    )],
                )])
                .grid_auto_rows([GridTrack::Px(100.0)])
                .gap(Space::Px(16.0)),
        );
        let card_keys = ["c0", "c1", "c2", "c3"];
        for key in card_keys {
            grid = grid.child(View::new().key(key));
        }
        let root = View::new()
            .style(Style::new().fill().row())
            .child(sidebar)
            .child(grid);

        let mut tree = ViewTree::new(root).unwrap();

        // Viewport 1200 → grid container 900 → floor((900 + 16) / 296) = 3 columns.
        tree.compute_layout(1200.0, 800.0).unwrap();
        let row_of = |tree: &ViewTree, key: &str| {
            let id = tree.find_view_by_key(key).unwrap();
            tree.get_bounds(id).unwrap().y
        };
        assert_eq!(
            row_of(&tree, "c2"),
            0.0,
            "three columns: third card in row 1"
        );
        assert_eq!(row_of(&tree, "c3"), 116.0, "fourth card wraps to row 2");

        // Viewport 892 → grid container 592 → 2 columns. Same tree, no
        // rebuild — the column count re-resolves at layout time.
        tree.compute_layout(892.0, 800.0).unwrap();
        assert_eq!(
            row_of(&tree, "c1"),
            0.0,
            "two columns: second card in row 1"
        );
        assert_eq!(row_of(&tree, "c2"), 116.0, "third card wraps to row 2");
    }

    /// A scrollable grid reports the full extent of its implicit tracks.
    /// A scrolling grid's content size covers its overflowing implicit
    /// rows, so a scroll view over a card grid can reach the last card.
    #[test]
    fn grid_content_size_reports_implicit_track_extent() {
        let mut grid = View::new().key("grid").style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .overflow(Overflow::Scroll)
                .grid_columns([GridTrack::Fr(1.0)])
                .grid_auto_rows([GridTrack::Px(60.0)])
                .gap(Space::Px(0.0)),
        );
        for _ in 0..4 {
            grid = grid.child(View::new());
        }
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(grid);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();

        assert_eq!(
            tree.content_size_by_key("grid"),
            Some((200.0, 240.0)),
            "four implicit 60px rows overflow the 100px viewport"
        );
    }
}

mod device_pixel_snapping {
    //! Static, axis-aligned geometry is snapped to the *device* pixel grid so a
    //! 1px border/edge renders crisp; animated or transformed geometry is left
    //! sub-pixel. Taffy already rounds layout to integer *logical* pixels, which
    //! only lands on the device grid at *integer* DPR — at fractional DPR (scaled
    //! Retina, Windows/Linux 150%, the very common case) an integer-logical edge
    //! maps to a half device pixel and straddles, washing out (bottom/right edges
    //! of an outlined button reading fainter than top/left). Snapping is what puts
    //! every edge back on the device grid there.

    use super::*;

    /// The single background quad's `[left, top, right, bottom]` logical edges.
    fn only_quad_edges(tree: &ViewTree) -> [f32; 4] {
        let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);
        let quads: Vec<_> = scene
            .quad_groups
            .iter()
            .flat_map(|g| g.quads.iter())
            .collect();
        assert_eq!(quads.len(), 1, "fixture must emit exactly one quad");
        let q = quads[0];
        [
            q.position[0],
            q.position[1],
            q.position[0] + q.size[0],
            q.position[1] + q.size[1],
        ]
    }

    /// A static box with odd extents: at 1.5× its right/bottom edges fall on half
    /// device pixels (the straddle). Snapping must return every edge to the device
    /// grid, and must actually move the straddling edges off the integer-logical
    /// grid to do so (proof it wasn't a no-op).
    #[test]
    fn static_edges_snap_to_device_grid_at_fractional_scale() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(201.0)
                .height(71.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(1.5);
        tree.compute_layout(400.0, 200.0).expect("layout");

        let edges = only_quad_edges(&tree);
        for (name, edge) in [
            ("left", edges[0]),
            ("top", edges[1]),
            ("right", edges[2]),
            ("bottom", edges[3]),
        ] {
            let dev = edge * 1.5;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "{name} edge {edge} off the device grid at 1.5×: device={dev}"
            );
        }
        // Non-vacuous: a straddling edge was moved off the integer-logical grid.
        let width = edges[2] - edges[0];
        let height = edges[3] - edges[1];
        assert!(
            (width - width.round()).abs() > 0.01 || (height - height.round()).abs() > 0.01,
            "snap must move a straddling edge off integer-logical (w={width} h={height})"
        );
    }

    /// At integer DPR the same box is already on the device grid (Taffy's logical
    /// rounding suffices), so snapping is a no-op — the extents stay integral.
    #[test]
    fn static_edges_already_on_grid_at_integer_scale() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(201.0)
                .height(71.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(400.0, 200.0).expect("layout");

        let edges = only_quad_edges(&tree);
        for edge in edges {
            let dev = edge * 2.0;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "edge {edge} off grid at 2×"
            );
        }
        // No-op: extents remain integer-logical (nothing needed moving).
        assert!(((edges[2] - edges[0]) - 201.0).abs() < 0.01);
        assert!(((edges[3] - edges[1]) - 71.0).abs() < 0.01);
    }

    /// A resting pure-translation render transform (an overlay centered by the
    /// resolver) is positioning, not motion: its offset snaps to the device
    /// grid and the subtree stays snappable, so every edge lands on the grid
    /// even when the raw offset is fractional. This is the modal-fringe
    /// regression test — before the fix, any tree transform marked the whole
    /// tree `dynamic` and a fractional centering offset washed out every 1px
    /// border inside the dialog.
    #[test]
    fn settled_transform_offset_snaps_to_device_grid() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(200.0)
                .height(70.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(400.0, 200.0).expect("layout");
        // A quarter-pixel centering offset — half a device pixel at 2×.
        tree.set_transform(RenderTransform::with_offset(10.25, 10.25));

        let edges = only_quad_edges(&tree);
        for (name, edge) in [
            ("left", edges[0]),
            ("top", edges[1]),
            ("right", edges[2]),
            ("bottom", edges[3]),
        ] {
            let dev = edge * 2.0;
            assert!(
                (dev - dev.round()).abs() < 0.01,
                "{name} edge {edge} off the device grid under a settled transform: device={dev}"
            );
        }
        // Non-vacuous: the offset actually moved the box (snapped, not dropped).
        assert!(
            (edges[0] - 20.0).abs() > 0.1,
            "transform offset must still be applied (left={})",
            edges[0]
        );
    }

    /// An animating render transform (non-unit scale — a modal mid-entry) is
    /// left sub-pixel: neither its offset nor the subtree geometry snaps, so
    /// motion never quantises into judder.
    #[test]
    fn animating_transform_stays_subpixel() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(200.0)
                .height(70.0)
                .background(Color::WHITE)
        });
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(boxv);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(400.0, 200.0).expect("layout");
        tree.set_transform(RenderTransform::with_all((10.25, 10.25), 0.97, 1.0));

        let edges = only_quad_edges(&tree);
        let off_grid = edges.iter().any(|e| {
            let dev = e * 2.0;
            (dev - dev.round()).abs() > 0.01
        });
        assert!(
            off_grid,
            "animating transform must keep sub-pixel geometry (edges={edges:?})"
        );
    }

    /// Overlay trees render into the parent tree's framebuffer, so they must
    /// inherit its scale factor — otherwise the settled-offset snap and the
    /// per-subtree snap inside the overlay round to the wrong grid.
    #[test]
    fn overlay_tree_inherits_scale_factor() {
        let mut tree =
            ViewTree::new(View::new().with_style(|s| s.width(400.0).height(200.0))).expect("tree");
        tree.set_scale_factor(2.0);

        let overlay_tree = ViewTree::new(View::new().with_style(|s| s.width(100.0).height(100.0)))
            .expect("overlay tree");
        assert!((overlay_tree.scale_factor() - 1.0).abs() < f32::EPSILON);
        tree.set_overlay(crate::layout::OverlayLayer::new("m", overlay_tree));
        let stamped = tree.overlays().next().expect("overlay").tree.scale_factor();
        assert!(
            (stamped - 2.0).abs() < f32::EPSILON,
            "set_overlay must stamp the parent scale factor (got {stamped})"
        );

        // A later DPR change reaches already-attached overlays too.
        tree.set_scale_factor(1.5);
        let restamped = tree.overlays().next().expect("overlay").tree.scale_factor();
        assert!(
            (restamped - 1.5).abs() < f32::EPSILON,
            "set_scale_factor must propagate to attached overlays (got {restamped})"
        );
    }

    /// A rotated subtree is not axis-aligned, so scene-gen bypasses
    /// `snap_rect_to_device` and preserves sub-pixel post-rotation coordinates
    /// instead of quantising them to the device grid.
    #[test]
    fn rotated_box_bypasses_snapping() {
        let boxv = View::new().with_style(|s| {
            s.absolute()
                .left(20.0)
                .top(20.0)
                .width(201.0)
                .height(71.0)
                .background(Color::WHITE)
        });
        let rotated_parent = View::new()
            .with_style(|s| s.width(400.0).height(200.0).rotate(0.1))
            .child(boxv);
        let root = View::new()
            .with_style(|s| s.width(400.0).height(200.0))
            .child(rotated_parent);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(1.5);
        tree.compute_layout(400.0, 200.0).expect("layout");

        let edges = only_quad_edges(&tree);
        let dev_left = edges[0] * 1.5;
        let dev_top = edges[1] * 1.5;
        assert!(
            (dev_left - dev_left.round()).abs() > 0.05 || (dev_top - dev_top.round()).abs() > 0.05,
            "rotated box must keep its unsnapped sub-pixel position (device left={dev_left}, top={dev_top})"
        );
    }

    /// At 2× Retina, a 6pt dot centered beside a 14.85pt Compact Caption label
    /// lands at 4.5pt (9 physical px) rather than jumping to 5.0pt (10px).
    #[test]
    fn dot_and_caption_center_on_device_grid_at_2x() {
        let dot = View::new()
            .key("dot")
            .with_style(|s| s.size(6.0, 6.0).background(Color::WHITE));
        let label = View::new()
            .key("label")
            .with_style(|s| s.width(80.0).height(14.85));
        let pill = View::new()
            .key("pill")
            .with_style(|s| {
                s.row()
                    .align(crate::api::AlignItems::Center)
                    .padding_vh(Space::Px(2.0), Space::Px(8.0))
            })
            .children(vec![dot, label]);
        let root = View::new()
            .with_style(|s| s.column().width(300.0).height(100.0))
            .child(pill);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_scale_factor(2.0);
        tree.compute_layout(300.0, 100.0).expect("layout");

        let (_, dot_b) = tree.view_by_key("dot").expect("dot bounds");
        let (_, lbl_b) = tree.view_by_key("label").expect("label bounds");
        let dot_mid_px = (dot_b.y + dot_b.height * 0.5) * 2.0;
        let lbl_mid_px = (lbl_b.y + lbl_b.height * 0.5) * 2.0;
        assert!(
            (dot_mid_px - lbl_mid_px).abs() <= 0.5,
            "dot center ({dot_mid_px}px) and label center ({lbl_mid_px}px) must match within 0.5 device px"
        );
    }
}

#[test]
fn suppressed_shadowed_view_casts_no_shadow() {
    // A NodeTransform opacity-0 view (shared-element suppression, presence
    // fades) must not leak its box shadow: the shadow rides the quad's
    // style/material, not its background alpha, so a fade route that only
    // dims fills leaves a full-strength shadow behind an invisible box.
    // Both fade-capture outcomes must hide it: a fade region carries the fade
    // in its opacity; premultiplied quads must carry zero-alpha shadows.
    use crate::api::Quad;

    let shadowed = |key: &'static str| {
        View::new().key(key).style(
            Style::new()
                .width(100.0)
                .height(50.0)
                .background(Color::WHITE)
                .shadow(20.0, Color::BLACK.with_alpha(0.5), [0.0, 10.0]),
        )
    };
    // "hero" renders into a fade region. "clipped-hero" clips its own child,
    // so its subtree can't be one layer and falls back to per-quad
    // premultiply — the route where a fill-only fade leaves the shadow behind.
    let clipped = shadowed("clipped-hero")
        .with_style(|s| s.overflow(Overflow::Hidden))
        .child(View::new().style(Style::new().width(20.0).height(20.0)));
    let root = View::new()
        .style(Style::new().width(300.0).height(200.0).column())
        .child(shadowed("hero"))
        .child(clipped);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 200.0).unwrap();
    for key in ["hero", "clipped-hero"] {
        tree.set_node_transform_by_key(
            key,
            crate::layout::NodeTransform {
                offset: (0.0, 0.0),
                scale: 1.0,
                opacity: 0.0,
            },
        );
    }

    let state = InteractionContext::new();
    let scene =
        tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());

    let casts_shadow = |quad: &Quad| {
        quad.style.opacity > 0.0
            && (quad
                .style
                .box_shadows()
                .iter()
                .any(|s| s.color.alpha() > 0.0)
                || quad
                    .style
                    .inline_material
                    .as_ref()
                    .is_some_and(|m| m.shadows().iter().any(|s| s.color.alpha() > 0.0)))
    };
    assert!(
        scene
            .quad_groups
            .iter()
            .filter(|group| group.filter.is_none())
            .flat_map(|group| &group.quads)
            .all(|quad| !casts_shadow(quad)),
        "an invisible view's shadow leaked into the direct quad output"
    );
    assert!(
        scene
            .quad_groups
            .iter()
            .filter_map(|group| group.filter.as_ref().map(|f| (f, &group.quads)))
            .all(|(region, quads)| region.opacity == 0.0 || quads.iter().all(|q| !casts_shadow(q))),
        "an invisible view's shadow leaked through a fade region"
    );
}

// =============================================================================
// Design Tokens: text tiers resolve against the tree's tokens
// =============================================================================

mod design_tokens {
    use super::*;
    use crate::api::design::{DesignTokens, TextDensity, TextTier, TypeRamp};
    use crate::api::{FontWeight, GridTrack, StyleOverride};
    use crate::layout::OverlayLayer;

    fn compact() -> DesignTokens {
        let mut tokens = DesignTokens::default();
        tokens.density.text = TextDensity::Compact;
        tokens
    }

    fn text_of<'a>(tree: &'a ViewTree, key: &str) -> &'a crate::api::TextContent {
        let id = tree.find_view_by_key(key).expect("keyed view");
        tree.view_at(id)
            .and_then(View::text_content)
            .expect("text content")
    }

    fn column(child: View) -> View {
        View::new()
            .style(
                Style::new()
                    .flex_direction(crate::api::FlexDirection::Column)
                    .width(400.0)
                    .height(300.0),
            )
            .child(child)
    }

    #[test]
    fn a_tier_resolves_against_the_tree_tokens_and_sizes_the_box() {
        let mut tokens = DesignTokens::default();
        tokens.type_scale.ramp = TypeRamp::neutral().with_size(TextTier::Title, 30.0);
        let root = column(
            View::new()
                .key("t")
                .text("Title")
                .text_tier(TextTier::Title),
        );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(tokens);
        tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
            .expect("layout");

        let tc = text_of(&tree, "t");
        assert_eq!(tc.font_size, 30.0);
        assert!((tc.line_height - 30.0 * 1.2).abs() < 1e-4);
        let id = tree.find_view_by_key("t").expect("t");
        let bounds = tree.get_bounds(id).expect("bounds");
        assert!((bounds.height - tc.line_height).abs() < 1e-3);
    }

    #[test]
    fn a_token_change_re_resolves_and_re_measures_text_already_laid_out() {
        let root = column(View::new().key("t").text("Body"));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
            .expect("layout");
        assert_eq!(text_of(&tree, "t").font_size, 14.0);
        let id = tree.find_view_by_key("t").expect("t");
        let before = tree.get_bounds(id).expect("bounds").height;

        tree.set_design_tokens(compact());
        tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
            .expect("layout");

        assert_eq!(text_of(&tree, "t").font_size, 13.0);
        let id = tree.find_view_by_key("t").expect("t");
        let after = tree.get_bounds(id).expect("bounds").height;
        // Layout snaps boxes to whole pixels: 19.6 → 20, 18.2 → 18.
        assert_eq!(before, (14.0_f32 * 1.4).round());
        assert_eq!(
            after,
            (13.0_f32 * 1.4).round(),
            "the box follows the re-resolved leading, not the cached run"
        );
    }

    #[test]
    fn the_same_tokens_again_change_nothing() {
        let mut tree = ViewTree::new(column(View::new().text("x"))).expect("tree");
        let before = tree.rebuild_counter();
        tree.set_design_tokens(DesignTokens::default());
        assert_eq!(tree.rebuild_counter(), before);
        tree.set_design_tokens(compact());
        assert_ne!(tree.rebuild_counter(), before);
    }

    #[test]
    fn unchanged_tree_and_viewport_skips_redundant_text_relayout() {
        struct CountingMeasurer {
            calls: usize,
        }
        impl TextMeasurer for CountingMeasurer {
            fn measure_text(
                &mut self,
                text: &str,
                font_size: f32,
                line_height: f32,
                max_width: Option<f32>,
                _font_weight: Option<u16>,
                _font_family: Option<&str>,
            ) -> (f32, f32) {
                self.calls += 1;
                let char_w = font_size * 0.6;
                let raw_w = text.len() as f32 * char_w;
                match max_width {
                    Some(w) if w > 0.0 && raw_w > w => {
                        let lines = (raw_w / w).ceil().max(1.0);
                        (w, lines * line_height)
                    }
                    _ => (raw_w, line_height),
                }
            }
        }

        let root = View::new()
            .style(Style::new().width_percent(1.0))
            .children(vec![
                View::new()
                    .key("wrap")
                    .text("A long wrapping paragraph that breaks across multiple lines when narrow")
                    .text_overflow(crate::api::TextOverflow::Wrap { max_lines: None })
                    .style(Style::new().width_percent(1.0)),
            ]);
        let mut tree = ViewTree::new(root).expect("tree");
        let mut measurer = CountingMeasurer { calls: 0 };

        tree.compute_layout_with_text(120.0, 300.0, &mut measurer)
            .expect("first layout");
        let after_first = measurer.calls;
        assert!(after_first > 0);

        // Second layout with identical tree and viewport must skip Taffy & wrapped re-measure.
        tree.compute_layout_with_text(120.0, 300.0, &mut measurer)
            .expect("idle relayout");
        assert_eq!(measurer.calls, after_first);

        // Resizing viewport must recompute layout and re-measure wrapped text.
        tree.compute_layout_with_text(200.0, 300.0, &mut measurer)
            .expect("resized layout");
        assert!(measurer.calls > after_first);
    }

    #[test]
    fn explicit_metrics_survive_a_token_change() {
        let root = column(
            View::new()
                .key("t")
                .text("Fixed")
                .text_tier(TextTier::Heading)
                .font_size(20.0)
                .line_height(30.0)
                .text_weight(FontWeight::Black)
                .letter_spacing(1.5),
        );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(compact());

        let tc = text_of(&tree, "t");
        assert_eq!(tc.tier, TextTier::Heading);
        assert_eq!(tc.font_size, 20.0);
        assert_eq!(tc.line_height, 30.0);
        assert_eq!(tc.weight, Some(FontWeight::Black));
        assert_eq!(tc.letter_spacing, 1.5);
    }

    #[test]
    fn views_entering_the_tree_resolve_against_its_tokens() {
        let mut tree = ViewTree::new(column(View::new().key("a").text("a"))).expect("tree");
        tree.set_design_tokens(compact());

        tree.set_root(column(View::new().key("b").text("b")))
            .expect("set_root");
        assert_eq!(text_of(&tree, "b").font_size, 13.0, "set_root");

        tree.patch_subtree("b", View::new().key("b").text("patched"))
            .expect("patch");
        assert_eq!(text_of(&tree, "b").font_size, 13.0, "patch_subtree");
    }

    #[test]
    fn an_overlay_resolves_against_the_tree_it_sits_over() {
        let mut tree = ViewTree::new(column(View::new().text("base"))).expect("tree");
        tree.set_design_tokens(compact());

        let overlay = ViewTree::new(column(View::new().key("o").text("menu"))).expect("overlay");
        tree.set_overlay(OverlayLayer::new("menu", overlay));
        let layer = tree.overlays().next().expect("overlay");
        assert_eq!(text_of(&layer.tree, "o").font_size, 13.0);

        tree.set_design_tokens(DesignTokens::default());
        let layer = tree.overlays().next().expect("overlay");
        assert_eq!(
            text_of(&layer.tree, "o").font_size,
            14.0,
            "a later token change reaches overlays already installed"
        );
    }
    // === Spacing and radii ===

    fn bounds_of(tree: &ViewTree, key: &str) -> crate::layout::Rect {
        let id = tree.find_view_by_key(key).expect("keyed view");
        tree.get_bounds(id).expect("bounds")
    }

    /// Two 50px boxes in a padded column, laid out.
    fn padded_pair(container: Style) -> ViewTree {
        let square = || Style::new().width(50.0).height(50.0);
        let root = View::new()
            .key("stack")
            .style(container.column().width(400.0).height(300.0))
            .child(View::new().key("a").style(square()))
            .child(View::new().key("b").style(square()));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree
    }

    fn half_density() -> DesignTokens {
        let mut tokens = DesignTokens::default();
        tokens.density.scale = 0.5;
        tokens
    }

    #[test]
    fn an_unset_gap_is_none() {
        let tree = padded_pair(Style::new());
        assert_eq!(bounds_of(&tree, "a").y, 0.0);
        assert_eq!(
            bounds_of(&tree, "b").y,
            50.0,
            "unset Style gap defaults to Space::None (0px)"
        );
    }

    #[test]
    fn explicit_space_steps_separate_siblings() {
        let md = padded_pair(Style::new().gap(Space::Md));
        assert_eq!(bounds_of(&md, "b").y, 58.0, "50px box + the 8px Md gap");

        let none = padded_pair(Style::new().gap(Space::None));
        assert_eq!(bounds_of(&none, "b").y, 50.0);
    }

    #[test]
    fn a_density_change_re_resolves_gap_and_padding_in_a_laid_out_tree() {
        let mut tree = padded_pair(Style::new().padding(Space::Lg).gap(Space::Xl));
        assert_eq!(bounds_of(&tree, "a").y, 16.0);
        assert_eq!(bounds_of(&tree, "b").y, 16.0 + 50.0 + 24.0);

        tree.set_design_tokens(half_density());
        tree.compute_layout(400.0, 300.0).expect("layout");

        assert_eq!(bounds_of(&tree, "a").y, 8.0, "Lg padding at half density");
        assert_eq!(
            bounds_of(&tree, "b").y,
            8.0 + 50.0 + 12.0,
            "Xl gap at half density"
        );
    }

    #[test]
    fn a_measure_ignores_density() {
        let mut tree = padded_pair(Style::new().padding(Space::Px(10.0)).gap(Space::Px(6.0)));
        tree.set_design_tokens(half_density());
        tree.compute_layout(400.0, 300.0).expect("layout");
        assert_eq!(bounds_of(&tree, "a").y, 10.0);
        assert_eq!(bounds_of(&tree, "b").y, 10.0 + 50.0 + 6.0);
    }

    #[test]
    fn per_axis_gaps_resolve_through_the_tokens() {
        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .grid_columns([GridTrack::Px(50.0), GridTrack::Px(50.0)])
                    .grid_auto_rows([GridTrack::Px(50.0)])
                    .row_gap(Space::Lg)
                    .column_gap(Space::Sm),
            )
            .children(["a", "b", "c"].map(|k| View::new().key(k).style(Style::new().height(50.0))));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(half_density());
        tree.compute_layout(400.0, 300.0).expect("layout");
        assert_eq!(bounds_of(&tree, "b").x, 50.0 + 2.0, "Sm column gap at half");
        assert_eq!(bounds_of(&tree, "c").y, 50.0 + 8.0, "Lg row gap at half");
    }

    /// Lays out a tree holding one `Radius::Lg` card, generates a scene to
    /// warm the fragment cache, swaps in tokens with a larger `lg`, and
    /// returns the card quad's radii before and after, laying out with
    /// `layout` each time.
    fn card_radii_across_a_token_change(layout: impl Fn(&mut ViewTree)) -> ([f32; 4], [f32; 4]) {
        let mut tokens = DesignTokens::default();
        tokens.radii.lg = 20.0;
        let root = column(
            View::new().key("card").style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::WHITE)
                    .corner_radius(Radius::Lg),
            ),
        );
        let card = |tree: &mut ViewTree| {
            gen_scene(tree)
                .quad_groups
                .iter()
                .flat_map(|g| g.quads.iter())
                .find(|q| q.size == [100.0, 100.0])
                .map(|q| q.style.corner_radii_px())
                .expect("card quad")
        };
        let mut tree = ViewTree::new(root).expect("tree");
        layout(&mut tree);
        let before = card(&mut tree);
        tree.set_design_tokens(tokens);
        layout(&mut tree);
        (before, card(&mut tree))
    }

    #[test]
    fn radii_follow_the_tree_radius_scale_into_the_scene() {
        let (before, after) = card_radii_across_a_token_change(|tree| {
            tree.compute_layout(400.0, 300.0).expect("layout");
        });
        assert_eq!(before, [8.0; 4], "the neutral Lg radius");
        assert_eq!(after, [20.0; 4], "a token change reaches cached fragments");
    }

    #[test]
    fn radii_follow_a_token_change_through_the_text_layout_path() {
        let (before, after) = card_radii_across_a_token_change(|tree| {
            tree.compute_layout_with_text(400.0, 300.0, &mut MockMeasurer)
                .expect("layout");
        });
        assert_eq!(before, [8.0; 4]);
        assert_eq!(after, [20.0; 4]);
    }

    #[test]
    fn state_overrides_resolve_against_the_tree_tokens() {
        let mut tokens = DesignTokens::default();
        tokens.radii.xl = 30.0;
        let root = column(
            View::new()
                .key("button")
                .hover_style(StyleOverride::new().corner_radius(Radius::Xl)),
        );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.set_design_tokens(tokens);

        let id = tree.find_view_by_key("button").expect("button");
        let hover = tree
            .view_at(id)
            .and_then(|v| v.interactive.as_deref())
            .and_then(crate::api::InteractiveStyles::hover)
            .and_then(StyleOverride::corner_radii_px);
        assert_eq!(hover, Some([30.0; 4]));
    }
}

/// A press under the pointer takes the press's adjustments, as its colours
/// replace the hover's: its brightness and opacity replace the hover's
/// rather than landing on the fill the hover already adjusted.
#[test]
fn a_pressed_state_replaces_the_hovers_adjustments() {
    use crate::api::{StyleOverride, Transition};

    let base = Color::srgb(0.2, 0.4, 0.6);
    let hover = StyleOverride::new().brightness(0.2).opacity(0.5);
    let press = StyleOverride::new().brightness(-0.2).opacity(0.8);
    let view = View::new()
        .key("button")
        .style(Style::new().width(100.0).height(40.0).background(base))
        .hover_style(hover.clone())
        .pressed_style(press.clone());
    let id = view.id();
    let mut tree = ViewTree::new(view).expect("tree");
    tree.compute_layout(100.0, 40.0).expect("layout");

    let mut state = InteractionContext::new();
    state.init_animations_from_tree(&tree, Transition::SMOOTH);
    state.set_hovered(Some("button"));
    state.set_pressed("button", true);
    state.settle_animations();

    let style = tree.compute_effective_style(tree.view_at(id).expect("view"), &state);
    let pressed_alone = Style::new().background(base).apply_override(&press, 1.0);
    assert_eq!(style.background, pressed_alone.background);
    assert_eq!(style.opacity, 0.8);

    // Halfway into the press each adjustment is halfway from the hover's:
    // brightness between +0.2 and -0.2 is none, opacity 0.65.
    let mut halfway = Style::new().background(base);
    Adjustments::NONE
        .then(&hover, 1.0)
        .then(&press, 0.5)
        .apply(&mut halfway);
    assert_eq!(halfway.background, base);
    assert!((halfway.opacity - 0.65).abs() < 1e-6, "{}", halfway.opacity);
}

/// The paper each label of `root` is drawn over, by its text.
fn papers(root: View) -> Vec<(String, Option<[f32; 3]>)> {
    let mut tree = ViewTree::new(root).expect("failed to create view tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(400.0, 300.0, &mut measurer)
        .unwrap();
    tree.generate_positioned_text(None)
        .into_iter()
        .map(|text| (text.text, text.paper))
        .collect()
}

fn label(text: &str) -> View {
    View::new().text(text).font_size(14.0)
}

#[test]
fn text_takes_the_nearest_solid_fill_under_it_as_its_paper() {
    let blue = Color::rgb(0, 65, 184);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .background(Color::WHITE),
        )
        .child(label("on the window"))
        .child(
            View::new()
                .style(Style::new().background(blue))
                .child(View::new().child(label("on the button"))),
        )
        .child(label("on itself").style(Style::new().background(Color::BLACK)));
    assert_eq!(
        papers(root),
        [
            ("on the window".to_string(), Some([1.0; 3])),
            (
                "on the button".to_string(),
                Some([blue.linear_r(), blue.linear_g(), blue.linear_b()])
            ),
            ("on itself".to_string(), Some([0.0; 3])),
        ]
    );
}

#[test]
fn text_over_no_one_colour_has_no_paper() {
    let root = View::new()
        .style(Style::new().width(400.0).height(300.0))
        .child(label("on nothing"))
        .child(
            View::new()
                .style(Style::new().gradient(Color::RED, Color::BLUE))
                .child(label("on a gradient"))
                .child(
                    View::new()
                        .style(Style::new().background(Color::WHITE))
                        .child(label("on a card over it")),
                ),
        );
    assert_eq!(
        papers(root),
        [
            ("on nothing".to_string(), None),
            ("on a gradient".to_string(), None),
            ("on a card over it".to_string(), Some([1.0; 3])),
        ]
    );
}

#[test]
fn a_see_through_fill_tints_the_paper_under_its_text() {
    let scrim = Color::linear(0.0, 0.0, 0.0, 0.5);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .background(Color::WHITE),
        )
        .child(
            View::new()
                .style(Style::new().background(scrim))
                .child(label("on a scrim")),
        );
    assert_eq!(papers(root), [("on a scrim".to_string(), Some([0.5; 3]))]);
}

// =============================================================================
// CSS Box-Model Borders
// =============================================================================

#[test]
fn border_reserves_layout_space_for_children() {
    let child = View::new()
        .key("child")
        .style(Style::new().width(80.0).height(40.0));
    let boxed = View::new()
        .key("box")
        .style(
            Style::new()
                .border_top(2.0, Color::RED)
                .border_right(3.0, Color::RED)
                .border_bottom(4.0, Color::RED)
                .border_left(5.0, Color::RED)
                .padding(Space::Px(10.0)),
        )
        .child(child);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(boxed);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");

    let box_id = tree.find_view_by_key("box").expect("box");
    let child_id = tree.find_view_by_key("child").expect("child");
    let bb = tree.get_bounds(box_id).expect("box bounds");
    let cb = tree.get_bounds(child_id).expect("child bounds");

    assert_eq!(tree.get_computed_border(box_id), Some([2.0, 3.0, 4.0, 5.0]));
    // Auto-sized container grows by border + padding around the 80x40 child.
    assert_eq!(bb.width, 5.0 + 10.0 + 80.0 + 10.0 + 3.0);
    assert_eq!(bb.height, 2.0 + 10.0 + 40.0 + 10.0 + 4.0);
    // Child sits inside border + padding.
    assert_eq!(cb.x, bb.x + 5.0 + 10.0);
    assert_eq!(cb.y, bb.y + 2.0 + 10.0);
}

#[test]
fn box_sizing_border_box_vs_content_box_with_borders() {
    let mk = |key: &'static str, sizing: crate::api::BoxSizing| {
        View::new()
            .key(key)
            .style(
                Style::new()
                    .box_sizing(sizing)
                    .width(100.0)
                    .height(60.0)
                    .padding(Space::Px(8.0))
                    .border(4.0, Color::WHITE),
            )
            .child(
                View::new()
                    .key(format!("{key}-child"))
                    .style(Style::new().width_percent(100.0).height_percent(100.0)),
            )
    };
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(mk("bb", crate::api::BoxSizing::BorderBox))
        .child(mk("cb", crate::api::BoxSizing::ContentBox));

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");

    let bb = tree
        .get_bounds(tree.find_view_by_key("bb").unwrap())
        .unwrap();
    let bb_child = tree
        .get_bounds(tree.find_view_by_key("bb-child").unwrap())
        .unwrap();
    assert_eq!((bb.width, bb.height), (100.0, 60.0));
    assert_eq!((bb_child.width, bb_child.height), (76.0, 36.0));
    assert_eq!((bb_child.x - bb.x, bb_child.y - bb.y), (12.0, 12.0));

    let cb = tree
        .get_bounds(tree.find_view_by_key("cb").unwrap())
        .unwrap();
    let cb_child = tree
        .get_bounds(tree.find_view_by_key("cb-child").unwrap())
        .unwrap();
    assert_eq!((cb.width, cb.height), (124.0, 84.0));
    assert_eq!((cb_child.width, cb_child.height), (100.0, 60.0));
}

#[test]
fn negative_margin_child_overlaps_parent_bottom_border() {
    let inactive = View::new()
        .key("inactive")
        .style(Style::new().width(60.0).height(28.0));
    let active = View::new().key("active").style(
        Style::new()
            .width(60.0)
            .height(29.0)
            .margin_bottom(-1.0)
            .border_top(1.0, Color::WHITE)
            .border_left(1.0, Color::WHITE)
            .border_right(1.0, Color::WHITE),
    );
    let bar = View::new()
        .key("bar")
        .style(
            Style::new()
                .row()
                .align(crate::api::AlignItems::Stretch)
                .border_bottom(1.0, Color::WHITE),
        )
        .child(active)
        .child(inactive);
    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(100.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(bar);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(300.0, 100.0).expect("layout");

    let bar_b = tree
        .get_bounds(tree.find_view_by_key("bar").unwrap())
        .unwrap();
    let active_b = tree
        .get_bounds(tree.find_view_by_key("active").unwrap())
        .unwrap();
    let inactive_b = tree
        .get_bounds(tree.find_view_by_key("inactive").unwrap())
        .unwrap();

    assert_eq!(bar_b.height, 29.0, "28px content + 1px bottom border");
    assert_eq!(
        inactive_b.y + inactive_b.height,
        bar_b.y + bar_b.height - 1.0,
        "inactive tab stops above the bar's bottom border"
    );
    assert_eq!(
        active_b.y + active_b.height,
        bar_b.y + bar_b.height,
        "negative-margin active tab reaches through the bar's bottom border"
    );
}

#[test]
fn bordered_text_insets_include_border_and_padding() {
    let view = View::new()
        .key("label")
        .text("hello")
        .font_size(14.0)
        .line_height(20.0)
        .text_valign(crate::api::TextValign::Top)
        .style(
            Style::new()
                .border_top(2.0, Color::WHITE)
                .border_left(3.0, Color::WHITE)
                .border_bottom(4.0, Color::WHITE)
                .border_right(5.0, Color::WHITE)
                .padding(Space::Px(6.0)),
        );
    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(100.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(view);

    let mut tree = ViewTree::new(root).expect("tree");
    let mut measurer = MockMeasurer;
    tree.compute_layout_with_text(300.0, 100.0, &mut measurer)
        .expect("layout");

    let id = tree.find_view_by_key("label").unwrap();
    let bounds = tree.get_bounds(id).unwrap();
    let texts = tree.generate_positioned_text(None);
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].x, bounds.x + 3.0 + 6.0);
    assert_eq!(texts[0].y, bounds.y + 2.0 + 6.0);
    // MockMeasurer measures "hello" at 14px as 5 * 14 * 0.6 = 42px wide, 20px tall.
    assert_eq!(bounds.width, 42.0 + 3.0 + 5.0 + 12.0);
    assert_eq!(bounds.height, 20.0 + 2.0 + 4.0 + 12.0);
}

#[test]
fn overflow_hidden_clips_children_to_padding_box_inside_borders() {
    let child = View::new().style(
        Style::new()
            .width(100.0)
            .height(100.0)
            .background(Color::BLUE),
    );
    let container = View::new()
        .style(
            Style::new()
                .width(60.0)
                .height(50.0)
                .corner_radius(Radius::Px(10.0))
                .border(3.0, Color::RED)
                .overflow(Overflow::Hidden)
                .background(Color::WHITE),
        )
        .child(child);
    let root = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(200.0)
                .align(crate::api::AlignItems::Start),
        )
        .child(container);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(200.0, 200.0).expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0);

    let child_group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(|q| q.style.background == Color::BLUE))
        .expect("child group");
    assert_eq!(
        child_group.clip_rect,
        Some([3.0, 3.0, 54.0, 44.0]),
        "overflow clip is inset by the 3px border"
    );
    let mask = child_group.alpha_mask.as_ref().expect("rounded alpha mask");
    assert_eq!(mask.bounds, [3.0, 3.0, 54.0, 44.0]);
    assert_eq!(mask.corner_radii, [7.0; 4]);
}

#[inline(never)]
fn build_deep_view_chain(depth: usize) -> View {
    let mut view = View::new()
        .style(
            Style::new()
                .width(120.0)
                .height(24.0)
                .background(Color::BLUE),
        )
        .text("deep leaf");
    for _ in 1..depth {
        view = View::new()
            .style(Style::new().column().width_percent(100.0))
            .child(view);
    }
    View::new()
        .style(Style::new().width(800.0).height(600.0).column())
        .child(view)
}

/// A 128-level view chain (two views per widget at `lumina-builder`'s 61-level
/// limit, plus chrome) must build its layout tree, lay out with text, emit a
/// visible scene, and drop inside Windows' 1 MiB main-thread stack even in an
/// unoptimized build.
#[test]
fn deep_tree_layout_and_scene_fit_within_one_mebibyte_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let root = build_deep_view_chain(128);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(800.0, 600.0).expect("layout");
            let mut measurer = MockMeasurer;
            tree.compute_layout_with_text(800.0, 600.0, &mut measurer)
                .expect("text layout");
            let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 1.0);
            assert!(
                scene
                    .quad_groups
                    .iter()
                    .flat_map(|g| g.quads.iter())
                    .any(|q| q.style.background == Color::BLUE),
                "deepest leaf quad must be emitted, not culled"
            );
            assert_eq!(scene.text.len(), 1);
            assert_eq!(scene.text[0].text, "deep leaf");
            drop(tree);
        })
        .expect("thread starts")
        .join()
        .expect("deep tree must not overflow a 1 MiB stack");
}

/// Sibling buttons with fractional intrinsic widths in a row inside a
/// fractionally offset parent (such as a `split_view` pane) must keep an exact,
/// uniform gap between every adjacent pair. Under Taffy 0.14.0's local-vs-
/// cumulative rounding mismatch, a 2 px gap swung between 1 px and 3 px.
#[test]
fn row_gap_stays_uniform_inside_fractionally_offset_parent() {
    let widths = [56.3_f32, 56.3, 63.0, 69.7];
    let buttons: Vec<View> = widths
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            View::new()
                .key(format!("btn-{i}"))
                .style(Style::new().width(w).height(28.0).flex_shrink(0.0))
        })
        .collect();
    let row = View::new()
        .style(Style::new().row().gap(Space::Px(2.0)))
        .children(buttons);
    // Simulate a split_view placing the right pane at a fractional X offset.
    let root = View::new()
        .style(Style::new().row().width(1440.0).height(400.0))
        .children(vec![
            View::new().style(Style::new().width(1099.4).height(400.0)),
            View::new()
                .style(
                    Style::new()
                        .column()
                        .flex_grow(1.0)
                        .padding_left(Space::Px(12.0)),
                )
                .child(row),
        ]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(1440.0, 400.0).expect("layout");

    let rects: Vec<_> = (0..widths.len())
        .map(|i| tree.view_by_key(&format!("btn-{i}")).expect("btn").1)
        .collect();
    for pair in rects.windows(2) {
        let gap = pair[1].x - (pair[0].x + pair[0].width);
        assert!(
            (gap - 2.0).abs() < 1e-3,
            "expected uniform 2.0 px gap, got {gap} between {:?} and {:?}",
            pair[0],
            pair[1]
        );
    }
}
