//! Unit tests for [`View`](super::View) and its supporting types.

use super::*;
use crate::api::text_content::{TextAlign, TextOverflow, TextValign};
use crate::api::transition::StateTransitions;

// === View Creation Tests ===

#[test]
fn view_new_creates_unique_ids() {
    let v1 = View::new();
    let v2 = View::new();
    let v3 = View::new();

    assert_ne!(v1.id(), v2.id());
    assert_ne!(v2.id(), v3.id());
    assert_ne!(v1.id(), v3.id());
}

#[test]
fn view_new_has_default_style() {
    let view = View::new();
    assert_eq!(view.style.background, Color::TRANSPARENT);
    assert_eq!(view.style.skew_x, 0.0);
    assert_eq!(view.style.rotation, 0.0);
}

#[test]
fn view_new_has_no_children() {
    let view = View::new();
    assert!(view.children.is_empty());
}

#[test]
fn view_new_has_no_text_content() {
    let view = View::new();
    assert!(view.text_content().is_none());
}

#[test]
fn view_new_has_no_handlers() {
    let view = View::new();
    assert!(view.handlers().is_none());
}

#[test]
fn view_default_equals_new() {
    let v1 = View::default();
    let v2 = View::new();

    // Both should have unique IDs (not equal)
    assert_ne!(v1.id(), v2.id());
    // But same default properties
    assert!(v1.children.is_empty());
    assert!(v2.children.is_empty());
}

// === Style Methods Tests ===

#[test]
fn view_style_sets_style() {
    let red = Color::linear_rgb(1.0, 0.0, 0.0);
    let style = Style::new().background(red);
    let view = View::new().style(style);

    assert_eq!(view.style.background, red);
}

#[test]
fn view_with_style_modifies_style() {
    let blue = Color::linear_rgb(0.0, 0.0, 1.0);
    let view = View::new().with_style(|s| s.background(blue).skew(0.5));

    assert_eq!(view.style.background, blue);
    assert_eq!(view.style.skew_x, 0.5);
}

#[test]
fn view_background_shortcut() {
    let green = Color::linear_rgb(0.0, 1.0, 0.0);
    let view = View::new().background(green);
    assert_eq!(view.style.background, green);
}

#[test]
fn view_skew_shortcut() {
    let view = View::new().skew(0.3);
    assert_eq!(view.style.skew_x, 0.3);
}

#[test]
fn view_rotate_shortcut() {
    let view = View::new().rotate(1.57);
    assert!((view.style.rotation - 1.57).abs() < 0.001);
}

#[test]
fn view_grunge_texture_shortcut() {
    let view = View::new().grunge_texture(TextureId(42), 0.7);
    assert_eq!(view.style.texture_id(), TextureId(42));
    assert!((view.style.texture_mix_val() - 0.7).abs() < 0.001);
}

#[test]
fn view_image_template_sets_texture_mix_and_template() {
    let view = View::new().image_template(TextureId(10));
    assert_eq!(view.style.texture_id(), TextureId(10));
    assert!((view.style.texture_mix_val() - 1.0).abs() < f32::EPSILON);
    assert!(view.style.texture_is_template_val());
}

#[cfg(all(feature = "raster-images", feature = "svg"))]
#[test]
fn image_sources_are_exclusive_and_hash_by_content() {
    let png: &[u8] = b"not really a png";
    let raster = View::new().raster_image(png);
    let source = raster.raster_image.as_ref().expect("raster source set");
    assert_eq!(&*source.data, png);
    assert_eq!(
        source.hash,
        View::new()
            .raster_image(png.to_vec())
            .raster_image
            .expect("raster source set")
            .hash,
        "equal bytes must share a cache key across allocations"
    );
    assert_ne!(
        source.hash,
        View::new()
            .raster_image(b"other bytes".as_slice())
            .raster_image
            .expect("raster source set")
            .hash
    );

    let replaced = View::new()
        .raster_image(png)
        .svg_image(b"<svg/>".as_slice(), false);
    assert!(replaced.raster_image.is_none() && replaced.svg_image.is_some());
    let replaced = View::new()
        .svg_image(b"<svg/>".as_slice(), false)
        .raster_image(png);
    assert!(replaced.svg_image.is_none() && replaced.raster_image.is_some());
}

#[test]
fn view_distortion_shortcut() {
    let view = View::new().distortion(2.5);
    assert!((view.style.distortion_val() - 2.5).abs() < 0.001);
}

// === Child Methods Tests ===

#[test]
fn view_child_adds_single_child() {
    let child = View::new();
    let child_id = child.id();
    let parent = View::new().child(child);

    assert_eq!(parent.children.len(), 1);
    assert_eq!(parent.children[0].id(), child_id);
}

#[test]
fn view_child_chaining() {
    let parent = View::new()
        .child(View::new())
        .child(View::new())
        .child(View::new());

    assert_eq!(parent.children.len(), 3);
}

#[test]
fn view_children_adds_multiple() {
    let kids = vec![View::new(), View::new(), View::new()];
    let ids: Vec<_> = kids.iter().map(|v| v.id()).collect();
    let parent = View::new().children(kids);

    assert_eq!(parent.children.len(), 3);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(parent.children[i].id(), *id);
    }
}

#[test]
fn view_children_with_iterator() {
    let parent = View::new().children((0..5).map(|_| View::new()));
    assert_eq!(parent.children.len(), 5);
}

#[test]
fn view_id_returns_correct_id() {
    let view = View::new();
    let id1 = view.id();
    let id2 = view.id();
    assert_eq!(id1, id2);
}

// === Text Content Tests ===

#[test]
fn view_text_sets_content() {
    let view = View::new().text("Hello World");
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.text, "Hello World");
}

#[test]
fn view_text_from_string() {
    let view = View::new().text(String::from("Dynamic text"));
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.text, "Dynamic text");
}

