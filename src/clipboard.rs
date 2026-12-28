//! Cross-platform clipboard helpers.
//!
//! Provides [`write_text`] across every target so callers do not need per-target
//! `#[cfg]` boilerplate:
//! - On desktop builds with the `clipboard` feature enabled, writes
//!   synchronously through the system clipboard and invokes `on_result`
//!   immediately.
//! - On iOS, writes synchronously through `UIPasteboard::generalPasteboard()`
//!   and invokes `on_result` immediately.
//! - On Android, writes synchronously through `ClipboardManager`
//!   (`ClipData.newPlainText`) and invokes `on_result` immediately.
//! - On `wasm32`, spawns the browser's async `navigator.clipboard.writeText`
//!   promise and invokes `on_result` when it settles.
//! - On targets without clipboard support (such as desktop builds with
//!   `--no-default-features`), invokes `on_result` with a descriptive error.

pub use crate::api::RichClipboardPayload;

#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "clipboard"
))]
pub use crate::platform::{Clipboard, ClipboardError, ClipboardImage};

#[cfg(target_arch = "wasm32")]
pub use crate::web::{WebClipboard, WebClipboardError, WebClipboardResult};

/// Writes `text` to the system clipboard and delivers the outcome to `on_result`.
///
/// On desktop (with the `clipboard` feature), `on_result` runs synchronously
/// before this function returns. On `wasm32`, `on_result` runs asynchronously
/// once the browser's `Clipboard.writeText` promise resolves or rejects (must
/// be triggered from a user gesture).
pub fn write_text(text: impl Into<String>, on_result: impl FnOnce(Result<(), String>) + 'static) {
    let text = text.into();

    #[cfg(all(
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
        feature = "clipboard"
    ))]
    {
        let result = Clipboard::new()
            .and_then(|mut cb| cb.set_text(&text))
            .map_err(|e| e.to_string());
        on_result(result);
    }

    #[cfg(target_os = "ios")]
    {
        let result = if crate::platform::ios::clipboard_set_text(&text) {
            Ok(())
        } else {
            Err("failed to write to iOS pasteboard".to_string())
        };
        on_result(result);
    }

    #[cfg(target_os = "android")]
    {
        let result = if crate::platform::android::clipboard_set_text(&text) {
            Ok(())
        } else {
            Err("failed to write to Android clipboard".to_string())
        };
        on_result(result);
    }

    #[cfg(target_arch = "wasm32")]
    {
        wasm_bindgen_futures::spawn_local(async move {
            let result = match WebClipboard::new() {
                Ok(cb) => cb.set_text(&text).await.map_err(|e| e.to_string()),
                Err(e) => Err(WebClipboardError::from(e).to_string()),
            };
            on_result(result);
        });
    }

    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "ios",
        target_os = "android",
        all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "clipboard"
        )
    )))]
    {
        let _ = text;
        on_result(Err(
            "clipboard support is not enabled on this target".to_string()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_text_invokes_callback_without_panicking() {
        use std::cell::Cell;
        use std::rc::Rc;

        let called = Rc::new(Cell::new(false));
        let called_clone = Rc::clone(&called);
        write_text("lumina-clipboard-probe", move |_res| {
            called_clone.set(true);
        });
        assert!(
            called.get(),
            "desktop/fallback write_text must invoke on_result synchronously"
        );
    }
}
