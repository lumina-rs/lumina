//! Safe iOS UIKit platform bridge for Lumina.
//!
//! Isolates the narrow `unsafe` pointer casts and Objective-C runtime bridges
//! behind a safe, panic-free API (zero exported `unsafe fn`) so `lumina`
//! itself stays `unsafe_code = "forbid"`:
//! - `safe_area_insets` reads `UIView.safeAreaInsets` (Dynamic Island, status
//!   bar, rounded corners, home indicator) in UIKit logical points.
//! - `install_scene_lifecycle_bridge` registers the Objective-C
//!   `LuminaIosSceneDelegate` (`UIWindowSceneDelegate`) class referenced by
//!   `UIApplicationSceneManifest` in `Info.plist` (mandatory on iOS 27+) and
//!   forwards scene activation/deactivation to `winit 0.30`'s notification
//!   observers.
//! - `attach_to_window_scene` attaches `winit 0.30`'s `UIWindow` to the active
//!   `UIWindowScene` and keeps the scene delegate's `window` property in sync.
//! - [`traits`] reads `UITraitCollection`, `UIAccessibility`, Dynamic Type
//!   (`UIContentSizeCategory`), and resolved `tintColor` into [`IosPreferences`].
//! - [`a11y`] queries live VoiceOver / Switch Control / Speak Screen /
//!   AssistiveTouch status and posts UIKit accessibility notifications
//!   (`Announcement`, `LayoutChanged`, `ScreenChanged`).
//! - [`haptics`] triggers native Taptic Engine feedback via
//!   `UIImpactFeedbackGenerator`, `UISelectionFeedbackGenerator`, and
//!   `UINotificationFeedbackGenerator`.
//! - [`clipboard`] reads and writes text, URLs, and PNG images via
//!   `UIPasteboard::generalPasteboard()`.
//! - [`share`] presents the native iOS share sheet (`UIActivityViewController`)
//!   with iPad popover anchoring.
//! - [`pickers`] presents native document (`UIDocumentPickerViewController`)
//!   and photo (`UIImagePickerController`) pickers.

pub mod a11y;
pub mod clipboard;
pub mod haptics;
#[cfg(target_os = "ios")]
pub(crate) mod ios_util;
pub mod pickers;
pub mod share;
pub mod traits;

pub use a11y::{
    AnnouncementPriority, IosAccessibilityStatus, accessibility_status, is_voiceover_running,
    post_announcement, post_layout_changed, post_screen_changed, sanitize_announcement_text,
};
pub use clipboard::{
    clear_clipboard, get_clipboard_image_png, get_clipboard_text, get_clipboard_url,
    set_clipboard_image_png, set_clipboard_text, set_clipboard_url,
};
pub use haptics::{HapticKind, trigger_haptic};
pub use pickers::{
    DEFAULT_DOCUMENT_UTI, DocumentPickerConfig, PhotoPickerResult, PickerResult,
    normalize_content_types, present_document_picker, present_photo_picker,
};
pub use share::{ShareItem, present_share_sheet};
pub use traits::{
    IosColorScheme, IosPreferences, dynamic_type_scale_for_category, read_preferences,
};

/// Safe-area insets in UIKit logical points.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LogicalInsets {
    /// Top inset in logical points (status bar / notch / Dynamic Island).
    pub top: f32,
    /// Right inset in logical points (landscape notch / sensor housing).
    pub right: f32,
    /// Bottom inset in logical points (home indicator).
    pub bottom: f32,
    /// Left inset in logical points (landscape notch / sensor housing).
    pub left: f32,
}

impl LogicalInsets {
    /// All-zero insets.
    pub const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };
}

/// Registers the `LuminaIosSceneDelegate` Objective-C class for
/// `UIApplicationSceneManifest` apps (required on iOS 27+) so `winit 0.30`'s
/// notification-based iOS event loop receives `Resumed` / `Suspended` events.
///
/// Call once on the main thread before starting `EventLoop::run_app`.
#[cfg(target_os = "ios")]
pub fn install_scene_lifecycle_bridge() {
    ios_impl::install_scene_lifecycle_bridge();
}

