//! Pan-gesture recognition: axis/edge-filtered drags with velocity estimation.
//!
//! A [`PanGesture`] attached via [`View::on_pan`](crate::api::View::on_pan)
//! turns raw pointer events into [`PanPhase`]s — begin, per-move updates, and
//! an end carrying the finger's release velocity. It is the input half of
//! interactive transitions: a back-swipe drives a
//! [`ScreenTransition`](crate::layout::ScreenTransition), a sheet drag drives
//! an overlay's interactive dismiss, and both hand off to a spring on `End`.
//!
//! The recognizer is engine-owned. A pan is not a press handler: the press
//! belongs to whichever view on the hit path claims it, so the engine arms the
//! recognizer during dispatch by scanning up from the view under the pointer
//! for a pan config whose filter matches, then lets the owner's press proceed
//! untouched. Once movement on
//! the pan axis crosses the threshold the gesture fires
//! [`Begin`](PanPhase::Begin); if the handler accepts, the pan steals the
//! pointer sequence — capture moves to the pan view and the child's in-flight
//! press is cancelled so no click fires on lift.

use crate::api::events::EventResult;

/// The axis a pan tracks. Movement on the cross axis past the threshold before
/// the pan axis disarms the recognizer (the gesture belongs to a scroll or
/// another recognizer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanAxis {
    /// Track horizontal movement (back-swipe, drawer).
    Horizontal,
    /// Track vertical movement (sheet dismiss, pull-to-refresh).
    Vertical,
}

/// A logical edge the press must land near for the pan to arm.
///
/// Resolved to a physical side in LTR (`Leading` = left) until the engine
/// exposes a resolved layout direction; the mapping then flips with it, the
/// same wire-through as the screen transition's `trailing_sign`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanEdge {
    /// The reading-start edge — left in LTR. The iOS back-swipe edge.
    Leading,
    /// The reading-end edge — right in LTR.
    Trailing,
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
}

/// Configuration for a pan recognizer attached with
/// [`View::on_pan`](crate::api::View::on_pan).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PanGesture {
    /// The tracked axis.
    pub axis: PanAxis,
    /// `Some` — the press must land within [`edge_width`](Self::edge_width) of
    /// this edge of the pan view (back-swipe); `None` — a pan starting anywhere
    /// in the view (sheet body).
    pub edge: Option<PanEdge>,
    /// How far from [`edge`](Self::edge) a press still arms the pan, in logical
    /// pixels.
    pub edge_width: f32,
    /// Movement on [`axis`](Self::axis) before the gesture begins, in logical
    /// pixels. Below it, taps and clicks on child views are untouched.
    pub threshold: f32,
}

impl PanGesture {
    /// A pan tracking `axis` from anywhere in the view, with the default
    /// threshold ([`DEFAULT_DRAG_THRESHOLD`](crate::api::drag::DEFAULT_DRAG_THRESHOLD)).
    pub fn new(axis: PanAxis) -> Self {
        Self {
            axis,
            edge: None,
            edge_width: DEFAULT_PAN_EDGE_WIDTH,
            threshold: crate::api::drag::DEFAULT_DRAG_THRESHOLD,
        }
    }

    /// Requires the press to land within [`edge_width`](Self::edge_width) of
    /// `edge` (builder).
    pub fn from_edge(mut self, edge: PanEdge) -> Self {
        self.edge = Some(edge);
        self
    }

    /// Sets the edge tolerance in logical pixels (builder).
    pub fn edge_width(mut self, width: f32) -> Self {
        self.edge_width = width;
        self
    }

    /// Sets the begin threshold in logical pixels (builder).
    pub fn threshold(mut self, threshold: f32) -> Self {
        self.threshold = threshold;
        self
    }
}

/// Default [`PanGesture::edge_width`]: how far from the screen edge an
/// edge-swipe may start. 20 logical pixels ≈ the iOS interactive-pop strip.
pub const DEFAULT_PAN_EDGE_WIDTH: f32 = 20.0;

/// A phase of a recognized pan, delivered to the
/// [`View::on_pan`](crate::api::View::on_pan) handler.
///
/// `translation` values are signed logical pixels from the press point;
/// `velocity` values are logical pixels per second, sign-consistent with the
/// translation. The recognizer owns all timing — handlers stay timeless.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanPhase {
    /// Movement crossed the threshold — the gesture is starting. Returning
    /// [`EventResult::Propagate`] declines it: the recognizer disarms and the
    /// child's press continues undisturbed. Any other result accepts, and the
    /// recognizer steals the sequence (capture + child-press cancel).
    Begin {
        /// Press position in window coordinates.
        x: f32,
        /// Press position in window coordinates.
        y: f32,
    },
    /// The finger moved during an accepted pan.
    Update {
        /// Signed pixels from the press point.
        translation_x: f32,
        /// Signed pixels from the press point.
        translation_y: f32,
    },
    /// The finger lifted — the gesture is over. Drive a release with the
    /// velocity (e.g. [`ScreenTransition::release`](crate::layout::ScreenTransition::release)).
    End {
        /// Signed pixels from the press point.
        translation_x: f32,
        /// Signed pixels from the press point.
        translation_y: f32,
        /// Estimated release velocity in pixels/sec over the final ~50 ms.
        velocity_x: f32,
        /// Estimated release velocity in pixels/sec over the final ~50 ms.
        velocity_y: f32,
    },
    /// The sequence was aborted — capture lost or Escape. Treat as a
    /// release-to-cancel with zero velocity.
    Cancel,
}

/// A view's pan registration: the gesture filter plus the phase handler.
/// Attached by [`View::on_pan`](crate::api::View::on_pan); read by the
/// engine's recognizer.
pub(crate) struct PanConfig {
    pub(crate) gesture: PanGesture,
    pub(crate) handler: Box<dyn Fn(PanPhase) -> EventResult + 'static>,
}

impl std::fmt::Debug for PanConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanConfig")
            .field("gesture", &self.gesture)
            .field("handler", &"...")
            .finish()
    }
}
