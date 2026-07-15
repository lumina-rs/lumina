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
