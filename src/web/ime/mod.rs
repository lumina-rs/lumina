//! Web text-input driver: bridges browser input to Lumina's event system.
//!
//! Canvas elements cannot receive text input. This driver creates an invisible
//! `<input>` element next to the canvas that captures what the browser's own
//! text-input machinery produces — IME composition on desktop, the soft
//! keyboard's entire text stream on phones — and converts it into
//! [`ImeEvent`]s and [`KeyEvent`]s that flow through the normal dispatch path.
//!
//! The driver is owned by [`Renderer`](crate::backend::Renderer) on wasm and
//! driven from `dispatch_event`; applications never construct it directly.
//! Widgets keep consuming [`ImeEvent`] exactly as they do on native targets.
//!
//! # Typing model per platform
//!
//! - **Desktop browsers:** plain keys are delivered through winit (the driver
//!   re-dispatches keyboard events from the hidden input to the canvas, so
//!   winit's listeners see them even while the input holds focus), and only
//!   IME composition flows through the bridge. Assistive features
//!   (autocorrect, autocapitalize) stay off.
//! - **Mobile browsers:** soft keyboards deliver key events as the unusable
//!   `keyCode 229`, so *all* text flows through the hidden input via
//!   `beforeinput`/`input`/composition events, reconciled against a mirror of
//!   the focused field's text.
//!
//! The mode is decided once at construction ([`WebInputMode`]) from the
//! primary pointer's coarseness and touch support.

mod keys;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::Closure;
use web_time::Instant;

use crate::api::events::{KeyEvent, Modifiers};
use crate::api::ime::ImeEvent;
use crate::api::ime_driver::{TextEditOp, TextInputEvent, forwarded_key_from_web_name};
use crate::api::shortcuts::Key;
use crate::layout::Rect;

/// Error type for web IME driver operations.
#[derive(Debug, Clone)]
pub struct WebImeError(String);

impl std::fmt::Display for WebImeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WebIme error: {}", self.0)
    }
}

impl std::error::Error for WebImeError {}

impl From<JsValue> for WebImeError {
    fn from(value: JsValue) -> Self {
        let msg = value.as_string().unwrap_or_else(|| format!("{:?}", value));
        WebImeError(msg)
    }
}

/// Result type for web IME driver operations.
pub type WebImeResult<T> = Result<T, WebImeError>;

/// How the browser delivers text, decided once at driver construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebInputMode {
    /// Hardware keyboard: keys via winit, only composition via the bridge.
    Desktop,
    /// Soft keyboard: all text via the bridge (`beforeinput` + composition).
    Mobile,
}

/// Window after `compositionend` in which a stray Enter/Escape keydown is
/// swallowed instead of re-dispatched.
///
/// Safari fires the keydown that confirmed a composition *after*
/// `compositionend`, with `isComposing == false` — indistinguishable from a
/// fresh keypress except by timing. Re-dispatching it would insert a newline
/// the user never typed.
const COMPOSITION_END_KEY_SWALLOW: std::time::Duration = std::time::Duration::from_millis(100);

/// State shared between the driver and its DOM event closures.
struct SharedState {
    /// Events awaiting a `drain_events` call from the dispatch path.
    queue: VecDeque<TextInputEvent>,
    /// Wakes the event loop so queued events get drained promptly.
    redraw: Option<Box<dyn Fn()>>,
    /// Whether the driver currently holds focus for text input.
    enabled: bool,
    /// True between `compositionstart` and `compositionend`.
    composing: bool,
    /// When the last composition ended (Safari post-composition key quirk).
    composition_ended_at: Option<Instant>,
    /// Last caret rect applied, to skip redundant DOM style writes.
    caret_rect: Option<Rect>,
    /// Text-delivery mode, fixed at construction.
    mode: WebInputMode,
}

impl SharedState {
    fn push(&mut self, event: TextInputEvent) {
        self.queue.push_back(event);
        if let Some(redraw) = &self.redraw {
            redraw();
        }
    }
}

/// Web text-input driver. See the [module docs](self) for the design.
pub struct WebIme {
    /// The hidden input element that receives browser text input.
    input: web_sys::HtmlInputElement,
    /// The canvas winit renders to; keyboard events are re-dispatched here
    /// and caret rects are resolved against its bounding rect.
    canvas: web_sys::HtmlCanvasElement,
    /// State shared with the DOM event closures.
    state: Rc<RefCell<SharedState>>,
    /// Retained closures; dropping them detaches the listeners' backing code.
    _listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>,
}

