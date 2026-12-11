//! Keyboard re-dispatch: keeps winit's key path alive while the hidden
//! input holds focus.
//!
//! Winit's web backend listens for `keydown`/`keyup` on the canvas element
//! and reads only the event's fields (`code`, `key`, `location`, `repeat`,
//! modifiers) — it does not check `isTrusted` or event provenance. Cloning a
//! keyboard event and dispatching the clone on the canvas therefore feeds
//! winit's normal pipeline: `KeyboardInput` window events, character text,
//! and application shortcuts all behave exactly as if the canvas were
//! focused.

use web_time::Instant;

/// `KeyboardEvent.keyCode` value browsers use for keys consumed by an IME.
const IME_PROCESS_KEY_CODE: u32 = 229;

/// Returns whether this key event belongs to IME composition and must be
/// left to the browser.
///
/// During composition every keystroke arrives as `keyCode 229` / key
/// `"Process"` with `isComposing` set; re-dispatching those would deliver
/// garbage keys to the application while the IME is working.
pub(super) fn is_composition_key(event: &web_sys::KeyboardEvent) -> bool {
    event.is_composing() || event.key_code() == IME_PROCESS_KEY_CODE || event.key() == "Process"
}

/// Returns whether this event is Safari's post-composition phantom.
///
/// Safari fires the Enter/Escape keydown that confirmed or cancelled a
/// composition *after* `compositionend` with `isComposing == false`. Only
/// timing distinguishes it from a fresh keypress: swallow Enter/Escape
/// keydowns that arrive within `window` of the composition ending.
pub(super) fn swallow_post_composition_key(
    event: &web_sys::KeyboardEvent,
    composition_ended_at: Option<Instant>,
    window: std::time::Duration,
) -> bool {
    if event.type_() != "keydown" {
        return false;
    }
    let key = event.key();
    if key != "Enter" && key != "Escape" {
        return false;
    }
    composition_ended_at.is_some_and(|ended| ended.elapsed() <= window)
}

/// Returns whether this is a clipboard chord (Cmd/Ctrl + C/X/V).
///
/// These must keep their browser default: the browser performs
/// copy/cut/paste against the hidden input's mirrored text and selection —
/// the only clipboard path on the web that needs no permission prompt.
/// The resulting edits (cut's deletion, paste's insertion) come back
/// through `beforeinput`.
pub(crate) fn is_clipboard_combo(event: &web_sys::KeyboardEvent) -> bool {
    if !(event.meta_key() || event.ctrl_key()) || event.alt_key() {
        return false;
    }
    matches!(event.key().as_str(), "c" | "C" | "x" | "X" | "v" | "V")
}

