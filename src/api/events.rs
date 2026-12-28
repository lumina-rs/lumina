//! Event types for interactive UI.
//!
//! This module provides event types for handling user input:
//! - [`PointerEvent`]: Mouse, touch, and pen events with position and modifier context
//! - [`KeyEvent`]: Keyboard events with key and modifier information
//! - [`ScrollEvent`]: Scroll/wheel events with delta information
//! - [`EventResult`]: Return type for handlers to control propagation and capture
//! - [`Modifiers`]: Modifier key state (shift, ctrl, alt, meta)
//! - [`PointerType`]: Distinguishes mouse, touch, and pen input

use super::shortcuts::Key;

/// Pointer/mouse events with full context.
///
/// Represents mouse, touch, and pen input events with position in logical
/// coordinates, button information, click count for multi-click detection,
/// and modifier key state.
///
/// # Example
///
/// ```ignore
/// View::new()
///     .on_click_event(|e: &PointerEvent| {
///         println!("Clicked at ({}, {})", e.x, e.y);
///         if e.click_count >= 2 {
///             println!("Double click!");
///         }
///         EventResult::Consume
///     })
/// ```
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct PointerEvent {
    /// X position in logical (window) coordinates.
    pub x: f32,
    /// Y position in logical (window) coordinates.
    pub y: f32,
    /// X position relative to the receiving view's bounds.
    ///
    /// This is set by ViewTree when dispatching events to handlers.
    /// For a view with bounds (100, 50, 200, 100), a click at window (150, 75)
    /// would have local_x = 50.
    pub local_x: f32,
    /// Y position relative to the receiving view's bounds.
    ///
    /// This is set by ViewTree when dispatching events to handlers.
    /// For a view with bounds (100, 50, 200, 100), a click at window (150, 75)
    /// would have local_y = 25.
    pub local_y: f32,
    /// Which button (0 = left/primary, 1 = right/secondary, 2 = middle).
    pub button: u8,
    /// Click count for multi-click detection (1 = single, 2 = double, 3 = triple).
    ///
    /// ViewTree tracks timing internally using the system double-click interval.
    pub click_count: u8,
    /// Pointer type for distinguishing mouse/touch/pen input.
    pub pointer_type: PointerType,
    /// Active modifier keys.
    pub modifiers: Modifiers,
    /// Bitmask of currently held mouse buttons.
    ///
    /// Bit 0 = left/primary, bit 1 = right/secondary, bit 2 = middle.
    /// Set by ViewTree from tracked button state. Useful for drag detection
    /// in widgets that rebuild during drag (e.g., sliders).
    pub buttons_down: u8,
    /// Width of the receiving view in logical pixels.
    ///
    /// Set by ViewTree when dispatching events. Useful for widgets that need
    /// to map pointer position to a normalized value (e.g., sliders).
    pub view_width: f32,
    /// Height of the receiving view in logical pixels.
    ///
    /// Set by ViewTree when dispatching events.
    pub view_height: f32,
    /// Width of the receiving view's parent in logical pixels.
    ///
    /// Set by ViewTree when dispatching events. Useful for child views
    /// that need to map pointer position relative to their parent's bounds
    /// (e.g., split view dividers that need the container size for ratio
    /// computation).
    ///
    /// Zero if the receiving view is the root or parent bounds are unavailable.
    pub parent_width: f32,
    /// Height of the receiving view's parent in logical pixels.
    ///
    /// Set by ViewTree when dispatching events.
    ///
    /// Zero if the receiving view is the root or parent bounds are unavailable.
    pub parent_height: f32,
    /// Uniform painted scale factor of the receiving view (window logical
    /// pixels per view layout unit).
    ///
    /// Set by `ViewTree` when dispatching events, folding ancestor
    /// [`Style::content_fit`](crate::Style::content_fit),
    /// [`Style::subtree_scale`](crate::Style::subtree_scale), per-node
    /// [`NodeTransform`](crate::layout::NodeTransform)s, and tree render
    /// transforms. Useful for converting window-space pointer deltas
    /// (`e.x - start_x`) into the view's own layout coordinate units (`dx / e.scale`).
    ///
    /// Defaults to `1.0`.
    pub scale: f32,
}

impl Default for PointerEvent {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            local_x: 0.0,
            local_y: 0.0,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::default(),
            modifiers: Modifiers::default(),
            buttons_down: 0,
            view_width: 0.0,
            view_height: 0.0,
            parent_width: 0.0,
            parent_height: 0.0,
            scale: 1.0,
        }
    }
}

