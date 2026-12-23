//! How a text run's widths are chosen: the width it is shaped against, the
//! width its alignment centres, and the width it breaks at.
//!
//! The scene walk ([`view_tree_scene`](super::view_tree_scene)) places text;
//! these are the rules it and layout share. The tests here pin text
//! placement as both frames see it.

use crate::api::text_content::{TextContent, TextOverflow};

/// The width a run is shaped against.
///
/// Layout decided whether the run fits its box; shaping follows that
/// decision rather than re-deciding it by a rounding hair. Run-level letter
/// spacing is applied during shaping, so `intrinsic_width` and `content_width`
/// are already in the same tracked coordinate space. A run whose single-line
/// width fits the content box — within the pixel layout rounding can take off
/// a box — is shaped a pixel wider than it needs, so it neither wraps nor
/// ellipsizes. One that does not is shaped at the content width with half a
/// pixel of slack — a line that fills the box exactly must not break by
/// rounding — so the modes that break or truncate do so at the box. Clip
/// shapes at the text's own width — nothing breaks, the overflow is clipped at
/// render time.
pub(super) fn shaping_width(tc: &TextContent, intrinsic_width: f32, content_width: f32) -> f32 {
    match tc.overflow {
        TextOverflow::Clip => intrinsic_width,
        TextOverflow::Wrap { .. } | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis => {
            match breaking_width(tc, intrinsic_width, content_width) {
                Some(width) => width,
                None if intrinsic_width + 1.0 > content_width => {
                    intrinsic_width.max(content_width) + 1.0
                }
                None => content_width.max(0.0),
            }
        }
    }
}

/// The width a run is aligned by in its content box: its measured width,
/// except for a run an ellipsis cuts to the box. That run is shaped no wider
/// than the box, so aligning it by its full width would push it off the
/// box's start by part of its overflow — all of it, for a centered label
/// squeezed below half its width. It aligns as a box-wide run instead: at
/// the start, as CSS aligns a line its content overflows. The fit decision
/// is [`breaking_width`]'s, so a run that fits within rounding keeps its own
/// width.
pub(super) fn aligned_width(
    tc: &TextContent,
    measured_width: f32,
    intrinsic_width: f32,
    content_width: f32,
) -> f32 {
    let ellipsized = matches!(
        tc.overflow,
        TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
    ) && breaking_width(tc, intrinsic_width, content_width).is_some();
    if ellipsized {
        content_width
    } else {
        measured_width
    }
}

