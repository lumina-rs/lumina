use super::*;

// ==========================================================================
// Drag and Drop Integration Tests
// ==========================================================================

mod drag_drop_tests {
    use super::*;
    use crate::api::StyleOverride;
    use crate::api::drag::{DragData, DragState, accepts};
    use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
    use crate::api::shortcuts::Key;
    use std::cell::Cell;
    use std::rc::Rc;

    fn make_pointer_event(x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            x,
            y,
            local_x: x,
            local_y: y,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Mouse,
            modifiers: Modifiers::default(),
            buttons_down: 1,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
            scale: 1.0,
        }
    }

    fn build_drag_test_tree() -> (ViewTree, InteractionContext) {
        // Layout:
        // [0,0 - 200,100]  Container (row)
        //   [0,0 - 100,100]   Source (draggable)
        //   [100,0 - 200,100]  Target (drop target)
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).expect("failed to create view tree");
        tree.compute_layout(200.0, 100.0).unwrap();
        let state = InteractionContext::new();
        (tree, state)
    }

    #[test]
    fn drag_phase_idle_by_default() {
        let (tree, _state) = build_drag_test_tree();
        assert_eq!(tree.drag_phase(), DragState::Idle);
    }

    #[test]
    fn pointer_down_on_draggable_starts_pending() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Pointer down on source (50, 50 is center of source)
        let event = make_pointer_event(50.0, 50.0);
        tree.handle_pointer_event(&mut state, event, PointerEventKind::Down);

        assert_eq!(tree.drag_phase(), DragState::Pending);
        assert!(tree.captured_view.is_some());
    }

    #[test]
    fn small_move_stays_pending() {
        let (mut tree, mut state) = build_drag_test_tree();

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        // Move 2px — below 5px threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(52.0, 50.0),
            PointerEventKind::Move,
        );

        assert_eq!(tree.drag_phase(), DragState::Pending);
    }

    #[test]
    fn move_past_threshold_activates() {
        let (mut tree, mut state) = build_drag_test_tree();

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        // Move 6px — past threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        assert_eq!(tree.drag_phase(), DragState::Active);
    }

    #[test]
    fn move_over_target_sets_drag_over() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Move over target (center at 150, 50)
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );

        assert!(state.is_drag_over("target"));
    }

    #[test]
    fn move_off_target_clears_drag_over() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag and enter target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(state.is_drag_over("target"));

        // Move back to source area (but source is the captured view, so no drop target)
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Move,
        );

        assert!(state.drag_over().is_none());
    }

    #[test]
    fn drop_on_valid_target_fires_callback() {
        let dropped = Rc::new(Cell::new(false));
        let dropped_value = Rc::new(Cell::new(0u32));
        let dropped_clone = dropped.clone();
        let value_clone = dropped_value.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .on_drop(move |data, _x, _y| {
                dropped_clone.set(true);
                if let Some(v) = data.get::<u32>() {
                    value_clone.set(*v);
                }
                EventResult::Consume
            })
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Drag from source to target and release
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Up,
        );

        assert!(dropped.get());
        assert_eq!(dropped_value.get(), 42);
        assert_eq!(tree.drag_phase(), DragState::Idle);
    }

    #[test]
    fn drop_on_empty_area_cancels() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Move outside both views and release
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Up,
        );

        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
    }

    #[test]
    fn escape_cancels_active_drag() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Active);

        // Press escape
        let key_event = crate::api::KeyEvent::Down {
            key: Key::Escape,
            modifiers: Modifiers::default(),
        };
        tree.handle_key_event(&mut state, key_event);

        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
    }

    #[test]
    fn escape_clears_drag_over() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag and enter target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(state.is_drag_over("target"));

        // Escape
        let key_event = crate::api::KeyEvent::Down {
            key: Key::Escape,
            modifiers: Modifiers::default(),
        };
        tree.handle_key_event(&mut state, key_event);

        assert!(state.drag_over().is_none());
    }

    #[test]
    fn wrong_type_target_not_accepted() {
        // Source drags u32, target only accepts String
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<String>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Drag over the incompatible target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );

        // Target should NOT be in drag_over state since it doesn't accept u32
        assert!(state.drag_over().is_none());
    }

    #[test]
    fn on_drag_enter_and_leave_callbacks() {
        let entered = Rc::new(Cell::new(false));
        let left = Rc::new(Cell::new(false));
        let entered_clone = entered.clone();
        let left_clone = left.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .on_drag_enter(move |_data| {
                entered_clone.set(true);
                EventResult::Consume
            })
            .on_drag_leave(move || {
                left_clone.set(true);
                EventResult::Consume
            })
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Enter target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(entered.get());
        assert!(!left.get());

        // Leave target (move outside)
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(left.get());
    }

    #[test]
    fn on_drag_start_callback() {
        let started = Rc::new(Cell::new(false));
        let started_clone = started.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .on_drag_start(move |_data| {
                started_clone.set(true);
                EventResult::Consume
            })
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .child(source);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Pointer down
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        assert!(!started.get());

        // Move past threshold — should fire on_drag_start
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(started.get());
    }

    #[test]
    fn pointer_up_during_pending_cancels_silently() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Pointer down
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        assert_eq!(tree.drag_phase(), DragState::Pending);

        // Pointer up without moving past threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Up,
        );

        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
    }

    #[test]
    fn cursor_override_during_drag() {
        let (mut tree, mut state) = build_drag_test_tree();

        assert!(state.cursor_override().is_none());

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Cursor should be overridden during drag
        assert!(state.cursor_override().is_some());

        // Cancel drag
        let key_event = crate::api::KeyEvent::Down {
            key: Key::Escape,
            modifiers: Modifiers::default(),
        };
        tree.handle_key_event(&mut state, key_event);

        // Cursor override should be cleared
        assert!(state.cursor_override().is_none());
    }

    #[test]
    fn drag_over_style_applied_in_effective_style() {
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let target_bg = Color::linear(0.0, 0.0, 1.0, 1.0);
        let drag_over_bg = Color::linear(0.0, 1.0, 0.0, 1.0);

        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .drag_over_style(StyleOverride::new().background(drag_over_bg))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = target_bg;
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Find the target view before drag
        let target_id = tree.find_view_by_key("target").unwrap();
        let target_view = tree.view_at(target_id).unwrap();

        // Before drag: effective style has original background
        let style_before = tree.compute_effective_style(target_view, &state);
        assert_eq!(style_before.background, target_bg);

        // Start drag and move over target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );

        // During drag-over: effective style should have drag_over background
        let target_view = tree.view_at(target_id).unwrap();
        let style_during = tree.compute_effective_style(target_view, &state);
        assert_eq!(style_during.background, drag_over_bg);

        // Move off target
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(250.0, 50.0),
            PointerEventKind::Move,
        );

        // After leaving: back to original
        let target_view = tree.view_at(target_id).unwrap();
        let style_after = tree.compute_effective_style(target_view, &state);
        assert_eq!(style_after.background, target_bg);
    }

    #[test]
    fn cannot_drop_on_self() {
        // A view that is both a drag source AND a drop target should not accept
        // drops from itself.
        let view = View::new()
            .key("both")
            .draggable(DragData::new(42u32))
            .drop_target(accepts::<u32>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .child(view);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Start drag
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );

        // Move back over the same view
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Move,
        );

        // Should NOT be drag_over because you can't drop on yourself
        assert!(state.drag_over().is_none());
    }

    #[test]
    fn view_builder_draggable() {
        let view = View::new().draggable(DragData::new(42u32));
        assert!(view.drag.is_some());
        assert!(view.drag.as_ref().unwrap().source.is_some());
    }

    #[test]
    fn view_builder_drop_target() {
        let view = View::new().drop_target(accepts::<u32>());
        assert!(view.drag.is_some());
        assert!(view.drag.as_ref().unwrap().target.is_some());
    }

    #[test]
    fn view_builder_drag_threshold() {
        let view = View::new()
            .draggable(DragData::new(42u32))
            .drag_threshold(10.0);
        let source = view.drag.as_ref().unwrap().source.as_ref().unwrap();
        assert_eq!(source.threshold, 10.0);
    }

    #[test]
    fn view_builder_drag_over_style() {
        let view = View::new()
            .drop_target(accepts::<u32>())
            .drag_over_style(StyleOverride::new().background(Color::RED));
        assert!(view.drag.as_ref().unwrap().drag_over_style.is_some());
    }

    #[test]
    fn draggable_view_is_interactive() {
        let view = View::new().draggable(DragData::new(42u32));
        assert!(view.is_interactive());
    }

    #[test]
    fn drop_target_view_is_interactive() {
        let view = View::new().drop_target(accepts::<u32>());
        assert!(view.is_interactive());
    }

    #[test]
    fn custom_threshold_integration() {
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .drag_threshold(20.0)
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            });

        let root = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s
            })
            .child(source);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );

        // Move 15px — below 20px threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(65.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Pending);

        // Move 21px — above threshold
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(71.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Active);
    }

    #[test]
    fn interaction_context_drag_over_methods() {
        let mut ctx = InteractionContext::new();

        assert!(ctx.drag_over().is_none());
        assert!(!ctx.is_drag_over("foo"));

        ctx.set_drag_over(Some("foo"));
        assert_eq!(ctx.drag_over(), Some("foo"));
        assert!(ctx.is_drag_over("foo"));
        assert!(!ctx.is_drag_over("bar"));

        ctx.set_drag_over(None::<&str>);
        assert!(ctx.drag_over().is_none());
    }

    #[test]
    fn interaction_context_cursor_override_methods() {
        let mut ctx = InteractionContext::new();

        assert!(ctx.cursor_override().is_none());

        ctx.set_cursor(crate::api::CursorStyle::Grabbing);
        assert_eq!(
            ctx.cursor_override(),
            Some(crate::api::CursorStyle::Grabbing)
        );

        ctx.clear_cursor_override();
        assert!(ctx.cursor_override().is_none());
    }

    #[test]
    fn drag_survives_set_root_rebuild() {
        let (mut tree, mut state) = build_drag_test_tree();

        // Start drag and activate
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(50.0, 50.0),
            PointerEventKind::Down,
        );
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(56.0, 50.0),
            PointerEventKind::Move,
        );
        assert_eq!(tree.drag_phase(), DragState::Active);

        // Rebuild the tree (simulating reactive UI rebuild)
        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s
            });
        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(0.0, 0.0, 1.0, 1.0);
                s
            });
        let root = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 100.0.into();
                s.flex_direction = crate::api::FlexDirection::Row;
                s
            })
            .children([source, target]);

        tree.set_root(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();

        // Drag should still be active
        assert_eq!(tree.drag_phase(), DragState::Active);
        assert!(tree.captured_view.is_some());

        // Should still be able to move over target and drop
        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Move,
        );
        assert!(state.is_drag_over("target"));

        tree.handle_pointer_event(
            &mut state,
            make_pointer_event(150.0, 50.0),
            PointerEventKind::Up,
        );
        assert_eq!(tree.drag_phase(), DragState::Idle);
    }
}