impl PointerEvent {
    /// Creates a new pointer event at the given position.
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            ..Default::default()
        }
    }

    /// Sets the button for this event.
    pub fn with_button(mut self, button: u8) -> Self {
        self.button = button;
        self
    }

    /// Sets the click count for this event.
    pub fn with_click_count(mut self, count: u8) -> Self {
        self.click_count = count;
        self
    }

    /// Sets the pointer type for this event.
    pub fn with_pointer_type(mut self, pointer_type: PointerType) -> Self {
        self.pointer_type = pointer_type;
        self
    }

    /// Sets the modifiers for this event.
    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// Sets the painted scale factor for this event.
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

/// Type of pointer device.
///
/// Used to distinguish between mouse, touch, and pen input when handling
/// pointer events, allowing for input-specific behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PointerType {
    /// Mouse pointer input.
    #[default]
    Mouse,
    /// Touch input (finger on touchscreen).
    Touch,
    /// Pen/stylus input.
    Pen,
    /// Keyboard activation (Enter/Space on focused element).
    Keyboard,
}

/// Result of handling an event.
///
/// Event handlers return `EventResult` to control propagation and pointer capture.
/// This follows the API design standards (see `docs/API_DESIGN_STANDARDS.md`) of using
/// a simple enum rather than a struct with booleans.
///
/// # Propagation
///
/// An event a view does not handle — no handler, or [`Propagate`](Self::Propagate) —
/// continues to the view's parent; any other result stops it.
///
/// - **Presses** walk up from the view under the pointer. The first view whose
///   `on_pointer_down` handles the press, or that has a click handler or is a
///   drag source, owns it: the owner gets the release, the click and the drag.
///   Views with none of these (labels, tooltip triggers, hover-styled boxes)
///   are transparent.
/// - **Clicks** fire on the owner when the release lands inside it and bubble
///   up from there — unless the owner consumed the press, in which case the
///   click stays with it. Clicks are the primary button's alone.
/// - **Releases and moves** bubble from the owner, or from the view under the
///   pointer; a view holding capture receives them alone.
/// - **Hover** covers every interactive view the pointer is inside;
///   `on_mouse_enter` and `on_mouse_leave` fire per view and do not propagate.
/// - **Scrolls** walk the scrollers under the pointer until one consumes, and a
///   gesture stays with the scroller that took it.
/// - **Keys** go to the focused view, then its ancestors. A Space or Enter
///   nothing consumed activates the focused view with a click that bubbles.
///   IME stays with the focused view.
///
/// `docs/reference/EVENT_DISPATCH.md` in the repository has the full rules.
///
/// # Example
///
/// ```ignore
/// // Consume event to stop propagation
/// View::new().on_click(|| {})
///
/// // Capture pointer for drag operations
/// View::new().on_pointer_down(|_| EventResult::ConsumeAndCapture)
///
/// // Release capture when done dragging
/// View::new().on_pointer_up(|_| EventResult::Release)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum EventResult {
    /// Event was not handled, continue propagation.
    #[default]
    Propagate,
    /// Event was handled, stop propagation.
    Consume,
    /// Event was handled, capture all future pointer events to this view.
    ///
    /// Use this when starting drag operations so that the view continues
    /// receiving events even when the pointer leaves its bounds.
    ConsumeAndCapture,
    /// Release pointer capture (only meaningful if currently captured).
    ///
    /// Use this when ending drag operations to restore normal hit testing.
    Release,
}

/// Keyboard events.
///
/// Represents key down, key up, and character input events with modifier state.
/// Uses the same `Key` type as the keyboard shortcut system.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum KeyEvent {
    /// A key was pressed down.
    Down {
        /// The key that was pressed.
        key: Key,
        /// Active modifier keys.
        modifiers: Modifiers,
    },
    /// A key was released.
    Up {
        /// The key that was released.
        key: Key,
        /// Active modifier keys.
        modifiers: Modifiers,
    },
    /// A character was typed (after keyboard layout processing).
    ///
    /// This is useful for text input where you need the actual character
    /// rather than the physical key.
    Char {
        /// The character that was typed.
        ch: char,
        /// Active modifier keys.
        modifiers: Modifiers,
    },
}

impl KeyEvent {
    /// Creates a key down event.
    pub fn down(key: Key, modifiers: Modifiers) -> Self {
        Self::Down { key, modifiers }
    }

    /// Creates a key up event.
    pub fn up(key: Key, modifiers: Modifiers) -> Self {
        Self::Up { key, modifiers }
    }

