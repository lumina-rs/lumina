//! Layout engine integration.
//!
//! Wraps the Taffy layout engine to provide Flexbox and Grid layout
//! capabilities for the view hierarchy.
//!
//! # Module Structure
//!
//! - [`types`]: Core types (Rect, ClippedQuadGroup, PositionedText, LayoutError)
//! - [`text_measurer`]: TextMeasurer trait for text measurement integration
//! - [`focus`]: Standalone focus state management
//! - [`taffy_layout`]: Taffy layout engine wrapper
//! - [`style_convert`]: Style conversion utilities
//! - [`view_tree`]: ViewTree struct with layout and event handling
//!
//! # Text Content Integration
//!
//! Views can have associated text content that affects layout sizing.
//! Use [`ViewTree::compute_layout_with_text`] to enable text measurement
//! during layout, and [`ViewTree::generate_positioned_text`] to produce text instances
//! for rendering.
//!
//! ```ignore
//! let button = View::new()
//!     .text("Click me")
//!     .font_size(14.0);
//!
//! let mut tree = ViewTree::new(button).expect("failed to create view tree");
//! tree.compute_layout_with_text(800.0, 600.0, &mut text_renderer)?;
//!
//! let quads = tree.generate_quads();
//! let text = tree.generate_positioned_text();
//! ```

mod focus;
pub(crate) mod style_convert;
pub(crate) mod taffy_layout;
mod text_measurer;
pub(crate) mod tree_helpers;
mod types;
mod view_tree;