#[test]
fn view_font_size_sets_size_and_line_height() {
    let view = View::new().text("Test").font_size(24.0);
    let tc = view.text_content().expect("should have text content");
    assert!((tc.font_size - 24.0).abs() < 0.001);
    assert!(
        (tc.line_height - 24.0 * 1.4).abs() < 0.001,
        "body leading ratio"
    );
}

#[test]
fn view_font_size_creates_text_content_if_missing() {
    let view = View::new().font_size(16.0);
    assert!(view.text_content().is_some());
}

#[test]
fn view_line_height_sets_height() {
    let view = View::new().text("Test").line_height(30.0);
    let tc = view.text_content().expect("should have text content");
    assert!((tc.line_height - 30.0).abs() < 0.001);
}

#[test]
fn view_line_height_creates_text_content_if_missing() {
    let view = View::new().line_height(20.0);
    assert!(view.text_content().is_some());
}

#[test]
fn view_text_color_sets_style_color() {
    let red = Color::linear_rgb(1.0, 0.0, 0.0);
    let view = View::new().text("Test").text_color(red);
    assert_eq!(view.style.text_color, Some(red));
}

#[test]
fn view_text_color_does_not_allocate_text_content() {
    let blue = Color::linear_rgb(0.0, 0.0, 1.0);
    let view = View::new().text_color(blue);
    assert!(view.text_content().is_none());
    assert_eq!(view.style.text_color, Some(blue));
}

#[test]
fn view_style_preserves_earlier_text_color_unless_overridden() {
    let red = Color::linear_rgb(1.0, 0.0, 0.0);
    let blue = Color::linear_rgb(0.0, 0.0, 1.0);

    let preserved = View::new()
        .text("Test")
        .text_color(red)
        .style(Style::new().pointer_events(false));
    assert_eq!(preserved.style.text_color, Some(red));
    assert!(!preserved.style.pointer_events);

    let overridden = View::new()
        .text("Test")
        .text_color(red)
        .style(Style::new().text_color(blue));
    assert_eq!(overridden.style.text_color, Some(blue));

    let after_style = View::new()
        .style(Style::new().text_color(blue))
        .text_color(red);
    assert_eq!(after_style.style.text_color, Some(red));
}

#[test]
fn view_text_align_sets_alignment() {
    let view = View::new().text("Test").text_align(TextAlign::Center);
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.align, Some(TextAlign::Center));
}

#[test]
fn view_text_valign_sets_vertical_alignment() {
    let view = View::new().text("Test").text_valign(TextValign::Bottom);
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.valign, Some(TextValign::Bottom));
}

#[test]
fn view_text_centered_sets_both_alignments() {
    let view = View::new().text("Test").text_centered();
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.align, Some(TextAlign::Center));
    assert_eq!(tc.valign, Some(TextValign::Center));
}

#[test]
fn view_text_overflow_sets_overflow() {
    let view = View::new()
        .text("Test")
        .text_overflow(TextOverflow::Ellipsis);
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.overflow, TextOverflow::Ellipsis);
}

#[test]
fn view_text_wraps_by_default() {
    let view = View::new().text("Test");
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.overflow, TextOverflow::Wrap { max_lines: None });
}

#[test]
fn view_max_lines_caps_a_wrapped_run() {
    let view = View::new().text("Test").max_lines(3);
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.overflow, TextOverflow::Wrap { max_lines: Some(3) });
}

#[test]
fn view_wrap_then_truncate_round_trips() {
    let view = View::new().text("Test").wrap();
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.overflow, TextOverflow::Wrap { max_lines: None });
    let view = view.truncate();
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.overflow, TextOverflow::Ellipsis);
}

// === Event Handler Tests ===

#[test]
fn view_on_click_sets_handler() {
    let view = View::new().on_click(|| {});
    assert!(view.handlers().is_some());
    assert!(view.handlers().unwrap().on_click.is_some());
}

#[test]
fn view_on_click_simple_form() {
    let view = View::new().on_click(|| {
        // Handler is called but we can't easily test it without a full event system
    });
    assert!(view.handlers().unwrap().on_click.is_some());
}

#[test]
fn view_on_double_click_sets_handler() {
    let view = View::new().on_double_click(|_| EventResult::Consume);
    assert!(view.handlers().unwrap().on_double_click.is_some());
}

#[test]
fn view_on_context_menu_sets_handler() {
    let view = View::new().on_context_menu(|_| EventResult::Consume);
    assert!(view.handlers().unwrap().on_context_menu.is_some());
}

#[test]
fn view_on_pointer_down_sets_handler() {
    let view = View::new().on_pointer_down(|_| EventResult::ConsumeAndCapture);
    assert!(view.handlers().unwrap().on_pointer_down.is_some());
}

#[test]
fn view_on_pointer_up_sets_handler() {
    let view = View::new().on_pointer_up(|_| EventResult::Release);
    assert!(view.handlers().unwrap().on_pointer_up.is_some());
}

#[test]
fn view_on_pointer_move_sets_handler() {
    let view = View::new().on_pointer_move(|_| EventResult::Consume);
    assert!(view.handlers().unwrap().on_pointer_move.is_some());
}

#[test]
fn view_on_mouse_enter_sets_handler() {
    let view = View::new().on_mouse_enter(|_| EventResult::Propagate);
    assert!(view.handlers().unwrap().on_mouse_enter.is_some());
}

#[test]
fn view_on_mouse_leave_sets_handler() {
    let view = View::new().on_mouse_leave(|_| EventResult::Propagate);
    assert!(view.handlers().unwrap().on_mouse_leave.is_some());
}

#[test]
fn view_on_scroll_sets_handler() {
    let view = View::new().on_scroll(|_| EventResult::Consume);
    assert!(view.handlers().unwrap().on_scroll.is_some());
}

#[test]
fn view_on_magnify_sets_handler() {
    let view = View::new().on_magnify(|_| EventResult::Consume);
    assert!(view.handlers().unwrap().on_magnify.is_some());
    assert!(view.has_magnify_handler());
}

#[test]
fn view_has_magnify_handler_false_without_handler() {
    let view = View::new();
    assert!(!view.has_magnify_handler());
}

