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
