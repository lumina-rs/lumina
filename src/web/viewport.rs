//! Visual-viewport tracking: on-screen keyboard occlusion.
//!
//! Mobile browsers don't resize the window when the soft keyboard appears
//! (iOS Safari especially) — they shrink the *visual viewport* instead,
//! leaving the layout viewport (and the canvas) partially covered. This
//! watcher subscribes to `visualViewport` changes and reports the covered
//! region as [`SafeAreaInsets`], the same surface native drivers will feed
//! from system bars and keyboards.
//!
//! The [`Renderer`](crate::backend::Renderer) owns a watcher on wasm and
//! exposes its value via `safe_area_insets()`.

use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

use crate::api::SafeAreaInsets;

/// Watches `visualViewport` and derives keyboard-occlusion insets.
///
/// Pinch-zoom also shrinks the visual viewport, but a zoomed-in view is the
/// user's choice of magnification, not obscured UI — insets are only
/// reported while the viewport scale is 1.
pub struct VisualViewportWatcher {
    /// Latest computed insets.
    insets: Rc<Cell<SafeAreaInsets>>,
    /// Retained listener closure (attached for both `resize` and `scroll`).
    _listener: Closure<dyn FnMut(web_sys::Event)>,
}

impl VisualViewportWatcher {
    /// Starts watching, or returns `None` where `visualViewport` is
    /// unsupported (insets then stay zero, matching the old behavior of
    /// browsers without the API).
    ///
    /// `on_change` fires after each recomputation that changed the insets —
    /// typically wired to `window.request_redraw()`.
    pub fn new(on_change: impl Fn() + 'static) -> Option<Self> {
        let window = web_sys::window()?;
        let viewport = window.visual_viewport()?;

        let insets = Rc::new(Cell::new(SafeAreaInsets::ZERO));
        insets.set(compute_insets(&window, &viewport));

        let listener = {
            let insets = Rc::clone(&insets);
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                let Some(window) = web_sys::window() else {
                    return;
                };
                let Some(viewport) = window.visual_viewport() else {
                    return;
                };
                let next = compute_insets(&window, &viewport);
                if next != insets.get() {
                    insets.set(next);
                    on_change();
                }
            }) as Box<dyn FnMut(web_sys::Event)>)
        };

        for event_type in ["resize", "scroll"] {
            if viewport
                .add_event_listener_with_callback(event_type, listener.as_ref().unchecked_ref())
                .is_err()
            {
                tracing::warn!(event_type, "failed to attach visualViewport listener");
                return None;
            }
        }

        Some(Self {
            insets,
            _listener: listener,
        })
    }

    /// The latest keyboard-occlusion insets, in logical pixels.
    pub fn insets(&self) -> SafeAreaInsets {
        self.insets.get()
    }
}

impl Drop for VisualViewportWatcher {
    fn drop(&mut self) {
        if let Some(viewport) = web_sys::window().and_then(|w| w.visual_viewport()) {
            for event_type in ["resize", "scroll"] {
                let _ = viewport.remove_event_listener_with_callback(
                    event_type,
                    self._listener.as_ref().unchecked_ref(),
                );
            }
        }
    }
}