impl WebIme {
    /// Creates the driver for the given canvas.
    ///
    /// Inserts an invisible `<input>` as a sibling of the canvas and attaches
    /// composition and keyboard listeners. The input only receives events
    /// while [`enable`](Self::enable) has focused it.
    ///
    /// # Errors
    ///
    /// Returns an error if the document is unavailable or the input element
    /// cannot be created and inserted.
    pub fn new(canvas: &web_sys::HtmlCanvasElement) -> WebImeResult<Self> {
        let window = web_sys::window().ok_or_else(|| WebImeError("no window".into()))?;
        let document = window
            .document()
            .ok_or_else(|| WebImeError("no document".into()))?;

        let mode = detect_mode(&window);
        tracing::info!(?mode, "web text-input driver initialized");

        let input = document
            .create_element("input")
            .map_err(WebImeError::from)?
            .dyn_into::<web_sys::HtmlInputElement>()
            .map_err(|_| WebImeError("created element is not an <input>".into()))?;

        style_input(&input)?;
        apply_mode_attributes(&input, mode)?;

        // Sibling of the canvas so it has a real layout box: browsers place
        // the IME candidate window at the focused input's caret, so the input
        // must be a rendered (if invisible) element we can move to the caret.
        if let Some(parent) = canvas.parent_element() {
            parent.append_child(&input).map_err(WebImeError::from)?;
        } else {
            document
                .body()
                .ok_or_else(|| WebImeError("no <body> element".into()))?
                .append_child(&input)
                .map_err(WebImeError::from)?;
        }

        let state = Rc::new(RefCell::new(SharedState {
            queue: VecDeque::new(),
            redraw: None,
            enabled: false,
            composing: false,
            composition_ended_at: None,
            caret_rect: None,
            mode,
        }));

        let mut listeners = Vec::new();
        attach_composition_listeners(&input, &state, &mut listeners)?;
        attach_keyboard_listeners(&input, canvas, &state, &mut listeners)?;
        if mode == WebInputMode::Mobile {
            attach_before_input_listener(&input, &state, &mut listeners)?;
        }

        Ok(WebIme {
            input,
            canvas: canvas.clone(),
            state,
            _listeners: listeners,
        })
    }

