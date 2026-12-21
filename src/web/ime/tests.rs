use super::*;
use crate::api::ime::ImeContentKind;
use wasm_bindgen::JsCast;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

fn canvas() -> web_sys::HtmlCanvasElement {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas: web_sys::HtmlCanvasElement = document
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    document.body().unwrap().append_child(&canvas).unwrap();
    canvas
}

fn active_textarea(document: &web_sys::Document) -> web_sys::HtmlTextAreaElement {
    document
        .active_element()
        .expect("an active element")
        .dyn_into::<web_sys::HtmlTextAreaElement>()
        .expect("active element is a <textarea>")
}

/// A test runs outside any user activation, as a press does on Android:
/// enabling takes DOM focus and owes the keyboard; settling outside an
/// activation neither pays it nor disturbs focus, and takes focus back
/// from the canvas when winit has taken it. Disabling forgets the debt.
#[wasm_bindgen_test]
fn a_keyboard_owed_outside_an_activation_waits_for_one() {
    let canvas = canvas();
    canvas.set_attribute("tabindex", "-1").unwrap();
    let ime = WebIme::new(&canvas).unwrap();
    assert!(!user_activation_is_active());
    ime.enable();
    assert!(ime.owes_keyboard());
    let document = web_sys::window().unwrap().document().unwrap();
    let input = document.active_element().unwrap();
    assert_eq!(input.tag_name(), "INPUT");

    ime.settle_focus();
    assert!(ime.owes_keyboard(), "no activation, still owed");
    assert_eq!(document.active_element().unwrap(), input, "focus kept");

    canvas.focus().unwrap();
    assert_eq!(document.active_element().unwrap(), *canvas.as_ref());
    ime.settle_focus();
    assert_eq!(
        document.active_element().unwrap(),
        input,
        "focus taken back"
    );
    assert!(ime.owes_keyboard());

    ime.disable();
    assert!(!ime.owes_keyboard());
    ime.summon_keyboard();
    assert!(!ime.owes_keyboard(), "nothing to summon for while disabled");
    drop(ime);
    canvas.remove();
}

/// Multiline fields mirror into a `<textarea>` so line breaks and selection
/// offsets past them survive intact (an `<input>` strips `\n`).
#[wasm_bindgen_test]
fn multiline_fields_preserve_newlines_and_selection_in_textarea() {
    let canvas = canvas();
    let document = web_sys::window().unwrap().document().unwrap();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Desktop).unwrap();

    ime.set_content_type(ImeContentType::new(ImeContentKind::Text).multiline());
    ime.enable();
    ime.sync_surrounding_text(&ImeSurroundingText {
        offset: 0,
        text: "ab\ncd".to_string(),
        selection: (4, 4),
    });

    let textarea = active_textarea(&document);
    assert_eq!(textarea.value(), "ab\ncd");
    assert_eq!(textarea.selection_start().unwrap(), Some(4));
    assert_eq!(textarea.selection_end().unwrap(), Some(4));

    // Selection spanning a newline stays exact.
    ime.sync_surrounding_text(&ImeSurroundingText {
        offset: 0,
        text: "ab\ncd".to_string(),
        selection: (1, 4),
    });
    assert_eq!(textarea.selection_start().unwrap(), Some(1));
    assert_eq!(textarea.selection_end().unwrap(), Some(4));

    drop(ime);
    canvas.remove();
}

/// Switching between single-line and multiline fields while enabled moves DOM
/// focus to the matching control, clears the previous one, and keeps password
/// fields on `<input type="password">` even if `multiline` is set.
#[wasm_bindgen_test]
fn switching_content_type_hands_focus_between_input_and_textarea() {
    let canvas = canvas();
    canvas.set_attribute("tabindex", "-1").unwrap();
    let document = web_sys::window().unwrap().document().unwrap();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Desktop).unwrap();

    ime.set_content_type(ImeContentType::new(ImeContentKind::Text));
    ime.enable();
    ime.sync_surrounding_text(&ImeSurroundingText {
        offset: 0,
        text: "single".to_string(),
        selection: (6, 6),
    });
    assert_eq!(document.active_element().unwrap().tag_name(), "INPUT");

    // Switch directly to multiline while still enabled.
    ime.set_content_type(ImeContentType::new(ImeContentKind::Text).multiline());
    let textarea = active_textarea(&document);
    assert_eq!(ime.input.value(), "", "previous control cleared");
    assert_eq!(
        ime.input.element().get_attribute("aria-hidden").as_deref(),
        Some("true")
    );
    assert_eq!(textarea.get_attribute("aria-hidden"), None);

    // Winit stealing focus onto the canvas settles back onto the textarea.
    canvas.focus().unwrap();
    ime.settle_focus();
    assert_eq!(document.active_element().unwrap().tag_name(), "TEXTAREA");

    // Password stays on <input type="password"> even if multiline is set.
    ime.set_content_type(ImeContentType::new(ImeContentKind::Password).multiline());
    let active = document.active_element().unwrap();
    assert_eq!(active.tag_name(), "INPUT");
    assert_eq!(active.get_attribute("type").as_deref(), Some("password"));
    assert_eq!(ime.textarea.value(), "", "previous textarea cleared");

    drop(ime);
    canvas.remove();
}

