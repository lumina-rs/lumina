//! Native iOS Share Sheet (`UIActivityViewController`).

use std::path::PathBuf;

use raw_window_handle::HasWindowHandle;

/// An item to share through the iOS system share sheet (`UIActivityViewController`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShareItem {
    /// Plain text string.
    Text(String),
    /// Web or custom-scheme URL string.
    Url(String),
    /// Local file path (`NSURL::fileURLWithPath`).
    File(PathBuf),
}

/// Presents the native iOS share sheet (`UIActivityViewController`) anchored to
/// the topmost view controller of `window`.
///
/// Automatically configures `popoverPresentationController` (centered over the
/// presenter's view) so iPad presentations never raise `NSGenericException`.
///
/// Returns `false` if `items` is empty, `window` has no UIKit root view
/// controller, or on non-iOS targets.
pub fn present_share_sheet(window: &impl HasWindowHandle, items: &[ShareItem]) -> bool {
    if items.is_empty() {
        return false;
    }
    #[cfg(target_os = "ios")]
    {
        ios::present_share_sheet(window, items)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = window;
        false
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSObject, NSString, NSURL};
    use objc2_ui_kit::UIActivityViewController;
    use raw_window_handle::HasWindowHandle;

    use super::ShareItem;
    use crate::ios_util::{
        configure_ipad_popover, extract_ui_view_ptr, run_on_main, topmost_view_controller,
    };

    fn into_any_object(obj: Retained<NSObject>) -> Retained<AnyObject> {
        Retained::into_super(obj)
    }

    pub(super) fn present_share_sheet(window: &impl HasWindowHandle, items: &[ShareItem]) -> bool {
        let Some(view_ptr) = extract_ui_view_ptr(window) else {
            return false;
        };
        let owned_items = items.to_vec();
        run_on_main(move |mtm| {
            // SAFETY: `window` stays borrowed for this synchronous main-thread call,
            // and `RawWindowHandle::UiKit` guarantees `ui_view` points to a live `UIView`.
            #[allow(unsafe_code)]
            let view = unsafe { &*view_ptr.as_ptr() };
            let Some(ui_window) = view.window() else {
                return false;
            };
            let Some(presenter) = topmost_view_controller(&ui_window) else {
                return false;
            };

            let mut objects: Vec<Retained<AnyObject>> = Vec::with_capacity(owned_items.len());
            for item in &owned_items {
                match item {
                    ShareItem::Text(text) => {
                        let ns = NSString::from_str(text);
                        objects.push(into_any_object(Retained::into_super(ns)));
                    }
                    ShareItem::Url(url) => {
                        if url.trim().is_empty() {
                            continue;
                        }
                        let ns = NSString::from_str(url);
                        if let Some(ns_url) = NSURL::URLWithString(&ns) {
                            objects.push(into_any_object(Retained::into_super(ns_url)));
                        } else {
                            objects.push(into_any_object(Retained::into_super(ns)));
                        }
                    }
                    ShareItem::File(path) => {
                        let Some(path_str) = path.to_str() else {
                            continue;
                        };
                        if path_str.is_empty() {
                            continue;
                        }
                        let ns = NSString::from_str(path_str);
                        let file_url = NSURL::fileURLWithPath(&ns);
                        objects.push(into_any_object(Retained::into_super(file_url)));
                    }
                }
            }
            if objects.is_empty() {
                return false;
            }

            let activity_items = NSArray::from_retained_slice(&objects);
            // SAFETY: `activity_items` contains valid `NSString` and `NSURL` objects
            // accepted by `UIActivityViewController` on the main thread.
            #[allow(unsafe_code)]
            let controller = unsafe {
                UIActivityViewController::initWithActivityItems_applicationActivities(
                    mtm.alloc(),
                    &activity_items,
                    None,
                )
            };
            configure_ipad_popover(&controller, &presenter);
            presenter.presentViewController_animated_completion(&controller, true, None);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyHandle;
    impl HasWindowHandle for DummyHandle {
        fn window_handle(
            &self,
        ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::Unavailable)
        }
    }

    #[test]
    fn empty_share_items_returns_false() {
        assert!(!present_share_sheet(&DummyHandle, &[]));
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_share_sheet_returns_false() {
        let items = [
            ShareItem::Text("Hello".to_string()),
            ShareItem::Url("https://lumina-rs.org".to_string()),
            ShareItem::File(PathBuf::from("/tmp/example.txt")),
        ];
        assert!(!present_share_sheet(&DummyHandle, &items));
    }
}