    /// Creates a character event.
    pub fn char(ch: char, modifiers: Modifiers) -> Self {
        Self::Char { ch, modifiers }
    }

    /// Returns the modifiers for this event.
    pub fn modifiers(&self) -> Modifiers {
        match self {
            Self::Down { modifiers, .. } => *modifiers,
            Self::Up { modifiers, .. } => *modifiers,
            Self::Char { modifiers, .. } => *modifiers,
        }
    }

    /// Returns the key if this is a Down or Up event.
    pub fn key(&self) -> Option<Key> {
        match self {
            Self::Down { key, .. } => Some(*key),
            Self::Up { key, .. } => Some(*key),
            Self::Char { .. } => None,
        }
    }
}

/// Scroll events.
///
/// Represents scroll wheel or trackpad scroll events with delta information.
/// Critical for scrollable containers.
///
/// # Example
///
/// ```ignore
/// let scroll_offset = Signal::new(0.0);
///
/// View::new()
///     .on_scroll({
///         let offset = scroll_offset.clone();
///         move |e| {
///             offset.update(|v| *v = (*v + e.delta_y).max(0.0));
///             EventResult::Consume
///         }
///     })
/// ```
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct ScrollEvent {
    /// X position where scroll occurred (logical coordinates).
    pub x: f32,
    /// Y position where scroll occurred (logical coordinates).
    pub y: f32,
    /// Horizontal scroll delta in logical pixels (positive = scroll right).
    ///
    /// Discrete mouse-wheel `LineDelta` events are already converted to logical
    /// pixels via [`ViewTree::line_delta_multiplier`](crate::layout::ViewTree::line_delta_multiplier)
    /// before this event is dispatched; do not multiply by a line height again.
    pub delta_x: f32,
    /// Vertical scroll delta in logical pixels. Positive scrolls *up*, toward
    /// the content's top; negative scrolls down. The OS natural-scroll
    /// preference is already folded into the sign, and discrete mouse-wheel
    /// `LineDelta` events are already scaled into logical pixels via
    /// [`ViewTree::line_delta_multiplier`](crate::layout::ViewTree::line_delta_multiplier).
    ///
    /// Its sign convention is easy to invert by accident. When deciding scroll
    /// *direction*, prefer [`scroll_up_amount`](Self::scroll_up_amount), which
    /// names the convention, over reading this field directly.
    pub delta_y: f32,
    /// Whether this event came from a continuous pixel-precise device
    /// (trackpad/touch, `true`) or a discrete stepped mouse wheel (`false`).
    ///
    /// Both `delta_x` and `delta_y` are **always in logical pixels** regardless
    /// of this flag (discrete wheel line deltas are pre-scaled by
    /// [`ViewTree::line_delta_multiplier`](crate::layout::ViewTree::line_delta_multiplier)).
    /// Use `precise` only for input-shape behavior such as momentum physics,
    /// zoom snapping, or discrete numeric steppers — never to rescale deltas
    /// by a line height.
    pub precise: bool,
    /// Phase of the scroll gesture lifecycle.
    ///
    /// On platforms that support it (macOS trackpad, precision touchpads on Windows),
    /// this indicates where in the gesture lifecycle this event falls. Use this to
    /// determine when to start momentum scrolling (after `Ended`) or when the OS
    /// is providing its own momentum events.
    ///
    /// Defaults to `ScrollPhase::Unknown` for mouse wheel events and platforms
    /// that don't report phases.
    pub phase: ScrollPhase,
    /// True if this event is OS-provided post-lift momentum rather than an active
    /// finger drag.
    ///
    /// This is a *capability* signal, not a platform one — a consumer reads it the
    /// same way regardless of which OS produced the event. Input sources that emit
    /// their own momentum stream after finger-lift set it; sources that don't leave
    /// it `false`, and the consumer supplies its own momentum from estimated
    /// velocity instead. A scroll container should *stop* feeding deltas into an
    /// already-overscrolled edge once `momentum` is true, letting the bounce spring
    /// take over instead of accumulating past the edge.
    ///
    /// Where the platform doesn't expose it directly it is reconstructed from the
    /// event lifecycle (see the winit layer). macOS is that case today — winit
    /// collapses `NSEvent.momentumPhase` into plain `TouchPhase`, discarding the
    /// field that would name it — but the reconstruction keys on event *shape*, so
    /// any source emitting the same shape is handled identically; nothing branches
    /// on the OS. Defaults to `false`.
    pub momentum: bool,
    /// Active modifier keys.
    pub modifiers: Modifiers,
}

