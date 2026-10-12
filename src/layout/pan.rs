//! Internal pan-gesture state machine.
//!
//! [`PanInteraction`] tracks one pointer sequence for a view registered with
//! [`View::on_pan`](crate::api::View::on_pan): armed on pointer-down (after
//! the engine's ancestor scan and edge filter), it watches moves until the
//! pan axis wins the threshold race, then reports activation so the dispatch
//! layer can fire [`PanPhase::Begin`](crate::api::PanPhase::Begin) and steal
//! the sequence. Like [`DragInteraction`](super::drag::DragInteraction), it
//! calls no ViewTree methods — its methods return [`PanAction`] values the
//! event dispatch executes, which keeps the logic borrow-free and testable.
//!
//! The state machine owns all timing: it collects `(position, Instant)`
//! samples and estimates release velocity over the trailing
//! [`VELOCITY_WINDOW`], so handlers never see a clock.

use std::collections::VecDeque;
use std::time::Duration;
use web_time::Instant;

use crate::api::ViewId;
use crate::api::gesture::{PanAxis, PanGesture};

/// Velocity is estimated over at most this trailing window of samples. Long
/// enough to smooth pointer jitter, short enough that a pause before lift
/// reads as zero velocity (the finger stopped — no fling).
pub(crate) const VELOCITY_WINDOW: Duration = Duration::from_millis(50);

/// Below this much time between the window's oldest sample and the lift, a
/// quotient would amplify noise into huge velocities; report zero instead.
const MIN_VELOCITY_DT: f32 = 0.004;

/// Internal state machine for one armed pan sequence.
pub(crate) struct PanInteraction {
    /// The view whose pan config owns this gesture (the handler target).
    pan_view: ViewId,
    /// The registered gesture (axis + threshold; the edge filter already
    /// passed at arming).
    gesture: PanGesture,
    /// Pointer position at the initial press (window coordinates).
    start_x: f32,
    start_y: f32,
    phase: Phase,
    /// Movement the dispatch layer has reserved for arbitration between
    /// recognizers; the pan cannot cross below it however small its own
    /// threshold is. See [`PanInteraction::with_threshold_floor`].
    threshold_floor: f32,
    /// `(x, y, t)` samples from the trailing [`VELOCITY_WINDOW`], oldest
    /// first. Kept by age, not count, so the window is whole at any input
    /// rate.
    samples: VecDeque<(f32, f32, Instant)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Armed, watching for the threshold race.
    Pending,
    /// Begin was accepted; the pan owns the sequence.
    Active,
}

/// What the dispatch layer should do in response to a pointer event fed to the
/// state machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PanAction {
    /// Still pending, below threshold — dispatch proceeds normally.
    None,
    /// The pan axis won the threshold race. Fire `Begin` on the pan view; on
    /// accept call [`PanInteraction::activate`] and steal the sequence, on
    /// decline drop the interaction.
    ThresholdCrossed,
    /// The cross axis won the threshold race — the gesture belongs to someone
    /// else (a scroll, another recognizer). Drop the interaction; dispatch
    /// proceeds normally.
    Rejected,
    /// An active pan moved. Fire `Update`.
    Update {
        translation_x: f32,
        translation_y: f32,
    },
    /// An active pan's pointer lifted. Fire `End` and release the steal.
    End {
        translation_x: f32,
        translation_y: f32,
        velocity_x: f32,
        velocity_y: f32,
    },
    /// A pending pan's pointer lifted below threshold. Drop the interaction
    /// quietly — the child's tap/click proceeds untouched.
    Disarm,
}

impl PanInteraction {
    /// Arms a pending pan at the press point. The edge filter has already been
    /// checked by the dispatch layer against the pan view's bounds.
    pub(crate) fn new(pan_view: ViewId, gesture: PanGesture, x: f32, y: f32, now: Instant) -> Self {
        let mut samples = VecDeque::new();
        samples.push_back((x, y, now));
        Self {
            pan_view,
            gesture,
            start_x: x,
            start_y: y,
            phase: Phase::Pending,
            threshold_floor: 0.0,
            samples,
        }
    }

    /// Reserves the first `floor` pixels of movement for the dispatch layer's
    /// own arbitration, raising the effective threshold to at least it.
    ///
    /// A touch sequence sets this to the touch slop. Below the slop a touch is
    /// still a tap and the touch layer has not yet decided who owns the drag;
    /// a pan whose threshold is under the slop — the default 5 px is — would
    /// otherwise claim the sequence before that decision ever runs, which is
    /// exactly how a sheet's dismiss pan came to swallow every drag over a
    /// scrollable list inside it.
    pub(crate) fn with_threshold_floor(mut self, floor: f32) -> Self {
        self.threshold_floor = floor;
        self
    }

