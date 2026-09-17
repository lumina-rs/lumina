//! Internal view-to-view drag and drop.
//!
//! This module provides the public types for drag-and-drop operations between
//! views within a Lumina application. It is distinct from [`super::file_drop`],
//! which handles OS-level file drops from external applications.
//!
//! # Quick Start
//!
//! ```ignore
//! use lumina::{View, DragData, EventResult, StyleOverride, Color};
//! use lumina::drag::accepts;
//!
//! // Define your payload type
//! #[derive(Debug, Clone)]
//! struct WidgetId(u32);
//!
//! // Drag source
//! View::new()
//!     .text("Drag me")
//!     .draggable(DragData::new(WidgetId(42)))
//!
//! // Drop target
//! View::new()
//!     .text("Drop here")
//!     .drop_target(accepts::<WidgetId>())
//!     .drag_over_style(StyleOverride::new().border_color(Color::BLUE))
//!     .on_drop(|data, _x, _y| {
//!         if let Some(id) = data.get::<WidgetId>() {
//!             println!("Dropped widget {}", id.0);
//!         }
//!         EventResult::Consume
//!     })
//! ```
//!
//! # Architecture
//!
//! The drag system is split into two layers:
//!
//! - **Public types** (this module): `DragData`, `DragState`, `DropResult`,
//!   `DragEffect`, `DragConfig`, `DragSource`, `DropTarget`. These are what
//!   framework authors interact with via `View` builder methods.
//!
//! - **State machine** (`layout::drag`): `DragInteraction` manages the lifecycle
//!   internally within `ViewTree`. Framework authors never touch it directly.

use std::any::{Any, TypeId};
use std::rc::Rc;

use crate::api::events::EventResult;
use crate::api::style::StyleOverride;
use crate::api::view::ViewId;

// ==========================================================================
// DragData — type-erased payload
// ==========================================================================

/// Type-erased payload attached to a drag operation.
///
/// Wraps any `'static` type in a reference-counted pointer for cheap cloning.
/// Use [`get`](Self::get) to downcast back to the concrete type.
///
/// # Example
///
/// ```
/// use lumina::DragData;
///
/// let data = DragData::new(42u32);
/// assert_eq!(data.get::<u32>(), Some(&42));
/// assert_eq!(data.get::<String>(), None);
/// assert_eq!(data.type_name(), "u32");
/// ```
pub struct DragData {
    type_id: TypeId,
    type_name: &'static str,
    data: Rc<dyn Any>,
}

impl DragData {
    /// Creates drag data wrapping any `'static` type.
    pub fn new<T: Any + 'static>(data: T) -> Self {
        Self {
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            data: Rc::new(data),
        }
    }

    /// Attempts to downcast to a concrete type.
    ///
    /// Returns `None` if the stored type doesn't match `T`.
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.data.downcast_ref()
    }

    /// Returns the `TypeId` of the stored payload.
    ///
    /// Useful for acceptance predicates that check type compatibility.
    pub fn type_id(&self) -> TypeId {
        self.type_id
    }

    /// Returns the human-readable type name (for debugging/tracing).
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }
}

impl Clone for DragData {
    fn clone(&self) -> Self {
        Self {
            type_id: self.type_id,
            type_name: self.type_name,
            data: Rc::clone(&self.data),
        }
    }
}

impl std::fmt::Debug for DragData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragData")
            .field("type_name", &self.type_name)
            .finish()
    }
}

// ==========================================================================
// DragState — current state of the drag system
// ==========================================================================

/// Current phase of the drag system, queryable by framework authors.
///
/// Use [`ViewTree::drag_phase()`] to check the current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DragState {
    /// No drag in progress.
    #[default]
    Idle,
    /// Pointer is down on a draggable view but hasn't moved past the threshold.
    Pending,
    /// Actively dragging.
    Active,
}

// ==========================================================================
// DropResult — how a drag ended
// ==========================================================================

/// How a drag operation ended.
#[derive(Debug)]
pub enum DropResult {
    /// Successfully dropped on a valid target.
    Dropped {
        /// The drop target view.
        target_id: ViewId,
        /// Drop position in window coordinates.
        x: f32,
        /// Drop position in window coordinates.
        y: f32,
    },
    /// Drag was cancelled (Escape key, or dropped outside a valid target).
    Cancelled,
}