impl Default for ScrollEvent {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            delta_x: 0.0,
            delta_y: 0.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        }
    }
}

impl ScrollEvent {
    /// Creates a new scroll event at the given position.
    pub fn new(x: f32, y: f32, delta_x: f32, delta_y: f32) -> Self {
        Self {
            x,
            y,
            delta_x,
            delta_y,
            ..Default::default()
        }
    }

    /// Marks this scroll event as precise (trackpad-style).
    pub fn with_precise(mut self, precise: bool) -> Self {
        self.precise = precise;
        self
    }

    /// Sets the scroll phase for this event.
    pub fn with_phase(mut self, phase: ScrollPhase) -> Self {
        self.phase = phase;
        self
    }

    /// Marks this scroll event as OS-provided momentum (post finger-lift).
    pub fn with_momentum(mut self, momentum: bool) -> Self {
        self.momentum = momentum;
        self
    }

    /// Sets the modifiers for this event.
    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// Vertical scroll intent in document space: positive scrolls toward the
    /// content's top ("scroll up"), negative toward the bottom. The OS
    /// natural-scroll preference is already resolved into the sign.
    ///
    /// Prefer this over reading [`delta_y`](Self::delta_y) directly when
    /// deciding direction; `delta_y` is a raw platform value whose sign
    /// convention is easy to invert by accident. A scroll container moves its
    /// offset *opposite* the scroll direction, so it reads
    /// `apply_delta(-event.scroll_up_amount())`.
    pub fn scroll_up_amount(&self) -> f32 {
        self.delta_y
    }
}

/// Phase of a scroll gesture.
///
/// Tracks the lifecycle of a scroll gesture (typically from a trackpad).
/// This maps directly from the platform's scroll phase information:
///
/// - **Started**: Finger touched the trackpad, scroll gesture began
/// - **Moved**: Finger is moving on the trackpad (active scrolling)
/// - **Ended**: Finger lifted from the trackpad (momentum should begin)
/// - **Cancelled**: System interrupted the gesture
/// - **Unknown**: Phase information unavailable (e.g., mouse wheel events on some platforms)
///
/// On macOS, the OS generates synthetic momentum scroll events after `Ended`.
/// These arrive as additional `ScrollEvent`s with phase `Moved` or `Unknown`
/// depending on the platform. Use this phase to decide whether to apply custom
/// momentum physics or defer to OS-provided momentum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ScrollPhase {
    /// Scroll gesture just started (finger touched trackpad).
    Started,
    /// Scroll gesture is ongoing (finger moving on trackpad).
    Moved,
    /// Scroll gesture ended (finger lifted from trackpad).
    Ended,
    /// Scroll gesture was cancelled by the system.
    Cancelled,
    /// Phase information is not available.
    ///
    /// This is the default for mouse wheel events and platforms that don't
    /// report scroll phases.
    #[default]
    Unknown,
}

/// Phase of a gesture (pinch, rotate, etc.).
///
/// Maps to the lifecycle of a trackpad or touch gesture. Use `Started` to
/// initialize state, `Changed` for incremental updates, and `Ended`/`Cancelled`
/// to finalize or revert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GesturePhase {
    /// The gesture just began.
    Started,
    /// The gesture value changed incrementally.
    Changed,
    /// The gesture completed normally.
    Ended,
    /// The gesture was cancelled (e.g., interrupted by the system).
    Cancelled,
}

/// Trackpad pinch / magnification events.
///
/// Represents a two-finger pinch gesture, typically used for zoom. The `delta`
/// is an incremental scale factor: positive values mean "zoom in" (fingers
/// spreading apart), negative values mean "zoom out" (fingers pinching together).
///
/// # Example
///
/// ```ignore
/// let scale = Signal::new(1.0_f32);
///
/// View::new()
///     .on_magnify({
///         let s = scale.clone();
///         move |e| {
///             s.update(|v| *v = (*v * (1.0 + e.delta)).clamp(0.1, 10.0));
///             EventResult::Consume
///         }
///     })
/// ```
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct MagnifyEvent {
    /// X position where the gesture occurred (logical coordinates).
    pub x: f32,
    /// Y position where the gesture occurred (logical coordinates).
    pub y: f32,
    /// Incremental magnification delta.
    ///
    /// Positive = zoom in (spread), negative = zoom out (pinch).
    /// A delta of 0.1 means ~10% zoom-in since the last event.
    pub delta: f32,
    /// Gesture lifecycle phase.
    pub phase: GesturePhase,
    /// Active modifier keys.
    pub modifiers: Modifiers,
}

