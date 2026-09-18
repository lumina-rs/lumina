//! Pointer re-dispatch: keeps winit's pointer path alive while the
//! accessibility bridge's elements sit over the canvas.
//!
//! Winit's web backend listens for pointer and wheel events on the canvas
//! element and reads only the event's fields (`pointerId`, `pointerType`,
//! `button`, `offsetX/Y`, deltas, modifiers) — it does not check `isTrusted`
//! or provenance. Cloning an event that landed on an element over the canvas
//! and dispatching the clone on the canvas therefore feeds winit's normal
//! pipeline: presses, moves, releases and scrolls arrive exactly as if the
//! canvas had been hit. Winit positions a pointer from `offsetX/Y`, which a
//! browser derives from `clientX/Y` against the clone's target — except that
//! Chrome on Android divides the result by the device pixel ratio for an
//! untrusted event, so each clone carries its own `offsetX/Y`, computed
//! here from the client position and the canvas's rect.

use wasm_bindgen::JsValue;
use web_sys::HtmlCanvasElement;

/// Clones a pointer event and dispatches the clone on the canvas.
///
/// The clone does not bubble (winit listens on the canvas itself) and is
/// cancelable so winit's own `preventDefault` call is a harmless no-op —
/// synthetic events have no default action.
pub(crate) fn redispatch_pointer_to_canvas(
    event: &web_sys::PointerEvent,
    canvas: &HtmlCanvasElement,
) {
    let init = web_sys::PointerEventInit::new();
    init.set_pointer_id(event.pointer_id());
    init.set_pointer_type(&event.pointer_type());
    init.set_is_primary(event.is_primary());
    init.set_pressure(event.pressure());
    init.set_width(event.width());
    init.set_height(event.height());
    // `button` is -1 on a move with no button change, and winit reads a
    // pressed button from anything else — the dictionary's default of 0
    // would turn every move into a chorded left press.
    init.set_button(event.button());
    init.set_buttons(event.buttons());
    init.set_ctrl_key(event.ctrl_key());
    init.set_shift_key(event.shift_key());
    init.set_alt_key(event.alt_key());
    init.set_meta_key(event.meta_key());
    init.set_bubbles(false);
    init.set_cancelable(true);
    set_client_position(&init, event);

    let event_type = event.type_();
    // Winit reads a move through `getCoalescedEvents()`, which is empty on
    // an untrusted event, so the clone is its own coalesced event — one
    // sample, at the position the move reports.
    if event_type == "pointermove" {
        match web_sys::PointerEvent::new_with_event_init_dict(&event_type, &init) {
            Ok(sample) => {
                set_offset_position(&sample, event, canvas);
                let samples = js_sys::Array::of1(&sample);
                let _ = js_sys::Reflect::set(&init, &"coalescedEvents".into(), &samples);
            }
            Err(error) => {
                tracing::warn!(?error, "failed to synthesize pointer sample for winit");
            }
        }
    }

    match web_sys::PointerEvent::new_with_event_init_dict(&event_type, &init) {
        Ok(clone) => {
            set_offset_position(&clone, event, canvas);
            let _ = canvas.dispatch_event(&clone);
        }
        Err(error) => {
            tracing::warn!(?error, "failed to synthesize pointer event for winit");
        }
    }
}

/// Gives the clone its own `offsetX/Y`: the event's client position relative
/// to the canvas's padding box, as a trusted event on the canvas reports.
///
/// Own data properties shadow the prototype getters, which is what winit
/// reads. A move's coalesced sample gets the same treatment, since that is
/// where winit takes a move's position from.
fn set_offset_position(
    clone: &web_sys::PointerEvent,
    event: &web_sys::MouseEvent,
    canvas: &HtmlCanvasElement,
) {
    let rect = canvas.get_bounding_client_rect();
    for (name, origin) in [("clientX", rect.left()), ("clientY", rect.top())] {
        let Some(client) = js_sys::Reflect::get(event, &name.into())
            .ok()
            .and_then(|value| value.as_f64())
        else {
            continue;
        };
        let offset_name = if name == "clientX" {
            "offsetX"
        } else {
            "offsetY"
        };
        let descriptor = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&descriptor, &"value".into(), &(client - origin).into());
        let _ = js_sys::Object::define_property(clone, &offset_name.into(), &descriptor);
    }
}

/// Clones a wheel event and dispatches the clone on the canvas.
pub(crate) fn redispatch_wheel_to_canvas(event: &web_sys::WheelEvent, canvas: &HtmlCanvasElement) {
    let init = web_sys::WheelEventInit::new();
    init.set_delta_x(event.delta_x());
    init.set_delta_y(event.delta_y());
    init.set_delta_z(event.delta_z());
    init.set_delta_mode(event.delta_mode());
    init.set_ctrl_key(event.ctrl_key());
    init.set_shift_key(event.shift_key());
    init.set_alt_key(event.alt_key());
    init.set_meta_key(event.meta_key());
    init.set_bubbles(false);
    init.set_cancelable(true);
    set_client_position(&init, event);

    match web_sys::WheelEvent::new_with_event_init_dict(&event.type_(), &init) {
        Ok(clone) => {
            let _ = canvas.dispatch_event(&clone);
        }
        Err(error) => {
            tracing::warn!(?error, "failed to synthesize wheel event for winit");
        }
    }
}

/// Copies `clientX/Y` from the event to the init dictionary at full
/// precision.
///
/// web-sys binds `clientX`/`clientY` as integers from an older IDL, on the
/// event and in the dictionary; browsers carry doubles, and a touch on a
/// high-DPR screen lands on fractions of a CSS pixel, so both sides go
/// through the objects' own properties.
fn set_client_position(init: &JsValue, event: &web_sys::MouseEvent) {
    for name in ["clientX", "clientY"] {
        let key = JsValue::from(name);
        if let Ok(value) = js_sys::Reflect::get(event, &key) {
            let _ = js_sys::Reflect::set(init, &key, &value);
        }
    }
}