    /// Creates the driver by looking the canvas up by element id.
    ///
    /// # Errors
    ///
    /// Returns an error if no canvas with that id exists, or construction
    /// fails (see [`new`](Self::new)).
    pub fn from_canvas_id(canvas_id: &str) -> WebImeResult<Self> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or_else(|| WebImeError("no document".into()))?;
        let canvas = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| WebImeError(format!("canvas '{canvas_id}' not found")))?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .map_err(|_| WebImeError(format!("element '{canvas_id}' is not a canvas")))?;
        Self::new(&canvas)
    }

    /// Sets the hook that wakes the event loop when events are queued.
    ///
    /// The renderer installs `window.request_redraw()` here so composition
    /// events — which arrive outside winit's event stream — get drained on
    /// the next `dispatch_event`.
    pub fn set_redraw_hook<F: Fn() + 'static>(&self, hook: F) {
        self.state.borrow_mut().redraw = Some(Box::new(hook));
    }

    /// Returns the driver's text-delivery mode.
    pub fn mode(&self) -> WebInputMode {
        self.state.borrow().mode
    }

    /// Takes all queued events, oldest first.
    pub fn drain_events(&self) -> Vec<TextInputEvent> {
        self.state.borrow_mut().queue.drain(..).collect()
    }

    /// Begins text input: focuses the hidden input and queues
    /// [`ImeEvent::Enabled`].
    ///
    /// Must be called synchronously inside a user-gesture call stack
    /// (pointer-up dispatch) — iOS Safari only shows the keyboard when
    /// `focus()` runs inside one. The renderer guarantees this by applying
    /// IME state per dispatched event, not per frame.
    pub fn enable(&self) {
        {
            let mut state = self.state.borrow_mut();
            if state.enabled {
                return;
            }
            state.enabled = true;
            state.push(TextInputEvent::Ime(ImeEvent::Enabled));
        }
        let _ = self.input.focus();
    }

    /// Ends text input: queues [`ImeEvent::Disabled`], blurs the hidden
    /// input, and returns focus to the canvas so winit keeps receiving
    /// keyboard events.
    pub fn disable(&self) {
        {
            let mut state = self.state.borrow_mut();
            if !state.enabled {
                return;
            }
            state.enabled = false;
            state.composing = false;
            state.push(TextInputEvent::Ime(ImeEvent::Disabled));
        }
        self.input.set_value("");
        let _ = self.input.blur();
        // Winit's keyboard listeners live on the canvas; without DOM focus
        // there, plain typing would go dead after leaving a text field.
        let _ = self.canvas.focus();
    }

    /// Returns whether the driver currently holds focus for text input.
    pub fn is_enabled(&self) -> bool {
        self.state.borrow().enabled
    }

    /// Moves the hidden input to the caret so the browser places the IME
    /// candidate window (and its scroll-into-view target) at the text caret.
    ///
    /// `rect` is the caret rectangle in logical pixels relative to the canvas
    /// — CSS pixels are logical pixels, so no scale factor is applied here.
    pub fn set_caret_rect(&self, rect: &Rect) {
        {
            let mut state = self.state.borrow_mut();
            if state.caret_rect.as_ref() == Some(rect) {
                return;
            }
            state.caret_rect = Some(*rect);
        }
        let canvas_rect = self.canvas.get_bounding_client_rect();
        let x = canvas_rect.left() + f64::from(rect.x);
        let y = canvas_rect.top() + f64::from(rect.y);
        let style = self.input.style();
        let _ = style.set_property("left", &format!("{x}px"));
        let _ = style.set_property("top", &format!("{y}px"));
        let _ = style.set_property("height", &format!("{}px", rect.height.max(1.0)));
    }
}

impl Drop for WebIme {
    fn drop(&mut self) {
        self.input.remove();
    }
}

/// Decides the text-delivery mode from the environment.
///
/// Mobile means "typing happens on a soft keyboard": a coarse primary pointer
/// *and* touch support. A touchscreen laptop keeps its fine primary pointer
/// and stays in desktop mode.
fn detect_mode(window: &web_sys::Window) -> WebInputMode {
    let coarse = window
        .match_media("(pointer: coarse)")
        .ok()
        .flatten()
        .map(|m| m.matches())
        .unwrap_or(false);
    let touch = window.navigator().max_touch_points() > 0;
    if coarse && touch {
        WebInputMode::Mobile
    } else {
        WebInputMode::Desktop
    }
}

/// Styles the input to be invisible but focusable, with a real layout box.
fn style_input(input: &web_sys::HtmlInputElement) -> WebImeResult<()> {
    let style = input.style();
    for (prop, value) in [
        // Fixed positioning: the caret rect resolves against the canvas
        // bounding rect into viewport coordinates.
        ("position", "fixed"),
        ("left", "0px"),
        ("top", "0px"),
        ("width", "1px"),
        ("height", "1px"),
        ("opacity", "0"),
        ("pointer-events", "none"),
        ("border", "none"),
        ("outline", "none"),
        ("padding", "0"),
        ("margin", "0"),
        ("background", "transparent"),
        ("color", "transparent"),
        // iOS Safari zooms the page toward inputs with font-size < 16px.
        ("font-size", "16px"),
    ] {
        style.set_property(prop, value).map_err(WebImeError::from)?;
    }
    Ok(())
}

/// Applies the attribute set for the driver's mode.
///
/// Desktop bridges hardware-keyboard IME composition only, so assistive
/// features must not rewrite what the user types. Mobile relies on them;
/// content-type-specific attributes are applied per focused field.
fn apply_mode_attributes(
    input: &web_sys::HtmlInputElement,
    mode: WebInputMode,
) -> WebImeResult<()> {
    let attrs: &[(&str, &str)] = match mode {
        WebInputMode::Desktop => &[
            ("autocomplete", "off"),
            ("autocorrect", "off"),
            ("autocapitalize", "off"),
            ("spellcheck", "false"),
        ],
        WebInputMode::Mobile => &[
            ("autocomplete", "off"),
            ("autocorrect", "on"),
            ("autocapitalize", "sentences"),
            ("spellcheck", "true"),
        ],
    };
    for (name, value) in attrs {
        input.set_attribute(name, value).map_err(WebImeError::from)?;
    }
    Ok(())
}