/// Derives occlusion insets from the visual viewport's placement within the
/// layout viewport.
///
/// With the keyboard open on iOS, `innerHeight` keeps the full window while
/// the visual viewport shrinks — the difference below the visual viewport is
/// the keyboard. Android Chrome resizes the window instead, so the insets
/// stay zero there and layout adapts through the normal resize path.
fn compute_insets(window: &web_sys::Window, viewport: &web_sys::VisualViewport) -> SafeAreaInsets {
    // Pinch zoom shrinks the visual viewport too; that's magnification, not
    // occlusion.
    if (viewport.scale() - 1.0).abs() > 0.01 {
        return SafeAreaInsets::ZERO;
    }

    let inner_width = window
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let inner_height = window
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    let top = viewport.offset_top();
    let left = viewport.offset_left();
    let bottom = inner_height - viewport.height() - top;
    let right = inner_width - viewport.width() - left;

    SafeAreaInsets {
        top: top.max(0.0) as f32,
        right: right.max(0.0) as f32,
        bottom: bottom.max(0.0) as f32,
        left: left.max(0.0) as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen::JsValue;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// Replaces `window.visualViewport` with a controllable `EventTarget` stub
    /// and restores the original property descriptor on drop.
    struct StubbedViewport {
        target: web_sys::EventTarget,
        original_desc: JsValue,
    }

    impl StubbedViewport {
        fn install(width: f64, height: f64, offset_top: f64, offset_left: f64, scale: f64) -> Self {
            let window = web_sys::window().unwrap();
            let original_desc = js_sys::Function::new_with_args(
                "w",
                "return Object.getOwnPropertyDescriptor(w, 'visualViewport');",
            )
            .call1(&JsValue::NULL, &window)
            .unwrap();

            let target = web_sys::EventTarget::new().unwrap();
            let stub = Self {
                target,
                original_desc,
            };
            stub.set_geometry(width, height, offset_top, offset_left, scale);

            let desc = js_sys::Object::new();
            js_sys::Reflect::set(&desc, &"value".into(), &stub.target).unwrap();
            js_sys::Reflect::set(&desc, &"configurable".into(), &true.into()).unwrap();
            js_sys::Object::define_property(&window, &"visualViewport".into(), &desc);
            stub
        }

        fn set_geometry(
            &self,
            width: f64,
            height: f64,
            offset_top: f64,
            offset_left: f64,
            scale: f64,
        ) {
            for (name, val) in [
                ("width", width),
                ("height", height),
                ("offsetTop", offset_top),
                ("offsetLeft", offset_left),
                ("scale", scale),
            ] {
                js_sys::Reflect::set(&self.target, &name.into(), &val.into()).unwrap();
            }
        }

        fn dispatch(&self, event_type: &str) {
            let ev = web_sys::Event::new(event_type).unwrap();
            self.target.dispatch_event(&ev).unwrap();
        }
    }

    impl Drop for StubbedViewport {
        fn drop(&mut self) {
            let window = web_sys::window().unwrap();
            if self.original_desc.is_undefined() {
                let _ = js_sys::Reflect::delete_property(&window, &"visualViewport".into());
            } else {
                let _ = js_sys::Object::define_property(
                    &window,
                    &"visualViewport".into(),
                    self.original_desc.unchecked_ref(),
                );
            }
        }
    }

    #[wasm_bindgen_test]
    fn compute_insets_derives_keyboard_occlusion_and_ignores_pinch_zoom() {
        let window = web_sys::window().unwrap();
        let inner_w = window.inner_width().unwrap().as_f64().unwrap();
        let inner_h = window.inner_height().unwrap().as_f64().unwrap();

        // Simulate a 220px soft keyboard covering the bottom, 10px top bar, 8px left shift.
        let vp_w = (inner_w - 20.0).max(1.0);
        let vp_h = (inner_h - 230.0).max(1.0);
        let stub = StubbedViewport::install(vp_w, vp_h, 10.0, 8.0, 1.0);
        let viewport = window.visual_viewport().unwrap();

        let insets = compute_insets(&window, &viewport);
        assert!((insets.top - 10.0).abs() < 1e-3);
        assert!((insets.left - 8.0).abs() < 1e-3);
        assert!((insets.bottom - (inner_h - vp_h - 10.0).max(0.0) as f32).abs() < 1e-3);
        assert!((insets.right - (inner_w - vp_w - 8.0).max(0.0) as f32).abs() < 1e-3);

        // Negative offsets/overflow clamp to zero.
        stub.set_geometry(inner_w + 50.0, inner_h + 50.0, -5.0, -4.0, 1.0);
        assert_eq!(compute_insets(&window, &viewport), SafeAreaInsets::ZERO);

        // Pinch zoom (scale != 1.0) reports zero insets rather than treating zoom as occlusion.
        stub.set_geometry(inner_w * 0.5, inner_h * 0.5, 0.0, 0.0, 2.0);
        assert_eq!(compute_insets(&window, &viewport), SafeAreaInsets::ZERO);
    }

    #[wasm_bindgen_test]
    fn watcher_tracks_changes_dedups_identical_insets_and_unsubscribes_on_drop() {
        let window = web_sys::window().unwrap();
        let inner_w = window.inner_width().unwrap().as_f64().unwrap();
        let inner_h = window.inner_height().unwrap().as_f64().unwrap();

        let stub = StubbedViewport::install(inner_w, inner_h, 0.0, 0.0, 1.0);
        let changes = Rc::new(Cell::new(0));
        let counted = Rc::clone(&changes);
        let watcher = VisualViewportWatcher::new(move || counted.set(counted.get() + 1)).unwrap();

        assert_eq!(watcher.insets(), SafeAreaInsets::ZERO);
        assert_eq!(changes.get(), 0);

        // Resize with unchanged geometry does not invoke `on_change`.
        stub.dispatch("resize");
        assert_eq!(changes.get(), 0);

        // Keyboard opens -> insets update and callback fires once.
        let kb_height = (inner_h * 0.4).max(1.0);
        stub.set_geometry(inner_w, (inner_h - kb_height).max(0.0), 0.0, 0.0, 1.0);
        stub.dispatch("resize");
        assert_eq!(changes.get(), 1);
        assert!((watcher.insets().bottom - kb_height as f32).abs() < 1.0);

        // Scroll event shifting offsetTop updates top/bottom insets and fires callback.
        stub.set_geometry(inner_w, (inner_h - kb_height).max(0.0), 12.0, 0.0, 1.0);
        stub.dispatch("scroll");
        assert_eq!(changes.get(), 2);
        assert!((watcher.insets().top - 12.0).abs() < 1e-3);

        // Dropping watcher removes both listeners so later events do not throw or fire.
        drop(watcher);
        stub.set_geometry(inner_w, inner_h, 0.0, 0.0, 1.0);
        stub.dispatch("resize");
        stub.dispatch("scroll");
        assert_eq!(changes.get(), 2);
    }
}