    /// Movement on the tracked axis that begins the gesture.
    fn effective_threshold(&self) -> f32 {
        self.gesture.threshold.max(self.threshold_floor)
    }

    pub(crate) fn pan_view(&self) -> ViewId {
        self.pan_view
    }

    /// Whether `Begin` has been accepted and the pan owns the sequence.
    pub(crate) fn is_active(&self) -> bool {
        self.phase == Phase::Active
    }

    /// The press position (window coordinates), for the `Begin` phase payload.
    pub(crate) fn start(&self) -> (f32, f32) {
        (self.start_x, self.start_y)
    }

    /// Marks the pan active after the handler accepted `Begin`.
    pub(crate) fn activate(&mut self) {
        self.phase = Phase::Active;
    }

    /// The axis this pan tracks, for arbitration against a same-axis scroller.
    pub(crate) fn axis(&self) -> PanAxis {
        self.gesture.axis
    }

    /// The edge this pan filters on, or `None` if it arms anywhere in its view.
    /// Arming certified the press against it, so a pan that declines can pass
    /// this on as the side the drag belongs to.
    pub(crate) fn edge(&self) -> Option<crate::api::PanEdge> {
        self.gesture.edge
    }

    /// Moves the origin to `(x, y)`, discarding accumulated translation and
    /// velocity history.
    ///
    /// Used while an inner scroller owns the drag: the pan waits at the
    /// finger, so the distance the content scrolled never counts toward its
    /// threshold and the surface starts from where the scroller ran out of
    /// room rather than jumping. A no-op once active — an accepted pan's
    /// translation is its whole contract with the handler.
    pub(crate) fn rebase(&mut self, x: f32, y: f32, now: Instant) {
        if self.phase == Phase::Active {
            return;
        }
        self.start_x = x;
        self.start_y = y;
        self.samples.clear();
        self.samples.push_back((x, y, now));
    }

    /// Remaps the pan view after a tree rebuild. Returns `false` when the view
    /// no longer exists — unlike a drag (which owns its payload), a pan without
    /// its handler view is meaningless and must be dropped.
    pub(crate) fn remap_view_id(&mut self, remap: impl FnOnce(ViewId) -> Option<ViewId>) -> bool {
        match remap(self.pan_view) {
            Some(new_id) => {
                self.pan_view = new_id;
                true
            }
            None => false,
        }
    }

    /// Feeds a pointer move. While pending this decides the threshold race;
    /// while active it reports the translation.
    pub(crate) fn handle_move(&mut self, x: f32, y: f32, now: Instant) -> PanAction {
        self.push_sample(x, y, now);
        let translation_x = x - self.start_x;
        let translation_y = y - self.start_y;

        match self.phase {
            Phase::Pending => {
                let (axis_delta, cross_delta) = match self.gesture.axis {
                    PanAxis::Horizontal => (translation_x, translation_y),
                    PanAxis::Vertical => (translation_y, translation_x),
                };
                let threshold = self.effective_threshold();
                if axis_delta.abs() >= threshold && axis_delta.abs() >= cross_delta.abs() {
                    PanAction::ThresholdCrossed
                } else if cross_delta.abs() >= threshold {
                    PanAction::Rejected
                } else {
                    PanAction::None
                }
            }
            Phase::Active => PanAction::Update {
                translation_x,
                translation_y,
            },
        }
    }

    /// Feeds the pointer lift. Consumes the interaction: active pans end with
    /// a velocity estimate, pending pans disarm quietly.
    pub(crate) fn handle_up(mut self, x: f32, y: f32, now: Instant) -> PanAction {
        match self.phase {
            Phase::Pending => PanAction::Disarm,
            Phase::Active => {
                self.push_sample(x, y, now);
                let (velocity_x, velocity_y) = self.velocity(now);
                PanAction::End {
                    translation_x: x - self.start_x,
                    translation_y: y - self.start_y,
                    velocity_x,
                    velocity_y,
                }
            }
        }
    }

    /// Records a sample for the release velocity, dropping those that have
    /// aged out of [`VELOCITY_WINDOW`].
    fn push_sample(&mut self, x: f32, y: f32, now: Instant) {
        while self
            .samples
            .front()
            .is_some_and(|&(_, _, t)| now.duration_since(t) > VELOCITY_WINDOW)
        {
            self.samples.pop_front();
        }
        self.samples.push_back((x, y, now));
    }