/// Attaches a listener to `target`, retaining its closure in `listeners`.
fn add_listener(
    target: &web_sys::EventTarget,
    event_type: &str,
    listeners: &mut Vec<Closure<dyn FnMut(web_sys::Event)>>,
    handler: impl FnMut(web_sys::Event) + 'static,
) -> WebImeResult<()> {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
    target
        .add_event_listener_with_callback(event_type, closure.as_ref().unchecked_ref())
        .map_err(WebImeError::from)?;
    listeners.push(closure);
    Ok(())
}

/// Wires `compositionstart`/`compositionupdate`/`compositionend` into
/// [`ImeEvent`]s.
///
/// `Enabled`/`Disabled` deliberately do *not* originate here: composition
/// starting is not "IME became available" — that lifecycle is driven by
/// [`WebIme::enable`]/[`WebIme::disable`] from focus state, mirroring what
/// winit's platform backends do on native targets.
fn attach_composition_listeners(
    input: &web_sys::HtmlInputElement,
    state: &Rc<RefCell<SharedState>>,
    listeners: &mut Vec<Closure<dyn FnMut(web_sys::Event)>>,
) -> WebImeResult<()> {
    {
        let state = Rc::clone(state);
        add_listener(input, "compositionstart", listeners, move |_event| {
            state.borrow_mut().composing = true;
        })?;
    }

    {
        let state = Rc::clone(state);
        add_listener(input, "compositionupdate", listeners, move |event| {
            let text = event
                .dyn_ref::<web_sys::CompositionEvent>()
                .and_then(|e| e.data())
                .unwrap_or_default();
            // Browsers do not expose the caret position within the preedit;
            // None means "at the end".
            state
                .borrow_mut()
                .push(TextInputEvent::Ime(ImeEvent::Preedit { text, cursor: None }));
        })?;
    }

    {
        let state = Rc::clone(state);
        let input = input.clone();
        add_listener(&input.clone(), "compositionend", listeners, move |event| {
            let text = event
                .dyn_ref::<web_sys::CompositionEvent>()
                .and_then(|e| e.data())
                .unwrap_or_default();
            {
                let mut state = state.borrow_mut();
                state.composing = false;
                state.composition_ended_at = Some(Instant::now());
                if !text.is_empty() {
                    state.push(TextInputEvent::Ime(ImeEvent::Commit(text)));
                }
                // Clear any leftover preedit display.
                state.push(TextInputEvent::Ime(ImeEvent::Preedit {
                    text: String::new(),
                    cursor: None,
                }));
            }
            if state.borrow().mode == WebInputMode::Desktop {
                // Desktop keeps the input empty: committed text lives in the
                // widget, and plain keys never reach the input's value at all
                // (their keydowns are prevented and re-dispatched to winit).
                input.set_value("");
            }
        })?;
    }

    Ok(())
}

/// Wires keyboard handling on the hidden input.
///
/// While the input holds focus, winit's canvas listeners hear nothing. The
/// two modes recover differently:
///
/// - **Desktop:** every non-composition key event is cloned and re-dispatched
///   onto the canvas, where winit picks it up exactly like a native key press
///   (shortcuts, focus navigation, and character input all keep working).
///   Keys that are part of IME composition stay with the browser.
/// - **Mobile:** soft keyboards deliver text through `beforeinput`, but
///   navigation and editing keys either never produce a `beforeinput`
///   (arrows, Enter — an `<input>` has no line breaks) or only sometimes do
///   (Backspace on an empty field). Those are forwarded as [`KeyEvent`]s
///   directly; printable keys are left to `beforeinput` to avoid double
///   delivery.
fn attach_keyboard_listeners(
    input: &web_sys::HtmlInputElement,
    canvas: &web_sys::HtmlCanvasElement,
    state: &Rc<RefCell<SharedState>>,
    listeners: &mut Vec<Closure<dyn FnMut(web_sys::Event)>>,
) -> WebImeResult<()> {
    for event_type in ["keydown", "keyup"] {
        let state = Rc::clone(state);
        let canvas = canvas.clone();
        let input = input.clone();
        add_listener(&input.clone(), event_type, listeners, move |event| {
            let Some(key_event) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
                return;
            };
            let mode = state.borrow().mode;
            if keys::is_composition_key(key_event) {
                return;
            }
            match mode {
                WebInputMode::Desktop => {
                    handle_desktop_key(key_event, &state, &canvas);
                }
                WebInputMode::Mobile => {
                    handle_mobile_key(key_event, &state, &input);
                }
            }
        })?;
    }
    Ok(())
}

