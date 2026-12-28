//! Safe macOS AppKit / CoreAnimation window hooks for Lumina.
//!
//! Isolates the narrow `unsafe` `AppKitWindowHandle::ns_view` pointer cast,
//! `CALayer::sublayers` read, and `NSView::superview` read behind a safe,
//! panic-free API so `lumina` itself keeps `unsafe_code = "forbid"`:
//! - [`is_in_live_resize`] reports whether the window or its content view is
//!   currently inside an interactive AppKit live-resize modal loop.
//! - [`set_presents_with_transaction`] toggles `CAMetalLayer.presentsWithTransaction`
//!   on the layer backing `window` (either as the view's root layer or as the
//!   `CAMetalLayer` sublayer created by `wgpu-hal` / `raw-window-metal`).
//! - [`is_presenting_with_transaction`] reads the current state of that flag.
//! - [`apply_titlebar`] and [`reposition_traffic_lights`] configure unified
//!   transparent titlebars and custom traffic-light placement.
//! - [`set_window_vibrancy`] installs, updates, or removes a behind-window
//!   `NSVisualEffectView` vibrancy underlay strictly behind `WinitView`.
//! - [`apply_utility_window`] configures floating window levels, Spaces
//!   collection behavior, deactivation hiding, and window shadows.
//! - [`read_rich`], [`write_rich`], [`read_html`], [`read_rtf`], [`read_png`],
//!   and [`read_file_paths`] exchange rich `NSPasteboard` UTIs atomically.
//! - [`begin_dragging_session`] starts native outbound AppKit drag-and-drop
//!   sessions for text, URLs, and files.
//! - [`check_spelling`], [`guesses_for_range`], [`learn_word`], and
//!   [`ignore_word`] wrap macOS `NSSpellChecker` with exact UTF-8 byte offsets.
//! - [`send_notification`] delivers native `UNUserNotificationCenter`
//!   notifications while guarding unbundled processes safely.
//!
//! On non-macOS targets every function is a safe no-op returning `false`
//! (or empty / `Err(NotificationError::Unsupported)`).

use raw_window_handle::HasWindowHandle;

mod chrome;
mod drag;
mod notifications;
mod pasteboard;
mod spellcheck;

pub use chrome::{
    TitlebarConfig, UtilityWindowConfig, VibrancyConfig, VibrancyMaterial, VibrancyState,
    WindowLevel, apply_titlebar, apply_utility_window, reposition_traffic_lights,
    set_window_vibrancy,
};
pub use drag::{DragItem, DragOperation, OutboundDragPayload, begin_dragging_session};
pub use notifications::{NotificationError, NotificationPayload, send_notification};
pub use pasteboard::{
    RichClipboardPayload, read_file_paths, read_html, read_png, read_rich, read_rtf, write_rich,
};
pub use spellcheck::{MisspelledRange, check_spelling, guesses_for_range, ignore_word, learn_word};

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
pub(crate) mod macos_impl {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSView;
    use objc2_quartz_core::{CALayer, CAMetalLayer};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub(crate) fn with_ns_view<R>(
        window: &impl HasWindowHandle,
        f: impl FnOnce(&NSView, MainThreadMarker) -> R,
    ) -> Option<R> {
        // AppKit views and layers must be queried on the main thread.
        let mtm = MainThreadMarker::new()?;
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
        Some(f(view, mtm))
    }

    pub(crate) fn visit_metal_layers(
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
        with_ns_view(window, |view, _| {
            view.inLiveResize() || view.window().is_some_and(|w| w.inLiveResize())
        })
        .unwrap_or(false)
    }

    pub(super) fn set_presents_with_transaction(
        window: &impl HasWindowHandle,
        enabled: bool,
    ) -> bool {
        with_ns_view(window, |view, _| {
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
        with_ns_view(window, |view, _| {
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
        assert!(!apply_titlebar(&handle, &TitlebarConfig::unified()));
        assert!(!reposition_traffic_lights(&handle, [14.0, 14.0]));
        assert!(!set_window_vibrancy(
            &handle,
            Some(&VibrancyConfig::new(VibrancyMaterial::Sidebar))
        ));
        assert!(!set_window_vibrancy(&handle, None));
        assert!(!apply_utility_window(
            &handle,
            &UtilityWindowConfig::default()
        ));
    }

    #[test]
    fn config_builders_and_defaults() {
        let titlebar = TitlebarConfig::unified().with(|t| {
            t.movable_by_background = true;
            t.traffic_light_inset = Some([14.0, 14.0]);
        });
        assert!(titlebar.full_size_content);
        assert!(titlebar.transparent_titlebar);
        assert!(titlebar.hide_title);
        assert!(titlebar.movable_by_background);
        assert_eq!(titlebar.traffic_light_inset, Some([14.0, 14.0]));

        let vibrancy = VibrancyConfig::build(|v| {
            v.material = VibrancyMaterial::HudWindow;
            v.state = VibrancyState::Active;
            v.corner_radius = Some(12.0);
        });
        assert_eq!(vibrancy.material, VibrancyMaterial::HudWindow);
        assert_eq!(vibrancy.state, VibrancyState::Active);
        assert_eq!(vibrancy.corner_radius, Some(12.0));

        let utility = UtilityWindowConfig::default();
        assert_eq!(utility.level, WindowLevel::Normal);
        assert!(!utility.join_all_spaces);
        assert!(!utility.full_screen_auxiliary);
        assert!(!utility.hides_on_deactivate);
        assert!(utility.has_shadow);
    }

    #[test]
    fn traffic_light_origin_math_handles_flipped_and_unflipped_superviews() {
        // Non-flipped AppKit superview (44pt tall) with 16pt buttons at [14, 14]:
        // top edge is at y = 44, so button bottom is at 44 - 14 - 16 = 14.
        let origins = chrome::compute_traffic_light_origins(
            44.0,
            false,
            [14.0, 14.0],
            [16.0, 16.0, 16.0],
            20.0,
        )
        .unwrap();
        assert_eq!(origins, [(14.0, 14.0), (34.0, 14.0), (54.0, 14.0)]);

        // Flipped superview: y increases downward, so origin_y == inset.y.
        let flipped = chrome::compute_traffic_light_origins(
            44.0,
            true,
            [14.0, 14.0],
            [16.0, 16.0, 16.0],
            20.0,
        )
        .unwrap();
        assert_eq!(flipped, [(14.0, 14.0), (34.0, 14.0), (54.0, 14.0)]);

        // Out-of-range measured pitch falls back to standard 20pt pitch.
        let fallback = chrome::compute_traffic_light_origins(
            28.0,
            false,
            [12.0, 6.0],
            [16.0, 16.0, 16.0],
            0.0,
        )
        .unwrap();
        assert_eq!(fallback, [(12.0, 6.0), (32.0, 6.0), (52.0, 6.0)]);

        // Non-finite insets are rejected cleanly.
        assert!(
            chrome::compute_traffic_light_origins(
                44.0,
                false,
                [f64::NAN, 14.0],
                [16.0, 16.0, 16.0],
                20.0,
            )
            .is_none()
        );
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
                apply_titlebar(&handle, &TitlebarConfig::unified()),
                reposition_traffic_lights(&handle, [14.0, 14.0]),
                set_window_vibrancy(
                    &handle,
                    Some(&VibrancyConfig::new(VibrancyMaterial::Sidebar)),
                ),
                apply_utility_window(&handle, &UtilityWindowConfig::default()),
            )
        })
        .join()
        .unwrap();
        assert_eq!(result, (false, false, false, false, false, false, false));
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
