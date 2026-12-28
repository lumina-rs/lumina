//! Native iOS document and photo pickers (`UIDocumentPickerViewController` and
//! `UIImagePickerController`).

use std::path::PathBuf;

use raw_window_handle::HasWindowHandle;

/// Default Uniform Type Identifier matching any file item.
pub const DEFAULT_DOCUMENT_UTI: &str = "public.item";

/// Configuration for [`present_document_picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocumentPickerConfig {
    /// Uniform Type Identifiers (UTIs) such as `"public.item"`,
    /// `"public.image"`, `"public.plain-text"`, or `"com.adobe.pdf"`.
    /// Defaults to `["public.item"]`.
    pub content_types: Vec<String>,
    /// Whether the user may select multiple documents in a single session.
    pub allows_multiple: bool,
}

impl Default for DocumentPickerConfig {
    fn default() -> Self {
        Self {
            content_types: vec![DEFAULT_DOCUMENT_UTI.to_string()],
            allows_multiple: false,
        }
    }
}

impl DocumentPickerConfig {
    /// Creates a default document picker configuration (`["public.item"]`, single selection).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a [`DocumentPickerConfig`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut config = Self::default();
        f(&mut config);
        config
    }

    /// Returns a modified copy of `self` after running `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Replaces the allowed UTI content types.
    #[must_use]
    pub fn with_content_types<I, S>(mut self, types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.content_types = types.into_iter().map(Into::into).collect();
        self
    }

    /// Sets whether multiple documents can be picked at once.
    #[must_use]
    pub fn with_allows_multiple(mut self, allows_multiple: bool) -> Self {
        self.allows_multiple = allows_multiple;
        self
    }
}

/// Outcome delivered by [`present_document_picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PickerResult {
    /// One or more document paths chosen by the user.
    Selected(Vec<PathBuf>),
    /// The user dismissed or cancelled the picker.
    Cancelled,
    /// The picker is unavailable on this platform or could not be presented.
    Unavailable,
}

/// Outcome delivered by [`present_photo_picker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PhotoPickerResult {
    /// Selected photo encoded as PNG bytes.
    SelectedPng(Vec<u8>),
    /// Selected photo file path on disk (fallback when PNG re-encoding fails).
    SelectedPath(PathBuf),
    /// The user dismissed or cancelled the picker.
    Cancelled,
    /// The photo library is unavailable on this platform or could not be presented.
    Unavailable,
}

/// Normalizes a caller-supplied UTI list: trims whitespace, drops empty
/// entries, removes duplicates while preserving order, and falls back to
/// `["public.item"]` if no non-empty UTIs remain.
pub fn normalize_content_types(types: &[String]) -> Vec<String> {
    let mut normalized = Vec::with_capacity(types.len().max(1));
    for ty in types {
        let trimmed = ty.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !normalized.iter().any(|existing| existing == trimmed) {
            normalized.push(trimmed.to_string());
        }
    }
    if normalized.is_empty() {
        normalized.push(DEFAULT_DOCUMENT_UTI.to_string());
    }
    normalized
}

/// Presents the native iOS document picker (`UIDocumentPickerViewController`).
///
/// Returns `true` when the picker was presented; `on_complete` is then invoked
/// exactly once on selection or cancellation. If presentation fails or on
/// non-iOS targets, `on_complete` is invoked immediately with
/// [`PickerResult::Unavailable`] and this function returns `false`.
pub fn present_document_picker(
    window: &impl HasWindowHandle,
    config: &DocumentPickerConfig,
    on_complete: impl FnOnce(PickerResult) + Send + 'static,
) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::present_document_picker(window, config, on_complete)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (window, config);
        on_complete(PickerResult::Unavailable);
        false
    }
}