/// Desktop key handling: re-dispatch through winit (see [`keys`]).
fn handle_desktop_key(
    key_event: &web_sys::KeyboardEvent,
    state: &Rc<RefCell<SharedState>>,
    canvas: &web_sys::HtmlCanvasElement,
) {
    let ended_at = state.borrow().composition_ended_at;
    if keys::swallow_post_composition_key(key_event, ended_at, COMPOSITION_END_KEY_SWALLOW) {
        state.borrow_mut().composition_ended_at = None;
        key_event.prevent_default();
        return;
    }
    // Prevent the browser's default (text insertion into the hidden
    // input, Tab moving focus away) — winit's canvas handler would
    // have done the same for a directly-focused canvas.
    key_event.prevent_default();
    keys::redispatch_to_canvas(key_event, canvas);
}

/// Mobile key handling: forward the navigation/editing keys that
/// `beforeinput` doesn't carry.
///
/// Only keydown is forwarded — soft keyboards don't deliver reliable key-up
/// events, so the driver synthesizes a down/up pair per press. Backspace and
/// Delete are forwarded only when the hidden input is empty; with content
/// present the same press also fires `beforeinput deleteContent*`, which is
/// the single source of truth to avoid double deletion.
fn handle_mobile_key(
    key_event: &web_sys::KeyboardEvent,
    state: &Rc<RefCell<SharedState>>,
    input: &web_sys::HtmlInputElement,
) {
    if key_event.type_() != "keydown" {
        return;
    }
    let Some(key) = forwarded_key_from_web_name(&key_event.key()) else {
        return;
    };
    if matches!(key, Key::Backspace | Key::Delete) && !input.value().is_empty() {
        return;
    }
    // Keep the browser's defaults out of the hidden input: Enter must not
    // submit, Tab must not move DOM focus, arrows must not fight the
    // driver-managed selection.
    key_event.prevent_default();

    let modifiers = Modifiers {
        shift: key_event.shift_key(),
        ctrl: key_event.ctrl_key(),
        alt: key_event.alt_key(),
        meta: key_event.meta_key(),
    };
    let mut state = state.borrow_mut();
    state.push(TextInputEvent::Key(KeyEvent::down(key, modifiers)));
    state.push(TextInputEvent::Key(KeyEvent::up(key, modifiers)));
}

/// Wires `beforeinput` (mobile mode): the soft keyboard's edit stream.
///
/// Mapped operations are prevented (the widget is the source of truth, not
/// the hidden input's value) and translated through
/// [`TextEditOp`]. Composition input types are left to the composition
/// listeners; unmapped types are ignored.
fn attach_before_input_listener(
    input: &web_sys::HtmlInputElement,
    state: &Rc<RefCell<SharedState>>,
    listeners: &mut Vec<Closure<dyn FnMut(web_sys::Event)>>,
) -> WebImeResult<()> {
    let state = Rc::clone(state);
    add_listener(input, "beforeinput", listeners, move |event| {
        let Some(input_event) = event.dyn_ref::<web_sys::InputEvent>() else {
            return;
        };
        if input_event.is_composing() {
            return;
        }
        let input_type = input_event.input_type();
        let data = input_event.data();
        // Paste on iOS delivers its payload via dataTransfer, not data.
        let data = data.or_else(|| {
            input_event
                .data_transfer()
                .and_then(|dt| dt.get_data("text/plain").ok())
        });
        let Some(op) = TextEditOp::from_input_type(&input_type, data.as_deref()) else {
            return;
        };
        input_event.prevent_default();
        let mut state = state.borrow_mut();
        for event in op.into_events() {
            state.push(event);
        }
    })?;
    Ok(())
}