/// The width a run that overflows its content box breaks or truncates at;
/// `None` for a run that fits on one line within the pixel layout rounding can
/// take off a box. The one fit decision the shaping width and the wrapped
/// re-measurement both follow, so a run is never measured as wrapped and drawn
/// as one line, or the reverse.
pub(super) fn breaking_width(
    _tc: &TextContent,
    intrinsic_width: f32,
    content_width: f32,
) -> Option<f32> {
    if intrinsic_width <= content_width + 1.0 {
        return None;
    }
    Some((content_width + 0.5).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::StyleOverride;
    use crate::api::design::Space;
    use crate::api::text_content::VibrantTextConfig;
    use crate::api::text_content::{TextAlign, TextValign};
    use crate::api::{Color, Overflow};
    use crate::api::{Style, View};
    use crate::layout::view_tree::ViewTree;
    use crate::layout::{InteractionContext, PositionedText, TextMeasurer};

    struct MockMeasurer;

    impl TextMeasurer for MockMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            let width = text.len() as f32 * font_size * 0.6;
            (width, line_height)
        }
    }

    /// The text a flat frame draws.
    fn flat_text(
        tree: &ViewTree,
        state: Option<&InteractionContext>,
        apply_transform: bool,
    ) -> Vec<PositionedText> {
        crate::layout::view_tree_scene::generate_flat_scene(tree, state, apply_transform).text
    }

    /// The text a clipped frame draws.
    fn clipped_text(
        tree: &ViewTree,
        state: Option<&InteractionContext>,
        alpha: f32,
    ) -> Vec<PositionedText> {
        let idle = InteractionContext::new();
        tree.generate_clipped_scene_uncached(state.unwrap_or(&idle), alpha)
            .text
    }

    /// The text a window's main tree draws, its caching scroll containers'
    /// text keyed to their content layers.
    fn layered_text(tree: &mut ViewTree) -> Vec<PositionedText> {
        tree.generate_clipped_scene_with_cache(
            &InteractionContext::new(),
            1.0,
            &std::collections::HashSet::new(),
        )
        .text
    }

    fn make_tree_with_text(root: View, viewport_w: f32, viewport_h: f32) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("tree creation");
        let mut measurer = MockMeasurer;
        tree.compute_layout_with_text(viewport_w, viewport_h, &mut measurer)
            .unwrap();
        tree
    }

    // === Basic behavior ===

    #[test]
    fn empty_tree_returns_empty_vec() {
        // A view with no text should produce no text items
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let tree = make_tree_with_text(root, 100.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert!(items.is_empty());
    }

    #[test]
    fn vibrant_config_reaches_positioned_text() {
        let config = VibrantTextConfig::with_colors([0.9, 0.95, 1.0, 1.0], [0.05, 0.1, 0.15, 1.0]);
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Adaptive")
            .text_vibrant(config);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].vibrant, Some(config));

        let plain = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Plain");
        let tree = make_tree_with_text(plain, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items[0].vibrant, None);
    }

    #[test]
    fn text_vibrant_auto_creates_text_content() {
        let view = View::new().text_vibrant_auto();
        let tc = view.text_content.as_ref().expect("text content created");
        assert_eq!(tc.vibrant, Some(VibrantTextConfig::default()));
    }

    #[test]
    fn empty_string_produces_no_text() {
        let root = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("")
            .font_size(16.0);
        let tree = make_tree_with_text(root, 100.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert!(items.is_empty());
    }

    /// An empty field is still a line with a caret on it: its text item is
    /// generated so the compositor can place the caret from real metrics.
    #[test]
    fn empty_text_with_edit_state_is_still_a_text_item() {
        let root = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("")
            .font_size(16.0)
            .text_edit_info(Some(crate::api::text_content::TextEditInfo {
                caret: Some(crate::api::text_content::CaretInfo {
                    byte_offset: 0,
                    color: Color::BLACK,
                    width: 2.0,
                    corner_radius: 1.0,
                    height_padding: 0.0,
                }),
                selection: None,
            }));
        let tree = make_tree_with_text(root, 100.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "");
        assert!(items[0].edit_info.is_some());
    }

    #[test]
    fn single_view_with_text() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let root_id = root.id();
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].view_id, root_id);
        assert_eq!(items[0].text, "Hello");
        assert_eq!(items[0].font_size, 16.0);
    }

    #[test]
    fn multiple_children_with_text() {
        let child1 = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("A")
            .font_size(14.0);
        let child2 = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("B")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0).column())
            .child(child1)
            .child(child2);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 2);
    }

    // === Text alignment ===

    #[test]
    fn text_align_start() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Start);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Start alignment: x = content_x = 0 (no padding)
        assert!((items[0].x - 0.0).abs() < 0.001);
    }

    #[test]
    fn text_align_center() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Center);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // "Hi" = 2 chars * 16 * 0.6 = 19.2 width
        // Center: x = (200 - 19.2) / 2 = 90.4
        let expected = (200.0 - 19.2) / 2.0;
        assert!((items[0].x - expected).abs() < 0.1);
    }

    #[test]
    fn text_align_end() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::End);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // End: x = 200 - 19.2 = 180.8
        let text_width = 2.0 * 16.0 * 0.6;
        let expected = 200.0 - text_width;
        assert!((items[0].x - expected).abs() < 0.1);
    }

    // === Vertical alignment ===

    #[test]
    fn text_valign_top() {
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].y - 0.0).abs() < 0.001);
    }

    #[test]
    fn text_valign_center() {
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_valign(TextValign::Center);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Center: y = (100 - 20) / 2 = 40
        assert!((items[0].y - 40.0).abs() < 0.1);
    }

    #[test]
    fn text_valign_bottom() {
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_valign(TextValign::Bottom);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Bottom: y = 100 - 20 = 80
        assert!((items[0].y - 80.0).abs() < 0.1);
    }

    // === Flex-derived alignment on leaf text views ===

    #[test]
    fn style_center_centers_leaf_text_within_fixed_and_min_width_boxes() {
        // Fixed square badge (e.g. a 18x18 step pill with a single digit).
        let badge = View::new()
            .style(Style::new().width(18.0).height(18.0).center())
            .text("1")
            .font_size(10.0)
            .line_height(12.0);
        let tree = make_tree_with_text(badge, 100.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        let text_w = 10.0 * 0.6;
        assert!((items[0].x - (18.0 - text_w) / 2.0).abs() < 0.1);
        assert!((items[0].y - (18.0 - 12.0) / 2.0).abs() < 0.1);

        // Min-width pill with symmetric padding: text must center inside the
        // extra space added by `min_width`, not hug `padding_left`.
        let pill = View::new()
            .style(
                Style::new()
                    .min_width(54.0)
                    .padding_vh(Space::Px(2.0), Space::Px(6.0))
                    .center(),
            )
            .text("Hi")
            .font_size(10.0)
            .line_height(12.0);
        let tree = make_tree_with_text(pill, 100.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        let text_w = 2.0 * 10.0 * 0.6;
        let expected_x = 6.0 + ((54.0 - 12.0) - text_w) / 2.0;
        assert!((items[0].x - expected_x).abs() < 0.1);
    }

    #[test]
    fn flex_axes_align_leaf_text_in_row_and_column() {
        use crate::api::{AlignItems, JustifyContent};

        // Row: justify -> horizontal, align -> vertical.
        let row_end_top = View::new()
            .style(
                Style::new()
                    .row()
                    .width(200.0)
                    .height(100.0)
                    .justify(JustifyContent::End)
                    .align(AlignItems::Start),
            )
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0);
        let tree = make_tree_with_text(row_end_top, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        let text_w = 2.0 * 16.0 * 0.6;
        assert!((items[0].x - (200.0 - text_w)).abs() < 0.1);
        assert!((items[0].y - 0.0).abs() < 0.1);

        // Column: align -> horizontal, justify -> vertical.
        let col_center_bottom = View::new()
            .style(
                Style::new()
                    .column()
                    .width(200.0)
                    .height(100.0)
                    .align(AlignItems::Center)
                    .justify(JustifyContent::End),
            )
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0);
        let tree = make_tree_with_text(col_center_bottom, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert!((items[0].x - (200.0 - text_w) / 2.0).abs() < 0.1);
        assert!((items[0].y - (100.0 - 20.0)).abs() < 0.1);
    }

    #[test]
    fn explicit_text_align_overrides_flex_centering() {
        let view = View::new()
            .style(Style::new().width(200.0).height(100.0).center())
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_align(TextAlign::Start)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(view, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert!((items[0].x - 0.0).abs() < 0.001);
        assert!((items[0].y - 0.0).abs() < 0.001);
    }

    #[test]
    fn default_row_and_column_styles_preserve_start_horizontal_and_center_vertical() {
        for style in [
            Style::new().width(200.0).height(100.0),
            Style::new().column().width(200.0).height(100.0),
        ] {
            let view = View::new()
                .style(style)
                .text("Hi")
                .font_size(16.0)
                .line_height(20.0);
            let tree = make_tree_with_text(view, 200.0, 100.0);
            let items = flat_text(&tree, None, true);
            assert!((items[0].x - 0.0).abs() < 0.001);
            assert!((items[0].y - 40.0).abs() < 0.1);
        }
    }

    // === Z-index accumulation ===

    #[test]
    fn z_index_from_parent() {
        let child = View::new()
            .style(Style::new().width(50.0).height(30.0))
            .text("Hi")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0).z_index(10.0))
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].z_index - 10.0).abs() < 0.001);
    }

    #[test]
    fn z_index_accumulates_through_hierarchy() {
        let grandchild = View::new()
            .style(Style::new().width(50.0).height(30.0).z_index(3.0))
            .text("Hi")
            .font_size(14.0);
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0).z_index(5.0))
            .child(grandchild);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0).z_index(2.0))
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // 2.0 + 5.0 + 3.0 = 10.0
        assert!((items[0].z_index - 10.0).abs() < 0.001);
    }

    // === Text overflow modes ===

    #[test]
    fn text_overflow_wrap_no_clip_bounds() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(items[0].clip_bounds.is_none());
    }

    #[test]
    fn text_overflow_clip_has_clip_bounds() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Clip);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(items[0].clip_bounds.is_some());
        let clip = items[0].clip_bounds.unwrap();
        // Clip bounds = content area (no padding)
        assert!((clip[2] - 200.0).abs() < 0.1); // width
        assert!((clip[3] - 50.0).abs() < 0.1); // height
    }

    #[test]
    fn text_overflow_ellipsis_has_clip_bounds() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Ellipsis);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(items[0].clip_bounds.is_some());
    }

    // === Text color ===

    #[test]
    fn text_color_explicit() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_color(Color::RED);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].color[0] - Color::RED.linear_r()).abs() < 0.001);
    }

    #[test]
    fn text_color_defaults_to_black() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // BLACK = r:0, g:0, b:0, a:1
        assert!((items[0].color[0] - 0.0).abs() < 0.001);
        assert!((items[0].color[1] - 0.0).abs() < 0.001);
        assert!((items[0].color[2] - 0.0).abs() < 0.001);
        assert!((items[0].color[3] - 1.0).abs() < 0.001);
    }

    #[test]
    fn text_color_inherited_from_parent_style() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hi")
            .font_size(14.0);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .text_color(Color::GREEN),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].color[1] - Color::GREEN.linear_g()).abs() < 0.001);
    }

    #[test]
    fn text_color_explicit_overrides_inherited() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hi")
            .font_size(14.0)
            .text_color(Color::BLUE);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .text_color(Color::RED),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Child's explicit BLUE should win over parent's RED
        assert!((items[0].color[2] - Color::BLUE.linear_b()).abs() < 0.001);
    }

    // === Inheritable Style::font_family ===

    #[test]
    fn font_family_inherited_from_parent_style_in_layout_and_scene() {
        struct RecordingMeasurer {
            seen: Vec<(String, Option<String>)>,
        }
        impl TextMeasurer for RecordingMeasurer {
            fn measure_text(
                &mut self,
                text: &str,
                font_size: f32,
                line_height: f32,
                _max_width: Option<f32>,
                _font_weight: Option<u16>,
                font_family: Option<&str>,
            ) -> (f32, f32) {
                self.seen
                    .push((text.to_string(), font_family.map(str::to_owned)));
                // Give JetBrains Mono wider metrics so layout depends on family.
                let factor = if font_family == Some("JetBrains Mono") {
                    0.8
                } else {
                    0.5
                };
                (text.len() as f32 * font_size * factor, line_height)
            }
        }

        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(200.0)
                    .column()
                    .font_family("Inter"),
            )
            .child(
                View::new()
                    .key("inherited")
                    .text("Inherited")
                    .font_size(16.0),
            )
            .child(
                View::new()
                    .style(Style::new().font_family("JetBrains Mono"))
                    .child(
                        View::new()
                            .key("child-style-override")
                            .text("Mono")
                            .font_size(16.0),
                    )
                    .child(
                        View::new()
                            .key("explicit-override")
                            .text("Explicit")
                            .font_size(16.0)
                            .font_family("Georgia"),
                    ),
            );

        let mut tree = ViewTree::new(root).expect("tree creation");
        let mut measurer = RecordingMeasurer { seen: Vec::new() };
        tree.compute_layout_with_text(400.0, 200.0, &mut measurer)
            .expect("layout");

        assert!(
            measurer
                .seen
                .contains(&("Inherited".to_string(), Some("Inter".to_string()))),
            "layout measurer must receive parent's Style::font_family"
        );
        assert!(
            measurer
                .seen
                .contains(&("Mono".to_string(), Some("JetBrains Mono".to_string()))),
            "layout measurer must receive child Style::font_family override"
        );
        assert!(
            measurer
                .seen
                .contains(&("Explicit".to_string(), Some("Georgia".to_string()))),
            "layout measurer must receive explicit View::font_family override"
        );

        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].text, "Inherited");
        assert_eq!(items[0].font_family.as_deref(), Some("Inter"));
        assert_eq!(items[1].text, "Mono");
        assert_eq!(items[1].font_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(items[2].text, "Explicit");
        assert_eq!(items[2].font_family.as_deref(), Some("Georgia"));
    }

    #[test]
    fn font_family_invalidates_layout_and_visual_hashes() {
        let base = Style::new();
        let inter = Style::new().font_family("Inter");
        let mono = Style::new().font_family("JetBrains Mono");

        assert_ne!(base.layout_hash(), inter.layout_hash());
        assert_ne!(inter.layout_hash(), mono.layout_hash());
        assert_ne!(base.visual_hash(), inter.visual_hash());
        assert_ne!(inter.visual_hash(), mono.visual_hash());
        assert_ne!(base.paint_hash(), inter.paint_hash());
        assert_eq!(
            inter.layout_hash(),
            Style::new().font_family("Inter").layout_hash()
        );
    }

    // === Padding affects content area ===

    #[test]
    fn padding_offsets_text_position() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .padding(Space::Px(20.0)),
            )
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // With 20px padding on all sides, content starts at (20, 20)
        assert!((items[0].x - 20.0).abs() < 0.1);
        assert!((items[0].y - 20.0).abs() < 0.1);
    }

    #[test]
    fn padding_reduces_content_width_for_center_alignment() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .padding(Space::Px(20.0)),
            )
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Center);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Content width = 200 - 40 = 160
        // text_width = 2 * 16 * 0.6 = 19.2
        // x = 20 + (160 - 19.2) / 2 = 20 + 70.4 = 90.4
        let expected = 20.0 + (160.0 - 19.2) / 2.0;
        assert!((items[0].x - expected).abs() < 0.1);
    }

    // === Clipped text generation ===

    #[test]
    fn clipped_text_no_overflow_hidden() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = clipped_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // No overflow hidden parent → no inherited clip
        assert!(items[0].clip_bounds.is_none());
    }

    #[test]
    fn clipped_text_with_overflow_hidden_parent() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hello")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = clipped_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Overflow::Hidden on parent → clip bounds set
        assert!(items[0].clip_bounds.is_some());
        let clip = items[0].clip_bounds.unwrap();
        assert!((clip[2] - 200.0).abs() < 0.1); // parent width
        assert!((clip[3] - 100.0).abs() < 0.1); // parent height
    }

    /// A single-line run under a clipping parent keeps its own box: the two
    /// clips intersect, and the one straddling the parent's edge is cut by
    /// both.
    #[test]
    fn clipped_single_line_text_intersects_its_box_with_the_parent_clip() {
        let label = |x: f32| {
            View::new()
                .style(
                    Style::new()
                        .position(crate::api::Position::Absolute)
                        .left(x)
                        .top(10.0)
                        .width(100.0)
                        .height(30.0),
                )
                .text("Hello")
                .font_size(14.0)
                .text_overflow(TextOverflow::Clip)
        };
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden),
            )
            .child(label(20.0))
            .child(label(150.0));
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = clipped_text(&tree, None, 1.0);
        let clips: Vec<_> = items.iter().map(|t| t.clip_bounds).collect();
        assert_eq!(
            clips,
            [
                Some([20.0, 10.0, 100.0, 30.0]),
                Some([150.0, 10.0, 50.0, 30.0]),
            ]
        );
    }

    /// An empty field's edit node is a zero-width box on the clip's edge;
    /// its caret still paints, so the node is not culled as invisible.
    #[test]
    fn empty_edit_text_on_the_clip_edge_is_not_culled() {
        let caret = crate::api::text_content::CaretInfo {
            byte_offset: 0,
            color: Color::BLACK,
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 2.0,
        };
        let field = View::new().text("").font_size(14.0).text_edit_info(Some(
            crate::api::text_content::TextEditInfo {
                caret: Some(caret),
                selection: None,
            },
        ));
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden),
            )
            .child(field);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = clipped_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        assert!(items[0].edit_info.is_some());
        assert_eq!(items[0].x, 0.0);
    }

    // === Hover style text color override ===

    #[test]
    fn hover_style_text_color_override() {
        use super::super::interaction_state::InteractionContext;

        let child = View::new()
            .key("btn")
            .style(
                Style::new()
                    .width(100.0)
                    .height(40.0)
                    .background(Color::BLUE),
            )
            .hover_style(StyleOverride::new().text_color(Color::RED))
            .text("Click")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);

        let mut ctx = InteractionContext::new();
        ctx.init_animations_from_tree(&tree, crate::api::Transition::default());
        ctx.set_hovered(Some("btn"));
        // Advance animations so hover spring reaches ~1.0
        for _ in 0..60 {
            ctx.update_animations(1.0 / 60.0);
        }

        let items = flat_text(&tree, Some(&ctx), true);
        assert_eq!(items.len(), 1);
        // Hovered text color should be close to RED
        assert!(
            items[0].color[0] > 0.5,
            "red channel should be high when hovered"
        );
    }

    // === Parent and child both have text ===

    #[test]
    fn parent_and_child_both_have_text() {
        let child = View::new()
            .style(Style::new().width(80.0).height(30.0))
            .text("child")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("parent")
            .font_size(16.0)
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 2);
    }

    // === Overflow mode preserved in output ===

    #[test]
    fn overflow_mode_preserved_in_positioned_text() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Ellipsis);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(matches!(items[0].overflow, TextOverflow::Ellipsis));
    }

    /// A run an ellipsis cuts is shaped to its box, so wherever it is aligned
    /// it starts at the box: aligned by its full 60 px in a 20 px box, a
    /// centered run would start 20 px left of the box and be clipped away.
    #[test]
    fn an_ellipsized_run_starts_at_its_box_however_it_is_aligned() {
        let label = |width: f32, align: TextAlign, overflow: TextOverflow| {
            View::new()
                .style(
                    Style::new()
                        .width(width)
                        .height(20.0)
                        .padding(Space::Px(4.0)),
                )
                .text("abcdefghij")
                .font_size(10.0)
                .text_align(align)
                .text_overflow(overflow)
        };
        let starts = |view: View| {
            let mut tree = make_tree_with_text(view, 400.0, 100.0);
            let state = InteractionContext::new();
            let x = |items: Vec<PositionedText>| items.iter().map(|t| t.x).collect::<Vec<_>>();
            [
                x(flat_text(&tree, None, true)),
                x(clipped_text(&tree, None, 0.0)),
                x(tree.generate_clipped_scene(&state, 0.0).text),
            ]
        };
        for overflow in [TextOverflow::Ellipsis, TextOverflow::MiddleEllipsis] {
            for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
                assert_eq!(
                    starts(label(28.0, align, overflow)),
                    [[4.0], [4.0], [4.0]],
                    "{align:?} {overflow:?}"
                );
            }
        }
        // A run with room keeps its alignment.
        assert_eq!(
            starts(label(200.0, TextAlign::Center, TextOverflow::Ellipsis)),
            [[70.0], [70.0], [70.0]]
        );
    }

    // === Style translation applied to text position ===

    #[test]
    fn translation_offsets_text_position() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .translation(30.0, 20.0),
            )
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Translation should offset text by (30, 20) from the layout position
        assert!(
            (items[0].x - 30.0).abs() < 0.1,
            "x={}, expected 30.0",
            items[0].x
        );
        assert!(
            (items[0].y - 20.0).abs() < 0.1,
            "y={}, expected 20.0",
            items[0].y
        );
    }

    #[test]
    fn translation_cascades_to_child_text() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("child")
            .font_size(14.0)
            .text_valign(TextValign::Top);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .translation(50.0, 40.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Child text should be offset by parent's translation
        assert!(
            (items[0].x - 50.0).abs() < 0.1,
            "x={}, expected 50.0",
            items[0].x
        );
        assert!(
            (items[0].y - 40.0).abs() < 0.1,
            "y={}, expected 40.0",
            items[0].y
        );
    }

    #[test]
    fn translation_accumulates_parent_and_child() {
        let child = View::new()
            .style(
                Style::new()
                    .width(100.0)
                    .height(30.0)
                    .translation(10.0, 5.0),
            )
            .text("nested")
            .font_size(14.0)
            .text_valign(TextValign::Top);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .translation(20.0, 15.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Parent translation (20, 15) cascades to child, plus child's own (10, 5)
        assert!(
            (items[0].x - 30.0).abs() < 0.1,
            "x={}, expected 30.0",
            items[0].x
        );
        assert!(
            (items[0].y - 20.0).abs() < 0.1,
            "y={}, expected 20.0",
            items[0].y
        );
    }

    #[test]
    fn translation_with_padding_and_alignment() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .padding(Space::Px(10.0))
                    .translation(25.0, 15.0),
            )
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // content_x = 0 + 10 (padding), then translation adds 25 → 35
        // content_y = 0 + 10 (padding), then translation adds 15 → 25
        assert!(
            (items[0].x - 35.0).abs() < 0.1,
            "x={}, expected 35.0",
            items[0].x
        );
        assert!(
            (items[0].y - 25.0).abs() < 0.1,
            "y={}, expected 25.0",
            items[0].y
        );
    }

    #[test]
    fn translation_offsets_clip_bounds() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .translation(30.0, 20.0),
            )
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Clip);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = flat_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        let clip = items[0].clip_bounds.expect("should have clip bounds");
        // Clip bounds should be offset by translation
        assert!(
            (clip[0] - 30.0).abs() < 0.1,
            "clip_x={}, expected 30.0",
            clip[0]
        );
        assert!(
            (clip[1] - 20.0).abs() < 0.1,
            "clip_y={}, expected 20.0",
            clip[1]
        );
    }

    #[test]
    fn zero_translation_matches_no_translation() {
        let without = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let with_zero = View::new()
            .style(Style::new().width(200.0).height(50.0).translation(0.0, 0.0))
            .text("Hello")
            .font_size(16.0);
        let tree_without = make_tree_with_text(without, 200.0, 50.0);
        let tree_with = make_tree_with_text(with_zero, 200.0, 50.0);
        let items_without = flat_text(&tree_without, None, true);
        let items_with = flat_text(&tree_with, None, true);
        assert!((items_without[0].x - items_with[0].x).abs() < 0.001);
        assert!((items_without[0].y - items_with[0].y).abs() < 0.001);
    }

    // === Clipped text with translation ===

    #[test]
    fn clipped_text_translation_cascades_to_child() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hello")
            .font_size(14.0)
            .text_valign(TextValign::Top)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .translation(40.0, 30.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = clipped_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Child text should be offset by parent's translation
        assert!(
            (items[0].x - 40.0).abs() < 0.1,
            "x={}, expected 40.0",
            items[0].x
        );
        assert!(
            (items[0].y - 30.0).abs() < 0.1,
            "y={}, expected 30.0",
            items[0].y
        );
    }

    #[test]
    fn clipped_text_translation_with_overflow_hidden() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hello")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden)
                    .translation(50.0, 25.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = clipped_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Clip bounds should include translation offset
        let clip = items[0]
            .clip_bounds
            .expect("should have clip bounds from Overflow::Hidden");
        assert!(
            (clip[0] - 50.0).abs() < 0.1,
            "clip_x={}, expected 50.0",
            clip[0]
        );
        assert!(
            (clip[1] - 25.0).abs() < 0.1,
            "clip_y={}, expected 25.0",
            clip[1]
        );
    }

    // === Subtree scale ===

    #[test]
    fn subtree_scale_keeps_font_size_and_sets_text_scale() {
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);
        let tree = make_tree_with_text(root, 400.0, 300.0);
        let items = flat_text(&tree, None, false);
        assert_eq!(items.len(), 1);
        // font_size stays at base (16.0) — glyph atlas stability
        assert!(
            (items[0].font_size - 16.0).abs() < 0.01,
            "font_size={}, expected 16.0",
            items[0].font_size
        );
        // text_scale carries the subtree scale for GPU-level glyph scaling
        assert!(
            (items[0].text_scale - 2.0).abs() < 0.01,
            "text_scale={}, expected 2.0",
            items[0].text_scale
        );
    }

    #[test]
    fn subtree_scale_scales_text_position() {
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .padding(Space::Px(10.0))
                    .subtree_scale(2.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 400.0, 300.0);
        let items = flat_text(&tree, None, false);
        assert_eq!(items.len(), 1);
        // Child at layout offset (10,10) under scale(2.0) → text position offset (20,20)
        assert!(
            (items[0].x - 20.0).abs() < 0.1,
            "x={}, expected 20.0",
            items[0].x
        );
        assert!(
            (items[0].y - 20.0).abs() < 0.1,
            "y={}, expected 20.0",
            items[0].y
        );
    }

    #[test]
    fn subtree_scale_width_stays_at_base_for_wrapping() {
        // Width must stay at base (not scaled by accumulated_scale) so cosmic-text
        // wrapping matches font_size. Compare with and without subtree_scale.
        let make_child = || {
            View::new()
                .style(Style::new().width(200.0).height(50.0))
                .text("Hello World")
                .font_size(16.0)
        };

        // Without scale
        let root_no_scale = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(make_child());
        let tree1 = make_tree_with_text(root_no_scale, 400.0, 300.0);
        let items1 = flat_text(&tree1, None, false);

        // With scale 3x
        let root_scaled = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(3.0))
            .child(make_child());
        let tree2 = make_tree_with_text(root_scaled, 400.0, 300.0);
        let items2 = flat_text(&tree2, None, false);

        assert_eq!(items1.len(), 1);
        assert_eq!(items2.len(), 1);

        // Width should be identical — subtree_scale doesn't affect shaping dimensions
        assert!(
            (items1[0].width - items2[0].width).abs() < 0.01,
            "no_scale width={}, scaled width={} — should match",
            items1[0].width,
            items2[0].width
        );
        // Font size should also match
        assert!(
            (items1[0].font_size - items2[0].font_size).abs() < 0.01,
            "font sizes should match"
        );
    }

    #[test]
    fn subtree_scale_text_scale_one_at_no_zoom() {
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);
        let tree = make_tree_with_text(root, 400.0, 300.0);
        let items = flat_text(&tree, None, false);
        assert_eq!(items.len(), 1);
        assert!(
            (items[0].text_scale - 1.0).abs() < 0.001,
            "text_scale={}, expected 1.0 with no subtree_scale",
            items[0].text_scale
        );
    }

    // === Scroll container key propagation ===

    #[test]
    fn text_inside_scroll_container_gets_scroll_key() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Scrolled")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let scroller = View::new()
            .key("scroller")
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(child);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(scroller);
        let mut tree = make_tree_with_text(root, 400.0, 400.0);
        let items = layered_text(&mut tree);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].scroll_container_key.as_deref(),
            Some("scroller"),
            "text inside Overflow::Scroll should have scroll_container_key"
        );
    }

    #[test]
    fn text_outside_scroll_container_has_no_scroll_key() {
        let header = View::new()
            .style(Style::new().width(200.0).height(30.0))
            .text("Header")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let scrolled = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Scrolled")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let scroller = View::new()
            .key("scroller")
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(scrolled);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0).column())
            .child(header)
            .child(scroller);
        let mut tree = make_tree_with_text(root, 400.0, 400.0);
        let items = layered_text(&mut tree);
        assert_eq!(items.len(), 2);
        let header_text = items.iter().find(|t| t.text == "Header").unwrap();
        let scrolled_text = items.iter().find(|t| t.text == "Scrolled").unwrap();
        assert_eq!(
            header_text.scroll_container_key, None,
            "text outside scroll container should have no scroll_container_key"
        );
        assert_eq!(
            scrolled_text.scroll_container_key.as_deref(),
            Some("scroller"),
        );
    }

    #[test]
    fn overflow_scroll_clips_text() {
        // Overflow::Scroll should produce clip bounds, just like Hidden
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Clipped")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let container = View::new()
            .key("clipper")
            .style(
                Style::new()
                    .width(200.0)
                    .height(80.0)
                    .overflow(Overflow::Scroll),
            )
            .child(child);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(container);
        let tree = make_tree_with_text(root, 400.0, 400.0);
        let items = clipped_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        assert!(
            items[0].clip_bounds.is_some(),
            "Overflow::Scroll should clip text like Overflow::Hidden"
        );
        let clip = items[0].clip_bounds.unwrap();
        assert!(
            (clip[2] - 200.0).abs() < 0.1,
            "clip width should match container"
        );
        assert!(
            (clip[3] - 80.0).abs() < 0.1,
            "clip height should match container"
        );
    }

    #[test]
    fn nested_scroll_containers_use_innermost_key() {
        let text_child = View::new()
            .style(Style::new().width(80.0).height(20.0))
            .text("Deep")
            .font_size(12.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let inner = View::new()
            .key("inner-scroll")
            .style(
                Style::new()
                    .width(150.0)
                    .height(60.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(text_child);
        let outer = View::new()
            .key("outer-scroll")
            .style(
                Style::new()
                    .width(300.0)
                    .height(200.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(inner);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(outer);
        let mut tree = make_tree_with_text(root, 400.0, 400.0);
        let items = layered_text(&mut tree);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].scroll_container_key.as_deref(),
            Some("inner-scroll"),
            "text should use innermost scroll container key"
        );
    }

    #[test]
    fn nested_scroll_container_gets_own_scroll_key() {
        // With universal auto-keying, every scroll container has a key and
        // becomes a proper scroll container. Text inside a nested scroll
        // container gets the inner container's key, not the outer one.
        let text_child = View::new()
            .style(Style::new().width(80.0).height(20.0))
            .text("Inherited")
            .font_size(12.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let inner_scroll = View::new()
            .style(
                Style::new()
                    .width(150.0)
                    .height(60.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(text_child);
        let outer = View::new()
            .key("parent-scroll")
            .style(
                Style::new()
                    .width(300.0)
                    .height(200.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(inner_scroll);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(outer);
        let mut tree = make_tree_with_text(root, 400.0, 400.0);
        let items = layered_text(&mut tree);
        assert_eq!(items.len(), 1);
        // Inner scroll container gets auto-key "__0/0" (path: root→outer→inner)
        // and text is assigned to that container, not the outer one.
        let scroll_key = items[0].scroll_container_key.as_deref().unwrap();
        assert!(
            scroll_key.starts_with("__"),
            "nested scroll container should have auto-key, got: {scroll_key}"
        );
    }

    #[test]
    fn rotated_parent_cascades_position_and_rotation_to_child_text() {
        // 200×100 card at (100, 100), center (200, 150), rotated 90° clockwise.
        // A text child at local (20, 10) has local offset (-80, -40) from the
        // card center; rotating 90° clockwise maps that offset to (+40, -80),
        // placing the text origin at (240, 70) with rotation = +π/2.
        let angle = std::f32::consts::FRAC_PI_2;
        let label = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(20.0)
                    .top(10.0)
                    .size(80.0, 20.0),
            )
            .text("Title")
            .font_size(14.0)
            .text_align(TextAlign::Start)
            .text_valign(TextValign::Top);
        let card = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(100.0)
                    .top(100.0)
                    .size(200.0, 100.0)
                    .rotate(angle),
            )
            .child(label);
        let root = View::new()
            .style(Style::new().size(400.0, 400.0))
            .child(card);
        let tree = make_tree_with_text(root, 400.0, 400.0);

        for items in [flat_text(&tree, None, true), clipped_text(&tree, None, 1.0)] {
            assert_eq!(items.len(), 1);
            let t = &items[0];
            assert!(
                (t.rotation - angle).abs() < 1e-5,
                "rotation = {}",
                t.rotation
            );
            assert!((t.x - 240.0).abs() < 1e-3, "x = {}", t.x);
            assert!((t.y - 70.0).abs() < 1e-3, "y = {}", t.y);
        }
    }

    #[test]
    fn rtl_text_align_start_and_end_resolve_against_direction() {
        use crate::api::{Direction, ResolvedDirection};

        // Single-line RTL Start sits flush right (`200 - 19.2 = 180.8`); End sits flush left (`0.0`).
        let start_view = View::new()
            .style(
                Style::new()
                    .direction(Direction::Rtl)
                    .width(200.0)
                    .height(50.0),
            )
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Start);
        let start_tree = make_tree_with_text(start_view, 200.0, 50.0);
        let start_items = flat_text(&start_tree, None, true);
        assert_eq!(start_items.len(), 1);
        assert_eq!(start_items[0].direction, ResolvedDirection::Rtl);
        assert_eq!(start_items[0].align, TextAlign::Start);
        assert!(!start_items[0].align_in_buffer);
        let expected_right = 200.0 - 2.0 * 16.0 * 0.6;
        assert!(
            (start_items[0].x - expected_right).abs() < 0.1,
            "RTL Start expected x={expected_right}, got {}",
            start_items[0].x
        );

        let end_view = View::new()
            .style(
                Style::new()
                    .direction(Direction::Rtl)
                    .width(200.0)
                    .height(50.0),
            )
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::End);
        let end_tree = make_tree_with_text(end_view, 200.0, 50.0);
        let end_items = flat_text(&end_tree, None, true);
        assert!((end_items[0].x - 0.0).abs() < 0.001);

        // Multi-line wrapped RTL anchors x to the content box's left edge and
        // delegates per-line right alignment to the shaped buffer.
        let wrapped_view = View::new()
            .style(
                Style::new()
                    .direction(Direction::Rtl)
                    .width(200.0)
                    .height(80.0)
                    .padding(Space::Px(8.0)),
            )
            .text("Line one\nLine two")
            .font_size(16.0)
            .text_align(TextAlign::Start)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let wrapped_tree = make_tree_with_text(wrapped_view, 200.0, 80.0);
        let wrapped_items = flat_text(&wrapped_tree, None, true);
        assert_eq!(wrapped_items.len(), 1);
        assert!((wrapped_items[0].x - 8.0).abs() < 0.001);
        assert!(wrapped_items[0].align_in_buffer);
        assert_eq!(wrapped_items[0].direction, ResolvedDirection::Rtl);
        assert_eq!(wrapped_items[0].align, TextAlign::Start);
    }

    #[test]
    fn style_typography_inherits_to_nested_body_text_and_respects_overrides_and_tiers() {
        use crate::api::design::{TextMetrics, TextTier};
        use crate::api::text_content::FontWeight;

        let cell_font = TextMetrics {
            size: 11.0,
            line_height: 15.0,
            weight: FontWeight::Medium,
            letter_spacing: 0.4,
        };

        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(200.0)
                    .column()
                    .typography(cell_font),
            )
            // Nested body text inherits all four metrics from ancestor Style::typography.
            .child(View::new().child(View::new().key("inherited").text("Nested body")))
            // Nested container overriding only font_size clears ancestor line_height
            // so leading scales proportionally instead of clipping to 15px.
            .child(
                View::new()
                    .style(Style::new().font_size(28.0))
                    .child(View::new().key("rescaled").text("Scaled")),
            )
            // Explicit leaf font_size wins while still inheriting weight & tracking.
            .child(
                View::new()
                    .key("leaf-override")
                    .text("Custom")
                    .font_size(21.0),
            )
            // Non-Body tier keeps its own ramp metrics untouched by container typography.
            .child(
                View::new()
                    .key("heading-tier")
                    .text("Heading")
                    .text_tier(TextTier::Heading),
            );

        let tree = make_tree_with_text(root, 400.0, 200.0);
        let items = flat_text(&tree, None, true);
        let find = |text: &str| {
            items
                .iter()
                .find(|t| t.text == text)
                .unwrap_or_else(|| panic!("missing text item {text:?}"))
        };

        let inherited = find("Nested body");
        assert!((inherited.font_size - 11.0).abs() < 1e-4);
        assert!((inherited.line_height - 15.0).abs() < 1e-4);
        assert_eq!(inherited.font_weight, Some(FontWeight::Medium.to_value()));
        assert!((inherited.letter_spacing - 0.4).abs() < 1e-4);

        // Layout measurement also used the inherited 11px size & 15px line height.
        let inherited_id = tree.find_view_by_key("inherited").unwrap();
        let inherited_bounds = tree.get_bounds(inherited_id).unwrap();
        assert!((inherited_bounds.height - 15.0).abs() < 0.5);

        let rescaled = find("Scaled");
        assert!((rescaled.font_size - 28.0).abs() < 1e-4);
        // Default Body leading ratio is 1.4 → 28 * 1.4 = 39.2 (not clipped at 15.0).
        assert!((rescaled.line_height - 39.2).abs() < 1e-2);
        assert_eq!(rescaled.font_weight, Some(FontWeight::Medium.to_value()));
        assert!((rescaled.letter_spacing - 0.4).abs() < 1e-4);

        let leaf = find("Custom");
        assert!((leaf.font_size - 21.0).abs() < 1e-4);
        assert!((leaf.line_height - 29.4).abs() < 1e-2);
        assert_eq!(leaf.font_weight, Some(FontWeight::Medium.to_value()));
        assert!((leaf.letter_spacing - 0.4).abs() < 1e-4);

        let heading = find("Heading");
        assert!((heading.font_size - 16.0).abs() < 1e-4);
        assert_eq!(heading.font_weight, Some(FontWeight::SemiBold.to_value()));
        assert!((heading.letter_spacing - 0.0).abs() < 1e-4);
    }

    #[test]
    fn style_font_features_cascade_reset_and_merge_with_leaf() {
        use crate::api::FontFeatures;

        let root = View::new()
            .style(
                Style::new()
                    .column()
                    .font_features(FontFeatures::new().enable(b"cv11").enable(b"ss01")),
            )
            .child(View::new().key("plain").text("Inherited"))
            .child(
                View::new()
                    .key("leaf-merge")
                    .text("12345")
                    .font_features(FontFeatures::new().tabular_figures().disable(b"ss01")),
            )
            .child(
                View::new()
                    .style(Style::new().font_features(FontFeatures::new()))
                    .child(View::new().key("reset").text("Reset")),
            );

        let tree = make_tree_with_text(root, 400.0, 200.0);
        let items = flat_text(&tree, None, true);
        let find = |text: &str| {
            items
                .iter()
                .find(|t| t.text == text)
                .unwrap_or_else(|| panic!("missing text item {text:?}"))
        };

        assert_eq!(
            find("Inherited").font_features,
            Some(FontFeatures::new().enable(b"cv11").enable(b"ss01")),
            "leaf inherits ancestor Style::font_features"
        );
        let merged = find("12345")
            .font_features
            .as_ref()
            .expect("merged features");
        let val = |tag: &[u8; 4]| {
            merged
                .as_slice()
                .iter()
                .find(|f| &f.tag == tag)
                .map(|f| f.value)
        };
        assert_eq!(val(b"cv11"), Some(1), "ancestor tag preserved");
        assert_eq!(val(b"ss01"), Some(0), "leaf disables ancestor tag");
        assert_eq!(val(b"tnum"), Some(1), "leaf adds tabular figures");

        assert_eq!(
            find("Reset").font_features,
            None,
            "empty Style::font_features resets subtree back to family defaults"
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn wrapped_tracked_paragraph_wraps_per_line_not_per_paragraph() {
        let mut renderer = crate::text::TextRenderer::new();
        let paragraph =
            "The quick brown fox jumps over the lazy dog and keeps running along the ridge";
        let root = View::new().style(Style::new().column().width(220.0)).child(
            View::new()
                .key("tracked")
                .text(paragraph)
                .font_size(14.0)
                .line_height(20.0)
                .letter_spacing(1.5)
                .text_overflow(TextOverflow::Wrap { max_lines: None }),
        );

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout_with_text(220.0, 600.0, &mut renderer)
            .expect("layout");

        let id = tree.find_view_by_key("tracked").expect("id");
        let bounds = tree.get_bounds(id).expect("bounds");
        let lines = (bounds.height / 20.0).round() as usize;
        // 75 chars × 1.5 px tracking = 112.5 px of total tracking across the paragraph.
        // Previously subtracting total tracking from one line's 220 px width forced
        // tiny ~107 px lines (7+ lines); per-line shaped tracking fits in 3–5 lines.
        assert!(
            (3..=5).contains(&lines),
            "tracked paragraph in 220px box should wrap cleanly in 3..=5 lines, got {lines} (height={})",
            bounds.height
        );
    }
}