/// Presents the native iOS photo library picker (`UIImagePickerController`).
///
/// Returns `true` when the picker was presented; `on_complete` is then invoked
/// exactly once with PNG bytes (or a file path fallback) on selection, or
/// [`PhotoPickerResult::Cancelled`] on cancel. If the photo library is
/// unavailable or on non-iOS targets, `on_complete` is invoked immediately with
/// [`PhotoPickerResult::Unavailable`] and this function returns `false`.
pub fn present_photo_picker(
    window: &impl HasWindowHandle,
    on_complete: impl FnOnce(PhotoPickerResult) + Send + 'static,
) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::present_photo_picker(window, on_complete)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = window;
        on_complete(PhotoPickerResult::Unavailable);
        false
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::PathBuf;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_foundation::{NSArray, NSDictionary, NSObject, NSObjectProtocol, NSString, NSURL};
    #[allow(deprecated)]
    use objc2_ui_kit::UIDocumentPickerMode;
    use objc2_ui_kit::{
        UIDocumentPickerDelegate, UIDocumentPickerViewController, UIImage, UIImagePickerController,
        UIImagePickerControllerDelegate, UIImagePickerControllerImageURL,
        UIImagePickerControllerInfoKey, UIImagePickerControllerOriginalImage,
        UIImagePickerControllerSourceType, UINavigationControllerDelegate,
    };
    use raw_window_handle::HasWindowHandle;

    use super::{DocumentPickerConfig, PhotoPickerResult, PickerResult, normalize_content_types};
    use crate::ios_util::{
        configure_ipad_popover, extract_ui_view_ptr, run_on_main, topmost_view_controller,
    };

    type DocumentCallback = Box<dyn FnOnce(PickerResult) + Send>;
    type PhotoCallback = Box<dyn FnOnce(PhotoPickerResult) + Send>;

    struct DocumentEntry {
        _delegate: Retained<LuminaDocumentPickerDelegate>,
        callback: DocumentCallback,
    }

    struct PhotoEntry {
        _delegate: Retained<LuminaImagePickerDelegate>,
        callback: PhotoCallback,
    }

    thread_local! {
        static DOCUMENT_DELEGATES: RefCell<HashMap<usize, DocumentEntry>> =
            RefCell::new(HashMap::new());
        static PHOTO_DELEGATES: RefCell<HashMap<usize, PhotoEntry>> =
            RefCell::new(HashMap::new());
    }

    fn finish_document_delegate(key: usize, result: PickerResult) {
        let entry = DOCUMENT_DELEGATES.with(|map| map.borrow_mut().remove(&key));
        if let Some(entry) = entry {
            let _keep_alive = entry._delegate;
            (entry.callback)(result);
        }
    }

    fn finish_photo_delegate(key: usize, result: PhotoPickerResult) {
        let entry = PHOTO_DELEGATES.with(|map| map.borrow_mut().remove(&key));
        if let Some(entry) = entry {
            let _keep_alive = entry._delegate;
            (entry.callback)(result);
        }
    }

    define_class!(
        // SAFETY:
        // - `NSObject` subclass conforming to `UIDocumentPickerDelegate`,
        //   allocated and invoked exclusively on the main thread.
        // - Does not implement `Drop`; has no Rust ivars (`()`).
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "LuminaDocumentPickerDelegate"]
        struct LuminaDocumentPickerDelegate;

        unsafe impl NSObjectProtocol for LuminaDocumentPickerDelegate {}

        unsafe impl UIDocumentPickerDelegate for LuminaDocumentPickerDelegate {
            #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
            fn __did_pick_documents(
                &self,
                _controller: &UIDocumentPickerViewController,
                urls: &NSArray<NSURL>,
            ) {
                let mut paths = Vec::with_capacity(urls.len());
                for url in urls.iter() {
                    if let Some(path) = url.path() {
                        paths.push(PathBuf::from(path.to_string()));
                    }
                }
                let result = if paths.is_empty() {
                    PickerResult::Cancelled
                } else {
                    PickerResult::Selected(paths)
                };
                finish_document_delegate(self as *const Self as usize, result);
            }

            #[unsafe(method(documentPicker:didPickDocumentAtURL:))]
            fn __did_pick_single_document(
                &self,
                _controller: &UIDocumentPickerViewController,
                url: &NSURL,
            ) {
                let result = match url.path() {
                    Some(path) => PickerResult::Selected(vec![PathBuf::from(path.to_string())]),
                    None => PickerResult::Cancelled,
                };
                finish_document_delegate(self as *const Self as usize, result);
            }

            #[unsafe(method(documentPickerWasCancelled:))]
            fn __was_cancelled(&self, _controller: &UIDocumentPickerViewController) {
                finish_document_delegate(self as *const Self as usize, PickerResult::Cancelled);
            }
        }
    );

    impl LuminaDocumentPickerDelegate {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            // SAFETY: Calling superclass `NSObject::init` on a freshly allocated
            // main-thread instance with initialized `()` ivars.
            #[allow(unsafe_code)]
            unsafe {
                msg_send![super(this), init]
            }
        }
    }

    define_class!(
        // SAFETY:
        // - `NSObject` subclass conforming to `UINavigationControllerDelegate` and
        //   `UIImagePickerControllerDelegate`, allocated and invoked exclusively on
        //   the main thread.
        // - Does not implement `Drop`; has no Rust ivars (`()`).
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "LuminaImagePickerDelegate"]
        struct LuminaImagePickerDelegate;

        unsafe impl NSObjectProtocol for LuminaImagePickerDelegate {}

        unsafe impl UINavigationControllerDelegate for LuminaImagePickerDelegate {}

        unsafe impl UIImagePickerControllerDelegate for LuminaImagePickerDelegate {
            #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
            fn __did_finish_picking(
                &self,
                picker: &UIImagePickerController,
                info: &NSDictionary<UIImagePickerControllerInfoKey, AnyObject>,
            ) {
                // SAFETY: `UIImagePickerControllerOriginalImage` and
                // `UIImagePickerControllerImageURL` are UIKit immutable constant keys.
                #[allow(unsafe_code)]
                let (original_key, url_key) = unsafe {
                    (
                        UIImagePickerControllerOriginalImage,
                        UIImagePickerControllerImageURL,
                    )
                };

                let result = if let Some(obj) = info.objectForKey(original_key)
                    && let Ok(image) = obj.downcast::<UIImage>()
                    && let Some(png) = image.png_representation()
                {
                    PhotoPickerResult::SelectedPng(png.to_vec())
                } else if let Some(obj) = info.objectForKey(url_key)
                    && let Ok(url) = obj.downcast::<NSURL>()
                    && let Some(path) = url.path()
                {
                    PhotoPickerResult::SelectedPath(PathBuf::from(path.to_string()))
                } else {
                    PhotoPickerResult::Cancelled
                };

                picker.dismissViewControllerAnimated_completion(true, None);
                finish_photo_delegate(self as *const Self as usize, result);
            }

            #[unsafe(method(imagePickerControllerDidCancel:))]
            fn __did_cancel(&self, picker: &UIImagePickerController) {
                picker.dismissViewControllerAnimated_completion(true, None);
                finish_photo_delegate(self as *const Self as usize, PhotoPickerResult::Cancelled);
            }
        }
    );

    impl LuminaImagePickerDelegate {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            // SAFETY: Calling superclass `NSObject::init` on a freshly allocated
            // main-thread instance with initialized `()` ivars.
            #[allow(unsafe_code)]
            unsafe {
                msg_send![super(this), init]
            }
        }
    }

    pub(super) fn present_document_picker(
        window: &impl HasWindowHandle,
        config: &DocumentPickerConfig,
        on_complete: impl FnOnce(PickerResult) + Send + 'static,
    ) -> bool {
        let Some(view_ptr) = extract_ui_view_ptr(window) else {
            on_complete(PickerResult::Unavailable);
            return false;
        };
        let utis = normalize_content_types(&config.content_types);
        let allows_multiple = config.allows_multiple;
        let mut callback = Some(Box::new(on_complete) as DocumentCallback);

        run_on_main(move |mtm| {
            // SAFETY: `window` stays borrowed for this synchronous main-thread call,
            // and `RawWindowHandle::UiKit` guarantees `ui_view` points to a live `UIView`.
            #[allow(unsafe_code)]
            let view = unsafe { &*view_ptr.as_ptr() };
            let Some(ui_window) = view.window() else {
                if let Some(cb) = callback.take() {
                    cb(PickerResult::Unavailable);
                }
                return false;
            };
            let Some(presenter) = topmost_view_controller(&ui_window) else {
                if let Some(cb) = callback.take() {
                    cb(PickerResult::Unavailable);
                }
                return false;
            };

            let ns_utis: Vec<Retained<NSString>> =
                utis.iter().map(|u| NSString::from_str(u)).collect();
            let uti_array = NSArray::from_retained_slice(&ns_utis);

            #[allow(deprecated)]
            let picker = UIDocumentPickerViewController::initWithDocumentTypes_inMode(
                mtm.alloc(),
                &uti_array,
                UIDocumentPickerMode::Import,
            );
            picker.setAllowsMultipleSelection(allows_multiple);

            let delegate = LuminaDocumentPickerDelegate::new(mtm);
            let key = Retained::as_ptr(&delegate) as usize;
            let proto: &ProtocolObject<dyn UIDocumentPickerDelegate> =
                ProtocolObject::from_ref(&*delegate);
            picker.setDelegate(Some(proto));

            if let Some(cb) = callback.take() {
                DOCUMENT_DELEGATES.with(|map| {
                    map.borrow_mut().insert(
                        key,
                        DocumentEntry {
                            _delegate: delegate,
                            callback: cb,
                        },
                    );
                });
            }

            configure_ipad_popover(&picker, &presenter);
            presenter.presentViewController_animated_completion(&picker, true, None);
            true
        })
    }

    pub(super) fn present_photo_picker(
        window: &impl HasWindowHandle,
        on_complete: impl FnOnce(PhotoPickerResult) + Send + 'static,
    ) -> bool {
        let Some(view_ptr) = extract_ui_view_ptr(window) else {
            on_complete(PhotoPickerResult::Unavailable);
            return false;
        };
        let mut callback = Some(Box::new(on_complete) as PhotoCallback);

        run_on_main(move |mtm| {
            #[allow(deprecated)]
            let source = UIImagePickerControllerSourceType::PhotoLibrary;
            if !UIImagePickerController::isSourceTypeAvailable(source, mtm) {
                if let Some(cb) = callback.take() {
                    cb(PhotoPickerResult::Unavailable);
                }
                return false;
            }

            // SAFETY: `window` stays borrowed for this synchronous main-thread call,
            // and `RawWindowHandle::UiKit` guarantees `ui_view` points to a live `UIView`.
            #[allow(unsafe_code)]
            let view = unsafe { &*view_ptr.as_ptr() };
            let Some(ui_window) = view.window() else {
                if let Some(cb) = callback.take() {
                    cb(PhotoPickerResult::Unavailable);
                }
                return false;
            };
            let Some(presenter) = topmost_view_controller(&ui_window) else {
                if let Some(cb) = callback.take() {
                    cb(PhotoPickerResult::Unavailable);
                }
                return false;
            };

            let picker = UIImagePickerController::new(mtm);
            picker.setSourceType(source);

            let delegate = LuminaImagePickerDelegate::new(mtm);
            let key = Retained::as_ptr(&delegate) as usize;
            // SAFETY: `LuminaImagePickerDelegate` conforms to both
            // `UINavigationControllerDelegate` and `UIImagePickerControllerDelegate`.
            #[allow(unsafe_code)]
            unsafe {
                picker.setDelegate(Some(delegate.as_ref()));
            }

            if let Some(cb) = callback.take() {
                PHOTO_DELEGATES.with(|map| {
                    map.borrow_mut().insert(
                        key,
                        PhotoEntry {
                            _delegate: delegate,
                            callback: cb,
                        },
                    );
                });
            }

            configure_ipad_popover(&picker, &presenter);
            presenter.presentViewController_animated_completion(&picker, true, None);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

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
    fn default_document_picker_config_uses_public_item_single_selection() {
        let cfg = DocumentPickerConfig::default();
        assert_eq!(cfg, DocumentPickerConfig::new());
        assert_eq!(cfg.content_types, vec!["public.item".to_string()]);
        assert!(!cfg.allows_multiple);
    }

    #[test]
    fn document_picker_config_builders_compose() {
        let cfg = DocumentPickerConfig::build(|c| {
            c.allows_multiple = true;
            c.content_types = vec!["com.adobe.pdf".to_string()];
        })
        .with(|c| {
            c.content_types.push("public.plain-text".to_string());
        });
        assert!(cfg.allows_multiple);
        assert_eq!(
            cfg.content_types,
            vec!["com.adobe.pdf".to_string(), "public.plain-text".to_string()]
        );

        let fluent = DocumentPickerConfig::new()
            .with_content_types(["public.image", "public.png"])
            .with_allows_multiple(true);
        assert!(fluent.allows_multiple);
        assert_eq!(
            fluent.content_types,
            vec!["public.image".to_string(), "public.png".to_string()]
        );
    }

    #[test]
    fn normalize_content_types_trims_dedups_and_falls_back() {
        let raw = vec![
            " ".to_string(),
            " public.image ".to_string(),
            "".to_string(),
            "com.adobe.pdf".to_string(),
            "public.image".to_string(),
        ];
        assert_eq!(
            normalize_content_types(&raw),
            vec!["public.image".to_string(), "com.adobe.pdf".to_string()]
        );
        assert_eq!(
            normalize_content_types(&[]),
            vec![DEFAULT_DOCUMENT_UTI.to_string()]
        );
        assert_eq!(
            normalize_content_types(&["   ".to_string()]),
            vec![DEFAULT_DOCUMENT_UTI.to_string()]
        );
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_pickers_report_unavailable_and_return_false() {
        let doc_slot = Arc::new(Mutex::new(None));
        let doc_slot_clone = Arc::clone(&doc_slot);
        let doc_ok =
            present_document_picker(&DummyHandle, &DocumentPickerConfig::default(), move |res| {
                if let Ok(mut guard) = doc_slot_clone.lock() {
                    *guard = Some(res);
                }
            });
        assert!(!doc_ok);
        assert_eq!(
            doc_slot.lock().ok().and_then(|g| g.clone()),
            Some(PickerResult::Unavailable)
        );

        let photo_slot = Arc::new(Mutex::new(None));
        let photo_slot_clone = Arc::clone(&photo_slot);
        let photo_ok = present_photo_picker(&DummyHandle, move |res| {
            if let Ok(mut guard) = photo_slot_clone.lock() {
                *guard = Some(res);
            }
        });
        assert!(!photo_ok);
        assert_eq!(
            photo_slot.lock().ok().and_then(|g| g.clone()),
            Some(PhotoPickerResult::Unavailable)
        );
    }
}
