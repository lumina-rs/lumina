//! Occlusion-aware frame pacing.
//!
//! [`FramePacer`] is the single decision point for "should the app render a
//! frame now, wake at a specific instant, or sleep until the next window
//! event". It extends [`ActivityState`]'s idle suppression with window
//! visibility, so a fully hidden window stops rendering even while
//! continuous animations are declared.
//!
//! # Visibility sources
//!
//! Two signals feed the pacer, with different authority:
//!
//! - **`WindowEvent::Occluded(bool)`** — authoritative where delivered
//!   (macOS, iOS, web). winit guarantees the matching `Occluded(false)`,
//!   so the pacer sleeps outright and waits for it.
//! - **Surface acquire results** — on Wayland and Windows the occlusion
//!   event never arrives; the only evidence is
//!   [`RenderError::SurfaceOccluded`] (or a timeout) from the frame
//!   acquire. Nothing will ever announce "visible again" on these
//!   platforms, so hidden-by-inference keeps a low-cadence probe frame
//!   alive: the acquire either succeeds (visible again, rendering
//!   resumes) or fails and re-arms the probe.
//!
//! The event outranks the inference: an acquire failure never downgrades
//! an event-reported state, and only `Occluded(false)` (or user input,
//! which proves the window is reachable) clears one.
//!
//! # The paced clock
//!
//! [`FramePacer::time`] returns seconds of *visible* time. Passing it as
//! the `time` argument to [`Renderer::frame`](crate::Renderer::frame)
//! keeps continuous animations (rotate, pulse, breathe) frozen while
//! hidden instead of teleporting forward on reveal. After a reveal,
//! [`take_resume_pending`](FramePacer::take_resume_pending) reports that
//! the caller should run [`Engine::reset_after_idle`](crate::Engine::reset_after_idle)
//! so spring physics don't step the entire hidden interval as one dt.
//!
//! # Usage
//!
//! Every mutating call takes `now` explicitly: the event loop takes one
//! timestamp per iteration and threads it through, which keeps the pacer
//! deterministic under test and immune to clock skew between the
//! observe and decide steps of a single iteration.
//!
//! ```ignore
//! // In window_event:
//! pacer.observe_window_event(&event, Instant::now());
//!
//! // In RedrawRequested, after presenting:
//! let result = renderer.frame(clear, pacer.time(now))
//!     .and_then(|f| f.quads(&quads).present());
//! pacer.observe_frame_result(&result, now);
//!
//! // In about_to_wait:
//! match pacer.decide(Instant::now(), DecideInputs {
//!     animations_active,
//!     has_continuous,
//!     external_deadline: None,
//! }) {
//!     Pace::Render => window.request_redraw(),
//!     Pace::WakeAt(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
//!     Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
//! }
//! ```

use std::time::Duration;

use web_time::Instant;
use winit::event::WindowEvent;

use super::activity::ActivityState;
use crate::backend::{RenderError, SurfaceFailure};

/// Cadence of probe frames while hidden-by-inference.
///
/// Bounds worst-case reveal latency on platforms without an occlusion
/// event to one probe interval — and only when no window event arrives
/// first, which is the uncommon path (exposure normally produces events).
const HIDDEN_PROBE_INTERVAL: Duration = Duration::from_secs(1);

/// A monotonic clock that accumulates only while running.
///
/// Paused while the window is hidden so `time()`-driven animations hold
/// their pose instead of jumping ahead on reveal.
struct PacedClock {
    /// Visible time accumulated across completed running intervals.
    accumulated: Duration,
    /// Start of the current running interval; `None` while paused.
    running_since: Option<Instant>,
}

impl PacedClock {
    fn start(now: Instant) -> Self {
        Self {
            accumulated: Duration::ZERO,
            running_since: Some(now),
        }
    }

    fn pause(&mut self, now: Instant) {
        if let Some(since) = self.running_since.take() {
            self.accumulated += now.saturating_duration_since(since);
        }
    }

    fn resume(&mut self, now: Instant) {
        if self.running_since.is_none() {
            self.running_since = Some(now);
        }
    }

    fn seconds(&self, now: Instant) -> f64 {
        let running = self
            .running_since
            .map(|since| now.saturating_duration_since(since))
            .unwrap_or(Duration::ZERO);
        (self.accumulated + running).as_secs_f64()
    }
}