// ==========================================================================
// Pointer-cancel Tests
// ==========================================================================
//
// PointerEventKind::Cancel is the touch-cancel primitive (system takes the
// touch, or a scroll container steals the gesture). handle_pointer_cancel had
// no tests despite carrying real cleanup logic: route to the gesture owner,
// clear press feedback, suppress click synthesis, and turn an in-flight drag
// into an escape-without-drop.

mod pointer_cancel_tests {
    use super::*;
    use crate::api::drag::{DragData, DragState, accepts};
    use crate::api::events::{EventResult, Modifiers, PointerEvent, PointerEventKind, PointerType};
    use std::cell::Cell;
    use std::rc::Rc;

    fn pointer_at(x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            x,
            y,
            local_x: x,
            local_y: y,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Mouse,
            modifiers: Modifiers::default(),
            buttons_down: 1,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
            scale: 1.0,
        }
    }

    #[test]
    fn cancel_clears_press_feedback_and_capture() {
        let btn = View::new()
            .key("btn")
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(|_| EventResult::Consume)
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0))
            .child(btn);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        assert!(
            state.is_pressed("btn"),
            "press feedback should be set on down"
        );
        assert!(tree.captured_view.is_some());
        assert!(tree.press_owner.is_some());

        let handled =
            tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Cancel);
        assert!(handled, "cancel of a live gesture is handled");
        assert!(!state.is_pressed("btn"), "cancel clears press feedback");
        assert!(tree.captured_view.is_none(), "cancel releases capture");
        assert!(tree.press_owner.is_none(), "cancel clears the down view");
    }

    #[test]
    fn cancel_does_not_synthesize_click() {
        let clicked = Rc::new(Cell::new(false));
        let clicked_clone = clicked.clone();
        let btn = View::new()
            .key("btn")
            .on_click(move || clicked_clone.set(true))
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0))
            .child(btn);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Cancel);

        assert!(
            !clicked.get(),
            "cancel must not synthesize a click the way a release would"
        );
    }

    #[test]
    fn cancel_routes_to_captured_view_not_pointer_position() {
        // The gesture owner (captured view A) receives the cancel even when the
        // event's coordinates fall over a different view B — cancel routes to
        // whoever holds the gesture, never to what's under the pointer.
        let a_got = Rc::new(Cell::new(false));
        let b_got = Rc::new(Cell::new(false));
        let a_clone = a_got.clone();
        let b_clone = b_got.clone();

        let view_a = View::new()
            .key("a")
            .on_pointer_down(|_| EventResult::ConsumeAndCapture)
            .on_pointer_up(move |_| {
                a_clone.set(true);
                EventResult::Consume
            })
            .style(Style::new().width(100.0).height(100.0));
        let view_b = View::new()
            .key("b")
            .on_pointer_up(move |_| {
                b_clone.set(true);
                EventResult::Consume
            })
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .flex_direction(crate::api::FlexDirection::Row),
            )
            .children([view_a, view_b]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Press A (captures), then cancel with coordinates over B.
        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        assert!(tree.captured_view.is_some());
        tree.handle_pointer_event(
            &mut state,
            pointer_at(150.0, 50.0),
            PointerEventKind::Cancel,
        );

        assert!(a_got.get(), "the captured view receives the cancel");
        assert!(!b_got.get(), "the view under the pointer must not");
    }

    #[test]
    fn cancel_with_active_drag_escapes_without_drop() {
        let dropped = Rc::new(Cell::new(false));
        let dropped_clone = dropped.clone();

        let source = View::new()
            .key("source")
            .draggable(DragData::new(42u32))
            .style(Style::new().width(100.0).height(100.0));
        let target = View::new()
            .key("target")
            .drop_target(accepts::<u32>())
            .on_drop(move |_data, _x, _y| {
                dropped_clone.set(true);
                EventResult::Consume
            })
            .style(Style::new().width(100.0).height(100.0));
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .flex_direction(crate::api::FlexDirection::Row),
            )
            .children([source, target]);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(200.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // Start the drag and hover the drop target.
        tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Down);
        tree.handle_pointer_event(&mut state, pointer_at(56.0, 50.0), PointerEventKind::Move);
        tree.handle_pointer_event(&mut state, pointer_at(150.0, 50.0), PointerEventKind::Move);
        assert_eq!(tree.drag_phase(), DragState::Active);
        assert!(state.is_drag_over("target"));

        // Cancel must abort exactly like Escape: no drop delivered.
        tree.handle_pointer_event(
            &mut state,
            pointer_at(150.0, 50.0),
            PointerEventKind::Cancel,
        );

        assert!(!dropped.get(), "cancel drops nothing");
        assert_eq!(tree.drag_phase(), DragState::Idle);
        assert!(tree.captured_view.is_none());
        assert!(
            state.drag_over().is_none(),
            "cancel clears the drag-over target"
        );
    }

    #[test]
    fn cancel_with_no_gesture_is_a_noop() {
        let root = View::new()
            .key("root")
            .style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();

        // No press in flight: cancel is inert and reports unhandled.
        let handled =
            tree.handle_pointer_event(&mut state, pointer_at(50.0, 50.0), PointerEventKind::Cancel);
        assert!(!handled, "cancel with nothing to cancel is unhandled");
        assert!(tree.captured_view.is_none());
        assert!(tree.press_owner.is_none());
    }
}