/// On mobile, an unprevented autocorrect (`insertReplacementText`) against a
/// multiline `<textarea>` diffs only the rewritten word and leaves newlines
/// intact; `compositionend` rebases the mirror with newlines preserved.
#[wasm_bindgen_test]
fn mobile_multiline_autocorrect_and_composition_preserve_newlines() {
    let canvas = canvas();
    let document = web_sys::window().unwrap().document().unwrap();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Mobile).unwrap();

    ime.set_content_type(ImeContentType::new(ImeContentKind::Text).multiline());
    ime.enable();
    let _ = ime.drain_events();

    ime.sync_surrounding_text(&ImeSurroundingText {
        offset: 0,
        text: "ab\nteh ".to_string(),
        selection: (7, 7),
    });
    let textarea = active_textarea(&document);
    assert_eq!(textarea.value(), "ab\nteh ");

    // Simulate mobile browser autocorrect rewriting "teh" -> "the".
    textarea.set_value("ab\nthe ");
    let input_init = web_sys::InputEventInit::new();
    input_init.set_input_type("insertReplacementText");
    let input_event = web_sys::InputEvent::new_with_event_init_dict("input", &input_init).unwrap();
    textarea.dispatch_event(&input_event).unwrap();

    let events = ime.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        TextInputEvent::Ime(ImeEvent::ReplaceRange { range: (4, 6), text }) if text == "he"
    ));

    // Simulate compositionend inserting text on the second line: mirror must
    // rebase with the newline kept so the next autocorrect lands accurately.
    let start = web_sys::CompositionEvent::new("compositionstart").unwrap();
    textarea.dispatch_event(&start).unwrap();
    textarea.set_value("ab\nthe cat");
    let end_init = web_sys::CompositionEventInit::new();
    end_init.set_data("cat");
    let end =
        web_sys::CompositionEvent::new_with_event_init_dict("compositionend", &end_init).unwrap();
    textarea.dispatch_event(&end).unwrap();
    let _ = ime.drain_events();

    textarea.set_value("ab\nthe dog");
    let input_event = web_sys::InputEvent::new_with_event_init_dict("input", &input_init).unwrap();
    textarea.dispatch_event(&input_event).unwrap();

    let events = ime.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        TextInputEvent::Ime(ImeEvent::ReplaceRange { range: (7, 10), text }) if text == "dog"
    ));

    drop(ime);
    canvas.remove();
}