/// Window visibility as known to the pacer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visibility {
    /// Rendering proceeds normally.
    Visible,
    /// winit reported `Occluded(true)`. Cleared only by `Occluded(false)`
    /// or user input; no probing needed because the reveal event is
    /// guaranteed on the platforms that emit the hide event.
    HiddenByEvent,
    /// Inferred from a failed surface acquire. Self-clearing: a probe
    /// frame every [`HIDDEN_PROBE_INTERVAL`] retries the acquire.
    HiddenInferred {
        /// When the last probe (or the initial failed acquire) happened.
        last_probe: Instant,
    },
}

/// What the event loop should do next, as decided by [`FramePacer::decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Call `window.request_redraw()` now.
    Render,
    /// Set `ControlFlow::WaitUntil` for this instant. The wake does not
    /// imply a render: run any due wall-clock work, then call
    /// [`FramePacer::decide`] again.
    WakeAt(Instant),
    /// Set `ControlFlow::Wait`; the next window event wakes the loop.
    Sleep,
}

/// Per-cycle inputs to [`FramePacer::decide`].
#[derive(Debug, Clone, Copy, Default)]
pub struct DecideInputs {
    /// Springs or timers still owe frames — the OR of this cycle's
    /// `Engine::tick_animations()` and related per-frame tick results.
    pub animations_active: bool,
    /// The view tree declares time-driven continuous animations
    /// (`ViewTree::has_continuous_animations()`).
    pub has_continuous: bool,
    /// Earliest wall-clock deadline the caller must wake for regardless
    /// of pacing (interval callbacks, cursor blink, tooltip delays).
    /// Deadlines at or before `now` yield an immediate wake so the
    /// caller can fire them and pass the next one.
    pub external_deadline: Option<Instant>,
}

/// Occlusion-aware render pacing: [`ActivityState`] idle suppression plus
/// a window-visibility gate and a paused-while-hidden animation clock.
///
/// See the [module docs](self) for the full contract and a usage sketch.
pub struct FramePacer {
    activity: ActivityState,
    clock: PacedClock,
    visibility: Visibility,
    /// Set on reveal; consumed by [`take_resume_pending`](Self::take_resume_pending).
    resume_pending: bool,
}

impl FramePacer {
    /// Creates a pacer considering the window visible, with the clock
    /// running and the first frame requested (via [`ActivityState::new`]).
    pub fn new(now: Instant) -> Self {
        Self {
            activity: ActivityState::new(),
            clock: PacedClock::start(now),
            visibility: Visibility::Visible,
            resume_pending: false,
        }
    }

    /// The underlying activity tracker, for latching frame requests and
    /// input from sources the pacer doesn't observe directly.
    ///
    /// Prefer [`mark_input`](Self::mark_input) for input: it also clears
    /// hidden state, which `ActivityState::mark_input` alone cannot.
    pub fn activity(&self) -> &ActivityState {
        &self.activity
    }

    /// Whether the pacer currently considers the window visible.
    pub fn is_visible(&self) -> bool {
        self.visibility == Visibility::Visible
    }

    /// Seconds of visible time — the value to pass as `time` to
    /// [`Renderer::frame`](crate::Renderer::frame). Frozen while hidden.
    pub fn time(&self, now: Instant) -> f64 {
        self.clock.seconds(now)
    }

    /// Reports (and clears) that a reveal happened since the last call.
    ///
    /// When this returns `true`, run
    /// [`Engine::reset_after_idle`](crate::Engine::reset_after_idle) before
    /// ticking animations, so the hidden interval isn't stepped as one
    /// giant dt.
    pub fn take_resume_pending(&mut self) -> bool {
        std::mem::take(&mut self.resume_pending)
    }

    /// Marks user input: latches an [`ActivityState`] input frame and
    /// clears any hidden state — input reaching the window proves it is
    /// visible enough to interact with.
    ///
    /// Called automatically by [`observe_window_event`](Self::observe_window_event)
    /// for winit input events; call directly for input the window never
    /// sees (e.g. evdev gamepads).
    pub fn mark_input(&mut self, now: Instant) {
        self.activity.mark_input();
        self.reveal(now);
    }

    /// Marks the application as suspended (e.g. from winit's
    /// `ApplicationHandler::suspended` when the presentation surface is
    /// released).
    ///
    /// Pauses the paced animation clock and suppresses rendering without
    /// periodic visibility probing until [`observe_resumed`](Self::observe_resumed)
    /// (or an explicit reveal event) arrives.
    pub fn observe_suspended(&mut self, now: Instant) {
        self.hide_by_event(now);
    }