// ==========================================================================
// DragEffect — cursor feedback
// ==========================================================================

/// The semantic effect of the current drag operation.
///
/// Determines which cursor icon is shown during drag:
/// - `Move` → `CursorStyle::Grabbing`
/// - `Copy` → `CursorStyle::Copy`
/// - `None` → `CursorStyle::NoDrop`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DragEffect {
    /// Move the dragged item to the target.
    #[default]
    Move,
    /// Copy the dragged item to the target.
    Copy,
    /// No valid drop target — cursor shows "not allowed."
    None,
}

// ==========================================================================
// DragEvent — lifecycle events
// ==========================================================================

/// Lifecycle event emitted during a drag operation.
///
/// Framework authors can observe these for global drag monitoring
/// (e.g., showing a drag preview overlay).
#[derive(Debug)]
#[allow(dead_code)] // Fields used by framework authors, not internally
pub enum DragEvent {
    /// Drag threshold exceeded — drag is now active.
    Started {
        /// The drag source view.
        source_id: ViewId,
        /// Current cursor position.
        x: f32,
        /// Current cursor position.
        y: f32,
    },
    /// Cursor moved during an active drag.
    Moved {
        /// Current cursor position.
        x: f32,
        /// Current cursor position.
        y: f32,
        /// The drop target currently under the cursor, if any.
        over_target: Option<ViewId>,
    },
    /// Cursor entered a valid drop target's bounds.
    EnteredTarget {
        /// The drop target view.
        target_id: ViewId,
    },
    /// Cursor left a valid drop target's bounds.
    LeftTarget {
        /// The drop target view that was left.
        target_id: ViewId,
    },
    /// Drag operation ended.
    Ended(DropResult),
}

// ==========================================================================
// Acceptance predicate
// ==========================================================================

/// Returns a predicate that accepts drag data containing type `T`.
///
/// Use this with [`View::drop_target()`] for simple type-based acceptance:
///
/// ```ignore
/// use lumina::drag::accepts;
///
/// View::new()
///     .drop_target(accepts::<WidgetId>())
/// ```
pub fn accepts<T: 'static>() -> impl Fn(&DragData) -> bool {
    let target_type = TypeId::of::<T>();
    move |data: &DragData| data.type_id() == target_type
}

// ==========================================================================
// DragSource / DropTarget / DragConfig
// ==========================================================================

/// Registration data for a drag source.
pub struct DragSource {
    /// The payload to attach to the drag operation.
    pub data: DragData,
    /// Minimum pointer movement (in logical pixels) before the drag activates.
    /// Default: 5.0.
    pub threshold: f32,
}

/// Type alias for drop acceptance predicates.
pub type AcceptsFn = Box<dyn Fn(&DragData) -> bool>;

/// Type alias for drag start callbacks.
pub type DragStartHandler = Box<dyn Fn(&DragData) -> EventResult>;

/// Type alias for drop callbacks.
pub type DropHandler = Box<dyn Fn(DragData, f32, f32) -> EventResult>;

/// Type alias for drag enter callbacks.
pub type DragEnterHandler = Box<dyn Fn(&DragData) -> EventResult>;

/// Type alias for drag leave callbacks.
pub type DragLeaveHandler = Box<dyn Fn() -> EventResult>;

/// Registration data for a drop target.
pub struct DropTarget {
    /// Predicate determining whether this target accepts the given payload.
    pub accepts: AcceptsFn,
}

/// Combined drag-and-drop configuration for a view.
///
/// Stored as `Option<Box<DragConfig>>` on [`View`] to avoid bloating
/// the common case (most views are neither drag sources nor drop targets).
pub struct DragConfig {
    /// If set, this view is a drag source.
    pub source: Option<DragSource>,
    /// If set, this view is a drop target.
    pub target: Option<DropTarget>,
    /// Style override applied when a valid drag hovers over this drop target.
    pub drag_over_style: Option<StyleOverride>,
    /// Called when a drag starts from this source.
    pub on_drag_start: Option<DragStartHandler>,
    /// Called when a payload is dropped on this target.
    pub on_drop: Option<DropHandler>,
    /// Called when a drag enters this drop target.
    pub on_drag_enter: Option<DragEnterHandler>,
    /// Called when a drag leaves this drop target.
    pub on_drag_leave: Option<DragLeaveHandler>,
}

