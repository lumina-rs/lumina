//! What the page around a canvas does with font smoothing.
//!
//! A page turns macOS's font smoothing off for its own text in CSS
//! (`-webkit-font-smoothing: antialiased`, and `-moz-osx-font-smoothing:
//! grayscale` for Firefox). Both properties are inherited, so the canvas's
//! computed style carries what the page chose for the text around it, and
//! text drawn into the canvas can match it.

/// The computed `-webkit-font-smoothing` and `-moz-osx-font-smoothing` of
/// `canvas`, each empty where the browser has no such property. A canvas
/// that is not in a document has no style, and both are empty.
#[cfg(any(feature = "text", test))]
pub(crate) fn of(canvas: &web_sys::HtmlCanvasElement) -> [String; 2] {
    let style =
        web_sys::window().and_then(|window| window.get_computed_style(canvas).ok().flatten());
    ["-webkit-font-smoothing", "-moz-osx-font-smoothing"].map(|property| {
        style
            .as_ref()
            .and_then(|style| style.get_property_value(property).ok())
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn canvas() -> web_sys::HtmlCanvasElement {
        let document = web_sys::window().unwrap().document().unwrap();
        document.create_element("canvas").unwrap().unchecked_into()
    }

    /// A canvas in a block of the page styled with `style`, removed on drop.
    struct Mounted {
        block: web_sys::Element,
        canvas: web_sys::HtmlCanvasElement,
    }

    impl Mounted {
        fn styled(style: &str) -> Self {
            let document = web_sys::window().unwrap().document().unwrap();
            let block = document.create_element("div").unwrap();
            block.set_attribute("style", style).unwrap();
            let canvas = canvas();
            block.append_child(&canvas).unwrap();
            document.body().unwrap().append_child(&block).unwrap();
            Self { block, canvas }
        }
    }

    impl Drop for Mounted {
        fn drop(&mut self) {
            self.block.remove();
        }
    }

    /// The canvas inherits the choice from the block it sits in: nothing is
    /// set on the canvas itself. Verifies `-webkit-font-smoothing` on Blink /
    /// WebKit and `-moz-osx-font-smoothing` on macOS Gecko; engines that expose
    /// neither property (such as Linux Firefox) return empty strings for both.
    #[wasm_bindgen_test]
    fn a_canvas_reads_what_the_page_around_it_chose() {
        let untouched = Mounted::styled("");
        let defaults = of(&untouched.canvas);
        let off = Mounted::styled(
            "-webkit-font-smoothing: antialiased; -moz-osx-font-smoothing: grayscale",
        );
        let inherited = of(&off.canvas);
        if !defaults[0].is_empty() {
            assert_eq!(defaults[0], "auto");
            assert_eq!(inherited[0], "antialiased");
        }
        if !defaults[1].is_empty() {
            assert_eq!(defaults[1], "auto");
            assert_eq!(inherited[1], "grayscale");
        }
    }

    #[wasm_bindgen_test]
    fn a_canvas_outside_a_document_has_no_style_to_read() {
        assert_eq!(of(&canvas()), [String::new(), String::new()]);
    }
}
