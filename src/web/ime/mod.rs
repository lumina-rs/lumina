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
//!
//! # The soft keyboard and user activation
//!
//! A browser shows the soft keyboard for a scripted `focus()` only inside a
//! user activation. Lumina focuses a field on the press, and Chrome grants a
//! touch's activation at the release, so the `focus()` that
//! [`enable`](WebIme::enable) makes on the press takes DOM focus but summons
//! no keyboard. The driver notes that the keyboard is owed and
//! [`settle_focus`](WebIme::settle_focus), called after every dispatched
//! event, re-focuses the input the first time it runs inside an activation
//! — the release of the same tap.
//!
//! The same call keeps DOM focus on the input while text input is enabled.
//! Winit focuses the canvas on every `pointerdown`, which would blur the
//! input and close the keyboard on any tap while Lumina still has the field
//! focused; restoring focus synchronously, inside the same dispatch, means
//! the browser never sees the input lose it.

mod keys;

pub(crate) use keys::{is_clipboard_combo, redispatch_to_canvas};

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::Closure;
use web_time::Instant;

use crate::api::events::{KeyEvent, Modifiers};
use crate::api::ime::{ImeAction, ImeContentKind, ImeContentType, ImeEvent, ImeSurroundingText};
use crate::api::ime_driver::{
    TextEditOp, TextInputEvent, byte_to_utf16_index, diff_replacement, forwarded_key_from_web_name,
};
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
    /// Whether the input was focused outside a user activation, so the soft
    /// keyboard has yet to be summoned.
    keyboard_owed: bool,
    /// True between `compositionstart` and `compositionend`.
    composing: bool,
    /// When the last composition ended (Safari post-composition key quirk).
    composition_ended_at: Option<Instant>,
    /// Last caret rect applied, to skip redundant DOM style writes.
    caret_rect: Option<Rect>,
    /// Last content type applied, to skip redundant attribute writes.
    content_type: Option<ImeContentType>,
    /// The surrounding-text window currently mirrored into the input's
    /// value; the baseline that unprevented browser edits are diffed against.
    mirror: Option<MirrorState>,
    /// Text-delivery mode, fixed at construction.
    mode: WebInputMode,
}