/// Attaches `window`'s backing `UIWindow` to the active `UIWindowScene` if it
/// does not already belong to one (required for `winit 0.30` windows created
/// with `initWithFrame:` inside a `UIApplicationSceneManifest` app).
///
/// No-op if the window is already attached to a `UIWindowScene`.
#[cfg(target_os = "ios")]
pub fn attach_to_window_scene(window: &impl raw_window_handle::HasWindowHandle) -> bool {
    ios_impl::attach_to_window_scene(window)
}

/// Queries the current `UIView.safeAreaInsets` in logical points for `window`.
///
/// Runs synchronously on the iOS main thread (inline when already on the main
/// thread). Returns `None` if `window` does not supply a `RawWindowHandle::UiKit`.
#[cfg(target_os = "ios")]
pub fn safe_area_insets(window: &impl raw_window_handle::HasWindowHandle) -> Option<LogicalInsets> {
    ios_impl::read_safe_area_insets(window)
}

#[cfg(target_os = "ios")]
pub(crate) mod ios_impl {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::{ClassType, MainThreadMarker, MainThreadOnly, Message, define_class};
    use objc2_foundation::{NSNotificationCenter, NSObject, NSObjectProtocol};
    use objc2_ui_kit::{
        UIApplication, UIApplicationDidBecomeActiveNotification,
        UIApplicationWillResignActiveNotification, UICoordinateSpace, UIResponder, UIScene,
        UISceneConnectionOptions, UISceneDelegate, UISceneSession, UIWindow, UIWindowScene,
        UIWindowSceneDelegate,
    };
    use raw_window_handle::HasWindowHandle;

    use super::LogicalInsets;
    use crate::ios_util::{extract_ui_view_ptr, run_on_main};

    thread_local! {
        static ACTIVE_SCENE: RefCell<Option<Retained<UIWindowScene>>> =
            const { RefCell::new(None) };
        static ATTACHED_WINDOW: RefCell<Option<Retained<UIWindow>>> =
            const { RefCell::new(None) };
    }

    pub(crate) fn active_scene() -> Option<Retained<UIWindowScene>> {
        ACTIVE_SCENE.with(|slot| slot.borrow().clone())
    }

    pub(crate) fn attached_window() -> Option<Retained<UIWindow>> {
        ATTACHED_WINDOW.with(|slot| slot.borrow().clone())
    }

    define_class!(
        // SAFETY:
        // - `UIResponder` subclass conforming to `UIWindowSceneDelegate`,
        //   instantiated by UIKit via `UISceneDelegateClassName = LuminaIosSceneDelegate`.
        // - Does not implement `Drop`; has no Rust ivars (`()`).
        #[unsafe(super(UIResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "LuminaIosSceneDelegate"]
        pub(crate) struct LuminaIosSceneDelegate;

        unsafe impl NSObjectProtocol for LuminaIosSceneDelegate {}

        unsafe impl UISceneDelegate for LuminaIosSceneDelegate {
            #[unsafe(method(scene:willConnectToSession:options:))]
            fn __scene_will_connect(
                &self,
                scene: &UIScene,
                _session: &UISceneSession,
                _options: &UISceneConnectionOptions,
            ) {
                if let Some(ws) = scene.downcast_ref::<UIWindowScene>() {
                    ACTIVE_SCENE.with(|slot| {
                        *slot.borrow_mut() = Some(ws.retain());
                    });
                }
            }

            #[unsafe(method(sceneDidBecomeActive:))]
            fn __scene_did_become_active(&self, scene: &UIScene) {
                let mtm = MainThreadMarker::from(self);
                if let Some(ws) = scene.downcast_ref::<UIWindowScene>() {
                    ACTIVE_SCENE.with(|slot| {
                        *slot.borrow_mut() = Some(ws.retain());
                    });
                }
                let app = UIApplication::sharedApplication(mtm);
                let center = NSNotificationCenter::defaultCenter();
                // SAFETY: `UIApplicationDidBecomeActiveNotification` is a UIKit constant
                // notification name posted with the live `UIApplication` singleton.
                #[allow(unsafe_code)]
                unsafe {
                    center.postNotificationName_object(
                        UIApplicationDidBecomeActiveNotification,
                        Some(&app),
                    );
                }
            }

            #[unsafe(method(sceneWillResignActive:))]
            fn __scene_will_resign_active(&self, _scene: &UIScene) {
                let mtm = MainThreadMarker::from(self);
                let app = UIApplication::sharedApplication(mtm);
                let center = NSNotificationCenter::defaultCenter();
                // SAFETY: `UIApplicationWillResignActiveNotification` is a UIKit constant
                // notification name posted with the live `UIApplication` singleton.
                #[allow(unsafe_code)]
                unsafe {
                    center.postNotificationName_object(
                        UIApplicationWillResignActiveNotification,
                        Some(&app),
                    );
                }
            }
        }

        unsafe impl UIWindowSceneDelegate for LuminaIosSceneDelegate {
            #[unsafe(method_id(window))]
            fn __window(&self) -> Option<Retained<UIWindow>> {
                ATTACHED_WINDOW.with(|slot| slot.borrow().clone())
            }

            #[unsafe(method(setWindow:))]
            fn __set_window(&self, window: Option<&UIWindow>) {
                ATTACHED_WINDOW.with(|slot| {
                    *slot.borrow_mut() = window.map(Message::retain);
                });
            }
        }
    );