impl DragConfig {
    /// Creates an empty drag config.
    pub(crate) fn new() -> Self {
        Self {
            source: None,
            target: None,
            drag_over_style: None,
            on_drag_start: None,
            on_drop: None,
            on_drag_enter: None,
            on_drag_leave: None,
        }
    }

    /// Fires the `on_drag_start` handler with this config's source data and
    /// returns whether the drag may start: `false` only when the handler
    /// returns [`EventResult::Propagate`].
    ///
    /// Without a handler, or without a `source` (an empty handler slot on a
    /// view that isn't a drag source is a malformed-but-tolerated state), the
    /// drag starts.
    pub(crate) fn fire_on_drag_start(&self) -> bool {
        match (&self.on_drag_start, &self.source) {
            (Some(handler), Some(source)) => handler(&source.data) != EventResult::Propagate,
            _ => true,
        }
    }

    /// Fires the `on_drag_enter` handler with the dragged payload. No-op if
    /// the handler is unset.
    pub(crate) fn fire_on_drag_enter(&self, data: &DragData) {
        if let Some(ref handler) = self.on_drag_enter {
            let _ = handler(data);
        }
    }

    /// Fires the `on_drag_leave` handler. No-op if the handler is unset.
    pub(crate) fn fire_on_drag_leave(&self) {
        if let Some(ref handler) = self.on_drag_leave {
            let _ = handler();
        }
    }

    /// Fires the `on_drop` handler with the dropped payload and drop point.
    /// No-op if the handler is unset.
    pub(crate) fn fire_on_drop(&self, data: DragData, x: f32, y: f32) {
        if let Some(ref handler) = self.on_drop {
            let _ = handler(data, x, y);
        }
    }
}

impl std::fmt::Debug for DragConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragConfig")
            .field("has_source", &self.source.is_some())
            .field("has_target", &self.target.is_some())
            .field("has_drag_over_style", &self.drag_over_style.is_some())
            .field("has_on_drag_start", &self.on_drag_start.is_some())
            .field("has_on_drop", &self.on_drop.is_some())
            .field("has_on_drag_enter", &self.on_drag_enter.is_some())
            .field("has_on_drag_leave", &self.on_drag_leave.is_some())
            .finish()
    }
}

impl std::fmt::Debug for DragSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragSource")
            .field("data", &self.data)
            .field("threshold", &self.threshold)
            .finish()
    }
}

impl std::fmt::Debug for DropTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DropTarget")
            .field("accepts", &"<fn>")
            .finish()
    }
}

// ==========================================================================
// Default threshold
// ==========================================================================

/// Default drag threshold in logical pixels.
///
/// The pointer must move at least this far from the initial press point
/// before a drag is activated. This prevents accidental drags on clicks.
pub const DEFAULT_DRAG_THRESHOLD: f32 = 5.0;