#[test]
fn view_on_focus_sets_handler() {
    let view = View::new().on_focus(|| EventResult::Propagate);
    assert!(view.handlers().unwrap().on_focus.is_some());
}

#[test]
fn view_on_blur_sets_handler() {
    let view = View::new().on_blur(|| EventResult::Propagate);
    assert!(view.handlers().unwrap().on_blur.is_some());
}

#[test]
fn view_on_key_down_sets_handler() {
    let view = View::new().on_key_down(|_| EventResult::Propagate);
    assert!(view.handlers().unwrap().on_key_down.is_some());
}

#[test]
fn view_on_key_up_sets_handler() {
    let view = View::new().on_key_up(|_| EventResult::Propagate);
    assert!(view.handlers().unwrap().on_key_up.is_some());
}

#[test]
fn view_chained_key_handlers_fall_through_on_propagate_and_short_circuit_on_consume() {
    use crate::{Key, Modifiers};
    use std::cell::RefCell;
    use std::rc::Rc;

    let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let view = View::new()
        .on_key_down({
            let log = Rc::clone(&log);
            move |e| {
                log.borrow_mut().push("widget");
                if matches!(e, KeyEvent::Char { .. }) {
                    EventResult::Consume
                } else {
                    EventResult::Propagate
                }
            }
        })
        .on_key_down({
            let log = Rc::clone(&log);
            move |e| {
                log.borrow_mut().push("caller");
                if matches!(
                    e,
                    KeyEvent::Down {
                        key: Key::Escape,
                        ..
                    }
                ) {
                    EventResult::Consume
                } else {
                    EventResult::Propagate
                }
            }
        })
        .on_key_up({
            let log = Rc::clone(&log);
            move |_| {
                log.borrow_mut().push("up-widget");
                EventResult::Consume
            }
        })
        .on_key_up({
            let log = Rc::clone(&log);
            move |_| {
                log.borrow_mut().push("up-caller");
                EventResult::Propagate
            }
        });

    let handlers = view.handlers().unwrap();
    let on_down = handlers.on_key_down.as_ref().unwrap();
    let on_up = handlers.on_key_up.as_ref().unwrap();

    // Typing propagates past caller and still reaches widget.
    assert_eq!(
        on_down(&KeyEvent::char('a', Modifiers::default())),
        EventResult::Consume
    );
    assert_eq!(*log.borrow(), vec!["caller", "widget"]);

    // Escape is intercepted by caller and short-circuits widget.
    log.borrow_mut().clear();
    assert_eq!(
        on_down(&KeyEvent::down(Key::Escape, Modifiers::default())),
        EventResult::Consume
    );
    assert_eq!(*log.borrow(), vec!["caller"]);

    // Key-up chains the same way.
    log.borrow_mut().clear();
    assert_eq!(
        on_up(&KeyEvent::up(Key::A, Modifiers::default())),
        EventResult::Consume
    );
    assert_eq!(*log.borrow(), vec!["up-caller", "up-widget"]);
}

#[test]
fn view_chained_focus_and_blur_handlers_run_in_registration_order() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let view = View::new()
        .on_focus({
            let log = Rc::clone(&log);
            move || {
                log.borrow_mut().push("focus-widget");
                EventResult::Consume
            }
        })
        .on_focus({
            let log = Rc::clone(&log);
            move || {
                log.borrow_mut().push("focus-caller");
                EventResult::Propagate
            }
        })
        .on_blur({
            let log = Rc::clone(&log);
            move || {
                log.borrow_mut().push("blur-widget");
                EventResult::Propagate
            }
        })
        .on_blur({
            let log = Rc::clone(&log);
            move || {
                log.borrow_mut().push("blur-caller");
                EventResult::Consume
            }
        });

    let handlers = view.handlers().unwrap();
    assert_eq!(
        (handlers.on_focus.as_ref().unwrap())(),
        EventResult::Consume
    );
    assert_eq!((handlers.on_blur.as_ref().unwrap())(), EventResult::Consume);
    assert_eq!(
        *log.borrow(),
        vec!["focus-widget", "focus-caller", "blur-widget", "blur-caller"]
    );
}

#[test]
fn view_on_ime_sets_handler() {
    let view = View::new().on_ime(|_| EventResult::Consume);
    assert!(view.handlers().unwrap().on_ime.is_some());
}

#[test]
fn view_multiple_handlers_chain() {
    let view = View::new()
        .on_click(|| {})
        .on_pointer_down(|_| EventResult::ConsumeAndCapture)
        .on_pointer_up(|_| EventResult::Release)
        .on_scroll(|_| EventResult::Consume);

    let handlers = view.handlers().unwrap();
    assert!(handlers.on_click.is_some());
    assert!(handlers.on_pointer_down.is_some());
    assert!(handlers.on_pointer_up.is_some());
    assert!(handlers.on_scroll.is_some());
}

#[test]
fn view_handlers_returns_none_when_no_handlers() {
    let view = View::new();
    assert!(view.handlers().is_none());
}

// === EventHandlers Tests ===

#[test]
fn event_handlers_default() {
    let handlers = EventHandlers::default();
    assert!(handlers.on_click.is_none());
    assert!(handlers.on_double_click.is_none());
    assert!(handlers.on_context_menu.is_none());
    assert!(handlers.on_pointer_down.is_none());
    assert!(handlers.on_pointer_up.is_none());
    assert!(handlers.on_pointer_move.is_none());
    assert!(handlers.on_mouse_enter.is_none());
    assert!(handlers.on_mouse_leave.is_none());
    assert!(handlers.on_scroll.is_none());
    assert!(handlers.on_magnify.is_none());
    assert!(handlers.on_focus.is_none());
    assert!(handlers.on_blur.is_none());
    assert!(handlers.on_key_down.is_none());
    assert!(handlers.on_key_up.is_none());
    assert!(handlers.on_ime.is_none());
}

#[test]
fn event_handlers_debug_with_none() {
    let handlers = EventHandlers::default();
    let debug_str = format!("{:?}", handlers);
    assert!(debug_str.contains("EventHandlers"));
    assert!(debug_str.contains("on_click: None"));
}

