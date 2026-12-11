//! Web cursor integration for WASM applications.
//!
//! This module provides helpers for applying cursor changes in web applications.
//! It uses the CSS cursor property to change the mouse cursor.
//!
//! # Example
//!
//! ```ignore
//! use lumina::web::cursor;
//!
//! // After rendering a frame:
//! let output = /* ... frame.present()? ... */;
//! cursor::apply(output.cursor);
//! ```

use wasm_bindgen::JsCast;

use crate::api::CursorStyle;

/// Applies the cursor to the document body.
///
/// This sets `document.body.style.cursor` to the appropriate CSS cursor value.
/// If `cursor` is `None`, the default cursor is used.
///
/// # Example
///
/// ```ignore
/// use lumina::api::CursorStyle;
/// use lumina::web::cursor;
///
/// cursor::apply(Some(CursorStyle::Pointer));  // Show hand cursor
/// cursor::apply(None);                         // Reset to default
/// ```
pub fn apply(cursor: Option<CursorStyle>) {
    let css_cursor = cursor.map(|c| c.to_css()).unwrap_or("default");
    set_body_cursor(css_cursor);
}

/// Applies all platform output effects for web.
///
/// Currently this only applies cursor changes.
///
/// # Example
///
/// ```ignore
/// let output = frame.present()?;
/// lumina::web::cursor::apply_output(&output);
/// ```
pub fn apply_output(output: &crate::api::PlatformOutput) {
    apply(output.cursor);
}

/// Sets the cursor style on the document body.
fn set_body_cursor(cursor: &str) {
    if let Some(window) = web_sys::window() {
        if let Some(document) = window.document() {
            if let Some(body) = document.body() {
                let style = body.style();
                let _ = style.set_property("cursor", cursor);
            }
        }
    }
}

/// Sets cursor on a specific HTML element by ID.
///
/// This is useful if you want to scope cursor changes to your canvas element
/// rather than the entire document body.
///
/// # Example
///
/// ```ignore
/// use lumina::api::CursorStyle;
/// use lumina::web::cursor;
///
/// // Set cursor on canvas element
/// cursor::apply_to_element("my-canvas", Some(CursorStyle::Pointer));
/// ```
pub fn apply_to_element(element_id: &str, cursor: Option<CursorStyle>) {
    let css_cursor = cursor.map(|c| c.to_css()).unwrap_or("default");

    if let Some(window) = web_sys::window() {
        if let Some(document) = window.document() {
            if let Some(element) = document.get_element_by_id(element_id) {
                if let Some(html_element) = element.dyn_ref::<web_sys::HtmlElement>() {
                    let style = html_element.style();
                    let _ = style.set_property("cursor", css_cursor);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn apply_sets_and_resets_body_cursor() {
        let body = web_sys::window()
            .unwrap()
            .document()
            .unwrap()
            .body()
            .unwrap();
        let prev = body.style().get_property_value("cursor").unwrap();

        apply(Some(CursorStyle::Pointer));
        assert_eq!(
            body.style().get_property_value("cursor").unwrap(),
            "pointer"
        );

        apply(Some(CursorStyle::Text));
        assert_eq!(body.style().get_property_value("cursor").unwrap(), "text");

        apply(None);
        assert_eq!(
            body.style().get_property_value("cursor").unwrap(),
            "default"
        );

        let output = crate::api::PlatformOutput {
            cursor: Some(CursorStyle::Grab),
            ..Default::default()
        };
        apply_output(&output);
        assert_eq!(body.style().get_property_value("cursor").unwrap(), "grab");

        let _ = body.style().set_property("cursor", &prev);
    }

    #[wasm_bindgen_test]
    fn apply_to_element_targets_id_and_ignores_missing_element() {
        let document = web_sys::window().unwrap().document().unwrap();
        let el: web_sys::HtmlElement = document.create_element("div").unwrap().dyn_into().unwrap();
        el.set_id("lumina-cursor-test-target");
        document.body().unwrap().append_child(&el).unwrap();

        apply_to_element("lumina-cursor-test-target", Some(CursorStyle::Crosshair));
        assert_eq!(
            el.style().get_property_value("cursor").unwrap(),
            "crosshair"
        );

        apply_to_element("lumina-cursor-test-target", None);
        assert_eq!(el.style().get_property_value("cursor").unwrap(), "default");

        // Missing ID is a safe no-op.
        apply_to_element("lumina-nonexistent-cursor-id", Some(CursorStyle::Pointer));
        assert_eq!(el.style().get_property_value("cursor").unwrap(), "default");

        el.remove();
    }
}