// ==========================================================================
// Tests
// ==========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_data_new_and_get() {
        let data = DragData::new(42u32);
        assert_eq!(data.get::<u32>(), Some(&42));
    }

    #[test]
    fn drag_data_get_wrong_type_returns_none() {
        let data = DragData::new(42u32);
        assert_eq!(data.get::<String>(), None);
    }

    #[test]
    fn drag_data_type_id() {
        let data = DragData::new(42u32);
        assert_eq!(data.type_id(), TypeId::of::<u32>());
    }

    #[test]
    fn drag_data_type_name() {
        let data = DragData::new(42u32);
        assert_eq!(data.type_name(), "u32");
    }

    #[test]
    fn drag_data_clone_shares_inner() {
        let data = DragData::new(String::from("hello"));
        let cloned = data.clone();
        assert_eq!(cloned.get::<String>(), Some(&String::from("hello")));
        assert_eq!(data.type_id(), cloned.type_id());
        // Both point to same Rc
        assert!(Rc::ptr_eq(&data.data, &cloned.data));
    }

    #[test]
    fn drag_data_debug() {
        let data = DragData::new(42u32);
        let debug = format!("{:?}", data);
        assert!(debug.contains("DragData"));
        assert!(debug.contains("u32"));
    }

    #[test]
    fn drag_data_with_struct() {
        #[derive(Debug, PartialEq)]
        struct MyPayload {
            id: u32,
            name: String,
        }

        let payload = MyPayload {
            id: 1,
            name: "test".into(),
        };
        let data = DragData::new(payload);
        let retrieved = data.get::<MyPayload>().unwrap();
        assert_eq!(retrieved.id, 1);
        assert_eq!(retrieved.name, "test");
    }

    #[test]
    fn accepts_matching_type() {
        let predicate = accepts::<u32>();
        let data = DragData::new(42u32);
        assert!(predicate(&data));
    }

    #[test]
    fn accepts_non_matching_type() {
        let predicate = accepts::<String>();
        let data = DragData::new(42u32);
        assert!(!predicate(&data));
    }

    #[test]
    fn accepts_with_custom_struct() {
        struct Foo;
        struct Bar;

        let predicate = accepts::<Foo>();
        assert!(predicate(&DragData::new(Foo)));
        assert!(!predicate(&DragData::new(Bar)));
    }

    #[test]
    fn drag_phase_default_is_idle() {
        assert_eq!(DragState::default(), DragState::Idle);
    }

    #[test]
    fn drag_effect_default_is_move() {
        assert_eq!(DragEffect::default(), DragEffect::Move);
    }

    #[test]
    fn drag_config_new_is_empty() {
        let config = DragConfig::new();
        assert!(config.source.is_none());
        assert!(config.target.is_none());
        assert!(config.drag_over_style.is_none());
        assert!(config.on_drag_start.is_none());
        assert!(config.on_drop.is_none());
        assert!(config.on_drag_enter.is_none());
        assert!(config.on_drag_leave.is_none());
    }

    #[test]
    fn drag_config_debug() {
        let config = DragConfig::new();
        let debug = format!("{:?}", config);
        assert!(debug.contains("DragConfig"));
        assert!(debug.contains("has_source"));
    }

    #[test]
    fn drag_source_debug() {
        let source = DragSource {
            data: DragData::new(42u32),
            threshold: 5.0,
        };
        let debug = format!("{:?}", source);
        assert!(debug.contains("DragSource"));
        assert!(debug.contains("threshold"));
    }

    #[test]
    fn drop_target_debug() {
        let target = DropTarget {
            accepts: Box::new(accepts::<u32>()),
        };
        let debug = format!("{:?}", target);
        assert!(debug.contains("DropTarget"));
    }

    #[test]
    fn default_drag_threshold_is_five() {
        assert_eq!(DEFAULT_DRAG_THRESHOLD, 5.0);
    }

    #[test]
    fn drop_result_dropped_debug() {
        let result = DropResult::Dropped {
            target_id: ViewId(1),
            x: 100.0,
            y: 200.0,
        };
        let debug = format!("{:?}", result);
        assert!(debug.contains("Dropped"));
    }

    #[test]
    fn drop_result_cancelled_debug() {
        let result = DropResult::Cancelled;
        let debug = format!("{:?}", result);
        assert!(debug.contains("Cancelled"));
    }

    #[test]
    fn drag_event_debug() {
        let event = DragEvent::Started {
            source_id: ViewId(1),
            x: 10.0,
            y: 20.0,
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("Started"));
    }

    #[test]
    fn drag_event_entered_target_debug() {
        let event = DragEvent::EnteredTarget {
            target_id: ViewId(2),
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("EnteredTarget"));
    }

    #[test]
    fn drag_event_left_target_debug() {
        let event = DragEvent::LeftTarget {
            target_id: ViewId(2),
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("LeftTarget"));
    }

    #[test]
    fn drag_event_moved_debug() {
        let event = DragEvent::Moved {
            x: 50.0,
            y: 60.0,
            over_target: Some(ViewId(3)),
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("Moved"));
    }

    #[test]
    fn drag_event_ended_debug() {
        let event = DragEvent::Ended(DropResult::Cancelled);
        let debug = format!("{:?}", event);
        assert!(debug.contains("Ended"));
    }
}