#[test]
fn event_handlers_debug_with_some() {
    let handlers = EventHandlers {
        on_click: Some(Box::new(|_| EventResult::Consume)),
        ..Default::default()
    };
    let debug_str = format!("{:?}", handlers);
    assert!(debug_str.contains("on_click: Some"));
}

// === ViewId Tests ===

#[test]
fn view_id_equality() {
    let view = View::new();
    let id = view.id();
    assert_eq!(id, id);
}

#[test]
fn view_id_hash() {
    use std::collections::HashSet;

    let mut ids = HashSet::new();
    for _ in 0..100 {
        ids.insert(View::new().id());
    }
    // All IDs should be unique
    assert_eq!(ids.len(), 100);
}

#[test]
fn view_id_clone() {
    let id = View::new().id();
    let cloned = id;
    assert_eq!(id, cloned);
}

#[test]
fn view_id_debug() {
    let id = ViewId(42);
    let debug_str = format!("{:?}", id);
    assert!(debug_str.contains("42"));
}

// === Chained Builder Pattern Tests ===

#[test]
fn view_full_builder_chain() {
    let view = View::new()
        .background(Color::linear_rgb(0.5, 0.5, 0.5))
        .skew(0.2)
        .rotate(0.1)
        .distortion(1.0)
        .text("Button")
        .font_size(14.0)
        .text_color(Color::WHITE)
        .text_centered()
        .on_click(|| {})
        .child(View::new().text("Icon"))
        .child(View::new().text("Label"));

    // Verify all properties were set
    assert!((view.style.skew_x - 0.2).abs() < 0.001);
    assert!((view.style.rotation - 0.1).abs() < 0.001);
    assert!((view.style.distortion_val() - 1.0).abs() < 0.001);
    assert_eq!(view.children.len(), 2);
    assert!(view.text_content().is_some());
    assert!(view.handlers().is_some());
}

// === Interactive Styles Tests ===

#[test]
fn view_new_has_no_interactive_styles() {
    let view = View::new();
    assert!(view.interactive_styles().is_none());
}

#[test]
fn view_hover_style_sets_hover() {
    let hover = StyleOverride::new().background(Color::hex(0x60A5FA));
    let view = View::new().hover_style(hover);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert!(interactive.hover().is_some());
}

#[test]
fn view_focused_style_sets_focused() {
    let focused = StyleOverride::new().outline(2.0, Color::hex(0x93C5FD));
    let view = View::new().focused_style(focused);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert!(interactive.focused().is_some());
}

#[test]
fn view_selected_style_sets_selected() {
    let selected = StyleOverride::new().background(Color::hex(0xDBEAFE));
    let view = View::new().selected_style(selected);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert!(interactive.selected().is_some());
}

#[test]
fn view_pressed_style_sets_pressed() {
    let pressed = StyleOverride::new().background(Color::hex(0x2563EB));
    let view = View::new().pressed_style(pressed);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert!(interactive.pressed().is_some());
}

#[test]
fn view_disabled_style_sets_disabled() {
    let disabled = StyleOverride::new().opacity(0.5);
    let view = View::new().disabled_style(disabled);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert!(interactive.disabled().is_some());
}

#[test]
fn view_transition_sets_default_transition() {
    let view = View::new().transition(Transition::SNAPPY);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert_eq!(interactive.transition, Some(Transition::SNAPPY));
}

#[test]
fn view_hover_transition_sets_override() {
    let view = View::new()
        .transition(Transition::SMOOTH)
        .hover_transition(Transition::INSTANT);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert_eq!(interactive.transition, Some(Transition::SMOOTH));
    assert_eq!(
        interactive.transition_override(InteractionState::Hover),
        Some(Transition::INSTANT)
    );
}

#[test]
fn view_focus_transition_sets_override() {
    let view = View::new().focus_transition(Transition::BOUNCY);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert_eq!(
        interactive.transition_override(InteractionState::Focused),
        Some(Transition::BOUNCY)
    );
}

#[test]
fn view_selected_transition_sets_override() {
    let view = View::new().selected_transition(Transition::GENTLE);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert_eq!(
        interactive.transition_override(InteractionState::Selected),
        Some(Transition::GENTLE)
    );
}

#[test]
fn view_pressed_transition_sets_override() {
    let view = View::new().pressed_transition(Transition::INSTANT);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert_eq!(
        interactive.transition_override(InteractionState::Pressed),
        Some(Transition::INSTANT)
    );
}

#[test]
fn view_disabled_transition_sets_override() {
    let view = View::new().disabled_transition(Transition::INSTANT);
    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert_eq!(
        interactive.transition_override(InteractionState::Disabled),
        Some(Transition::INSTANT)
    );
}

#[test]
fn view_interactive_builder_chain() {
    let view = View::new()
        .style(Style::new().background(Color::hex(0x3B82F6)))
        .hover_style(StyleOverride::new().background(Color::hex(0x60A5FA)))
        .focused_style(StyleOverride::new().outline(2.0, Color::hex(0x93C5FD)))
        .pressed_style(StyleOverride::new().background(Color::hex(0x2563EB)))
        .disabled_style(StyleOverride::new().opacity(0.5))
        .transition(Transition::SNAPPY)
        .hover_transition(Transition::SMOOTH)
        .pressed_transition(Transition::INSTANT)
        .on_click(|| {});

    let interactive = view
        .interactive_styles()
        .expect("should have interactive styles");
    assert!(interactive.hover().is_some());
    assert!(interactive.focused().is_some());
    assert!(interactive.pressed().is_some());
    assert!(interactive.disabled().is_some());
    assert_eq!(interactive.transition, Some(Transition::SNAPPY));
    assert_eq!(
        interactive.transition_override(InteractionState::Hover),
        Some(Transition::SMOOTH)
    );
    assert_eq!(
        interactive.transition_override(InteractionState::Pressed),
        Some(Transition::INSTANT)
    );
    assert!(view.handlers().is_some());
}