    pub(super) fn install_scene_lifecycle_bridge() {
        // Force Objective-C runtime class registration before `UIApplicationMain`
        // resolves `UISceneDelegateClassName = "LuminaIosSceneDelegate"`.
        let _ = LuminaIosSceneDelegate::class();
    }

    pub(super) fn attach_to_window_scene(window: &impl HasWindowHandle) -> bool {
        let Some(send_ptr) = extract_ui_view_ptr(window) else {
            return false;
        };
        run_on_main(move |mtm| {
            let ptr = send_ptr;
            // SAFETY: `window` stays borrowed for the duration of this
            // synchronous main-thread call.
            #[allow(unsafe_code)]
            let view = unsafe { &*ptr.0 };
            let Some(ui_window) = view.window() else {
                return false;
            };
            if ui_window.windowScene().is_some() {
                return false;
            }
            let cached_scene = ACTIVE_SCENE.with(|slot| slot.borrow().clone());
            let target_scene = cached_scene.or_else(|| {
                let app = UIApplication::sharedApplication(mtm);
                let scenes = app.connectedScenes();
                scenes
                    .iter()
                    .find_map(|s| s.downcast::<UIWindowScene>().ok())
            });
            if let Some(window_scene) = target_scene {
                ATTACHED_WINDOW.with(|slot| {
                    *slot.borrow_mut() = Some(ui_window.clone());
                });
                ui_window.setWindowScene(Some(&window_scene));
                // `effectiveGeometry` requires iOS 26+; `coordinateSpace` works on iOS 17+.
                #[allow(deprecated)]
                let bounds = window_scene.coordinateSpace().bounds();
                ui_window.setFrame(bounds);
                ui_window.makeKeyAndVisible();
                ui_window.layoutIfNeeded();
                tracing::info!(
                    width = bounds.size.width,
                    height = bounds.size.height,
                    "Attached UIWindow to active UIWindowScene"
                );
                return true;
            }
            false
        })
    }

    fn sanitize(v: f64) -> f32 {
        if v.is_finite() && v > 0.0 {
            #[allow(clippy::cast_possible_truncation)]
            {
                v as f32
            }
        } else {
            0.0
        }
    }

    pub(super) fn read_safe_area_insets(window: &impl HasWindowHandle) -> Option<LogicalInsets> {
        let handle = match window.window_handle() {
            Ok(h) => h,
            Err(err) => {
                tracing::warn!("failed to retrieve iOS window handle for safeAreaInsets: {err}");
                return None;
            }
        };
        let ui_view_ptr = match handle.as_raw() {
            raw_window_handle::RawWindowHandle::UiKit(uikit) => {
                uikit.ui_view.as_ptr().cast::<objc2_ui_kit::UIView>()
            }
            _ => return None,
        };

        let send_ptr = crate::ios_util::SendUiViewPtr(ui_view_ptr);
        Some(run_on_main(move |_mtm| {
            let ptr = send_ptr;
            // SAFETY: `window` stays borrowed for the full duration of this
            // synchronous main-thread call, and `RawWindowHandle::UiKit`
            // guarantees `ui_view` points to a live `UIView`.
            #[allow(unsafe_code)]
            let view = unsafe { &*ptr.0 };
            let insets = view.safeAreaInsets();
            LogicalInsets {
                top: sanitize(insets.top),
                right: sanitize(insets.right),
                bottom: sanitize(insets.bottom),
                left: sanitize(insets.left),
            }
        }))
    }
}