/// On desktop, plain keys are prevented on the hidden input and re-dispatched
/// to the canvas, Safari's post-composition Enter is swallowed, and clipboard
/// chords keep default while desktop `beforeinput` handles paste/cut only.
#[wasm_bindgen_test]
fn desktop_key_redispatch_safari_swallow_and_clipboard_beforeinput() {
    let canvas = canvas();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Desktop).unwrap();
    ime.enable();
    let _ = ime.drain_events();

    let redispatched = Rc::new(RefCell::new(Vec::<String>::new()));
    let captured = Rc::clone(&redispatched);
    let on_key = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        if let Ok(ke) = ev.dyn_into::<web_sys::KeyboardEvent>() {
            captured.borrow_mut().push(ke.key());
        }
    });
    canvas
        .add_event_listener_with_callback("keydown", on_key.as_ref().unchecked_ref())
        .unwrap();

    let input_el = ime.input.element();

    // Plain key is prevented and re-dispatched to canvas.
    let init = web_sys::KeyboardEventInit::new();
    init.set_key("k");
    init.set_code("KeyK");
    init.set_cancelable(true);
    let plain =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap();
    input_el.dispatch_event(&plain).unwrap();
    assert!(plain.default_prevented());
    assert_eq!(redispatched.borrow().as_slice(), &["k"]);

    // Clipboard chord (Ctrl+C) keeps browser default and still re-dispatches to canvas.
    let copy_init = web_sys::KeyboardEventInit::new();
    copy_init.set_key("c");
    copy_init.set_code("KeyC");
    copy_init.set_ctrl_key(true);
    copy_init.set_cancelable(true);
    let copy =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &copy_init).unwrap();
    input_el.dispatch_event(&copy).unwrap();
    assert!(!copy.default_prevented());
    assert_eq!(redispatched.borrow().as_slice(), &["k", "c"]);

    // After compositionend, immediate Enter keydown is swallowed (not re-dispatched).
    let start = web_sys::CompositionEvent::new("compositionstart").unwrap();
    input_el.dispatch_event(&start).unwrap();
    let end_init = web_sys::CompositionEventInit::new();
    end_init.set_data("漢");
    let end =
        web_sys::CompositionEvent::new_with_event_init_dict("compositionend", &end_init).unwrap();
    input_el.dispatch_event(&end).unwrap();
    let _ = ime.drain_events();

    let enter_init = web_sys::KeyboardEventInit::new();
    enter_init.set_key("Enter");
    enter_init.set_code("Enter");
    enter_init.set_cancelable(true);
    let enter =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &enter_init).unwrap();
    input_el.dispatch_event(&enter).unwrap();
    assert!(enter.default_prevented());
    assert_eq!(
        redispatched.borrow().as_slice(),
        &["k", "c"],
        "post-composition Enter must be swallowed"
    );

    // Desktop beforeinput consumes `insertFromPaste` and `deleteByCut`, ignores `insertText`.
    let text_init = web_sys::InputEventInit::new();
    text_init.set_input_type("insertText");
    text_init.set_data(Some("ignored"));
    text_init.set_cancelable(true);
    let text_ev = web_sys::InputEvent::new_with_event_init_dict("beforeinput", &text_init).unwrap();
    input_el.dispatch_event(&text_ev).unwrap();
    assert!(ime.drain_events().is_empty());

    let paste_init = web_sys::InputEventInit::new();
    paste_init.set_input_type("insertFromPaste");
    paste_init.set_data(Some("pasted"));
    paste_init.set_cancelable(true);
    let paste_ev =
        web_sys::InputEvent::new_with_event_init_dict("beforeinput", &paste_init).unwrap();
    input_el.dispatch_event(&paste_ev).unwrap();
    assert!(paste_ev.default_prevented());
    let events = ime.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        TextInputEvent::Ime(ImeEvent::Commit(s)) if s == "pasted"
    ));

    let cut_init = web_sys::InputEventInit::new();
    cut_init.set_input_type("deleteByCut");
    cut_init.set_cancelable(true);
    let cut_ev = web_sys::InputEvent::new_with_event_init_dict("beforeinput", &cut_init).unwrap();
    input_el.dispatch_event(&cut_ev).unwrap();
    assert!(cut_ev.default_prevented());
    let events = ime.drain_events();
    assert!(!events.is_empty());

    drop(ime);
    canvas.remove();
}

/// On mobile, navigation/editing keys synthesize down/up KeyEvents, while
/// Backspace is suppressed whenever the hidden control holds text (letting
/// `beforeinput deleteContentBackward` remain the single source of truth).
#[wasm_bindgen_test]
fn mobile_key_forwarding_and_backspace_dedup() {
    let canvas = canvas();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Mobile).unwrap();
    ime.enable();
    let _ = ime.drain_events();

    let input_el = ime.input.element();

    // ArrowLeft with Shift forwards a synthetic Key down + up pair.
    let arrow_init = web_sys::KeyboardEventInit::new();
    arrow_init.set_key("ArrowLeft");
    arrow_init.set_shift_key(true);
    arrow_init.set_cancelable(true);
    let arrow =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &arrow_init).unwrap();
    input_el.dispatch_event(&arrow).unwrap();
    assert!(arrow.default_prevented());
    let events = ime.drain_events();
    assert_eq!(events.len(), 2);
    assert!(matches!(
        &events[0],
        TextInputEvent::Key(ev) if ev.key() == Some(Key::Left) && ev.modifiers().shift
    ));

    // Backspace with empty control forwards Key::Backspace.
    ime.input.set_value("");
    let bs_init = web_sys::KeyboardEventInit::new();
    bs_init.set_key("Backspace");
    bs_init.set_cancelable(true);
    let bs_empty =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &bs_init).unwrap();
    input_el.dispatch_event(&bs_empty).unwrap();
    assert_eq!(ime.drain_events().len(), 2);

    // Backspace with non-empty control is suppressed (no duplicate deletion).
    ime.input.set_value("abc");
    let bs_full =
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &bs_init).unwrap();
    input_el.dispatch_event(&bs_full).unwrap();
    assert!(ime.drain_events().is_empty());

    drop(ime);
    canvas.remove();
}