// === Interaction Group Tests ===

#[test]
fn interaction_states_hold_what_was_added() {
    let none = InteractionStateSet::default();
    assert!(none.is_empty());
    assert!(InteractionState::ALL.into_iter().all(|s| !none.contains(s)));

    let some = none
        .with(InteractionState::Focused)
        .with(InteractionState::Disabled)
        .with(InteractionState::Focused);
    assert!(!some.is_empty());
    for state in InteractionState::ALL {
        let added = matches!(
            state,
            InteractionState::Focused | InteractionState::Disabled
        );
        assert_eq!(some.contains(state), added, "{state:?}");
    }
    assert_eq!(format!("{some:?}"), "{Focused, Disabled}");
}

#[test]
fn follow_group_adds_one_state_per_call() {
    let view = View::new()
        .follow_group(InteractionState::Focused)
        .follow_group(InteractionState::Hover);
    let followed = view
        .interactive_styles()
        .expect("following registers interactive styles")
        .group_states;
    assert_eq!(
        followed,
        InteractionStateSet::default()
            .with(InteractionState::Hover)
            .with(InteractionState::Focused)
    );
}

#[test]
fn an_interaction_group_is_tracked_for_hover() {
    assert!(!View::new().is_interactive());
    assert!(View::new().interaction_group().is_interactive());
}

// === InteractiveStyles Tests ===

#[test]
fn interactive_styles_default() {
    let styles = InteractiveStyles::default();
    for state in InteractionState::ALL {
        assert!(styles.style_for_state(state).is_none());
        assert!(styles.transition_override(state).is_none());
    }
    assert!(styles.transition.is_none());
}

#[test]
fn state_transitions_prefer_the_per_state_override() {
    let mut styles = InteractiveStyles::default();
    styles.transition = Some(Transition::SMOOTH);
    styles.set_transition_override(InteractionState::Hover, Some(Transition::SNAPPY));

    let all = styles.state_transitions(Transition::GENTLE);
    assert_eq!(all.hover, Transition::SNAPPY);
    assert_eq!(all.focused, Transition::SMOOTH);
    assert_eq!(all.value, Transition::SMOOTH);
    assert_eq!(
        styles.transition_for_state(InteractionState::Hover, Transition::GENTLE),
        Transition::SNAPPY
    );
}

#[test]
fn state_transitions_fall_back_to_the_view_default() {
    let mut styles = InteractiveStyles::default();
    styles.transition = Some(Transition::BOUNCY);

    assert_eq!(
        styles.state_transitions(Transition::GENTLE),
        StateTransitions::uniform(Transition::BOUNCY)
    );
}

#[test]
fn state_transitions_fall_back_to_the_ambient_default() {
    let mut styles = InteractiveStyles::default();
    styles.set_transition_override(InteractionState::Pressed, Some(Transition::INSTANT));

    let all = styles.state_transitions(Transition::GENTLE);
    assert_eq!(all.pressed, Transition::INSTANT);
    assert_eq!(all.hover, Transition::GENTLE);
    assert_eq!(all.disabled, Transition::GENTLE);
}

#[test]
fn interactive_styles_style_for_state() {
    let mut styles = InteractiveStyles::default();
    let hover = StyleOverride::new().background(Color::RED);
    styles.set_style(InteractionState::Hover, hover);

    assert!(styles.style_for_state(InteractionState::Hover).is_some());
    assert!(styles.style_for_state(InteractionState::Focused).is_none());
}

// === InteractionState Tests ===

#[test]
fn interaction_state_debug() {
    let state = InteractionState::Hover;
    let debug_str = format!("{:?}", state);
    assert!(debug_str.contains("Hover"));
}

#[test]
fn interaction_state_equality() {
    assert_eq!(InteractionState::Hover, InteractionState::Hover);
    assert_ne!(InteractionState::Hover, InteractionState::Focused);
}

#[test]
fn interaction_state_hash() {
    use std::collections::HashSet;
    let mut states = HashSet::new();
    states.insert(InteractionState::Hover);
    states.insert(InteractionState::Focused);
    states.insert(InteractionState::Selected);
    states.insert(InteractionState::Pressed);
    states.insert(InteractionState::Disabled);
    assert_eq!(states.len(), 5);
}

// === Text Styling Tests ===

#[test]
fn view_text_shadow_sets_shadow() {
    let view = View::new()
        .text("Test")
        .text_shadow(Color::BLACK, [2.0, 2.0]);

    let tc = view.text_content().expect("should have text content");
    assert!(tc.shadow.is_some());
    let shadow = tc.shadow.unwrap();
    assert_eq!(shadow.color, Color::BLACK);
    assert_eq!(shadow.offset, [2.0, 2.0]);
    assert_eq!(shadow.blur, 0.0);
}

#[test]
fn view_text_shadow_creates_text_content_if_missing() {
    let view = View::new().text_shadow(Color::BLACK, [1.0, 1.0]);
    assert!(view.text_content().is_some());
    assert!(view.text_content().unwrap().shadow.is_some());
}

#[test]
fn view_text_blur_shadow_sets_blurred_shadow() {
    let view =
        View::new()
            .text("Test")
            .text_blur_shadow(Color::BLACK.with_alpha(0.5), [3.0, 3.0], 4.0);

    let tc = view.text_content().expect("should have text content");
    assert!(tc.shadow.is_some());
    let shadow = tc.shadow.unwrap();
    assert_eq!(shadow.offset, [3.0, 3.0]);
    assert!((shadow.blur - 4.0).abs() < 0.001);
    assert!((shadow.color.alpha() - 0.5).abs() < 0.001);
}

#[test]
fn view_text_outline_sets_outline() {
    let view = View::new().text("Test").text_outline(Color::BLACK, 1.5);

    let tc = view.text_content().expect("should have text content");
    assert!(tc.outline.is_some());
    let outline = tc.outline.unwrap();
    assert_eq!(outline.color, Color::BLACK);
    assert!((outline.width - 1.5).abs() < 0.001);
}