// === Value Spring Layout Override Tests ===

fn hoverable(key: &'static str) -> View {
    use crate::api::StyleOverride;
    View::new()
        .key(key)
        .style(Style::new().size(10.0, 10.0))
        .hover_style(StyleOverride::new().opacity(0.5))
}

/// Three views under one ambient default: one that says nothing about
/// motion, one with its own `.transition()`, one that also overrides a
/// single state.
fn transition_fixture() -> ViewTree {
    use crate::api::Transition;
    ViewTree::new(View::new().style(Style::new().row()).children(vec![
            hoverable("ambient"),
            hoverable("own").transition(Transition::SNAPPY),
            hoverable("state")
                .transition(Transition::SNAPPY)
                .hover_transition(Transition::INSTANT),
        ]))
    .expect("tree")
}

#[test]
fn init_resolves_view_transitions_against_the_ambient_default() {
    use crate::api::Transition;

    let tree = transition_fixture();
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(&tree, Transition::GENTLE);

    let hover_and_pressed = |key: &str| {
        let anim = ctx.get_animation(key).expect("animation");
        (anim.hover().transition, anim.pressed().transition)
    };
    assert_eq!(
        hover_and_pressed("ambient"),
        (Transition::GENTLE, Transition::GENTLE),
        "a view without a transition follows the ambient default"
    );
    assert_eq!(
        hover_and_pressed("own"),
        (Transition::SNAPPY, Transition::SNAPPY),
        "a view's own transition overrides the ambient default for every state"
    );
    assert_eq!(
        hover_and_pressed("state"),
        (Transition::INSTANT, Transition::SNAPPY),
        "a per-state transition overrides the view's own for that state only"
    );
}

#[test]
fn changing_the_ambient_default_retunes_tracked_views_in_flight() {
    use crate::api::Transition;

    let tree = transition_fixture();
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(&tree, Transition::GENTLE);

    ctx.set_hovered(Some("ambient"));
    for _ in 0..3 {
        ctx.update_animations(1.0 / 60.0);
    }
    let before = ctx.get_animation("ambient").unwrap().hover().clone();
    assert!(
        before.position() > 0.0 && before.position() < 1.0,
        "mid-flight"
    );

    ctx.init_animations_from_tree(&tree, Transition::SNAPPY);

    let after = ctx.get_animation("ambient").unwrap().hover();
    assert_eq!(after.transition, Transition::SNAPPY, "retuned");
    assert_eq!(after.position(), before.position(), "position kept");
    assert_eq!(after.velocity, before.velocity, "velocity kept");
    assert_eq!(
        ctx.get_animation("own").unwrap().hover().transition,
        Transition::SNAPPY,
        "a view's own transition is untouched by the ambient change"
    );
}