/// The surrounding-text window last written to (or reconciled from) the
/// hidden input's value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MirrorState {
    /// Byte offset of the window within the full field text.
    offset: usize,
    /// The window text (must equal the input's value outside composition).
    text: String,
    /// Selection in full-field byte offsets, as last synced.
    selection: (usize, usize),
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
            keyboard_owed: false,
            composing: false,
            composition_ended_at: None,
            caret_rect: None,
            content_type: None,
            mirror: None,
            mode,
        }));

        let mut listeners = Vec::new();
        attach_composition_listeners(&input, &state, &mut listeners)?;
        attach_keyboard_listeners(&input, canvas, &state, &mut listeners)?;
        attach_before_input_listener(&input, &state, &mut listeners)?;
        if mode == WebInputMode::Mobile {
            attach_mirror_diff_listener(&input, &state, &mut listeners)?;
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
    /// Called synchronously inside the dispatch of the event that focused
    /// the field, which the renderer guarantees by applying IME state per
    /// dispatched event, not per frame. Whether that dispatch is inside a
    /// user activation decides whether the soft keyboard appears now or is
    /// owed to [`settle_keyboard`](Self::settle_keyboard).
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
        self.state.borrow_mut().keyboard_owed = !user_activation_is_active();
    }

    /// Keeps DOM focus on the input while text input is enabled, and
    /// summons the soft keyboard owed since [`enable`](Self::enable) once a
    /// call is inside a user activation.
    ///
    /// Focus taken by the canvas (winit focuses it on every `pointerdown`)
    /// is taken back. Re-focusing the input is what asks the browser for the
    /// keyboard; a `focus()` on the element that already has focus is a
    /// no-op, so an owed keyboard is paid with a blur first. Nothing else
    /// observes the blur: the driver's listeners hear composition, keys and
    /// edits, not focus.
    pub fn settle_focus(&self) {
        if !self.state.borrow().enabled {
            return;
        }
        let active = user_activation_is_active();
        let document = self.input.owner_document();
        let holds_focus = document
            .and_then(|document| document.active_element())
            .is_some_and(|element| element == *self.input.as_ref());
        let mut state = self.state.borrow_mut();
        if !holds_focus {
            let _ = self.input.focus();
            state.keyboard_owed = state.keyboard_owed || !active;
            if active {
                state.keyboard_owed = false;
            }
            return;
        }
        if state.keyboard_owed && active {
            state.keyboard_owed = false;
            let _ = self.input.blur();
            let _ = self.input.focus();
        }
    }

    /// Owes the soft keyboard again for the current text input, as when the
    /// focused field is pressed after the keyboard was dismissed by its own
    /// key; [`settle_focus`](Self::settle_focus) pays it inside the next
    /// user activation — the release of that press.
    pub fn summon_keyboard(&self) {
        let mut state = self.state.borrow_mut();
        if state.enabled {
            state.keyboard_owed = true;
        }
    }

    /// Whether the soft keyboard is still owed for the current text input.
    pub fn owes_keyboard(&self) -> bool {
        self.state.borrow().keyboard_owed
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
            state.keyboard_owed = false;
            state.push(TextInputEvent::Ime(ImeEvent::Disabled));
        }
        self.state.borrow_mut().mirror = None;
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

    /// Applies the focused field's content type to the hidden input.
    ///
    /// Maps [`ImeContentType`] to `type=`/`inputmode=`/`enterkeyhint=` and
    /// the assistive-typing attributes for the driver's mode. Redundant
    /// applications are skipped; browsers (iOS especially) may only honor
    /// attribute changes on the next focus, which is why the renderer
    /// applies content type before the enable edge.
    pub fn set_content_type(&self, content: ImeContentType) {
        {
            let mut state = self.state.borrow_mut();
            if state.content_type == Some(content) {
                return;
            }
            state.content_type = Some(content);
            // A different field is being configured; its text arrives with
            // the next surrounding-text sync.
            state.mirror = None;
        }
        apply_content_attributes(&self.input, self.mode(), content);
    }

    /// Mirrors the focused field's text and selection into the hidden input.
    ///
    /// This gives the browser's assistive typing real context: autocorrect
    /// can see (and rewrite) committed words, autocapitalize can see
    /// sentence position. Browser edits to the mirror come back through
    /// [`ImeEvent::ReplaceRange`] via value diffing.
    ///
    /// Skipped mid-composition — the window would contain the preedit, and
    /// rewriting the input's value would abort the composition.
    pub fn sync_surrounding_text(&self, surrounding: &ImeSurroundingText) {
        {
            let mut state = self.state.borrow_mut();
            if state.composing {
                return;
            }
            let mirror = MirrorState {
                offset: surrounding.offset,
                text: surrounding.text.clone(),
                selection: surrounding.selection,
            };
            if state.mirror.as_ref() == Some(&mirror) {
                return;
            }
            state.mirror = Some(mirror);
        }

        if self.input.value() != surrounding.text {
            self.input.set_value(&surrounding.text);
        }
        // setSelectionRange speaks UTF-16 code units, window-relative.
        let rel_start = surrounding.selection.0.saturating_sub(surrounding.offset);
        let rel_end = surrounding.selection.1.saturating_sub(surrounding.offset);
        let start = byte_to_utf16_index(&surrounding.text, rel_start) as u32;
        let end = byte_to_utf16_index(&surrounding.text, rel_end) as u32;
        let _ = self.input.set_selection_range(start, end);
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
        let mut x = canvas_rect.left() + f64::from(rect.x);
        let mut y = canvas_rect.top() + f64::from(rect.y);
        let height = f64::from(rect.height.max(1.0));

        // Keep the input inside the visual viewport: browsers scroll the
        // focused element into view when the keyboard opens, and an input
        // parked under the keyboard would make them scroll the page away
        // from the caret instead of toward it.
        if let Some(viewport) = web_sys::window().and_then(|w| w.visual_viewport()) {
            let (vx, vy) = (viewport.offset_left(), viewport.offset_top());
            x = x.clamp(vx, (vx + viewport.width() - 1.0).max(vx));
            y = y.clamp(vy, (vy + viewport.height() - height).max(vy));
        }

        let style = self.input.style();
        let _ = style.set_property("left", &format!("{x}px"));
        let _ = style.set_property("top", &format!("{y}px"));
        let _ = style.set_property("height", &format!("{height}px"));
    }
}

