//! Safe macOS AppKit / CoreAnimation window hooks for Lumina.
//!
//! Isolates the narrow `unsafe` `AppKitWindowHandle::ns_view` pointer cast and
//! `CALayer::sublayers` read behind a safe, panic-free API so `lumina` itself
//! keeps `unsafe_code = "forbid"`:
//! - [`is_in_live_resize`] reports whether the window or its content view is
//!   currently inside an interactive AppKit live-resize modal loop.
//! - [`set_presents_with_transaction`] toggles `CAMetalLayer.presentsWithTransaction`
//!   on the layer backing `window` (either as the view's root layer or as the
//!   `CAMetalLayer` sublayer created by `wgpu-hal` / `raw-window-metal`).
//! - [`is_presenting_with_transaction`] reads the current state of that flag.
//!
//! On non-macOS targets every function is a safe no-op returning `false`.

use raw_window_handle::HasWindowHandle;

/// Returns `true` while `window` (or its backing `NSView`) is inside an
/// interactive AppKit live-resize drag.
///
/// Returns `false` on non-macOS targets, off the AppKit main thread, or when
/// `window` does not provide a `RawWindowHandle::AppKit`.
pub fn is_in_live_resize(window: &impl HasWindowHandle) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_impl::is_in_live_resize(window)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        false
    }
}

/// Sets `CAMetalLayer.presentsWithTransaction` on the Metal layer(s) backing
/// `window`.
///
/// When enabled, `wgpu-hal`'s Metal backend commits the command buffer, waits
/// until it is scheduled (`waitUntilScheduled`), and calls `drawable.present()`
/// inside the active CoreAnimation transaction so the resized frame and OS
/// window border land on the same display refresh. Because `waitUntilScheduled`
/// de-pipelines GPU work, enable this only while [`is_in_live_resize`] is
/// `true` and disable it immediately when the drag ends.
///
/// Returns `true` if at least one backing `CAMetalLayer` was found and updated.
/// Returns `false` on non-macOS targets, off the AppKit main thread, or when
/// `window` has no attached `CAMetalLayer`.
pub fn set_presents_with_transaction(window: &impl HasWindowHandle, enabled: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_impl::set_presents_with_transaction(window, enabled)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, enabled);
        false
    }
}