    /// Velocity in pixels/sec over the trailing [`VELOCITY_WINDOW`]: the
    /// displacement from the window's oldest sample to the lift. A pause
    /// before lifting empties the window and reads as zero — no fling.
    fn velocity(&self, now: Instant) -> (f32, f32) {
        let Some(&(last_x, last_y, _)) = self.samples.back() else {
            return (0.0, 0.0);
        };
        let oldest_in_window = self
            .samples
            .iter()
            .find(|(_, _, t)| now.duration_since(*t) <= VELOCITY_WINDOW);
        let Some(&(first_x, first_y, first_t)) = oldest_in_window else {
            return (0.0, 0.0);
        };
        let dt = now.duration_since(first_t).as_secs_f32();
        if dt < MIN_VELOCITY_DT {
            return (0.0, 0.0);
        }
        ((last_x - first_x) / dt, (last_y - first_y) / dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::gesture::PanAxis;

    fn horizontal() -> PanInteraction {
        PanInteraction::new(
            ViewId(1),
            PanGesture::new(PanAxis::Horizontal),
            100.0,
            100.0,
            Instant::now(),
        )
    }

    fn t(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn below_threshold_is_none() {
        let mut pan = horizontal();
        let now = Instant::now();
        assert_eq!(pan.handle_move(103.0, 100.0, now), PanAction::None);
        assert!(!pan.is_active());
    }

    #[test]
    fn axis_movement_past_threshold_crosses() {
        let mut pan = horizontal();
        let now = Instant::now();
        assert_eq!(
            pan.handle_move(106.0, 101.0, now),
            PanAction::ThresholdCrossed
        );
        // Not active until the handler accepts.
        assert!(!pan.is_active());
        pan.activate();
        assert!(pan.is_active());
    }

    #[test]
    fn negative_axis_movement_also_crosses() {
        let mut pan = horizontal();
        let now = Instant::now();
        assert_eq!(
            pan.handle_move(94.0, 100.0, now),
            PanAction::ThresholdCrossed
        );
    }

    #[test]
    fn cross_axis_winning_the_race_rejects() {
        let mut pan = horizontal();
        let now = Instant::now();
        // Mostly-vertical movement past threshold: this is a scroll, not our pan.
        assert_eq!(pan.handle_move(101.0, 108.0, now), PanAction::Rejected);
    }

    #[test]
    fn active_moves_report_translation() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.handle_move(106.0, 100.0, base);
        pan.activate();
        assert_eq!(
            pan.handle_move(140.0, 103.0, t(base, 16)),
            PanAction::Update {
                translation_x: 40.0,
                translation_y: 3.0
            }
        );
    }

    #[test]
    fn up_while_pending_disarms() {
        let pan = horizontal();
        assert_eq!(
            pan.handle_up(102.0, 100.0, Instant::now()),
            PanAction::Disarm
        );
    }

    #[test]
    fn up_while_active_ends_with_velocity_matching_direction() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.handle_move(110.0, 100.0, base);
        pan.activate();
        // 100 px rightward over 40 ms → +2500 px/s.
        pan.handle_move(160.0, 100.0, t(base, 20));
        let action = pan.handle_up(210.0, 100.0, t(base, 40));
        let PanAction::End {
            translation_x,
            velocity_x,
            velocity_y,
            ..
        } = action
        else {
            panic!("expected End, got {action:?}");
        };
        assert_eq!(translation_x, 110.0);
        assert!(
            velocity_x > 2000.0,
            "rightward fling must report a large positive velocity, got {velocity_x}"
        );
        assert!(velocity_y.abs() < 1.0);
    }

    #[test]
    fn leftward_fling_reports_negative_velocity() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.handle_move(94.0, 100.0, base);
        pan.activate();
        pan.handle_move(60.0, 100.0, t(base, 20));
        let action = pan.handle_up(20.0, 100.0, t(base, 40));
        let PanAction::End { velocity_x, .. } = action else {
            panic!("expected End, got {action:?}");
        };
        assert!(
            velocity_x < -1000.0,
            "leftward fling must report negative velocity, got {velocity_x}"
        );
    }