impl Default for MagnifyEvent {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            delta: 0.0,
            phase: GesturePhase::Started,
            modifiers: Modifiers::default(),
        }
    }
}

impl MagnifyEvent {
    /// Creates a new magnify event at the given position.
    pub fn new(x: f32, y: f32, delta: f32, phase: GesturePhase) -> Self {
        Self {
            x,
            y,
            delta,
            phase,
            ..Default::default()
        }
    }

    /// Sets the modifiers for this event.
    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
}

/// Modifier key state.
///
/// Tracks which modifier keys are held during an event. This is separate from
/// the `Modifier` enum in shortcuts.rs because it represents actual key state
/// rather than a shortcut definition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Shift key is held.
    pub shift: bool,
    /// Ctrl key is held.
    pub ctrl: bool,
    /// Alt key is held (Option on macOS).
    pub alt: bool,
    /// Meta key is held (Cmd on macOS, Win on Windows).
    pub meta: bool,
}

impl Modifiers {
    /// Creates a new modifiers state with all keys released.
    pub fn none() -> Self {
        Self::default()
    }

    /// Creates a modifiers state with shift held.
    pub fn shift() -> Self {
        Self {
            shift: true,
            ..Default::default()
        }
    }

    /// Creates a modifiers state with ctrl held.
    pub fn ctrl() -> Self {
        Self {
            ctrl: true,
            ..Default::default()
        }
    }

    /// Creates a modifiers state with alt held.
    pub fn alt() -> Self {
        Self {
            alt: true,
            ..Default::default()
        }
    }

    /// Creates a modifiers state with meta held.
    pub fn meta() -> Self {
        Self {
            meta: true,
            ..Default::default()
        }
    }

    /// Returns true if no modifiers are held.
    pub fn is_empty(&self) -> bool {
        !self.shift && !self.ctrl && !self.alt && !self.meta
    }

    /// Returns the primary modifier for the current platform.
    ///
    /// Returns `ctrl` on Windows/Linux, `meta` (Cmd) on macOS.
    pub fn primary(&self) -> bool {
        if crate::platform::mac_keyboard_conventions() {
            self.meta
        } else {
            self.ctrl
        }
    }

    /// Returns the word-movement modifier for the current platform.
    ///
    /// Returns `ctrl` on Windows/Linux, `alt` (Option) on macOS.
    /// This is used for word-by-word navigation (e.g., Option+Arrow on macOS,
    /// Ctrl+Arrow on Linux/Windows).
    pub fn word_modifier(&self) -> bool {
        if crate::platform::mac_keyboard_conventions() {
            self.alt // Option key for word movement on macOS
        } else {
            self.ctrl // Ctrl for word movement on Linux/Windows
        }
    }
}

/// Result of an event filter check.
///
/// Returned by [`View::event_filter`](crate::View::event_filter) callbacks to decide whether the event
/// should reach the view's normal handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterResult {
    /// Allow the event through to the handler.
    #[default]
    Pass,
    /// Consume the event, skipping the handler entirely.
    Consume,
}

/// Standard editing commands delivered through the view tree's responder chain.
///
/// Dispatched by [`ViewTree::handle_command`](crate::ViewTree::handle_command)
/// (or [`Renderer::dispatch_command`](crate::Renderer::dispatch_command)) to
/// the currently focused view and bubbled up through its ancestors until a
/// [`View::on_command`](crate::View::on_command) handler returns a handled
/// [`EventResult`].
///
/// Menu bars (including macOS native menus whose key equivalents intercept
/// editing chords before the window receives key-down events) use these
/// commands so editing actions target whichever text field, list, table, or
/// document currently owns focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StandardCommand {
    /// Undo the most recent edit.
    Undo,
    /// Redo the most recently undone edit.
    Redo,
    /// Cut the current selection to the clipboard.
    Cut,
    /// Copy the current selection to the clipboard.
    Copy,
    /// Paste from the clipboard at the caret or selection.
    Paste,
    /// Select all content in the focused control or document.
    SelectAll,
}

