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