    #[test]
    fn pause_before_lift_reads_as_zero_velocity() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.handle_move(150.0, 100.0, base);
        pan.activate();
        // Fast drag, then a 300 ms hold before lifting: every sample falls out
        // of the velocity window, so there is no fling.
        pan.handle_move(200.0, 100.0, t(base, 20));
        let action = pan.handle_up(200.0, 100.0, t(base, 320));
        let PanAction::End {
            velocity_x,
            velocity_y,
            ..
        } = action
        else {
            panic!("expected End, got {action:?}");
        };
        assert_eq!((velocity_x, velocity_y), (0.0, 0.0));
    }

    #[test]
    fn vertical_axis_tracks_y() {
        let mut pan = PanInteraction::new(
            ViewId(2),
            PanGesture::new(PanAxis::Vertical),
            100.0,
            100.0,
            Instant::now(),
        );
        let now = Instant::now();
        assert_eq!(
            pan.handle_move(101.0, 108.0, now),
            PanAction::ThresholdCrossed
        );
    }

    #[test]
    fn samples_are_kept_for_the_window_only() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.handle_move(106.0, 100.0, base);
        pan.activate();
        for i in 0..100 {
            pan.handle_move(106.0 + i as f32, 100.0, t(base, i));
        }
        let last = t(base, 99);
        assert!(
            pan.samples
                .iter()
                .all(|&(_, _, at)| last.duration_since(at) <= VELOCITY_WINDOW),
            "a sample older than the velocity window was kept"
        );
        assert_eq!(pan.samples.len(), 51, "1 ms samples over a 50 ms window");
    }

    /// The release velocity of a horizontal pan moving at 1000 px/s that
    /// slows to 200 px/s for the last 20 ms before the lift, sampled every
    /// `interval`.
    fn release_velocity(interval: Duration) -> f32 {
        let base = Instant::now();
        let mut pan = horizontal();
        pan.activate();
        let fast = Duration::from_millis(200);
        let lift = fast + Duration::from_millis(20);

        let mut elapsed = Duration::ZERO;
        let mut x = 100.0;
        while elapsed < lift {
            elapsed += interval;
            let speed = if elapsed <= fast { 1000.0 } else { 200.0 };
            x += speed * interval.as_secs_f32();
            pan.handle_move(x, 100.0, base + elapsed);
        }
        let action = pan.handle_up(x, 100.0, base + elapsed);
        let PanAction::End { velocity_x, .. } = action else {
            panic!("expected End, got {action:?}");
        };
        velocity_x
    }

    #[test]
    fn release_velocity_spans_the_window_at_any_input_rate() {
        // The trailing 50 ms: 30 ms at 1000 px/s and 20 ms at 200 px/s, 34 px.
        for hz in [200, 500, 1000] {
            let released = release_velocity(Duration::from_secs(1) / hz);
            assert!(
                (released - 680.0).abs() < 1.0,
                "{hz} Hz input releases at {released} px/s, not the window's 680"
            );
        }
    }

    #[test]
    fn rebase_restarts_the_threshold_race_from_the_new_origin() {
        let mut pan = horizontal();
        let base = Instant::now();
        // 40 px of movement that belonged to a scroller, not to us.
        assert_eq!(pan.handle_move(104.0, 100.0, base), PanAction::None);
        pan.rebase(140.0, 100.0, t(base, 20));
        // 4 px past the new origin is still below threshold, even though the
        // finger is 40 px from where it first touched down.
        assert_eq!(pan.handle_move(144.0, 100.0, t(base, 30)), PanAction::None);
        assert_eq!(
            pan.handle_move(146.0, 100.0, t(base, 40)),
            PanAction::ThresholdCrossed
        );
    }

    #[test]
    fn rebase_reports_translation_from_the_new_origin() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.rebase(200.0, 150.0, base);
        pan.handle_move(206.0, 150.0, t(base, 10));
        pan.activate();
        assert_eq!(
            pan.handle_move(230.0, 150.0, t(base, 20)),
            PanAction::Update {
                translation_x: 30.0,
                translation_y: 0.0
            }
        );
    }

    #[test]
    fn rebase_is_a_no_op_once_active() {
        let mut pan = horizontal();
        let base = Instant::now();
        pan.handle_move(106.0, 100.0, base);
        pan.activate();
        pan.rebase(500.0, 500.0, t(base, 10));
        assert_eq!(
            pan.handle_move(150.0, 100.0, t(base, 20)),
            PanAction::Update {
                translation_x: 50.0,
                translation_y: 0.0
            },
            "an accepted pan's translation must stay measured from its Begin"
        );
    }

    #[test]
    fn rebase_discards_stale_velocity_samples() {
        let mut pan = horizontal();
        let base = Instant::now();
        // A fast scroll-owned drag that must not read as a fling.
        pan.handle_move(300.0, 100.0, t(base, 10));
        pan.rebase(300.0, 100.0, t(base, 10));
        pan.handle_move(306.0, 100.0, t(base, 20));
        pan.activate();
        let action = pan.handle_up(310.0, 100.0, t(base, 30));
        let PanAction::End { velocity_x, .. } = action else {
            panic!("expected End, got {action:?}");
        };
        assert!(
            velocity_x < 1000.0,
            "velocity must come from post-rebase movement, got {velocity_x}"
        );
    }

    #[test]
    fn remap_drops_when_view_vanished() {
        let mut pan = horizontal();
        assert!(pan.remap_view_id(|_| Some(ViewId(9))));
        assert_eq!(pan.pan_view(), ViewId(9));
        assert!(!pan.remap_view_id(|_| None));
    }
}