#[test]
fn view_text_outline_creates_text_content_if_missing() {
    let view = View::new().text_outline(Color::WHITE, 2.0);
    assert!(view.text_content().is_some());
    assert!(view.text_content().unwrap().outline.is_some());
}

#[test]
fn view_text_styling_full_chain() {
    let view = View::new()
        .text("Styled Button")
        .font_size(22.0)
        .text_color(Color::WHITE)
        .text_centered()
        .text_shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0])
        .text_outline(Color::BLACK, 1.0);

    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.text, "Styled Button");
    assert!((tc.font_size - 22.0).abs() < 0.001);
    assert_eq!(view.style.text_color, Some(Color::WHITE));
    assert_eq!(tc.align, Some(TextAlign::Center));
    assert!(tc.shadow.is_some());
    assert!(tc.outline.is_some());
}

// === Accessibility Tests (feature-gated) ===

mod a11y_tests {
    use super::*;
    use crate::a11y::Role;

    /// An IME handler is what makes a view editable: it is the channel a
    /// platform text edit and a screen reader's SetValue arrive on, so a
    /// view that has one can take them and a view without one cannot.
    #[test]
    fn an_ime_handler_makes_a_view_editable() {
        use crate::api::events::EventResult;

        let plain = View::new().role(Role::TextField);
        assert!(!plain.a11y().editable);

        let field = View::new()
            .role(Role::TextField)
            .on_ime(|_| EventResult::Consume);
        assert!(field.a11y().editable);
    }

    /// What the field accepts decides how it reads: a content type that
    /// takes line breaks is a multiline field, and a password is obscured.
    #[test]
    fn a_content_type_declares_multiline_and_password() {
        use crate::api::{ImeContentKind, ImeContentType};

        let area = View::new().ime_content(ImeContentType::new(ImeContentKind::Text).multiline());
        assert!(area.a11y().multiline);
        assert!(!area.a11y().password);

        let secret = View::new().ime_content(ImeContentType::new(ImeContentKind::Password));
        assert!(secret.a11y().password);
        assert!(!secret.a11y().multiline);

        let plain = View::new().ime_content(ImeContentType::default());
        assert!(!plain.a11y().multiline);
        assert!(!plain.a11y().password);
    }

    /// The state a control reports, beside its role and label.
    #[test]
    fn view_publishes_the_state_a_control_reports() {
        let checked = View::new().role(Role::Checkbox).a11y_checked(true);
        assert_eq!(checked.a11y().checked, Some(true));

        let tab = View::new().role(Role::Tab).a11y_selected(false);
        assert_eq!(tab.a11y().selected, Some(false));

        let field = View::new()
            .role(Role::TextField)
            .a11y_value("Ada")
            .a11y_placeholder("Your name");
        assert_eq!(field.a11y().value.as_deref(), Some("Ada"));
        assert_eq!(field.a11y().placeholder.as_deref(), Some("Your name"));

        let slider = View::new().role(Role::Slider).a11y_number(3.0, 0.0..=11.0);
        assert_eq!(slider.a11y().numeric_value, Some(3.0));
        assert_eq!(slider.a11y().value_min, Some(0.0));
        assert_eq!(slider.a11y().value_max, Some(11.0));
    }

    #[test]
    fn view_label_sets_a11y_label() {
        let view = View::new().label("Submit Button");
        assert_eq!(view.a11y().label, Some("Submit Button".to_string()));
    }

    #[test]
    fn view_a11y_description_sets_description() {
        let view = View::new().a11y_description("Click to submit the form");
        assert_eq!(
            view.a11y().description,
            Some("Click to submit the form".to_string())
        );
    }

    #[test]
    fn view_role_sets_role() {
        let view = View::new().role(Role::Button);
        assert_eq!(view.a11y().role, Role::Button);
    }

    #[test]
    fn view_a11y_disabled_sets_disabled() {
        let view = View::new().a11y_disabled(true);
        assert!(view.a11y().disabled);
    }

    #[test]
    fn view_a11y_hidden_sets_hidden() {
        let view = View::new().a11y_hidden(true);
        assert!(view.a11y().hidden);
    }

    #[test]
    fn view_live_sets_live_region() {
        assert_eq!(View::new().a11y().live, Live::Off);
        let view = View::new().live(Live::Polite);
        assert_eq!(view.a11y().live, Live::Polite);
        let view = View::new().live(Live::Assertive);
        assert_eq!(view.a11y().live, Live::Assertive);
    }

    #[test]
    fn view_accessibility_sets_full_attrs() {
        use crate::a11y::AccessibilityAttrs;

        let attrs = AccessibilityAttrs::new()
            .label("Test")
            .description("Description")
            .role(Role::Button);
        let view = View::new().accessibility(attrs);
        assert_eq!(view.a11y().label, Some("Test".to_string()));
        assert_eq!(view.a11y().description, Some("Description".to_string()));
        assert_eq!(view.a11y().role, Role::Button);
    }

    #[test]
    fn view_a11y_returns_reference() {
        let view = View::new().label("Test").role(Role::Link);
        let a11y = view.a11y();
        assert_eq!(a11y.label, Some("Test".to_string()));
        assert_eq!(a11y.role, Role::Link);
    }
}

// === Focus Navigation Tests ===

#[test]
fn view_tab_index_sets_value() {
    let view = View::new().tab_index(5);
    assert_eq!(view.tab_index, Some(5));
}

#[test]
fn view_tab_index_zero() {
    let view = View::new().tab_index(0);
    assert_eq!(view.tab_index, Some(0));
}

#[test]
fn view_tab_index_negative_one() {
    let view = View::new().tab_index(-1);
    assert_eq!(view.tab_index, Some(-1));
}

#[test]
fn view_tab_index_default_none() {
    let view = View::new();
    assert_eq!(view.tab_index, None);
}

#[test]
fn view_focus_group_sets_value() {
    let view = View::new().focus_group("toolbar/formatting");
    assert_eq!(view.focus_group, Some("toolbar/formatting".to_string()));
}

