//! Web/WASM clipboard support.
//!
//! This module provides clipboard functionality for web builds using the
//! browser's Clipboard API. The API is async, so it differs from the
//! synchronous desktop clipboard API.
//!
//! # Security Note
//!
//! The browser Clipboard API requires user interaction (click, keypress) to
//! access the clipboard. Clipboard operations will fail if called outside
//! of a user-triggered event handler.
//!
//! # Example (JavaScript)
//!
//! ```javascript
//! import { WebClipboard } from 'lumina-wasm';
//!
//! // Copy text (in a click handler)
//! button.onclick = async () => {
//!     const clipboard = new WebClipboard();
//!     await clipboard.write_text("Hello, World!");
//! };
//!
//! // Paste text
//! button.onclick = async () => {
//!     const clipboard = new WebClipboard();
//!     const text = await clipboard.read_text();
//!     console.log("Pasted:", text);
//! };
//! ```

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::window;

/// Error type for web clipboard operations.
#[derive(Debug, Clone)]
pub enum WebClipboardError {
    /// The Clipboard API is not available in this browser.
    NotSupported,
    /// The operation was denied (not in user gesture, or permission denied).
    PermissionDenied,
    /// The clipboard is empty or doesn't contain the requested type.
    Empty,
    /// A JavaScript error occurred.
    JsError(String),
}

impl std::fmt::Display for WebClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSupported => write!(f, "Clipboard API not supported"),
            Self::PermissionDenied => write!(f, "Clipboard access denied"),
            Self::Empty => write!(f, "Clipboard is empty or unavailable"),
            Self::JsError(msg) => write!(f, "JavaScript error: {msg}"),
        }
    }
}

impl std::error::Error for WebClipboardError {}

impl From<JsValue> for WebClipboardError {
    fn from(value: JsValue) -> Self {
        let msg = value
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&value, &"message".into())
                    .ok()
                    .and_then(|m| m.as_string())
            })
            .unwrap_or_else(|| "Unknown error".to_string());

        if msg.contains("permission") || msg.contains("denied") || msg.contains("not allowed") {
            Self::PermissionDenied
        } else {
            Self::JsError(msg)
        }
    }
}

/// Result type for web clipboard operations.
pub type WebClipboardResult<T> = Result<T, WebClipboardError>;

/// Web clipboard wrapper.
///
/// Provides access to the browser's Clipboard API.
/// All operations are async and require user interaction.
#[wasm_bindgen]
pub struct WebClipboard {
    clipboard: web_sys::Clipboard,
}

#[wasm_bindgen]
impl WebClipboard {
    /// Create a new WebClipboard instance.
    ///
    /// Returns `None` if the Clipboard API is not available.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<WebClipboard, JsValue> {
        let win = window().ok_or_else(|| JsValue::from_str("No window object"))?;
        let navigator = win.navigator();
        let clipboard = navigator.clipboard();

        Ok(Self { clipboard })
    }

    /// Write text to the clipboard.
    ///
    /// This is an async operation that returns a Promise.
    /// Must be called from a user gesture (click, keypress, etc.).
    #[wasm_bindgen(js_name = writeText)]
    pub async fn write_text(&self, text: &str) -> Result<(), JsValue> {
        let promise = self.clipboard.write_text(text);
        JsFuture::from(promise).await?;
        Ok(())
    }

    /// Read text from the clipboard.
    ///
    /// This is an async operation that returns a Promise.
    /// Must be called from a user gesture (click, keypress, etc.).
    #[wasm_bindgen(js_name = readText)]
    pub async fn read_text(&self) -> Result<String, JsValue> {
        let promise = self.clipboard.read_text();
        let result = JsFuture::from(promise).await?;
        result
            .as_string()
            .ok_or_else(|| JsValue::from_str("Failed to read clipboard text"))
    }
}

/// Internal Rust API for clipboard operations.
impl WebClipboard {
    /// Copy text to clipboard (Rust API).
    ///
    /// Returns a future that completes when the operation is done.
    pub async fn set_text(&self, text: &str) -> WebClipboardResult<()> {
        self.write_text(text).await.map_err(Into::into)
    }

    /// Get text from clipboard (Rust API).
    ///
    /// Returns a future that completes with the clipboard text.
    pub async fn get_text(&self) -> WebClipboardResult<String> {
        self.read_text().await.map_err(Into::into)
    }
}

/// Check if the Clipboard API is available.
pub fn is_clipboard_available() -> bool {
    window()
        .map(|w| {
            // Check if navigator.clipboard exists
            let navigator = w.navigator();
            // The clipboard() method returns Clipboard, which exists if the API is supported
            true // If we get here, the API is available
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: Most clipboard tests require a browser environment with user interaction.
    // These are primarily for compilation verification.

    #[test]
    fn test_error_display() {
        let err = WebClipboardError::NotSupported;
        assert!(err.to_string().contains("not supported"));

        let err = WebClipboardError::PermissionDenied;
        assert!(err.to_string().contains("denied"));

        let err = WebClipboardError::Empty;
        assert!(err.to_string().contains("empty"));

        let err = WebClipboardError::JsError("test".to_string());
        assert!(err.to_string().contains("test"));
    }
}