/// Clones a keyboard event and dispatches the clone on the canvas.
///
/// The clone does not bubble (winit listens on the canvas itself) and is
/// cancelable so winit's own `preventDefault` call is a harmless no-op —
/// synthetic events have no default action.
pub(crate) fn redispatch_to_canvas(
    event: &web_sys::KeyboardEvent,
    canvas: &web_sys::HtmlCanvasElement,
) {
    let init = web_sys::KeyboardEventInit::new();
    init.set_key(&event.key());
    init.set_code(&event.code());
    init.set_location(event.location());
    init.set_repeat(event.repeat());
    init.set_ctrl_key(event.ctrl_key());
    init.set_shift_key(event.shift_key());
    init.set_alt_key(event.alt_key());
    init.set_meta_key(event.meta_key());
    init.set_bubbles(false);
    init.set_cancelable(true);

    match web_sys::KeyboardEvent::new_with_keyboard_event_init_dict(&event.type_(), &init) {
        Ok(clone) => {
            let _ = canvas.dispatch_event(&clone);
        }
        Err(error) => {
            tracing::warn!(?error, "failed to synthesize keyboard event for winit");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn key_event(
        event_type: &str,
        key: &str,
        code: &str,
        configure: impl FnOnce(&web_sys::KeyboardEventInit),
    ) -> web_sys::KeyboardEvent {
        let init = web_sys::KeyboardEventInit::new();
        init.set_key(key);
        init.set_code(code);
        configure(&init);
        web_sys::KeyboardEvent::new_with_keyboard_event_init_dict(event_type, &init).unwrap()
    }

    #[wasm_bindgen_test]
    fn is_composition_key_detects_composing_process_and_keycode_229() {
        let plain = key_event("keydown", "a", "KeyA", |_| {});
        assert!(!is_composition_key(&plain));

        let composing = key_event("keydown", "a", "KeyA", |i| {
            i.set_is_composing(true);
        });
        assert!(is_composition_key(&composing));

        let process = key_event("keydown", "Process", "KeyA", |_| {});
        assert!(is_composition_key(&process));

        let kc229 = key_event("keydown", "Unidentified", "", |i| {
            i.set_key_code(IME_PROCESS_KEY_CODE);
        });
        assert!(is_composition_key(&kc229));
    }

    #[wasm_bindgen_test]
    fn swallow_post_composition_key_only_swallows_recent_enter_or_escape_keydown() {
        let window = Duration::from_secs(5);
        let now = Some(web_time::Instant::now());

        let enter_down = key_event("keydown", "Enter", "Enter", |_| {});
        let escape_down = key_event("keydown", "Escape", "Escape", |_| {});
        let enter_up = key_event("keyup", "Enter", "Enter", |_| {});
        let a_down = key_event("keydown", "a", "KeyA", |_| {});

        assert!(swallow_post_composition_key(&enter_down, now, window));
        assert!(swallow_post_composition_key(&escape_down, now, window));
        assert!(!swallow_post_composition_key(&enter_up, now, window));
        assert!(!swallow_post_composition_key(&a_down, now, window));
        assert!(!swallow_post_composition_key(&enter_down, None, window));
        assert!(!swallow_post_composition_key(
            &enter_down,
            now,
            Duration::ZERO
        ));
    }

    #[wasm_bindgen_test]
    fn is_clipboard_combo_matches_cmd_or_ctrl_cxv_without_alt() {
        for key in ["c", "C", "x", "X", "v", "V"] {
            let ctrl = key_event("keydown", key, "", |i| {
                i.set_ctrl_key(true);
            });
            let meta = key_event("keydown", key, "", |i| {
                i.set_meta_key(true);
            });
            let alt_ctrl = key_event("keydown", key, "", |i| {
                i.set_ctrl_key(true);
                i.set_alt_key(true);
            });
            let bare = key_event("keydown", key, "", |_| {});

            assert!(is_clipboard_combo(&ctrl), "Ctrl+{key} must match");
            assert!(is_clipboard_combo(&meta), "Meta+{key} must match");
            assert!(
                !is_clipboard_combo(&alt_ctrl),
                "Alt+Ctrl+{key} must not match"
            );
            assert!(!is_clipboard_combo(&bare), "plain {key} must not match");
        }

        let ctrl_a = key_event("keydown", "a", "KeyA", |i| {
            i.set_ctrl_key(true);
        });
        assert!(!is_clipboard_combo(&ctrl_a));
    }

    #[wasm_bindgen_test]
    fn redispatch_to_canvas_clones_all_fields_non_bubbling_cancelable() {
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas: web_sys::HtmlCanvasElement = document
            .create_element("canvas")
            .unwrap()
            .dyn_into()
            .unwrap();
        document.body().unwrap().append_child(&canvas).unwrap();

        let received = Rc::new(RefCell::new(None::<web_sys::KeyboardEvent>));
        let captured = Rc::clone(&received);
        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            if let Ok(ke) = ev.dyn_into::<web_sys::KeyboardEvent>() {
                *captured.borrow_mut() = Some(ke);
            }
        });
        canvas
            .add_event_listener_with_callback("keydown", listener.as_ref().unchecked_ref())
            .unwrap();

        let src = key_event("keydown", "ArrowRight", "ArrowRight", |i| {
            i.set_location(2);
            i.set_repeat(true);
            i.set_shift_key(true);
            i.set_meta_key(true);
        });
        redispatch_to_canvas(&src, &canvas);

        let clone = received
            .borrow()
            .clone()
            .expect("cloned keydown dispatched");
        assert_eq!(clone.type_(), "keydown");
        assert_eq!(clone.key(), "ArrowRight");
        assert_eq!(clone.code(), "ArrowRight");
        assert_eq!(clone.location(), 2);
        assert!(clone.repeat());
        assert!(clone.shift_key() && clone.meta_key() && !clone.ctrl_key() && !clone.alt_key());
        assert!(!clone.bubbles());
        assert!(clone.cancelable());

        canvas.remove();
    }
}