    /// Marks the application as resumed (e.g. from re-entrant
    /// `ApplicationHandler::resumed` after attaching a new surface).
    ///
    /// Resumes the paced animation clock, sets the resume flag so callers
    /// reset fixed-timestep accumulators rather than replaying the suspended
    /// interval, and latches a reveal frame.
    pub fn observe_resumed(&mut self, now: Instant) {
        self.reveal(now);
    }

    /// Feeds a window event into the pacer.
    ///
    /// Handles `Occluded` transitions, treats input events as
    /// [`mark_input`](Self::mark_input), and latches a frame for events
    /// that invalidate the presented content (resize, scale, theme).
    /// Forward every event; irrelevant ones are ignored.
    pub fn observe_window_event(&mut self, event: &WindowEvent, now: Instant) {
        match event {
            WindowEvent::Occluded(true) => self.hide_by_event(now),
            WindowEvent::Occluded(false) => self.reveal(now),
            // Focus without an occlusion event is reveal evidence, but
            // only against the inference — where the real event exists,
            // its `Occluded(false)` pair is the authority.
            WindowEvent::Focused(true) => {
                if matches!(self.visibility, Visibility::HiddenInferred { .. }) {
                    self.reveal(now);
                }
            }
            WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::ThemeChanged(_) => self.activity.request_frame(),
            WindowEvent::KeyboardInput { .. }
            | WindowEvent::ModifiersChanged(_)
            | WindowEvent::Ime(_)
            | WindowEvent::CursorMoved { .. }
            | WindowEvent::CursorEntered { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::PinchGesture { .. }
            | WindowEvent::PanGesture { .. }
            | WindowEvent::DoubleTapGesture { .. }
            | WindowEvent::RotationGesture { .. }
            | WindowEvent::TouchpadPressure { .. }
            | WindowEvent::AxisMotion { .. }
            | WindowEvent::Touch(_) => self.mark_input(now),
            _ => {}
        }
    }

    /// Feeds a frame's render result into the pacer.
    ///
    /// A failed surface acquire (occluded, or the timeout macOS reports
    /// for invisible windows) enters hidden-by-inference; a successful
    /// frame while hidden-by-inference is a probe that found the window
    /// visible again.
    pub fn observe_frame_result<T>(&mut self, result: &Result<T, RenderError>, now: Instant) {
        match result {
            Ok(_) => {
                if matches!(self.visibility, Visibility::HiddenInferred { .. }) {
                    self.reveal(now);
                }
            }
            Err(RenderError::SurfaceOccluded)
            | Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout)) => match self.visibility {
                Visibility::Visible => {
                    self.clock.pause(now);
                    self.visibility = Visibility::HiddenInferred { last_probe: now };
                }
                // Probe failed: re-arm the interval from now.
                Visibility::HiddenInferred { .. } => {
                    self.visibility = Visibility::HiddenInferred { last_probe: now };
                }
                // The event said hidden; the acquire agreeing adds nothing.
                Visibility::HiddenByEvent => {}
            },
            Err(_) => {}
        }
    }

    /// Decides what the event loop should do this cycle.
    ///
    /// While hidden this never returns [`Pace::Render`] for activity or
    /// animations — pending activity stays latched (unconsumed) so the
    /// reveal frame renders immediately. The only hidden render is the
    /// probe frame of the inferred state.
    pub fn decide(&mut self, now: Instant, inputs: DecideInputs) -> Pace {
        match self.visibility {
            Visibility::Visible => {
                if self
                    .activity
                    .needs_frame(inputs.animations_active, inputs.has_continuous)
                {
                    return Pace::Render;
                }
                match inputs.external_deadline {
                    // Elapsed deadline: render so the owing subsystem
                    // (interval, blink) fires inside RedrawRequested.
                    Some(deadline) if deadline <= now => Pace::Render,
                    Some(deadline) => Pace::WakeAt(deadline),
                    None => Pace::Sleep,
                }
            }
            Visibility::HiddenByEvent => match inputs.external_deadline {
                Some(deadline) => Pace::WakeAt(deadline),
                None => Pace::Sleep,
            },
            Visibility::HiddenInferred { last_probe } => {
                let probe_at = last_probe + HIDDEN_PROBE_INTERVAL;
                if now >= probe_at {
                    self.visibility = Visibility::HiddenInferred { last_probe: now };
                    return Pace::Render;
                }
                let wake = match inputs.external_deadline {
                    Some(deadline) if deadline < probe_at => deadline,
                    _ => probe_at,
                };
                Pace::WakeAt(wake)
            }
        }
    }

    fn hide_by_event(&mut self, now: Instant) {
        if self.visibility == Visibility::Visible {
            self.clock.pause(now);
        }
        // Also upgrades HiddenInferred: the event outranks the inference,
        // and event-hidden needs no probe.
        self.visibility = Visibility::HiddenByEvent;
    }

    fn reveal(&mut self, now: Instant) {
        if self.visibility == Visibility::Visible {
            return;
        }
        self.clock.resume(now);
        self.visibility = Visibility::Visible;
        self.resume_pending = true;
        // The reveal frame must render even if nothing else is pending —
        // the last presented image may be arbitrarily stale.
        self.activity.request_frame();
    }
}