/// `set_caret_rect` positions the active hidden control and `Drop` removes
/// both hidden DOM nodes from the document.
#[wasm_bindgen_test]
fn caret_rect_positions_control_and_drop_removes_dom_nodes() {
    let canvas = canvas();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Desktop).unwrap();
    ime.enable();

    let input_node: web_sys::Node = ime.input.element().clone().into();
    let textarea_node: web_sys::Node = ime.textarea.element().clone().into();
    assert!(input_node.is_connected());
    assert!(textarea_node.is_connected());

    ime.set_caret_rect(&Rect::new(24.0, 40.0, 2.0, 18.0));
    let height = ime
        .input
        .element()
        .style()
        .get_property_value("height")
        .unwrap();
    assert_eq!(height, "18px");

    drop(ime);
    assert!(!input_node.is_connected(), "hidden input removed on drop");
    assert!(
        !textarea_node.is_connected(),
        "hidden textarea removed on drop"
    );
    canvas.remove();
}

/// Field identity travels onto the active control before focus, follows
/// `<input>` ↔ `<textarea>` switches while clearing the previous control, and
/// clears + hides both controls when editing ends.
#[wasm_bindgen_test]
fn field_identity_follows_active_control_and_clears_on_disable() {
    let canvas = canvas();
    canvas.set_attribute("tabindex", "-1").unwrap();
    let ime = WebIme::with_mode(&canvas, WebInputMode::Desktop).unwrap();

    // Both controls start hidden until a text field takes focus.
    assert_eq!(
        ime.input.element().get_attribute("aria-hidden").as_deref(),
        Some("true")
    );
    assert_eq!(
        ime.textarea
            .element()
            .get_attribute("aria-hidden")
            .as_deref(),
        Some("true")
    );

    let mut identity = ImeFieldIdentity::default();
    identity.label = Some("Display name".to_string());
    identity.placeholder = Some("Enter name".to_string());
    identity.required = true;
    ime.set_content_type(ImeContentType::new(ImeContentKind::Text));
    ime.set_field_identity(Some(&identity));
    ime.enable();

    let input_el = ime.input.element();
    assert_eq!(input_el.get_attribute("aria-hidden"), None);
    assert_eq!(
        input_el.get_attribute("aria-label").as_deref(),
        Some("Display name")
    );
    assert_eq!(
        input_el.get_attribute("placeholder").as_deref(),
        Some("Enter name")
    );
    assert_eq!(
        input_el.get_attribute("aria-required").as_deref(),
        Some("true")
    );

    // Switching to multiline carries the identity to <textarea> and clears <input>.
    ime.set_content_type(ImeContentType::new(ImeContentKind::Text).multiline());
    let textarea_el = ime.textarea.element();
    assert_eq!(input_el.get_attribute("aria-label"), None);
    assert_eq!(
        input_el.get_attribute("aria-hidden").as_deref(),
        Some("true")
    );
    assert_eq!(textarea_el.get_attribute("aria-hidden"), None);
    assert_eq!(
        textarea_el.get_attribute("aria-label").as_deref(),
        Some("Display name")
    );
    assert_eq!(
        textarea_el.get_attribute("aria-required").as_deref(),
        Some("true")
    );

    // Disabling strips identity and hides both controls again.
    ime.disable();
    assert_eq!(textarea_el.get_attribute("aria-label"), None);
    assert_eq!(
        textarea_el.get_attribute("aria-hidden").as_deref(),
        Some("true")
    );
    assert_eq!(
        input_el.get_attribute("aria-hidden").as_deref(),
        Some("true")
    );

    drop(ime);
    canvas.remove();
}