#[test]
fn view_focus_group_simple() {
    let view = View::new().focus_group("toolbar");
    assert_eq!(view.focus_group, Some("toolbar".to_string()));
}

#[test]
fn view_focus_group_default_none() {
    let view = View::new();
    assert_eq!(view.focus_group, None);
}

#[test]
fn view_focusable_explicit_true() {
    let view = View::new().focusable(true);
    assert_eq!(view.focusable, Some(true));
}

#[test]
fn view_focusable_explicit_false() {
    let view = View::new().focusable(false);
    assert_eq!(view.focusable, Some(false));
}

#[test]
fn view_focusable_default_none() {
    let view = View::new();
    assert_eq!(view.focusable, None);
}

#[test]
fn view_focus_navigation_chain() {
    let view = View::new()
        .tab_index(1)
        .focus_group("toolbar")
        .focusable(true)
        .on_click(|| {});

    assert_eq!(view.tab_index, Some(1));
    assert_eq!(view.focus_group, Some("toolbar".to_string()));
    assert_eq!(view.focusable, Some(true));
    assert!(view.handlers().is_some());
}

// === Stable Key Tests ===

#[test]
fn view_key_sets_static_key() {
    let view = View::new().key("my-button");
    assert_eq!(view.get_key(), Some("my-button"));
}

#[test]
fn view_key_sets_dynamic_key() {
    let id = 42;
    let view = View::new().key(format!("item-{}", id));
    assert_eq!(view.get_key(), Some("item-42"));
}

#[test]
fn view_key_default_none() {
    let view = View::new();
    assert_eq!(view.get_key(), None);
}

#[test]
fn view_key_in_builder_chain() {
    let view = View::new()
        .key("settings-button")
        .text("Settings")
        .on_click(|| {});

    assert_eq!(view.get_key(), Some("settings-button"));
    assert!(view.text_content().is_some());
    assert!(view.handlers().is_some());
}

// === User Data Tests ===

#[derive(Debug, PartialEq)]
struct TestRegistration {
    content: String,
    priority: u32,
}

#[test]
fn view_user_data_attach_and_retrieve() {
    let view = View::new().user_data(TestRegistration {
        content: "tooltip text".into(),
        priority: 10,
    });

    let data = view.get_user_data::<TestRegistration>();
    assert!(data.is_some());
    let data = data.unwrap();
    assert_eq!(data.content, "tooltip text");
    assert_eq!(data.priority, 10);
}

#[test]
fn view_user_data_wrong_type_returns_none() {
    let view = View::new().user_data(42u32);

    assert!(view.get_user_data::<u32>().is_some());
    assert!(view.get_user_data::<String>().is_none());
    assert!(view.get_user_data::<i32>().is_none());
}

#[test]
fn view_user_data_default_none() {
    let view = View::new();
    assert!(view.get_user_data::<TestRegistration>().is_none());
}

#[test]
fn view_user_data_replaces_previous() {
    let view = View::new()
        .user_data("first".to_string())
        .user_data("second".to_string());

    let data = view.get_user_data::<String>();
    assert_eq!(data, Some(&"second".to_string()));
}

#[test]
fn view_user_data_different_types_coexist() {
    let view = View::new()
        .user_data(42u32)
        .user_data("also a string".to_string());

    assert_eq!(view.get_user_data::<u32>(), Some(&42));
    assert_eq!(
        view.get_user_data::<String>(),
        Some(&"also a string".to_string())
    );
}

#[test]
fn view_user_data_in_builder_chain() {
    let view = View::new()
        .key("tooltip-trigger")
        .user_data(TestRegistration {
            content: "help text".into(),
            priority: 5,
        })
        .text("Hover me")
        .on_click(|| {});

    assert_eq!(view.get_key(), Some("tooltip-trigger"));
    assert!(view.get_user_data::<TestRegistration>().is_some());
    assert!(view.text_content().is_some());
    assert!(view.handlers().is_some());
}

// === Interactive Tests ===

#[test]
fn view_is_interactive_default_false() {
    let view = View::new();
    assert!(!view.is_interactive());
}

#[test]
fn view_is_interactive_with_hover_style() {
    let view = View::new().hover_style(StyleOverride::new().background(Color::RED));
    assert!(view.is_interactive());
}

#[test]
fn view_is_interactive_with_pressed_style() {
    let view = View::new().pressed_style(StyleOverride::new().background(Color::BLUE));
    assert!(view.is_interactive());
}

#[test]
fn view_is_interactive_with_user_data() {
    let view = View::new().user_data(42u32);
    assert!(view.is_interactive());
}

#[test]
fn view_is_interactive_with_both() {
    let view = View::new()
        .hover_style(StyleOverride::new().background(Color::RED))
        .user_data("tooltip registration");
    assert!(view.is_interactive());
}

// === Font Family Tests ===

#[test]
fn view_font_family_sets_text_content() {
    let view = View::new().text("Hi").font_family("Inter");
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.font_family, Some("Inter".to_string()));
}

#[test]
fn view_font_family_creates_text_content_if_none() {
    let view = View::new().font_family("Inter");
    let tc = view.text_content().expect("should have text content");
    assert_eq!(tc.font_family, Some("Inter".to_string()));
}

// === Flex Layout Shorthand Tests ===

#[test]
fn view_flex_shorthands_match_with_style() {
    let assert_same_style = |a: View, b: View| {
        assert_eq!(a.style.width, b.style.width);
        assert_eq!(a.style.height, b.style.height);
        assert_eq!(a.style.min_width, b.style.min_width);
        assert_eq!(a.style.min_height, b.style.min_height);
        assert_eq!(a.style.flex_grow, b.style.flex_grow);
        assert_eq!(a.style.flex_shrink, b.style.flex_shrink);
        assert_eq!(a.style.layout_hash(), b.style.layout_hash());
        assert_eq!(a.style.visual_hash(), b.style.visual_hash());
    };

    assert_same_style(
        View::new().fill_width(),
        View::new().with_style(|s| s.width_percent(100.0)),
    );
    assert_same_style(
        View::new().fill_height(),
        View::new().with_style(|s| s.height_percent(100.0)),
    );
    assert_same_style(
        View::new().flex_fill(),
        View::new().with_style(|s| s.flex_grow(1.0).min_width(0.0)),
    );
    assert_same_style(
        View::new().no_shrink(),
        View::new().with_style(|s| s.flex_shrink(0.0)),
    );
    assert_same_style(
        View::new().fill_pane(),
        View::new().with_style(|s| s.width_percent(100.0).flex_grow(1.0).min_height(0.0)),
    );
}