// Re-export public types
pub use focus::FocusState;
pub use taffy_layout::Layout;
pub use text_measurer::TextMeasurer;
pub use types::{ClippedQuadGroup, LayoutError, PositionedText, Rect};
pub use view_tree::ViewTree;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Overflow, View};

    // ==========================================================================
    // ViewTree Tests
    // ==========================================================================

    #[test]
    fn view_tree_compute_layout_succeeds() {
        let view = View::new();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        let result = tree.compute_layout(800.0, 600.0);
        assert!(result.is_ok());
    }

    #[test]
    fn view_tree_generate_quads_empty_view() {
        let view = View::new();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();
        let quads = tree.generate_quads();
        assert!(quads.is_empty());
    }

    #[test]
    fn view_tree_generate_quads_with_background() {
        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = 100.0.into();
            s.height = 50.0.into();
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();
        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].size, [100.0, 50.0]);
    }

    #[test]
    fn view_tree_node_at_returns_none_outside_bounds() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(tree.node_at(150.0, 150.0).is_none());
        assert!(tree.node_at(-10.0, 50.0).is_none());
    }

    #[test]
    fn view_tree_node_at_returns_view_inside_bounds() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert_eq!(tree.node_at(50.0, 50.0), Some(view_id));
    }

    #[test]
    fn view_tree_node_at_returns_deepest_child() {
        let child = View::new().with_style(|mut s| {
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert_eq!(tree.node_at(25.0, 25.0), Some(child_id));
    }

    #[test]
    fn view_tree_get_bounds_returns_correct_rect() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 50.0.into();
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(view_id).unwrap();
        assert_eq!(bounds.x, 0.0);
        assert_eq!(bounds.y, 0.0);
        assert_eq!(bounds.width, 100.0);
        assert_eq!(bounds.height, 50.0);
    }

    #[test]
    fn view_tree_get_bounds_returns_none_for_unknown_id() {
        let view = View::new();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let unknown_id = crate::api::ViewId(999999);
        assert!(tree.get_bounds(unknown_id).is_none());
    }

    #[test]
    fn view_tree_get_padding_returns_values() {
        let view = View::new().with_style(|mut s| {
            s.padding = [10.0, 20.0, 30.0, 40.0];
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let padding = tree.get_padding(view_id).unwrap();
        assert_eq!(padding, [10.0, 20.0, 30.0, 40.0]);
    }

    #[test]
    fn view_tree_get_margin_returns_values() {
        let view = View::new().with_style(|mut s| {
            s.margin = [5.0, 10.0, 15.0, 20.0];
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let margin = tree.get_margin(view_id).unwrap();
        assert_eq!(margin, [5.0, 10.0, 15.0, 20.0]);
    }

    #[test]
    fn view_tree_node_at_pos_returns_view() {
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert_eq!(tree.node_at_pos(Vec2::new(50.0, 50.0)), Some(view_id));
    }

    #[test]
    fn view_tree_node_at_pos_returns_none_outside() {
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(tree.node_at_pos(Vec2::new(200.0, 200.0)).is_none());
    }

    #[test]
    fn view_tree_is_point_over_ui_true() {
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(tree.is_point_over_ui(Vec2::new(50.0, 50.0)));
    }

    #[test]
    fn view_tree_is_point_over_ui_false() {
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(!tree.is_point_over_ui(Vec2::new(200.0, 200.0)));
    }

    // ==========================================================================
    // Overflow / Clipping Tests
    // ==========================================================================

    #[test]
    fn overflow_visible_by_default() {
        let view = View::new();
        assert_eq!(view.style.overflow, Overflow::Visible);
    }

    #[test]
    fn overflow_hidden_builder() {
        let view = View::new().with_style(|mut s| {
            s.overflow = Overflow::Hidden;
            s
        });
        assert_eq!(view.style.overflow, Overflow::Hidden);
    }

    #[test]
    fn generate_clipped_quads_no_overflow_hidden() {
        let child = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::from_rgba(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();
        assert_eq!(groups.len(), 1);
        assert!(groups[0].clip_rect.is_none());
        assert_eq!(groups[0].quads.len(), 2);
    }

    #[test]
    fn generate_clipped_quads_with_overflow_hidden() {
        let child = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::from_rgba(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.overflow = Overflow::Hidden;
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();
        assert_eq!(groups.len(), 2);

        let unclipped = groups.iter().find(|g| g.clip_rect.is_none()).unwrap();
        assert_eq!(unclipped.quads.len(), 1);

        let clipped = groups.iter().find(|g| g.clip_rect.is_some()).unwrap();
        assert_eq!(clipped.quads.len(), 1);
        assert_eq!(clipped.clip_rect, Some([0.0, 0.0, 100.0, 100.0]));
    }

    // ==========================================================================
    // Z-Index Tests
    // ==========================================================================

    #[test]
    fn z_index_default_is_zero() {
        let view = View::new();
        assert_eq!(view.style.z_index, 0.0);
    }

    #[test]
    fn z_index_builder_method() {
        let view = View::new().with_style(|mut s| {
            s.z_index = 5.0;
            s
        });
        assert_eq!(view.style.z_index, 5.0);
    }

    #[test]
    fn z_index_negative_values() {
        let view = View::new().with_style(|mut s| {
            s.z_index = -1.0;
            s
        });
        assert_eq!(view.style.z_index, -1.0);
    }

    #[test]
    fn generate_quads_sorts_by_z_index() {
        let back = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.z_index = 0.0;
            s
        });

        let front = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s.z_index = 1.0;
            s
        });

        let container = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 200.0.into();
                s
            })
            .children([front, back]);

        let mut tree = ViewTree::new(container).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 2);
        assert_eq!(quads[0].size, [100.0, 100.0]);
        assert_eq!(quads[1].size, [50.0, 50.0]);
    }

    #[test]
    fn generate_quads_stable_sort_preserves_tree_order() {
        let first = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.z_index = 0.0;
            s
        });

        let second = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s.width = 80.0.into();
            s.height = 80.0.into();
            s.z_index = 0.0;
            s
        });

        let third = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(0.0, 0.0, 1.0, 1.0);
            s.width = 60.0.into();
            s.height = 60.0.into();
            s.z_index = 0.0;
            s
        });

        let container = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 300.0.into();
                s.flex_direction = crate::api::FlexDirection::Column;
                s
            })
            .children([first, second, third]);

        let mut tree = ViewTree::new(container).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 3);
        assert_eq!(quads[0].size, [100.0, 100.0]);
        assert_eq!(quads[1].size, [80.0, 80.0]);
        assert_eq!(quads[2].size, [60.0, 60.0]);
    }

    // ==========================================================================
    // Transform Origin Tests
    // ==========================================================================

    #[test]
    fn transform_origin_default_is_center() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].transform_origin, [0.5, 0.5]);
    }

    #[test]
    fn transform_origin_custom_value() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.transform_origin = [0.0, 0.0];
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].transform_origin, [0.0, 0.0]);
    }

    #[test]
    fn transform_origin_with_builder() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.transform_origin = [0.25, 0.75];
            s
        });

        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].transform_origin, [0.25, 0.75]);
    }

    // ==========================================================================
    // Gradient Tests
    // ==========================================================================

    #[test]
    fn gradient_disabled_by_default() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].gradient_params[1], 0.0);
    }

    #[test]
    fn gradient_enabled_with_colors() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.gradient_enabled = true;
            s.gradient_start = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.gradient_end = Color::from_rgba(0.0, 0.0, 1.0, 1.0);
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].gradient_params[1], 1.0);
        assert_eq!(quads[0].gradient_start, Color::from_rgba(1.0, 0.0, 0.0, 1.0));
        assert_eq!(quads[0].gradient_end, Color::from_rgba(0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn gradient_with_angle() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.gradient_enabled = true;
            s.gradient_angle = 45.0;
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].gradient_params[0], 45.0);
    }

    #[test]
    fn gradient_builder_method() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.gradient_enabled = true;
            s.gradient_start = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.gradient_end = Color::from_rgba(0.0, 0.0, 1.0, 1.0);
            s
        });

        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].gradient_params[1], 1.0);
    }
}