impl std::fmt::Debug for FramePacer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FramePacer")
            .field("visibility", &self.visibility)
            .field("resume_pending", &self.resume_pending)
            .field("activity", &self.activity)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Instant {
        Instant::now()
    }

    fn at(base: Instant, secs: f32) -> Instant {
        base + Duration::from_secs_f32(secs)
    }

    /// Consumes the initial always-render frame every pacer starts with.
    fn settled(now: Instant) -> FramePacer {
        let mut pacer = FramePacer::new(now);
        assert_eq!(pacer.decide(now, DecideInputs::default()), Pace::Render);
        pacer
    }

    fn occluded_err() -> Result<(), RenderError> {
        Err(RenderError::SurfaceOccluded)
    }

    // ---- Visible column of the decision table ----

    #[test]
    fn first_frame_renders_then_sleeps() {
        let t0 = base();
        let mut pacer = FramePacer::new(t0);
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Render);
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Sleep);
    }

    #[test]
    fn visible_activity_renders() {
        let t0 = base();
        let mut pacer = settled(t0);

        pacer.mark_input(t0);
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Render);

        let animating = DecideInputs {
            animations_active: true,
            ..Default::default()
        };
        assert_eq!(pacer.decide(t0, animating), Pace::Render);

        let continuous = DecideInputs {
            has_continuous: true,
            ..Default::default()
        };
        assert_eq!(pacer.decide(t0, continuous), Pace::Render);
    }

    #[test]
    fn visible_idle_waits_for_future_deadline_and_renders_elapsed_one() {
        let t0 = base();
        let mut pacer = settled(t0);

        let deadline = at(t0, 0.2);
        let inputs = DecideInputs {
            external_deadline: Some(deadline),
            ..Default::default()
        };
        assert_eq!(pacer.decide(t0, inputs), Pace::WakeAt(deadline));
        // Deadline elapsed: render so the owing subsystem fires in-frame.
        assert_eq!(pacer.decide(deadline, inputs), Pace::Render);
    }

    // ---- Hidden by event ----

    #[test]
    fn occluded_stops_rendering_despite_continuous_animations() {
        let t0 = base();
        let mut pacer = settled(t0);

        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);
        assert!(!pacer.is_visible());

        let inputs = DecideInputs {
            animations_active: true,
            has_continuous: true,
            ..Default::default()
        };
        assert_eq!(pacer.decide(t0, inputs), Pace::Sleep);
    }

    #[test]
    fn hidden_by_event_still_wakes_for_external_deadlines() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);

        let deadline = at(t0, 0.5);
        let inputs = DecideInputs {
            external_deadline: Some(deadline),
            ..Default::default()
        };
        assert_eq!(pacer.decide(t0, inputs), Pace::WakeAt(deadline));
    }

    #[test]
    fn activity_latched_across_hidden_interval() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);

        // A signal-style frame request lands while hidden.
        pacer.activity().request_frame();
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Sleep);
        // Still latched — hidden decide() must not have consumed it.
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Sleep);

        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 5.0));
        assert_eq!(
            pacer.decide(at(t0, 5.0), DecideInputs::default()),
            Pace::Render
        );
    }

    #[test]
    fn macos_open_occluded_sequence() {
        // macOS reports Occluded(true) at window open, before the first
        // frame ever renders. The initial frame request must survive.
        let t0 = base();
        let mut pacer = FramePacer::new(t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Sleep);

        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 1.0));
        assert_eq!(
            pacer.decide(at(t0, 1.0), DecideInputs::default()),
            Pace::Render
        );
    }

    #[test]
    fn reveal_renders_even_without_prior_activity() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Sleep);

        // Nothing happened while hidden; the reveal alone owes a frame
        // because the stale image must be replaced.
        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 2.0));
        assert_eq!(
            pacer.decide(at(t0, 2.0), DecideInputs::default()),
            Pace::Render
        );
    }

    #[test]
    fn input_reveals_hidden_window() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);

        pacer.mark_input(at(t0, 1.0));
        assert!(pacer.is_visible());
        assert_eq!(
            pacer.decide(at(t0, 1.0), DecideInputs::default()),
            Pace::Render
        );
    }

    // ---- Hidden by inference ----

    #[test]
    fn failed_acquire_enters_inferred_hidden_with_probe_cadence() {
        let t0 = base();
        let mut pacer = settled(t0);

        pacer.observe_frame_result(&occluded_err(), t0);
        assert!(!pacer.is_visible());

        // Before the probe interval: wake at the probe, no render.
        let probe_at = t0 + HIDDEN_PROBE_INTERVAL;
        assert_eq!(
            pacer.decide(at(t0, 0.5), DecideInputs::default()),
            Pace::WakeAt(probe_at)
        );

        // At the probe instant: render one probe frame.
        assert_eq!(
            pacer.decide(probe_at, DecideInputs::default()),
            Pace::Render
        );
    }

    #[test]
    fn timeout_acquire_also_enters_inferred_hidden() {
        let t0 = base();
        let mut pacer = settled(t0);
        let timeout: Result<(), RenderError> =
            Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout));
        pacer.observe_frame_result(&timeout, t0);
        assert!(!pacer.is_visible());
    }

    #[test]
    fn other_render_errors_do_not_change_visibility() {
        let t0 = base();
        let mut pacer = settled(t0);
        let lost: Result<(), RenderError> = Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost));
        pacer.observe_frame_result(&lost, t0);
        assert!(pacer.is_visible());
    }

    #[test]
    fn failed_probe_rearms_successful_probe_reveals() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_frame_result(&occluded_err(), t0);

        // First probe fires and fails: cadence re-arms from the failure.
        let p1 = t0 + HIDDEN_PROBE_INTERVAL;
        assert_eq!(pacer.decide(p1, DecideInputs::default()), Pace::Render);
        pacer.observe_frame_result(&occluded_err(), p1);
        assert_eq!(
            pacer.decide(at(t0, 1.5), DecideInputs::default()),
            Pace::WakeAt(p1 + HIDDEN_PROBE_INTERVAL)
        );

        // Second probe succeeds: visible again, rendering resumes.
        let p2 = p1 + HIDDEN_PROBE_INTERVAL;
        assert_eq!(pacer.decide(p2, DecideInputs::default()), Pace::Render);
        let ok: Result<(), RenderError> = Ok(());
        pacer.observe_frame_result(&ok, p2);
        assert!(pacer.is_visible());
        assert_eq!(pacer.decide(p2, DecideInputs::default()), Pace::Render);
    }

    #[test]
    fn inferred_probe_merges_with_earlier_external_deadline() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_frame_result(&occluded_err(), t0);

        let deadline = at(t0, 0.3);
        let inputs = DecideInputs {
            external_deadline: Some(deadline),
            ..Default::default()
        };
        assert_eq!(pacer.decide(at(t0, 0.1), inputs), Pace::WakeAt(deadline));

        // A deadline past the probe loses to the probe.
        let late = t0 + HIDDEN_PROBE_INTERVAL + Duration::from_secs(5);
        let inputs = DecideInputs {
            external_deadline: Some(late),
            ..Default::default()
        };
        assert_eq!(
            pacer.decide(at(t0, 0.1), inputs),
            Pace::WakeAt(t0 + HIDDEN_PROBE_INTERVAL)
        );
    }

    #[test]
    fn focus_clears_inferred_hidden_only() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_frame_result(&occluded_err(), t0);
        pacer.observe_window_event(&WindowEvent::Focused(true), at(t0, 0.5));
        assert!(pacer.is_visible());

        // But focus does not override the authoritative event.
        pacer.observe_window_event(&WindowEvent::Occluded(true), at(t0, 1.0));
        pacer.observe_window_event(&WindowEvent::Focused(true), at(t0, 1.5));
        assert!(!pacer.is_visible());
    }

    // ---- Event outranks inference ----

    #[test]
    fn event_upgrades_inferred_hidden_and_stops_probing() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_frame_result(&occluded_err(), t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), at(t0, 0.1));

        // No probe render even long past the probe interval.
        assert_eq!(
            pacer.decide(at(t0, 10.0), DecideInputs::default()),
            Pace::Sleep
        );
    }

    #[test]
    fn acquire_failure_does_not_downgrade_event_hidden() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);
        pacer.observe_frame_result(&occluded_err(), at(t0, 0.1));

        // Still event-hidden: sleeping, not probing.
        assert_eq!(
            pacer.decide(at(t0, 10.0), DecideInputs::default()),
            Pace::Sleep
        );
        // And Ok results don't clear event-hidden either (only the
        // event's own false pair or input do).
        let ok: Result<(), RenderError> = Ok(());
        pacer.observe_frame_result(&ok, at(t0, 10.0));
        assert!(!pacer.is_visible());
    }

    // ---- Paced clock ----

    #[test]
    fn clock_freezes_while_hidden_and_resumes_on_reveal() {
        let t0 = base();
        let mut pacer = settled(t0);

        assert_eq!(pacer.time(at(t0, 2.0)), 2.0);

        pacer.observe_window_event(&WindowEvent::Occluded(true), at(t0, 2.0));
        // Ten hidden seconds don't advance the clock.
        assert_eq!(pacer.time(at(t0, 12.0)), 2.0);

        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 12.0));
        assert_eq!(pacer.time(at(t0, 12.0)), 2.0);
        // Visible time accumulates again.
        assert_eq!(pacer.time(at(t0, 13.5)), 3.5);
    }

    #[test]
    fn clock_pauses_on_inferred_hidden_too() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_frame_result(&occluded_err(), at(t0, 1.0));
        assert_eq!(pacer.time(at(t0, 4.0)), 1.0);
    }

    #[test]
    fn redundant_visibility_reports_do_not_skew_the_clock() {
        let t0 = base();
        let mut pacer = settled(t0);

        // Occluded(false) while already visible: no-op.
        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 1.0));
        assert!(!pacer.take_resume_pending());

        // Double-hide then double-reveal keeps accumulation consistent.
        pacer.observe_window_event(&WindowEvent::Occluded(true), at(t0, 2.0));
        pacer.observe_window_event(&WindowEvent::Occluded(true), at(t0, 3.0));
        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 10.0));
        assert_eq!(pacer.time(at(t0, 11.0)), 3.0);
    }

    #[test]
    fn resume_pending_fires_once_per_reveal() {
        let t0 = base();
        let mut pacer = settled(t0);
        assert!(!pacer.take_resume_pending());

        pacer.observe_window_event(&WindowEvent::Occluded(true), t0);
        assert!(!pacer.take_resume_pending());

        pacer.observe_window_event(&WindowEvent::Occluded(false), at(t0, 5.0));
        assert!(pacer.take_resume_pending());
        assert!(!pacer.take_resume_pending());
    }

    // ---- Event classification ----

    #[test]
    fn resize_latches_a_frame() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(
            &WindowEvent::Resized(winit::dpi::PhysicalSize::new(800, 600)),
            t0,
        );
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Render);
    }

    #[test]
    fn irrelevant_events_do_not_wake_rendering() {
        let t0 = base();
        let mut pacer = settled(t0);
        pacer.observe_window_event(&WindowEvent::CloseRequested, t0);
        pacer.observe_window_event(&WindowEvent::Focused(false), t0);
        assert_eq!(pacer.decide(t0, DecideInputs::default()), Pace::Sleep);
    }

    #[test]
    fn suspended_pauses_clock_suppresses_renders_and_resumed_reveals() {
        let t0 = base();
        let mut pacer = settled(t0);
        assert_eq!(pacer.time(at(t0, 2.0)), 2.0);

        pacer.observe_suspended(at(t0, 2.0));
        assert!(!pacer.is_visible());
        assert_eq!(pacer.time(at(t0, 10.0)), 2.0);
        assert_eq!(
            pacer.decide(
                at(t0, 10.0),
                DecideInputs {
                    animations_active: true,
                    has_continuous: true,
                    external_deadline: None,
                },
            ),
            Pace::Sleep
        );

        pacer.observe_resumed(at(t0, 10.0));
        assert!(pacer.is_visible());
        assert!(pacer.take_resume_pending());
        assert!(!pacer.take_resume_pending());
        assert_eq!(pacer.time(at(t0, 11.5)), 3.5);
        assert_eq!(
            pacer.decide(at(t0, 11.5), DecideInputs::default()),
            Pace::Render
        );
    }
}