/// Unified event reference for event filter callbacks.
///
/// Wraps all input event types so that a single filter closure can inspect
/// any event before it reaches the handler.
#[non_exhaustive]
pub enum Event<'a> {
    /// A pointer event (click, down, up, move, enter, leave, etc.).
    Pointer(&'a PointerEvent, PointerEventKind),
    /// A scroll wheel or trackpad scroll event.
    Scroll(&'a ScrollEvent),
    /// A keyboard event.
    Key(&'a KeyEvent),
    /// A trackpad pinch/magnify gesture event.
    Magnify(&'a MagnifyEvent),
    /// A standard editing command routed along the responder chain.
    Command(StandardCommand),
}

/// The kind of pointer event for dispatch purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PointerEventKind {
    /// Pointer button was pressed down.
    Down,
    /// Pointer button was released.
    Up,
    /// Pointer moved.
    Move,
    /// Pointer sequence aborted without a release (system took the touch,
    /// or a scroll container stole the gesture). Delivered through the
    /// `on_pointer_up` handler for cleanup; click synthesis never runs.
    /// Event filters see this kind and can tell a cancel from a real release.
    Cancel,
    /// Click (pointer down + up on same view).
    Click,
    /// Double-click.
    DoubleClick,
    /// Right-click / context menu.
    ContextMenu,
    /// Touch press held within slop past [`LONG_PRESS_DURATION`](crate::layout::LONG_PRESS_DURATION).
    LongPress,
    /// Pointer entered view bounds.
    Enter,
    /// Pointer left view bounds.
    Leave,
}

#[cfg(test)]
mod tests {
    use super::*;

    // PointerEvent tests

    #[test]
    fn pointer_event_default() {
        let e = PointerEvent::default();
        assert_eq!(e.x, 0.0);
        assert_eq!(e.y, 0.0);
        assert_eq!(e.button, 0);
        assert_eq!(e.click_count, 1);
        assert_eq!(e.pointer_type, PointerType::Mouse);
        assert!(e.modifiers.is_empty());
    }

    #[test]
    fn pointer_event_new() {
        let e = PointerEvent::new(100.0, 200.0);
        assert_eq!(e.x, 100.0);
        assert_eq!(e.y, 200.0);
    }

    #[test]
    fn pointer_event_builder() {
        let e = PointerEvent::new(10.0, 20.0)
            .with_button(1)
            .with_click_count(2)
            .with_pointer_type(PointerType::Touch)
            .with_modifiers(Modifiers::shift());

        assert_eq!(e.x, 10.0);
        assert_eq!(e.y, 20.0);
        assert_eq!(e.button, 1);
        assert_eq!(e.click_count, 2);
        assert_eq!(e.pointer_type, PointerType::Touch);
        assert!(e.modifiers.shift);
    }

    // PointerType tests

    #[test]
    fn pointer_type_default() {
        assert_eq!(PointerType::default(), PointerType::Mouse);
    }

    #[test]
    fn pointer_type_equality() {
        assert_eq!(PointerType::Touch, PointerType::Touch);
        assert_ne!(PointerType::Mouse, PointerType::Touch);
    }

    // EventResult tests

    #[test]
    fn event_result_default() {
        assert_eq!(EventResult::default(), EventResult::Propagate);
    }

    #[test]
    fn event_result_variants() {
        assert_ne!(EventResult::Propagate, EventResult::Consume);
        assert_ne!(EventResult::Consume, EventResult::ConsumeAndCapture);
        assert_ne!(EventResult::ConsumeAndCapture, EventResult::Release);
    }

    // KeyEvent tests

    #[test]
    fn key_event_down() {
        let e = KeyEvent::down(Key::A, Modifiers::shift());
        assert_eq!(e.key(), Some(Key::A));
        assert!(e.modifiers().shift);
    }

    #[test]
    fn key_event_up() {
        let e = KeyEvent::up(Key::Space, Modifiers::ctrl());
        assert_eq!(e.key(), Some(Key::Space));
        assert!(e.modifiers().ctrl);
    }

    #[test]
    fn key_event_char() {
        let e = KeyEvent::char('x', Modifiers::none());
        assert_eq!(e.key(), None);
        if let KeyEvent::Char { ch, .. } = e {
            assert_eq!(ch, 'x');
        } else {
            panic!("Expected Char variant");
        }
    }

    // ScrollEvent tests

    #[test]
    fn scroll_event_default() {
        let e = ScrollEvent::default();
        assert_eq!(e.x, 0.0);
        assert_eq!(e.y, 0.0);
        assert_eq!(e.delta_x, 0.0);
        assert_eq!(e.delta_y, 0.0);
        assert!(!e.precise);
        assert_eq!(e.phase, ScrollPhase::Unknown);
        assert!(!e.momentum);
    }

    #[test]
    fn scroll_event_new() {
        let e = ScrollEvent::new(50.0, 100.0, -10.0, 20.0);
        assert_eq!(e.x, 50.0);
        assert_eq!(e.y, 100.0);
        assert_eq!(e.delta_x, -10.0);
        assert_eq!(e.delta_y, 20.0);
        assert_eq!(e.phase, ScrollPhase::Unknown);
    }

    #[test]
    fn scroll_event_builder() {
        let e = ScrollEvent::new(0.0, 0.0, 0.0, 100.0)
            .with_precise(true)
            .with_phase(ScrollPhase::Moved)
            .with_momentum(true)
            .with_modifiers(Modifiers::alt());

        assert!(e.precise);
        assert_eq!(e.phase, ScrollPhase::Moved);
        assert!(e.momentum);
        assert!(e.modifiers.alt);
    }

    #[test]
    fn scroll_up_amount_sign_convention() {
        // Positive delta_y means scrolling up (toward the content's top).
        let up = ScrollEvent::new(0.0, 0.0, 0.0, 12.5);
        assert_eq!(up.scroll_up_amount(), 12.5);
        assert!(up.scroll_up_amount() > 0.0);

        // Negative delta_y means scrolling down (toward the content's bottom).
        let down = ScrollEvent::new(0.0, 0.0, 0.0, -12.5);
        assert_eq!(down.scroll_up_amount(), -12.5);
        assert!(down.scroll_up_amount() < 0.0);
    }

    // ScrollPhase tests

    #[test]
    fn scroll_phase_default() {
        assert_eq!(ScrollPhase::default(), ScrollPhase::Unknown);
    }

    #[test]
    fn scroll_phase_equality() {
        assert_eq!(ScrollPhase::Started, ScrollPhase::Started);
        assert_ne!(ScrollPhase::Started, ScrollPhase::Moved);
        assert_ne!(ScrollPhase::Moved, ScrollPhase::Ended);
        assert_ne!(ScrollPhase::Ended, ScrollPhase::Cancelled);
        assert_ne!(ScrollPhase::Cancelled, ScrollPhase::Unknown);
    }

    #[test]
    fn scroll_event_with_phase_lifecycle() {
        // Simulate a typical trackpad gesture lifecycle
        let started = ScrollEvent::new(100.0, 200.0, 0.0, 0.0)
            .with_precise(true)
            .with_phase(ScrollPhase::Started);
        assert_eq!(started.phase, ScrollPhase::Started);

        let moved = ScrollEvent::new(100.0, 200.0, 0.0, -15.0)
            .with_precise(true)
            .with_phase(ScrollPhase::Moved);
        assert_eq!(moved.phase, ScrollPhase::Moved);
        assert_eq!(moved.delta_y, -15.0);

        let ended = ScrollEvent::new(100.0, 200.0, 0.0, -2.0)
            .with_precise(true)
            .with_phase(ScrollPhase::Ended);
        assert_eq!(ended.phase, ScrollPhase::Ended);
    }

    // Modifiers tests

    #[test]
    fn modifiers_default() {
        let m = Modifiers::default();
        assert!(!m.shift);
        assert!(!m.ctrl);
        assert!(!m.alt);
        assert!(!m.meta);
        assert!(m.is_empty());
    }

    #[test]
    fn modifiers_none() {
        let m = Modifiers::none();
        assert!(m.is_empty());
    }

    #[test]
    fn modifiers_shift() {
        let m = Modifiers::shift();
        assert!(m.shift);
        assert!(!m.ctrl);
        assert!(!m.is_empty());
    }

    #[test]
    fn modifiers_ctrl() {
        let m = Modifiers::ctrl();
        assert!(m.ctrl);
        assert!(!m.shift);
    }

    #[test]
    fn modifiers_alt() {
        let m = Modifiers::alt();
        assert!(m.alt);
    }

    #[test]
    fn modifiers_meta() {
        let m = Modifiers::meta();
        assert!(m.meta);
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn modifiers_primary_non_mac() {
        let ctrl = Modifiers::ctrl();
        assert!(ctrl.primary());

        let meta = Modifiers::meta();
        assert!(!meta.primary());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn modifiers_primary_mac() {
        let meta = Modifiers::meta();
        assert!(meta.primary());

        let ctrl = Modifiers::ctrl();
        assert!(!ctrl.primary());
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn modifiers_word_modifier_non_mac() {
        let ctrl = Modifiers::ctrl();
        assert!(ctrl.word_modifier());

        let alt = Modifiers::alt();
        assert!(!alt.word_modifier());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn modifiers_word_modifier_mac() {
        let alt = Modifiers::alt();
        assert!(alt.word_modifier());

        let ctrl = Modifiers::ctrl();
        assert!(!ctrl.word_modifier());
    }

    // PointerEventKind tests

    #[test]
    fn pointer_event_kind_equality() {
        assert_eq!(PointerEventKind::Down, PointerEventKind::Down);
        assert_ne!(PointerEventKind::Down, PointerEventKind::Up);
        assert_ne!(PointerEventKind::Up, PointerEventKind::Move);
    }

    // GesturePhase tests

    #[test]
    fn gesture_phase_equality() {
        assert_eq!(GesturePhase::Started, GesturePhase::Started);
        assert_ne!(GesturePhase::Started, GesturePhase::Changed);
        assert_ne!(GesturePhase::Changed, GesturePhase::Ended);
        assert_ne!(GesturePhase::Ended, GesturePhase::Cancelled);
    }

    // MagnifyEvent tests

    #[test]
    fn magnify_event_default() {
        let e = MagnifyEvent::default();
        assert_eq!(e.x, 0.0);
        assert_eq!(e.y, 0.0);
        assert_eq!(e.delta, 0.0);
        assert_eq!(e.phase, GesturePhase::Started);
        assert!(e.modifiers.is_empty());
    }

    #[test]
    fn magnify_event_new() {
        let e = MagnifyEvent::new(50.0, 100.0, 0.05, GesturePhase::Changed);
        assert_eq!(e.x, 50.0);
        assert_eq!(e.y, 100.0);
        assert_eq!(e.delta, 0.05);
        assert_eq!(e.phase, GesturePhase::Changed);
    }

    #[test]
    fn magnify_event_builder() {
        let e = MagnifyEvent::new(0.0, 0.0, 0.1, GesturePhase::Started)
            .with_modifiers(Modifiers::meta());
        assert!(e.modifiers.meta);
    }

    // FilterResult tests

    #[test]
    fn filter_result_default_is_pass() {
        assert_eq!(FilterResult::default(), FilterResult::Pass);
    }

    #[test]
    fn filter_result_values_distinct() {
        assert_ne!(FilterResult::Pass, FilterResult::Consume);
    }

    // Event enum tests

    #[test]
    fn event_wraps_scroll() {
        let scroll = ScrollEvent {
            x: 10.0,
            y: 20.0,
            delta_x: 0.0,
            delta_y: 5.0,
            precise: false,
            phase: ScrollPhase::Unknown,
            momentum: false,
            modifiers: Modifiers::default(),
        };
        let event = Event::Scroll(&scroll);
        match event {
            Event::Scroll(e) => assert_eq!(e.delta_y, 5.0),
            _ => panic!("Expected Event::Scroll"),
        }
    }

    #[test]
    fn event_wraps_pointer_with_kind() {
        let pe = PointerEvent::new(50.0, 60.0);
        let event = Event::Pointer(&pe, PointerEventKind::Click);
        match event {
            Event::Pointer(e, kind) => {
                assert_eq!(e.x, 50.0);
                assert_eq!(kind, PointerEventKind::Click);
            }
            _ => panic!("Expected Event::Pointer"),
        }
    }

    #[test]
    fn event_wraps_key() {
        let ke = KeyEvent::down(Key::A, Modifiers::default());
        let event = Event::Key(&ke);
        match event {
            Event::Key(e) => {
                if let KeyEvent::Down { key, .. } = e {
                    assert_eq!(*key, Key::A);
                } else {
                    panic!("Expected KeyEvent::Down");
                }
            }
            _ => panic!("Expected Event::Key"),
        }
    }

    #[test]
    fn event_wraps_magnify() {
        let me = MagnifyEvent::new(100.0, 200.0, 0.5, GesturePhase::Started);
        let event = Event::Magnify(&me);
        match event {
            Event::Magnify(e) => assert!((e.delta - 0.5).abs() < f32::EPSILON),
            _ => panic!("Expected Event::Magnify"),
        }
    }

    // PointerEventKind extended variants

    #[test]
    fn pointer_event_kind_all_variants_distinct() {
        let kinds = [
            PointerEventKind::Down,
            PointerEventKind::Up,
            PointerEventKind::Move,
            PointerEventKind::Click,
            PointerEventKind::DoubleClick,
            PointerEventKind::ContextMenu,
            PointerEventKind::LongPress,
            PointerEventKind::Enter,
            PointerEventKind::Leave,
        ];
        for (i, a) in kinds.iter().enumerate() {
            for (j, b) in kinds.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "Variants at index {i} and {j} should differ");
                }
            }
        }
    }
}
