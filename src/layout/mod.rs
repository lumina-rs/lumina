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

mod animation;
mod drag;
mod focus;
mod interaction_state;
mod layer_transform;
#[cfg(debug_assertions)]
mod layout_lint;
mod overlay;
#[cfg(feature = "devtools")]
mod painted;
mod pan;
mod presence;
pub(crate) mod scene_cache;
mod screen_transition;
mod scroll;
mod scroll_timeline;
mod shared_element;
mod size_transition;
pub(crate) mod style_convert;
pub(crate) mod taffy_layout;
mod text_measurer;
mod timer;
pub(crate) mod tree_helpers;
mod types;
mod view_tree;
mod view_tree_accessibility;
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
mod view_tree_evdev;
mod view_tree_events;
mod view_tree_hit_test;
#[cfg(feature = "devtools")]
pub(crate) use view_tree_hit_test::{PaintFrame, rendered_placement};
mod view_tree_render;
mod view_tree_scene;
mod view_tree_text;
mod view_tree_winit;

// Re-export public types
pub use animation::ViewAnimationState;
pub use focus::FocusState;
pub use interaction_state::InteractionContext;
pub use layer_transform::LayerTransform;
pub use overlay::{
    Backdrop, DISMISS_THRESHOLD, InteractiveDismiss, OverlayLayer, OverlayResolver, overlay_poses,
};
#[cfg(feature = "devtools")]
pub use painted::{Carrier, Local, PaintedRegion};
pub use screen_transition::{
    DEFAULT_RELEASE_THRESHOLD, FLING_DECISIVE, NavDirection, SCREEN_TRANSITION_LAYER_SPAN,
    SCREEN_TRANSITION_Z, ScreenLayerRenderData, ScreenRole, ScreenTransition,
    ScreenTransitionResolution, ScreenTransitionStyle, TransitionState,
    collect_screen_transition_clipped, collect_screen_transition_layers,
    collect_screen_transition_render_data,
};
pub use scroll::{
    DECELERATION_FAST, DECELERATION_NORMAL, INPUT_GRACE_PERIOD, MAX_MOMENTUM_VELOCITY,
    OverscrollMode, RUBBER_BAND_COEFFICIENT, Scroller, VELOCITY_THRESHOLD, VELOCITY_WINDOW,
    reveal_delta,
};
pub use shared_element::{
    BorderSnapshot, FrozenFragment, MorphDriver, MorphFrame, SHARED_ELEMENT_BAND_SPAN,
    SHARED_ELEMENT_Z, SharedElementMorph, SharedElementSnapshot, SharedElementTransition,
    collect_shared_element_clipped, collect_shared_element_render_data,
};
pub use taffy_layout::{Layout, NodeContext};
pub use text_measurer::TextMeasurer;
pub use timer::TimerHandle;
pub use tree_helpers::DiffStats;
pub(crate) use types::FADE_OPACITY_MIN;
pub use types::{
    AlphaMaskRegion, ClipRegion, ClippedQuadGroup, FilterRegion, FocusDirection, IsolatedLayer,
    LayoutError, NodeTransform, PositionedText, Rect, RenderTransform, SceneOutput,
    ScrollContainerInfo,
};
pub use view_tree::ViewTree;
pub use view_tree_render::{ForeignViewport, RasterImageRequest, SvgImageRequest};
pub(crate) use view_tree_scene::premultiply_fade_groups;
#[cfg(feature = "text")]
pub(crate) use view_tree_scene::strip_all_scroll_keys;
pub use view_tree_winit::{EventResponse, FocusedIme};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::{Radius, Space};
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
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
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
            s = s.padding_edges(
                Space::Px(10.0),
                Space::Px(20.0),
                Space::Px(30.0),
                Space::Px(40.0),
            );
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
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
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
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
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
    // Clip Shape Tests
    // ==========================================================================

    #[test]
    fn clip_shape_none_by_default() {
        let view = View::new();
        assert!(view.style.clip_shape.is_none());
    }

    #[test]
    fn clip_shape_builder_on_style() {
        use crate::api::Shape;
        let style = crate::api::Style::new().clip_shape(Shape::Ellipse);
        assert_eq!(style.clip_shape, Some(Shape::Ellipse));
    }

    #[test]
    fn clip_shape_builder_on_view() {
        use crate::api::Shape;
        let view = View::new().clip_shape(Shape::Ellipse);
        assert_eq!(view.style.clip_shape, Some(Shape::Ellipse));
    }

    #[test]
    fn generate_clipped_quads_with_clip_shape() {
        use crate::api::Shape;

        let child = View::new().with_style(|mut s| {
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });

        let parent = View::new()
            .clip_shape(Shape::Ellipse)
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();

        // Parent quad is unclipped (clip_shape only applies to children)
        let unclipped = groups
            .iter()
            .filter(|g| g.clip_shapes.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(unclipped.len(), 1);
        assert_eq!(unclipped[0].quads.len(), 1); // parent

        // Child quad has a clip shape
        let clipped = groups
            .iter()
            .filter(|g| !g.clip_shapes.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(clipped.len(), 1);
        assert_eq!(clipped[0].quads.len(), 1); // child
        assert_eq!(clipped[0].clip_shapes.len(), 1);
        assert_eq!(clipped[0].clip_shapes[0].shape, Shape::Ellipse);
        assert_eq!(clipped[0].clip_shapes[0].depth, 1);
    }

    #[test]
    fn generate_clipped_quads_nested_clip_shapes() {
        use crate::api::Shape;

        let grandchild = View::new().with_style(|mut s| {
            s.background = Color::linear(0.0, 1.0, 0.0, 1.0);
            s.width = 25.0.into();
            s.height = 25.0.into();
            s
        });

        let child = View::new()
            .clip_shape(Shape::RoundedRect)
            .with_style(|mut s| {
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s.width = 50.0.into();
                s.height = 50.0.into();
                s = s.corner_radius(Radius::Px(8.0));
                s
            })
            .children([grandchild]);

        let parent = View::new()
            .clip_shape(Shape::Ellipse)
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();

        // Find the grandchild group (should have 2 nested clip shapes)
        let deeply_clipped = groups
            .iter()
            .filter(|g| g.clip_shapes.len() == 2)
            .collect::<Vec<_>>();
        assert_eq!(deeply_clipped.len(), 1);
        assert_eq!(deeply_clipped[0].clip_shapes[0].shape, Shape::Ellipse);
        assert_eq!(deeply_clipped[0].clip_shapes[0].depth, 1);
        assert_eq!(deeply_clipped[0].clip_shapes[1].shape, Shape::RoundedRect);
        assert_eq!(deeply_clipped[0].clip_shapes[1].depth, 2);
        assert_eq!(deeply_clipped[0].clip_shapes[1].corner_radii, [8.0; 4]);
    }

    #[test]
    fn clip_shape_combined_with_overflow_hidden() {
        use crate::api::Shape;

        let child = View::new().with_style(|mut s| {
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s
        });

        let parent = View::new()
            .clip_shape(Shape::Ellipse)
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.overflow = Overflow::Hidden;
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();

        // Child should have both clip_rect (from overflow) AND clip_shape
        let child_group = groups.iter().find(|g| !g.clip_shapes.is_empty()).unwrap();
        assert!(child_group.clip_rect.is_some());
        assert_eq!(child_group.clip_shapes.len(), 1);
        assert_eq!(child_group.clip_shapes[0].shape, Shape::Ellipse);
    }

    #[test]
    fn overflow_hidden_with_corner_radius_auto_promotes_to_alpha_mask() {
        use crate::api::Shape;

        let child = View::new().with_style(|mut s| {
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 80.0.into();
            s.height = 80.0.into();
            s
        });

        // overflow:hidden + corner_radius, but NO explicit clip_shape
        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.overflow = Overflow::Hidden;
                s = s.corner_radius(Radius::Px(16.0));
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();

        // Child should get auto-promoted RoundedRect alpha mask (not stencil)
        // for antialiased rounded clipping
        let mask_group = groups.iter().find(|g| g.alpha_mask.is_some());
        assert!(
            mask_group.is_some(),
            "overflow:hidden + corner_radius should auto-promote to alpha mask"
        );
        let group = mask_group.unwrap();
        assert!(group.clip_rect.is_some());
        assert!(
            group.clip_shapes.is_empty(),
            "should NOT have stencil clips"
        );
        let mask = group.alpha_mask.as_ref().unwrap();
        assert_eq!(mask.shape, Shape::RoundedRect);
        assert_eq!(mask.corner_radii, [16.0; 4]);
        assert_eq!(
            mask.feather, 0.0,
            "auto-promoted mask should use 0.0 feather (shader clamps to 0.5px AA)"
        );
    }

    #[test]
    fn overflow_hidden_without_corner_radius_no_stencil() {
        // overflow:hidden with zero corner radii should NOT produce stencil clips
        let child = View::new().with_style(|mut s| {
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 80.0.into();
            s.height = 80.0.into();
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.overflow = Overflow::Hidden;
                // corner_radii defaults to [0.0; 4]
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();

        let stencil_groups: Vec<_> = groups
            .iter()
            .filter(|g| !g.clip_shapes.is_empty())
            .collect();
        assert!(
            stencil_groups.is_empty(),
            "overflow:hidden with zero corner radii should use scissor only, not stencil"
        );
    }

    #[test]
    fn explicit_clip_shape_takes_priority_over_auto_promote() {
        use crate::api::Shape;

        let child = View::new().with_style(|mut s| {
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 80.0.into();
            s.height = 80.0.into();
            s
        });

        // Has both corner_radius AND explicit clip_shape(Ellipse)
        let parent = View::new()
            .clip_shape(Shape::Ellipse)
            .with_style(|mut s| {
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.overflow = Overflow::Hidden;
                s = s.corner_radius(Radius::Px(16.0));
                s
            })
            .children([child]);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();

        // Explicit Ellipse should win over auto-promoted RoundedRect
        let stencil_group = groups.iter().find(|g| !g.clip_shapes.is_empty()).unwrap();
        assert_eq!(stencil_group.clip_shapes[0].shape, Shape::Ellipse);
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
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.z_index = 0.0;
            s
        });

        let front = View::new().with_style(|mut s| {
            s.background = Color::linear(0.0, 1.0, 0.0, 1.0);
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
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.z_index = 0.0;
            s
        });

        let second = View::new().with_style(|mut s| {
            s.background = Color::linear(0.0, 1.0, 0.0, 1.0);
            s.width = 80.0.into();
            s.height = 80.0.into();
            s.z_index = 0.0;
            s
        });

        let third = View::new().with_style(|mut s| {
            s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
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
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1);
        // Check transform_origin via to_instance_for_test() which produces the GPU data
        let instance = quads[0].to_instance_for_test();
        // transform_origin is [x, y] normalized (center); z is a length in
        // px — the pivot sits on the view's plane by default.
        assert_eq!(instance.transform_origin, [0.5, 0.5, 0.0]);
    }

    #[test]
    fn transform_origin_custom_value() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.transform_origin = [0.0, 0.0];
            s.transform_origin_z = 0.0;
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        let instance = quads[0].to_instance_for_test();
        assert_eq!(instance.transform_origin, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn transform_origin_with_builder() {
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.transform_origin = [0.25, 0.75];
            s.transform_origin_z = 0.5;
            s
        });

        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        let instance = quads[0].to_instance_for_test();
        assert_eq!(instance.transform_origin, [0.25, 0.75, 0.5]);
    }

    // ==========================================================================
    // Material Reference Tests
    // ==========================================================================

    #[test]
    fn material_id_default_zero() {
        // Views without explicit material_id should have 0 (no material)
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        // material_id is stored in style
        assert_eq!(quads[0].style.material_id, 0);
    }

    #[test]
    fn material_id_from_style() {
        // Test that material_id is passed through to quads
        let view = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.material_id = 42;
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads[0].style.material_id, 42);
    }

    // ==========================================================================
    // Foreign Texture Viewport Tests
    // ==========================================================================

    #[test]
    fn collect_foreign_viewports_empty_when_no_foreign_textures() {
        let view = View::new().with_style(|mut s| {
            s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
            s.width = 200.0.into();
            s.height = 100.0.into();
            s
        });
        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let viewports = tree.collect_foreign_viewports();
        assert!(viewports.is_empty());
    }

    #[test]
    fn collect_foreign_viewports_finds_view_with_foreign_texture() {
        use crate::api::ForeignTextureId;

        let foreign_id = ForeignTextureId(42);
        let view = View::new()
            .with_style(|mut s| {
                s.width = 800.0.into();
                s.height = 600.0.into();
                s
            })
            .children(vec![View::new().foreign_texture(foreign_id).with_style(
                |mut s| {
                    s.width = 400.0.into();
                    s.height = 300.0.into();
                    s
                },
            )]);

        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let viewports = tree.collect_foreign_viewports();
        assert_eq!(viewports.len(), 1);
        assert_eq!(viewports[0].id, foreign_id);
        assert_eq!(viewports[0].dest_rect[2], 400.0); // width
        assert_eq!(viewports[0].dest_rect[3], 300.0); // height
        assert!((viewports[0].opacity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn collect_foreign_viewports_inherits_z_index() {
        use crate::api::ForeignTextureId;

        let foreign_id = ForeignTextureId(1);
        let view = View::new()
            .with_style(|mut s| {
                s.width = 800.0.into();
                s.height = 600.0.into();
                s.z_index = 5.0;
                s
            })
            .children(vec![View::new().foreign_texture(foreign_id).with_style(
                |mut s| {
                    s.width = 100.0.into();
                    s.height = 100.0.into();
                    s.z_index = 3.0;
                    s
                },
            )]);

        let mut tree = ViewTree::new(view).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        let viewports = tree.collect_foreign_viewports();
        assert_eq!(viewports.len(), 1);
        // z_index should be accumulated: parent 5.0 + child 3.0
        assert!((viewports[0].z_index - 8.0).abs() < f32::EPSILON);
    }
}