// === Letter Spacing Tests ===

#[test]
fn view_letter_spacing_builder() {
    let view = View::new().text("Test").letter_spacing(2.0);
    let tc = view.text_content().expect("should have text content");
    assert!((tc.letter_spacing - 2.0).abs() < 0.001);
}

#[test]
fn view_negative_letter_spacing() {
    let view = View::new().text("TIGHT").letter_spacing(-0.5);
    let tc = view.text_content().expect("should have text content");
    assert!(tc.letter_spacing < 0.0);
}

#[test]
fn view_letter_spacing_creates_text_content_if_none() {
    let view = View::new().letter_spacing(1.5);
    let tc = view.text_content().expect("should have text content");
    assert!((tc.letter_spacing - 1.5).abs() < 0.001);
}

// === Ripple / Reveal Builder Tests ===

#[test]
fn view_ripple_sets_style_color() {
    let color = Color::WHITE.with_alpha(0.12);
    let view = View::new().ripple(color);
    assert_eq!(view.style.ripple_color_val(), Some(color));
}

#[test]
fn view_reveal_highlight_sets_style_color() {
    let color = Color::WHITE.with_alpha(0.08);
    let view = View::new().reveal_highlight(color);
    assert_eq!(view.style.reveal_color_val(), Some(color));
}

#[test]
fn view_ripple_and_reveal_chainable() {
    let view = View::new()
        .key("btn")
        .ripple(Color::WHITE.with_alpha(0.12))
        .reveal_highlight(Color::WHITE.with_alpha(0.08));

    assert!(view.style.ripple_color_val().is_some());
    assert!(view.style.reveal_color_val().is_some());
}

// =========================================================================
// Font Style Tests
// =========================================================================

#[test]
fn view_text_style_sets_font_style() {
    let view = View::new()
        .text("Italic text")
        .text_style(FontStyle::Italic);
    let tc = view.text_content.as_ref().unwrap();
    assert_eq!(tc.style, Some(FontStyle::Italic));
}

#[test]
fn view_text_style_oblique() {
    let view = View::new().text("Oblique").text_style(FontStyle::Oblique);
    let tc = view.text_content.as_ref().unwrap();
    assert_eq!(tc.style, Some(FontStyle::Oblique));
}

#[test]
fn view_text_italic_shorthand() {
    let view = View::new().text("Italic").text_italic();
    let tc = view.text_content.as_ref().unwrap();
    assert_eq!(tc.style, Some(FontStyle::Italic));
}

#[test]
fn view_text_italic_creates_text_content() {
    // text_italic should create TextContent if none exists
    let view = View::new().text_italic();
    let tc = view.text_content.as_ref().unwrap();
    assert_eq!(tc.style, Some(FontStyle::Italic));
}

#[test]
fn view_text_bold_and_italic_chainable() {
    let view = View::new().text("Bold Italic").text_bold().text_italic();
    let tc = view.text_content.as_ref().unwrap();
    assert_eq!(tc.weight, Some(FontWeight::Bold));
    assert_eq!(tc.style, Some(FontStyle::Italic));
}

// HDR tests

#[test]
fn view_hdr_content() {
    let view = View::new().hdr_content(true);
    assert!(view.style.is_hdr_content());
}

#[test]
fn view_exposure() {
    let view = View::new().exposure(1.5);
    assert_eq!(view.style.exposure_val(), 1.5);
}

#[test]
fn view_hdr_content_with_exposure() {
    let view = View::new().hdr_content(true).exposure(2.0);
    assert!(view.style.is_hdr_content());
    assert_eq!(view.style.exposure_val(), 2.0);
}

/// `View` and `Style` are passed by value through fluent builder chains, so
/// unoptimized debug builds materialize a stack copy at every chained call.
/// Rare large payloads (`Shape::Polygon`, `Style::inline_material`,
/// `View::text_content`, `View::a11y`) stay boxed so a builder chain cannot
/// quietly grow back into multi-kilobyte per-call stack frames (and overflow
/// Windows' 1 MiB main thread stack).
#[test]
fn view_and_style_stay_compact() {
    use std::mem::size_of;

    let shape = size_of::<crate::api::Shape>();
    let style = size_of::<Style>();
    let view = size_of::<View>();
    let quad = size_of::<crate::api::Quad>();

    assert!(
        shape <= 32,
        "Shape grew to {shape} B (budget 32 B); box any large variant payload"
    );
    assert!(
        style <= 352,
        "Style grew to {style} B (budget 352 B); box rare large fields instead of inlining them"
    );
    // `View` is 624 B with default features and 656 B under `--all-features`
    // (where `svg` adds `Option<SvgImageSource>`).
    assert!(
        view <= 672,
        "View grew to {view} B (budget 672 B); box rare large fields instead of inlining them"
    );
    assert!(
        quad <= 416,
        "Quad grew to {quad} B (budget 416 B); keep Style and Quad compact"
    );
}

#[test]
fn default_view_does_not_allocate_a11y_or_text() {
    let view = View::new();
    assert!(view.text_content.is_none());
    assert!(view.a11y.is_none());
    assert_eq!(view.a11y().role, crate::a11y::Role::GenericContainer);
    assert!(view.a11y().label.is_none());
    assert!(!view.a11y().disabled);
    assert!(!view.a11y().hidden);
    assert_eq!(view.a11y().live, crate::a11y::Live::Off);
}