impl Drop for WebIme {
    fn drop(&mut self) {
        self.input.remove();
    }
}

/// Decides the text-delivery mode from the environment.
fn detect_mode(window: &web_sys::Window) -> WebInputMode {
    if types_on_soft_keyboard(window) {
        WebInputMode::Mobile
    } else {
        WebInputMode::Desktop
    }
}

/// Whether typing happens on a soft keyboard: a coarse primary pointer *and*
/// touch support. A touchscreen laptop keeps its fine primary pointer and
/// counts as a hardware keyboard.
pub(crate) fn types_on_soft_keyboard(window: &web_sys::Window) -> bool {
    let coarse = window
        .match_media("(pointer: coarse)")
        .ok()
        .flatten()
        .map(|m| m.matches())
        .unwrap_or(false);
    coarse && window.navigator().max_touch_points() > 0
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
        input
            .set_attribute(name, value)
            .map_err(WebImeError::from)?;
    }
    Ok(())
}

/// Applies content-type-specific attributes to the hidden input.
///
/// `type=` stays `"text"` for everything except passwords — keyboard
/// selection comes from `inputmode=`, because non-text `type`s (email,
/// number) disable the selection APIs the mirror needs. Assistive typing is
/// only ever enabled in mobile mode, and only for free-form text; machine
/// formats (email, URIs, numbers) and passwords must not be "corrected".
fn apply_content_attributes(
    input: &web_sys::HtmlInputElement,
    mode: WebInputMode,
    content: ImeContentType,
) {
    let is_password = content.kind == ImeContentKind::Password;
    let (input_type, inputmode) = match content.kind {
        ImeContentKind::Text => ("text", "text"),
        ImeContentKind::Password => ("password", "text"),
        ImeContentKind::Number => ("text", "decimal"),
        ImeContentKind::Phone => ("text", "tel"),
        ImeContentKind::Email => ("text", "email"),
        ImeContentKind::Uri => ("text", "url"),
    };

    let assistive = mode == WebInputMode::Mobile && content.kind == ImeContentKind::Text;
    let (autocorrect, autocapitalize, spellcheck) = if assistive {
        ("on", "sentences", "true")
    } else {
        ("off", "off", "false")
    };

    // "new-password" suppresses password-manager autofill popups, which
    // have no sensible anchor on an invisible input.
    let autocomplete = if is_password { "new-password" } else { "off" };

    let enterkeyhint = match content.action {
        ImeAction::None => {
            if content.multiline {
                "enter"
            } else {
                ""
            }
        }
        ImeAction::Done => "done",
        ImeAction::Go => "go",
        ImeAction::Next => "next",
        ImeAction::Previous => "previous",
        ImeAction::Search => "search",
        ImeAction::Send => "send",
    };

    input.set_type(input_type);
    for (name, value) in [
        ("inputmode", inputmode),
        ("autocorrect", autocorrect),
        ("autocapitalize", autocapitalize),
        ("spellcheck", spellcheck),
        ("autocomplete", autocomplete),
    ] {
        let _ = input.set_attribute(name, value);
    }
    if enterkeyhint.is_empty() {
        let _ = input.remove_attribute("enterkeyhint");
    } else {
        let _ = input.set_attribute("enterkeyhint", enterkeyhint);
    }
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
                .push(TextInputEvent::Ime(ImeEvent::Preedit {
                    text,
                    cursor: None,
                }));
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
            let mode = state.borrow().mode;
            match mode {
                WebInputMode::Desktop => {
                    // Desktop keeps the input empty: committed text lives in
                    // the widget, and plain keys never reach the input's
                    // value at all (their keydowns are prevented and
                    // re-dispatched to winit).
                    input.set_value("");
                }
                WebInputMode::Mobile => {
                    // The browser just wrote the composed text into the
                    // value. Rebase the diff baseline on it so a follow-up
                    // edit isn't misread; the widget-truth resync arrives
                    // with the next platform output.
                    let mut state = state.borrow_mut();
                    if let Some(mirror) = &mut state.mirror {
                        mirror.text = input.value();
                    }
                }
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

/// Wires the `input` event (mobile mode): reconciles unprevented browser
/// edits against the mirror.
///
/// Most operations are prevented in `beforeinput` and never reach here. What
/// does arrive is the browser rewriting text on its own authority —
/// autocorrect and spelling replacements (`insertReplacementText`), which
/// aren't reliably cancelable and carry no target ranges on `<input>`
/// elements. The edit is recovered by diffing the value against the mirror
/// and forwarded as [`ImeEvent::ReplaceRange`] in full-field byte offsets.
fn attach_mirror_diff_listener(
    input: &web_sys::HtmlInputElement,
    state: &Rc<RefCell<SharedState>>,
    listeners: &mut Vec<Closure<dyn FnMut(web_sys::Event)>>,
) -> WebImeResult<()> {
    let state = Rc::clone(state);
    let input = input.clone();
    add_listener(&input.clone(), "input", listeners, move |event| {
        let Some(input_event) = event.dyn_ref::<web_sys::InputEvent>() else {
            return;
        };
        // Composition edits are owned by the composition listeners; the
        // mirror rebases on compositionend.
        if input_event.is_composing() || input_event.input_type().contains("omposition") {
            return;
        }
        let new_value = input.value();
        let mut state = state.borrow_mut();
        let Some(mirror) = &mut state.mirror else {
            // No baseline synced yet — nothing to diff against. The next
            // surrounding-text sync re-establishes the value.
            return;
        };
        let Some((range, text)) = diff_replacement(&mirror.text, &new_value) else {
            return;
        };
        let range = (mirror.offset + range.0, mirror.offset + range.1);
        mirror.text = new_value;
        state.push(TextInputEvent::Ime(ImeEvent::ReplaceRange { range, text }));
    })?;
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
    if keys::is_clipboard_combo(key_event) {
        // Let the browser copy/cut/paste against the mirrored selection
        // (see `is_clipboard_combo`); cut/paste edits return via
        // `beforeinput`. Still re-dispatched so application-level shortcut
        // observers see the chord — widget clipboard actions are native-only
        // and no-op on wasm, so nothing double-handles the clipboard.
        keys::redispatch_to_canvas(key_event, canvas);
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

/// Wires `beforeinput`: the browser's edit stream.
///
/// Mapped operations are prevented (the widget is the source of truth, not
/// the hidden input's value) and translated through
/// [`TextEditOp`]. Composition input types are left to the composition
/// listeners; unmapped types are ignored.
///
/// On mobile this carries the soft keyboard's entire text stream. On
/// desktop, keys flow through winit instead, so only the clipboard edits
/// whose keydowns deliberately kept their browser default are consumed
/// here: paste's insertion and cut's deletion (the clipboard write itself
/// happened during the browser's `cut`/`copy` action).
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
        if state.borrow().mode == WebInputMode::Desktop
            && !matches!(input_type.as_str(), "insertFromPaste" | "deleteByCut")
        {
            return;
        }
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

/// Whether the browser is inside a user activation, as `navigator.userActivation`
/// reports it. A browser without the API is taken to be inside one, which
/// keeps the keyboard summoned on the press as before.
fn user_activation_is_active() -> bool {
    let Some(navigator) = web_sys::window().map(|window| window.navigator()) else {
        return true;
    };
    js_sys::Reflect::get(&navigator, &"userActivation".into())
        .ok()
        .filter(|activation| !activation.is_undefined())
        .and_then(|activation| js_sys::Reflect::get(&activation, &"isActive".into()).ok())
        .and_then(|active| active.as_bool())
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