/// Returns `true` if any `CAMetalLayer` backing `window` currently has
/// `presentsWithTransaction` enabled.
///
/// Returns `false` on non-macOS targets, off the AppKit main thread, or when
/// `window` has no attached `CAMetalLayer`.
pub fn is_presenting_with_transaction(window: &impl HasWindowHandle) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_impl::is_presenting_with_transaction(window)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        false
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSView;
    use objc2_quartz_core::{CALayer, CAMetalLayer};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    fn with_ns_view<R>(window: &impl HasWindowHandle, f: impl FnOnce(&NSView) -> R) -> Option<R> {
        // AppKit views and layers must be queried on the main thread.
        let _mtm = MainThreadMarker::new()?;
        let handle = window.window_handle().ok()?;
        let ns_view_ptr = match handle.as_raw() {
            RawWindowHandle::AppKit(appkit) => appkit.ns_view.as_ptr().cast::<NSView>(),
            _ => return None,
        };
        // SAFETY: `window` remains borrowed for the duration of this call on
        // the AppKit main thread, and `RawWindowHandle::AppKit` guarantees
        // `ns_view` points to a live `NSView` for the handle's lifetime.
        #[allow(unsafe_code)]
        let view = unsafe { &*ns_view_ptr };
        Some(f(view))
    }

    pub(super) fn visit_metal_layers(
        root_layer: &CALayer,
        mut f: impl FnMut(&CAMetalLayer),
    ) -> usize {
        let mut count = 0usize;
        if let Some(metal) = root_layer.downcast_ref::<CAMetalLayer>() {
            f(metal);
            count += 1;
        }
        // `wgpu-hal` / `raw-window-metal` attaches its `CAMetalLayer`
        // (`ObserverLayer`) as a sublayer of the layer-backed `NSView`'s root
        // `CALayer` so `WinitView::drawRect:` and AppKit bounds/scale sync stay
        // intact.
        //
        // SAFETY: Called on the main thread while `root_layer` is alive; we do
        // not mutate the sublayer array while iterating it.
        #[allow(unsafe_code)]
        let sublayers = unsafe { root_layer.sublayers() };
        if let Some(sublayers) = sublayers {
            for sub in sublayers.iter() {
                if let Some(metal) = sub.downcast_ref::<CAMetalLayer>() {
                    f(metal);
                    count += 1;
                }
            }
        }
        count
    }

    pub(super) fn is_in_live_resize(window: &impl HasWindowHandle) -> bool {
        with_ns_view(window, |view| {
            view.inLiveResize() || view.window().is_some_and(|w| w.inLiveResize())
        })
        .unwrap_or(false)
    }

    pub(super) fn set_presents_with_transaction(
        window: &impl HasWindowHandle,
        enabled: bool,
    ) -> bool {
        with_ns_view(window, |view| {
            let Some(root_layer) = view.layer() else {
                return false;
            };
            visit_metal_layers(&root_layer, |metal| {
                metal.setPresentsWithTransaction(enabled);
            }) > 0
        })
        .unwrap_or(false)
    }

    pub(super) fn is_presenting_with_transaction(window: &impl HasWindowHandle) -> bool {
        with_ns_view(window, |view| {
            let Some(root_layer) = view.layer() else {
                return false;
            };
            let mut active = false;
            visit_metal_layers(&root_layer, |metal| {
                if metal.presentsWithTransaction() {
                    active = true;
                }
            });
            active
        })
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raw_window_handle::{HandleError, WindowHandle};

    struct DummyHandle;

    impl HasWindowHandle for DummyHandle {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    #[test]
    fn unavailable_handle_returns_false() {
        let handle = DummyHandle;
        assert!(!is_in_live_resize(&handle));
        assert!(!set_presents_with_transaction(&handle, true));
        assert!(!is_presenting_with_transaction(&handle));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn off_main_thread_returns_false_without_panicking() {
        let handle = DummyHandle;
        let result = std::thread::spawn(move || {
            (
                is_in_live_resize(&handle),
                set_presents_with_transaction(&handle, true),
                is_presenting_with_transaction(&handle),
            )
        })
        .join()
        .unwrap();
        assert_eq!(result, (false, false, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn toggles_presents_with_transaction_on_sublayer_and_root_metal_layers() {
        use objc2_quartz_core::{CALayer, CAMetalLayer};

        // Plain layer without any CAMetalLayer child reports 0 layers touched.
        let plain = CALayer::layer();
        assert_eq!(macos_impl::visit_metal_layers(&plain, |_| {}), 0);

        // Layer-backed NSView with a raw-window-metal CAMetalLayer sublayer.
        let root = CALayer::layer();
        let sub = CAMetalLayer::layer();
        assert!(!sub.presentsWithTransaction());
        root.addSublayer(&sub);

        let touched = macos_impl::visit_metal_layers(&root, |m| {
            m.setPresentsWithTransaction(true);
        });
        assert_eq!(touched, 1);
        assert!(sub.presentsWithTransaction());

        let touched = macos_impl::visit_metal_layers(&root, |m| {
            m.setPresentsWithTransaction(false);
        });
        assert_eq!(touched, 1);
        assert!(!sub.presentsWithTransaction());

        // Host view whose root layer is itself a CAMetalLayer.
        let direct = CAMetalLayer::layer();
        assert!(!direct.presentsWithTransaction());
        let touched = macos_impl::visit_metal_layers(&direct, |m| {
            m.setPresentsWithTransaction(true);
        });
        assert_eq!(touched, 1);
        assert!(direct.presentsWithTransaction());
    }
}
