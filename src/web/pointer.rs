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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn mounted_canvas(left: i32, top: i32) -> HtmlCanvasElement {
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas: HtmlCanvasElement = document
            .create_element("canvas")
            .unwrap()
            .dyn_into()
            .unwrap();
        let style = canvas.style();
        style.set_property("position", "fixed").unwrap();
        style.set_property("left", &format!("{left}px")).unwrap();
        style.set_property("top", &format!("{top}px")).unwrap();
        style.set_property("width", "200px").unwrap();
        style.set_property("height", "120px").unwrap();
        document.body().unwrap().append_child(&canvas).unwrap();
        canvas
    }

    #[wasm_bindgen_test]
    fn redispatch_pointer_preserves_fields_computes_offset_and_coalesces_moves() {
        let canvas = mounted_canvas(40, 30);
        let received = Rc::new(RefCell::new(Vec::<web_sys::PointerEvent>::new()));
        let captured = Rc::clone(&received);
        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            if let Ok(pe) = ev.dyn_into::<web_sys::PointerEvent>() {
                captured.borrow_mut().push(pe);
            }
        });
        for ty in ["pointermove", "pointerdown"] {
            canvas
                .add_event_listener_with_callback(ty, listener.as_ref().unchecked_ref())
                .unwrap();
        }

        // 1. pointermove: button == -1 preserved, offsetX/Y relative to canvas rect, 1 coalesced sample.
        let move_init = web_sys::PointerEventInit::new();
        move_init.set_pointer_id(7);
        move_init.set_pointer_type("touch");
        move_init.set_is_primary(true);
        move_init.set_pressure(0.75);
        move_init.set_button(-1);
        move_init.set_buttons(1);
        move_init.set_shift_key(true);
        move_init.set_ctrl_key(true);
        js_sys::Reflect::set(&move_init, &"clientX".into(), &115.5_f64.into()).unwrap();
        js_sys::Reflect::set(&move_init, &"clientY".into(), &82.25_f64.into()).unwrap();
        let move_ev =
            web_sys::PointerEvent::new_with_event_init_dict("pointermove", &move_init).unwrap();

        redispatch_pointer_to_canvas(&move_ev, &canvas);

        // 2. pointerdown: button == 0 preserved, non-bubbling, cancelable, no coalesced sample.
        let down_init = web_sys::PointerEventInit::new();
        down_init.set_pointer_id(3);
        down_init.set_pointer_type("mouse");
        down_init.set_button(0);
        down_init.set_buttons(1);
        down_init.set_alt_key(true);
        js_sys::Reflect::set(&down_init, &"clientX".into(), &60.0_f64.into()).unwrap();
        js_sys::Reflect::set(&down_init, &"clientY".into(), &50.0_f64.into()).unwrap();
        let down_ev =
            web_sys::PointerEvent::new_with_event_init_dict("pointerdown", &down_init).unwrap();

        redispatch_pointer_to_canvas(&down_ev, &canvas);

        let events = received.borrow();
        assert_eq!(events.len(), 2);

        let m = &events[0];
        assert_eq!(m.type_(), "pointermove");
        assert_eq!(m.pointer_id(), 7);
        assert_eq!(m.pointer_type(), "touch");
        assert!(m.is_primary());
        assert!((m.pressure() - 0.75).abs() < 1e-4);
        assert_eq!(m.button(), -1);
        assert_eq!(m.buttons(), 1);
        assert!(m.shift_key() && m.ctrl_key() && !m.alt_key() && !m.meta_key());
        assert!(!m.bubbles());
        assert!(m.cancelable());
        let rect = canvas.get_bounding_client_rect();
        let ox = js_sys::Reflect::get(m, &"offsetX".into())
            .unwrap()
            .as_f64()
            .unwrap();
        let oy = js_sys::Reflect::get(m, &"offsetY".into())
            .unwrap()
            .as_f64()
            .unwrap();
        assert!((ox - (115.5 - rect.left())).abs() < 1e-3);
        assert!((oy - (82.25 - rect.top())).abs() < 1e-3);

        let coalesced = m.get_coalesced_events();
        assert_eq!(coalesced.length(), 1);
        let sample: web_sys::PointerEvent = coalesced.get(0).dyn_into().unwrap();
        let sample_ox = js_sys::Reflect::get(&sample, &"offsetX".into())
            .unwrap()
            .as_f64()
            .unwrap();
        assert!((sample_ox - ox).abs() < 1e-3);

        let d = &events[1];
        assert_eq!(d.type_(), "pointerdown");
        assert_eq!(d.pointer_id(), 3);
        assert_eq!(d.pointer_type(), "mouse");
        assert_eq!(d.button(), 0);
        assert!(d.alt_key());
        assert!(!d.bubbles());
        assert!(d.cancelable());
        assert_eq!(d.get_coalesced_events().length(), 0);

        canvas.remove();
    }

    #[wasm_bindgen_test]
    fn redispatch_wheel_preserves_deltas_mode_and_modifiers() {
        let canvas = mounted_canvas(0, 0);
        let received = Rc::new(RefCell::new(None::<web_sys::WheelEvent>));
        let captured = Rc::clone(&received);
        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            if let Ok(we) = ev.dyn_into::<web_sys::WheelEvent>() {
                *captured.borrow_mut() = Some(we);
            }
        });
        canvas
            .add_event_listener_with_callback("wheel", listener.as_ref().unchecked_ref())
            .unwrap();

        let init = web_sys::WheelEventInit::new();
        init.set_delta_x(-12.5);
        init.set_delta_y(48.0);
        init.set_delta_z(1.0);
        init.set_delta_mode(1);
        init.set_meta_key(true);
        init.set_shift_key(true);
        js_sys::Reflect::set(&init, &"clientX".into(), &75.0_f64.into()).unwrap();
        js_sys::Reflect::set(&init, &"clientY".into(), &25.0_f64.into()).unwrap();
        let wheel = web_sys::WheelEvent::new_with_event_init_dict("wheel", &init).unwrap();

        redispatch_wheel_to_canvas(&wheel, &canvas);

        let clone = received.borrow().clone().expect("wheel clone dispatched");
        assert_eq!(clone.delta_x(), -12.5);
        assert_eq!(clone.delta_y(), 48.0);
        assert_eq!(clone.delta_z(), 1.0);
        assert_eq!(clone.delta_mode(), 1);
        assert!(clone.meta_key() && clone.shift_key() && !clone.ctrl_key() && !clone.alt_key());
        assert!(!clone.bubbles());
        assert!(clone.cancelable());

        canvas.remove();
    }
}
