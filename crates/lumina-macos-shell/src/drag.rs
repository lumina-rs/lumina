//! Outbound macOS OS drag-and-drop via `NSView::beginDraggingSessionWithItems:event:source:`.
//!
//! Initiates native AppKit dragging sessions for text, URLs, and local files
//! without swizzling `WinitView` or disturbing `winit`'s event loop. On
//! non-macOS targets [`begin_dragging_session`] is a safe no-op returning `false`.

use std::path::PathBuf;

use raw_window_handle::HasWindowHandle;

/// A single item exported from Lumina into a macOS OS drag-and-drop session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DragItem {
    /// Plain UTF-8 text (`NSPasteboardTypeString`).
    Text(String),
    /// A URL string (`NSPasteboardTypeURL` + plain-text fallback).
    Url(String),
    /// A local filesystem path (`NSURL::fileURLWithPath`).
    File(PathBuf),
}

/// Permitted drop operation advertised by the drag source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DragOperation {
    /// Duplicate the dragged item at the destination (`NSDragOperationCopy`).
    Copy,
    /// Relocate the dragged item to the destination (`NSDragOperationMove`).
    Move,
    /// Create a reference/link at the destination (`NSDragOperationLink`).
    Link,
}

/// Configuration and items for an outbound macOS drag-and-drop session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutboundDragPayload {
    /// Items carried by the dragging session.
    pub items: Vec<DragItem>,
    /// Allowed drop operations (defaults to `[DragOperation::Copy]`).
    pub operations: Vec<DragOperation>,
    /// Optional human-readable label describing the drag payload.
    pub label: Option<String>,
}

impl Default for OutboundDragPayload {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            operations: vec![DragOperation::Copy],
            label: None,
        }
    }
}

impl OutboundDragPayload {
    /// Builds an [`OutboundDragPayload`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut payload = Self::default();
        f(&mut payload);
        payload
    }

    /// Returns a modified copy of `self` after running `f`.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Starts a native macOS outbound drag-and-drop session anchored on `window`.
///
/// Must be called on the AppKit main thread, typically from a pointer-drag or
/// `on_pointer_down` handler. Returns `true` if AppKit started the dragging
/// session; returns `false` on non-macOS targets, off the main thread, when
/// `payload.items` is empty, or when `window` has no AppKit handle.
pub fn begin_dragging_session(
    window: &impl HasWindowHandle,
    payload: &OutboundDragPayload,
) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_drag::begin_dragging_session(window, payload)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, payload);
        false
    }
}

#[cfg(target_os = "macos")]
mod macos_drag {
    use std::cell::{Cell, RefCell};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{
        AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    };
    use objc2_app_kit::{
        NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
        NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSPasteboardItem,
        NSPasteboardType, NSPasteboardTypeString, NSPasteboardTypeURL, NSPasteboardWriting, NSView,
    };
    use objc2_foundation::{
        NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    };
    use raw_window_handle::HasWindowHandle;

    use super::{DragItem, DragOperation, OutboundDragPayload};
    use crate::macos_impl::with_ns_view;

    struct DragSourceIvars {
        mask: Cell<NSDragOperation>,
    }

    define_class!(
        // SAFETY:
        // - Superclass `NSObject` has no subclassing restrictions.
        // - `LuminaDraggingSource` does not implement `Drop`.
        // - Main-thread-only matches `NSDraggingSource`'s AppKit threading contract.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "LuminaDraggingSource"]
        #[ivars = DragSourceIvars]
        struct LuminaDraggingSource;

        unsafe impl NSObjectProtocol for LuminaDraggingSource {}

        unsafe impl NSDraggingSource for LuminaDraggingSource {
            #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
            fn dragging_session_source_operation_mask(
                &self,
                _session: &NSDraggingSession,
                _context: NSDraggingContext,
            ) -> NSDragOperation {
                self.ivars().mask.get()
            }

            #[unsafe(method(draggingSession:endedAtPoint:operation:))]
            fn dragging_session_ended(
                &self,
                _session: &NSDraggingSession,
                _screen_point: NSPoint,
                _operation: NSDragOperation,
            ) {
                ACTIVE_DRAG_SOURCE.with(|slot| {
                    *slot.borrow_mut() = None;
                });
            }
        }
    );

