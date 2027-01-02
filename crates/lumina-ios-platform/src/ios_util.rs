//! Shared main-thread dispatch, window lookup, and popover helpers for iOS UIKit.

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_ui_kit::{
    UIApplication, UIPopoverArrowDirection, UIView, UIViewController, UIWindow, UIWindowScene,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Wraps a `*const UIView` for synchronous main-thread dispatch while
/// the caller's `HasWindowHandle` stays borrowed on the calling stack frame.
pub(crate) struct SendUiViewPtr(pub(crate) *const UIView);

impl SendUiViewPtr {
    /// Returns the raw `UIView` pointer without triggering disjoint closure field capture.
    pub(crate) fn as_ptr(&self) -> *const UIView {
        self.0
    }
}

#[allow(unsafe_code)]
// SAFETY: Used exclusively to pass a `UIView` pointer across a synchronous
// `DispatchQueue::main().exec_sync` boundary while the caller's `&impl HasWindowHandle`
// remains live and borrowed on the calling stack.
unsafe impl Send for SendUiViewPtr {}

/// Executes `f` synchronously on the iOS main thread (inline if already on it).
pub(crate) fn run_on_main<R: Send>(f: impl FnOnce(MainThreadMarker) -> R + Send) -> R {
    if let Some(mtm) = MainThreadMarker::new() {
        return f(mtm);
    }
    let mut out: Option<R> = None;
    let out_slot = &mut out;
    let mut work = Some(f);
    DispatchQueue::main().exec_sync(|| {
        // SAFETY: `DispatchQueue::main()` always runs on the main thread.
        #[allow(unsafe_code)]
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        if let Some(f) = work.take() {
            *out_slot = Some(f(mtm));
        }
    });
    #[allow(clippy::expect_used)]
    out.expect("DispatchQueue::main().exec_sync must execute its closure")
}

/// Extracts the raw `UIView` pointer from a `HasWindowHandle` if it is a UIKit handle.
pub(crate) fn extract_ui_view_ptr(window: &impl HasWindowHandle) -> Option<SendUiViewPtr> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::UiKit(uikit) => {
            Some(SendUiViewPtr(uikit.ui_view.as_ptr().cast::<UIView>()))
        }
        _ => None,
    }
}

/// Returns `UIApplication.sharedApplication` once `UIApplicationMain` has
/// initialized the singleton, or `None` during early startup before
/// `UIApplicationMain` runs (where `UIApplication::sharedApplication` would
/// panic on a NULL return).
pub(crate) fn try_shared_application(_mtm: MainThreadMarker) -> Option<Retained<UIApplication>> {
    // SAFETY: `+[UIApplication sharedApplication]` is safe on the main thread
    // and returns `nil` before `UIApplicationMain` initializes the singleton.
    #[allow(unsafe_code)]
    unsafe {
        objc2::msg_send![objc2::class!(UIApplication), sharedApplication]
    }
}

/// Finds the active key (or first connected) `UIWindow` on the main thread.
pub(crate) fn find_active_window(mtm: MainThreadMarker) -> Option<Retained<UIWindow>> {
    if let Some(window) = crate::ios_impl::attached_window() {
        return Some(window);
    }
    if let Some(scene) = crate::ios_impl::active_scene() {
        if let Some(key) = scene.keyWindow() {
            return Some(key);
        }
        if let Some(first) = scene.windows().firstObject() {
            return Some(first);
        }
    }
    let app = try_shared_application(mtm)?;
    for scene in app.connectedScenes() {
        if let Ok(ws) = scene.downcast::<UIWindowScene>() {
            if let Some(key) = ws.keyWindow() {
                return Some(key);
            }
            if let Some(first) = ws.windows().firstObject() {
                return Some(first);
            }
        }
    }
    None
}

/// Walks `window.rootViewController` through any active `presentedViewController`
/// chain to locate the topmost controller eligible to present a modal sheet.
pub(crate) fn topmost_view_controller(window: &UIWindow) -> Option<Retained<UIViewController>> {
    let mut current = window.rootViewController()?;
    while let Some(presented) = current.presentedViewController() {
        if std::ptr::eq(Retained::as_ptr(&presented), Retained::as_ptr(&current)) {
            break;
        }
        current = presented;
    }
    Some(current)
}

/// Configures `popoverPresentationController` on iPad (and any popover-hosted
/// presentation) so presenting a sheet or picker never throws `NSGenericException`.
pub(crate) fn configure_ipad_popover(presented: &UIViewController, presenter: &UIViewController) {
    let Some(popover) = presented.popoverPresentationController() else {
        return;
    };
    let Some(source_view) = presenter.view() else {
        return;
    };
    let bounds = source_view.bounds();
    let center_rect = CGRect::new(
        CGPoint::new(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
        ),
        CGSize::new(1.0, 1.0),
    );
    popover.setSourceView(Some(&source_view));
    popover.setSourceRect(center_rect);
    popover.setPermittedArrowDirections(UIPopoverArrowDirection::empty());
}
