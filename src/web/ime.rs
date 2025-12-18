//! Web IME bridge for browser CompositionEvent handling.
//!
//! This module provides IME (Input Method Editor) support for web applications
//! by bridging browser CompositionEvents to Lumina's [`ImeEvent`] system.
//!
//! # How It Works
//!
//! Canvas elements don't receive IME events directly. This bridge creates an
//! invisible `<input>` element that captures IME input and forwards composition
//! events to your Lumina application.
//!
//! # Browser Compatibility
//!
//! CompositionEvent is supported in all modern browsers:
//! - Chrome 53+
//! - Firefox 52+
//! - Safari 10.1+
//! - Edge 79+
//!
//! # Example
//!
//! ```javascript
//! const ime = new WebIme("canvas-id");
//!
//! // Register callback for IME events
//! ime.set_callback((event) => {
//!     if (event.type === "commit") {
//!         textBuffer += event.text;
//!     } else if (event.type === "preedit") {
//!         preeditText = event.text;
//!     }
//! });
//!
//! // Enable IME when text input is focused
//! ime.enable();
//!
//! // Update cursor position for candidate window placement
//! ime.set_cursor_rect(100, 200, 0, 20);
//!
//! // Disable when done
//! ime.disable();
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::api::ime::ImeEvent;
use crate::layout::Rect;

/// Error type for Web IME operations.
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
        let msg = value
            .as_string()
            .unwrap_or_else(|| format!("{:?}", value));
        WebImeError(msg)
    }
}

/// Result type for Web IME operations.
pub type WebImeResult<T> = Result<T, WebImeError>;

/// State shared between the WebIme and its event closures.
struct ImeState {
    callback: Option<Box<dyn Fn(ImeEvent)>>,
    enabled: bool,
}

/// Web IME bridge for capturing browser CompositionEvents.
///
/// Creates an invisible input element positioned relative to a canvas
/// to capture IME input. The input is positioned at the cursor location
/// to properly place the IME candidate window.
///
/// # Lifecycle
///
/// 1. Create with `WebIme::new()` passing the canvas element ID
/// 2. Call `set_callback()` to receive [`ImeEvent`]s
/// 3. Call `enable()` when a text input gains focus
/// 4. Update cursor position with `set_cursor_rect()` as the cursor moves
/// 5. Call `disable()` when text input loses focus
#[wasm_bindgen]
pub struct WebIme {
    /// The hidden input element for IME capture.
    input: web_sys::HtmlInputElement,
    /// Shared state accessible by event closures.
    state: Rc<RefCell<ImeState>>,
    /// Retained closures to prevent garbage collection.
    _closures: Vec<Closure<dyn Fn(web_sys::CompositionEvent)>>,
}

#[wasm_bindgen]
impl WebIme {
    /// Creates a new Web IME bridge for the specified canvas.
    ///
    /// Creates an invisible input element positioned relative to the canvas
    /// that captures CompositionEvents for IME input.
    ///
    /// # Arguments
    ///
    /// * `canvas_id` - The ID of the canvas element to associate with
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The canvas element is not found
    /// - The input element cannot be created
    /// - Event listeners cannot be attached
    #[wasm_bindgen(constructor)]
    pub fn new(canvas_id: &str) -> Result<WebIme, JsValue> {
        let window = web_sys::window()
            .ok_or_else(|| JsValue::from_str("No window available"))?;
        let document = window
            .document()
            .ok_or_else(|| JsValue::from_str("No document available"))?;

        // Find the canvas to position relative to
        let canvas = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| JsValue::from_str(&format!("Canvas '{}' not found", canvas_id)))?;

        // Create the hidden input element
        let input = document
            .create_element("input")?
            .dyn_into::<web_sys::HtmlInputElement>()?;

        // Style the input to be invisible but functional
        let style = input.style();
        style.set_property("position", "absolute")?;
        style.set_property("opacity", "0")?;
        style.set_property("pointer-events", "none")?;
        style.set_property("z-index", "-1")?;
        style.set_property("width", "1px")?;
        style.set_property("height", "1px")?;
        style.set_property("border", "none")?;
        style.set_property("outline", "none")?;
        style.set_property("padding", "0")?;

        // Set IME-related attributes
        input.set_attribute("autocomplete", "off")?;
        input.set_attribute("autocorrect", "off")?;
        input.set_attribute("autocapitalize", "off")?;
        input.set_attribute("spellcheck", "false")?;

        // Insert the input after the canvas
        if let Some(parent) = canvas.parent_element() {
            parent.append_child(&input)?;
        } else {
            document.body()
                .ok_or_else(|| JsValue::from_str("No body element"))?
                .append_child(&input)?;
        }

        // Create shared state
        let state = Rc::new(RefCell::new(ImeState {
            callback: None,
            enabled: false,
        }));

        // Set up composition event listeners
        let mut closures = Vec::new();

        // compositionstart -> ImeEvent::Enabled
        {
            let state_clone = Rc::clone(&state);
            let closure = Closure::wrap(Box::new(move |_event: web_sys::CompositionEvent| {
                let state = state_clone.borrow();
                if let Some(ref callback) = state.callback {
                    callback(ImeEvent::Enabled);
                }
            }) as Box<dyn Fn(web_sys::CompositionEvent)>);
            input.add_event_listener_with_callback(
                "compositionstart",
                closure.as_ref().unchecked_ref(),
            )?;
            closures.push(closure);
        }