    impl LuminaDraggingSource {
        fn new(mtm: MainThreadMarker, mask: NSDragOperation) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(DragSourceIvars {
                mask: Cell::new(mask),
            });
            // SAFETY: Standard `-[NSObject init]` call on a freshly allocated instance.
            #[allow(unsafe_code)]
            unsafe {
                msg_send![super(this), init]
            }
        }
    }

    // Keeps the active `NSDraggingSource` alive until AppKit fires
    // `draggingSession:endedAtPoint:operation:` (or another drag starts).
    thread_local! {
        static ACTIVE_DRAG_SOURCE: RefCell<Option<Retained<LuminaDraggingSource>>> =
            const { RefCell::new(None) };
    }

    fn pb_type_string() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypeString
        }
    }

    fn pb_type_url() -> &'static NSPasteboardType {
        // SAFETY: Immutable AppKit extern static constant.
        #[allow(unsafe_code)]
        unsafe {
            NSPasteboardTypeURL
        }
    }

    pub(crate) fn operations_to_mask(ops: &[DragOperation]) -> NSDragOperation {
        let mut mask = NSDragOperation::None;
        for op in ops {
            match op {
                DragOperation::Copy => mask |= NSDragOperation::Copy,
                DragOperation::Move => mask |= NSDragOperation::Move,
                DragOperation::Link => mask |= NSDragOperation::Link,
            }
        }
        if mask == NSDragOperation::None {
            NSDragOperation::Copy
        } else {
            mask
        }
    }

    fn drag_preview_image(item: &DragItem) -> Retained<NSImage> {
        let symbol_name = match item {
            DragItem::Text(_) => "doc.text",
            DragItem::Url(_) => "link",
            DragItem::File(_) => "doc",
        };
        let ns_name = NSString::from_str(symbol_name);
        if let Some(img) =
            NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns_name, None)
        {
            img.setSize(NSSize::new(32.0, 32.0));
            return img;
        }
        NSImage::initWithSize(NSImage::alloc(), NSSize::new(32.0, 32.0))
    }

    fn resolve_drag_event(view: &NSView, mtm: MainThreadMarker) -> Option<Retained<NSEvent>> {
        let app = NSApplication::sharedApplication(mtm);
        if let Some(current) = app.currentEvent() {
            let ty = current.r#type();
            if matches!(
                ty,
                NSEventType::LeftMouseDown
                    | NSEventType::LeftMouseDragged
                    | NSEventType::RightMouseDown
                    | NSEventType::RightMouseDragged
                    | NSEventType::OtherMouseDown
                    | NSEventType::OtherMouseDragged
            ) {
                return Some(current);
            }
        }

        let ns_window = view.window()?;
        let location = ns_window.mouseLocationOutsideOfEventStream();
        let window_number = ns_window.windowNumber();
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseDragged,
            location,
            NSEventModifierFlags::empty(),
            0.0,
            window_number,
            None,
            0,
            1,
            1.0,
        )
    }

    fn build_dragging_item(
        item: &DragItem,
        origin: NSPoint,
        index: usize,
    ) -> Retained<NSDraggingItem> {
        let writer: Retained<ProtocolObject<dyn NSPasteboardWriting>> = match item {
            DragItem::Text(text) => {
                let pb_item = NSPasteboardItem::new();
                let ns = NSString::from_str(text);
                pb_item.setString_forType(&ns, pb_type_string());
                ProtocolObject::from_retained(pb_item)
            }
            DragItem::Url(url) => {
                let pb_item = NSPasteboardItem::new();
                let ns = NSString::from_str(url);
                pb_item.setString_forType(&ns, pb_type_url());
                pb_item.setString_forType(&ns, pb_type_string());
                ProtocolObject::from_retained(pb_item)
            }
            DragItem::File(path) => {
                let ns_path = NSString::from_str(&path.to_string_lossy());
                let url = NSURL::fileURLWithPath(&ns_path);
                ProtocolObject::from_retained(url)
            }
        };

        let dragging_item =
            NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
        let offset = (index as f64) * 6.0;
        let frame = NSRect::new(
            NSPoint::new(origin.x - 16.0 + offset, origin.y - 16.0 - offset),
            NSSize::new(32.0, 32.0),
        );
        let image = drag_preview_image(item);
        let contents: &AnyObject = image.as_ref();
        // SAFETY: `contents` is a valid, live `NSImage` as required by AppKit's
        // `-[NSDraggingItem setDraggingFrame:contents:]` contract.
        #[allow(unsafe_code)]
        unsafe {
            dragging_item.setDraggingFrame_contents(frame, Some(contents));
        }
        dragging_item
    }

    pub(super) fn begin_dragging_session(
        window: &impl HasWindowHandle,
        payload: &OutboundDragPayload,
    ) -> bool {
        if payload.items.is_empty() {
            return false;
        }
        with_ns_view(window, |view, mtm| {
            let Some(event) = resolve_drag_event(view, mtm) else {
                return false;
            };
            let loc_in_window = event.locationInWindow();
            let loc_in_view = view.convertPoint_fromView(loc_in_window, None);

            let dragging_items: Vec<Retained<NSDraggingItem>> = payload
                .items
                .iter()
                .enumerate()
                .map(|(idx, item)| build_dragging_item(item, loc_in_view, idx))
                .collect();
            let ns_items = NSArray::from_retained_slice(&dragging_items);

            let mask = operations_to_mask(&payload.operations);
            let source = LuminaDraggingSource::new(mtm, mask);
            let source_proto = ProtocolObject::from_ref(&*source);
            ACTIVE_DRAG_SOURCE.with(|slot| {
                *slot.borrow_mut() = Some(source.clone());
            });

            let _session =
                view.beginDraggingSessionWithItems_event_source(&ns_items, &event, source_proto);
            true
        })
        .unwrap_or(false)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn drag_operation_mask_defaults_to_copy_and_combines_flags() {
            assert_eq!(operations_to_mask(&[]), NSDragOperation::Copy);
            assert_eq!(
                operations_to_mask(&[DragOperation::Copy, DragOperation::Move]),
                NSDragOperation::Copy | NSDragOperation::Move
            );
            assert_eq!(
                operations_to_mask(&[DragOperation::Link]),
                NSDragOperation::Link
            );
        }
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
    fn outbound_drag_payload_defaults_and_unavailable_handle() {
        let empty = OutboundDragPayload::default();
        assert!(empty.items.is_empty());
        assert_eq!(empty.operations, vec![DragOperation::Copy]);
        assert!(!begin_dragging_session(&DummyHandle, &empty));

        let payload = OutboundDragPayload::build(|p| {
            p.items.push(DragItem::Text("hello".to_string()));
            p.items
                .push(DragItem::Url("https://lumina-rs.org".to_string()));
            p.label = Some("Lumina item".to_string());
        });
        assert_eq!(payload.items.len(), 2);
        assert!(!begin_dragging_session(&DummyHandle, &payload));
    }
}