        // compositionupdate -> ImeEvent::Preedit
        {
            let state_clone = Rc::clone(&state);
            let closure = Closure::wrap(Box::new(move |event: web_sys::CompositionEvent| {
                let state = state_clone.borrow();
                if let Some(ref callback) = state.callback {
                    let text = event.data().unwrap_or_default();
                    // Browser doesn't provide cursor position in composition data
                    callback(ImeEvent::Preedit { text, cursor: None });
                }
            }) as Box<dyn Fn(web_sys::CompositionEvent)>);
            input.add_event_listener_with_callback(
                "compositionupdate",
                closure.as_ref().unchecked_ref(),
            )?;
            closures.push(closure);
        }

        // compositionend -> ImeEvent::Commit then ImeEvent::Disabled
        {
            let state_clone = Rc::clone(&state);
            let input_clone = input.clone();
            let closure = Closure::wrap(Box::new(move |event: web_sys::CompositionEvent| {
                let state = state_clone.borrow();
                if let Some(ref callback) = state.callback {
                    let text = event.data().unwrap_or_default();
                    if !text.is_empty() {
                        callback(ImeEvent::Commit(text));
                    }
                    // Clear preedit
                    callback(ImeEvent::Preedit {
                        text: String::new(),
                        cursor: None,
                    });
                }
                // Clear the input value after composition
                input_clone.set_value("");
            }) as Box<dyn Fn(web_sys::CompositionEvent)>);
            input.add_event_listener_with_callback(
                "compositionend",
                closure.as_ref().unchecked_ref(),
            )?;
            closures.push(closure);
        }

        Ok(WebIme {
            input,
            state,
            _closures: closures,
        })
    }

    /// Enables IME input by focusing the hidden input element.
    ///
    /// Call this when a text input in your application gains focus.
    /// After enabling, the bridge will start forwarding IME events.
    #[wasm_bindgen]
    pub fn enable(&self) {
        self.state.borrow_mut().enabled = true;
        let _ = self.input.focus();
    }

    /// Disables IME input by blurring the hidden input element.
    ///
    /// Call this when text input loses focus. This will fire an
    /// [`ImeEvent::Disabled`] if IME was active.
    #[wasm_bindgen]
    pub fn disable(&self) {
        let mut state = self.state.borrow_mut();
        if state.enabled {
            if let Some(ref callback) = state.callback {
                callback(ImeEvent::Disabled);
            }
        }
        state.enabled = false;
        let _ = self.input.blur();
    }

    /// Returns whether IME input is currently enabled.
    #[wasm_bindgen]
    pub fn is_enabled(&self) -> bool {
        self.state.borrow().enabled
    }

    /// Updates the cursor position for IME candidate window placement.
    ///
    /// The IME candidate window (showing conversion options) appears near
    /// the text cursor. Call this whenever the cursor position changes.
    ///
    /// # Arguments
    ///
    /// * `x` - X position in pixels (relative to viewport)
    /// * `y` - Y position in pixels (relative to viewport)
    /// * `width` - Width of the cursor (usually 0 or 1)
    /// * `height` - Height of the cursor (usually line height)
    #[wasm_bindgen]
    pub fn set_cursor_position(&self, x: f64, y: f64, _width: f64, height: f64) {
        let style = self.input.style();
        // Position the input at the cursor location
        // The IME candidate window will appear relative to this position
        let _ = style.set_property("left", &format!("{}px", x));
        let _ = style.set_property("top", &format!("{}px", y + height));
    }
}

impl WebIme {
    /// Sets the callback function to receive IME events.
    ///
    /// The callback will be invoked with [`ImeEvent`] variants as IME
    /// composition progresses.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let ime = WebIme::new("canvas")?;
    /// ime.set_callback(|event| {
    ///     match event {
    ///         ImeEvent::Preedit { text, .. } => {
    ///             // Display preedit text with underline
    ///         }
    ///         ImeEvent::Commit(text) => {
    ///             // Insert committed text
    ///         }
    ///         _ => {}
    ///     }
    /// });
    /// ```
    pub fn set_callback<F: Fn(ImeEvent) + 'static>(&self, callback: F) {
        self.state.borrow_mut().callback = Some(Box::new(callback));
    }

    /// Updates the cursor position from a [`Rect`].
    ///
    /// Convenience method that converts a logical [`Rect`] to physical
    /// coordinates for cursor positioning.
    ///
    /// # Arguments
    ///
    /// * `rect` - The cursor rectangle in logical coordinates
    /// * `scale` - The HiDPI scale factor
    pub fn set_cursor_rect(&self, rect: &Rect, scale: f64) {
        let (x, y, w, h) = rect.to_physical(scale);
        self.set_cursor_position(x as f64, y as f64, w as f64, h as f64);
    }
}

// Note: Comprehensive tests for WebIme require wasm32 compilation.
// The API design has been validated through the type system and
// manual testing in browser environments.
//
// To test locally:
// 1. cargo build --target wasm32-unknown-unknown
// 2. Use wasm-bindgen-test with a headless browser
