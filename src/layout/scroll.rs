//! Scroll physics primitive.
//!
//! [`Scroller`] is the engine-level state machine that turns scroll *input* (a
//! [`ScrollEvent`], or a raw delta) into a scroll *offset*: momentum decay,
//! velocity estimation, rubber-band overscroll, and the bounce spring.
//! It sits between the winit translation that produces [`ScrollEvent`]s and the
//! `ViewTree` offset application that consumes the result — the "how things move"
//! middle of the scroll loop, alongside [`spring_step`](crate::math::spring_step)
//! which it builds on.
//!
//! Widgets read the offset; they do not own the physics. A typical frame:
//!
//! ```ignore
//! let mut scroller = Scroller::new().with_overscroll(OverscrollMode::Bounce);
//! scroller.set_bounds(content_w, viewport_w, content_h, viewport_h);
//!
//! scroller.apply_event(&scroll_event); // reads delta / precise / phase / momentum
//! scroller.tick(dt);                   // momentum decay, rubber band, bounce spring
//! let (x, y) = (scroller.offset_x(), scroller.offset());
//! ```

use std::collections::VecDeque;
use std::time::Duration;

use web_time::Instant;

use crate::api::events::{ScrollEvent, ScrollPhase};
use crate::api::{ResolvedDirection, Transition};
use crate::layout::Rect;
use crate::math::spring_step;

// =============================================================================
// Overscroll Mode
// =============================================================================

/// Behavior when scrolling past content boundaries.
///
/// macOS/iOS use rubber-band bounce, Android shows an edge glow,
/// and Windows clamps to a hard stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum OverscrollMode {
    /// Rubber-band bounce (macOS/iOS).
    Bounce,
    /// Colored edge glow (Android).
    Glow,
    /// Hard stop — no overscroll (Windows).
    #[default]
    Clamp,
}

// =============================================================================
// Scroll Physics Constants
// =============================================================================

/// Standard momentum deceleration rate (per millisecond).
/// After 1 second: 0.998^1000 ≈ 0.135 (13.5% velocity remaining).
pub const DECELERATION_NORMAL: f32 = 0.998;

/// Fast momentum deceleration rate (per millisecond).
/// After 1 second: 0.99^1000 ≈ 0.000043 (essentially stopped).
pub const DECELERATION_FAST: f32 = 0.99;

/// Coefficient for rubber-band overscroll resistance during active input.
/// Standard rubber-band resistance coefficient.
pub const RUBBER_BAND_COEFFICIENT: f32 = 0.55;

/// The spring an animated scroll-to rides to its target.
const SCROLL_TO_SPRING: Transition = Transition::spring(Duration::from_millis(440), 0.0);

/// The spring an overscrolled edge returns in-bounds on.
const BOUNCE_BACK_SPRING: Transition = Transition::spring(Duration::from_millis(360), 0.0);

/// Sensitivity multiplier for edge glow intensity.
/// Higher = glow appears faster from small overscroll amounts.
const GLOW_SENSITIVITY: f32 = 4.0;

/// Exponential decay rate for edge glow (per second).
/// Higher = faster fade. At 8.0, full decay ≈ 0.6s (matches Android EdgeEffect recede).
const GLOW_DECAY_RATE: f32 = 8.0;

/// Time window for velocity estimation (seconds).
/// Only samples within this window contribute to velocity calculation.
pub const VELOCITY_WINDOW: f32 = 0.1; // 100ms

/// Grace period before momentum kicks in (seconds).
/// Prevents momentum from starting while user is still actively scrolling.
pub const INPUT_GRACE_PERIOD: f32 = 0.05; // 50ms

/// Minimum velocity threshold (pixels/second).
/// Below this, momentum stops completely.
pub const VELOCITY_THRESHOLD: f32 = 0.5;

/// Maximum momentum velocity (pixels/second).
/// Caps how fast momentum can go, even from fast flicks.
/// iOS typically caps around 1000-1500 px/s for comfortable scrolling.
pub const MAX_MOMENTUM_VELOCITY: f32 = 1200.0;

// =============================================================================
// Clock
// =============================================================================

/// Monotonic time source for the physics, in seconds.
///
/// Production uses the wall clock ([`Instant`]); the grace period and velocity
/// window only need a consistent monotonic reading. Tests use a manual clock so
/// an event stream can be replayed deterministically without `sleep`.
///
/// Readings are `f64` because they count from the scroller's creation, and a
/// root viewport lives as long as the app: in `f32` they would coarsen to 4 ms
/// steps after 9 hours and 62.5 ms after a week, wider than the input interval
/// the velocity window measures.
#[derive(Debug, Clone)]
enum Clock {
    /// Wall-clock time, measured as elapsed seconds since `start`.
    System { start: Instant },
    /// Test clock advanced explicitly via [`Scroller::advance_time`].
    Manual { now: f64 },
}

impl Clock {
    fn now(&self) -> f64 {
        match self {
            Clock::System { start } => start.elapsed().as_secs_f64(),
            Clock::Manual { now } => *now,
        }
    }

    fn advance(&mut self, dt: f32) {
        if let Clock::Manual { now } = self {
            *now += f64::from(dt);
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Clock::System {
            start: Instant::now(),
        }
    }
}

// =============================================================================
// Scroll Sample
// =============================================================================

/// A single scroll input sample with timestamp.
#[derive(Debug, Clone, Copy)]
struct ScrollSample {
    /// When this sample was recorded (clock seconds).
    timestamp_secs: f64,
    /// The delta value (in pixels).
    delta: f32,
}

// =============================================================================
// Axis State
// =============================================================================

/// Per-axis scroll state with velocity estimation.
///
/// Time-source-free: the owning [`Scroller`] reads its [`Clock`] once per call
/// and threads `now` in, so the same engine can run on the wall clock in
/// production and a manual clock in tests.
#[derive(Debug, Clone)]
struct AxisState {
    /// Display offset in pixels (what consumers see and use for positioning).
    /// Computed from `raw_offset` via rubber-band formula when overscrolling.
    offset: f32,
    /// Raw unclamped offset — the "truth" of where the user has scrolled.
    /// Equal to `offset` when in-bounds. Exceeds bounds during overscroll.
    raw_offset: f32,
    /// Current scroll velocity in pixels/second (estimated or momentum).
    velocity: f32,
    /// Samples from the trailing [`VELOCITY_WINDOW`], oldest first. Kept by
    /// age, not count, so the window is whole at any input rate.
    samples: VecDeque<ScrollSample>,
    /// Time of last input (for grace period detection), in clock seconds.
    last_input_time: f64,
    /// Target offset for animated scroll-to (None = no animation in progress).
    scroll_target: Option<f32>,
    /// Glow intensity at the start edge (top/left), 0.0–1.0.
    glow_start: f32,
    /// Glow intensity at the end edge (bottom/right), 0.0–1.0.
    glow_end: f32,
    /// Latches once the current OS-momentum stream has overshot an edge, so the
    /// rest of that stream is absorbed rather than re-applied. Without it, the
    /// bounce spring returns the offset in-bounds while the (still-arriving)
    /// momentum stream pushes it back past the edge — a second, delayed bounce.
    /// Reset at each momentum-begin and on any active gesture.
    momentum_absorbed: bool,
}

impl Default for AxisState {
    fn default() -> Self {
        Self {
            offset: 0.0,
            raw_offset: 0.0,
            velocity: 0.0,
            samples: VecDeque::new(),
            last_input_time: 0.0,
            scroll_target: None,
            glow_start: 0.0,
            glow_end: 0.0,
            momentum_absorbed: false,
        }
    }
}

impl AxisState {
    fn new() -> Self {
        Self::default()
    }

    fn at(offset: f32) -> Self {
        Self {
            offset,
            raw_offset: offset,
            ..Default::default()
        }
    }

    /// Hyperbolic rubber-band overscroll position formula.
    ///
    /// Maps an overscroll distance to a displayed distance. The result is
    /// asymptotic to `viewport` — no matter how far you overscroll, the
    /// displayed offset never exceeds the viewport size.
    ///
    /// Formula: `(1 - 1 / (x * c / d + 1)) * d`
    /// where x = overscroll pixels, c = coefficient (0.55), d = viewport size.
    ///
    /// Properties:
    /// - Continuous at the boundary (0 overscroll = 0 displayed)
    /// - Path-independent (same total movement = same result regardless of event count)
    /// - Matches iOS UIScrollView behavior
    fn rubber_band_position(overscroll: f32, viewport: f32) -> f32 {
        if viewport <= 0.0 || overscroll.abs() < 0.001 {
            return 0.0;
        }
        let c = RUBBER_BAND_COEFFICIENT;
        let abs_x = overscroll.abs();
        let d = viewport;
        let clamped = (1.0 - 1.0 / (abs_x * c / d + 1.0)) * d;
        clamped.copysign(overscroll)
    }

    /// Computes the display offset from raw_offset using rubber-band for overscroll.
    fn display_offset(&self, max_scroll: f32, viewport_size: f32) -> f32 {
        if self.raw_offset < 0.0 {
            Self::rubber_band_position(self.raw_offset, viewport_size)
        } else if self.raw_offset > max_scroll {
            let overscroll = self.raw_offset - max_scroll;
            max_scroll + Self::rubber_band_position(overscroll, viewport_size)
        } else {
            self.raw_offset
        }
    }

    /// Whether `delta` (in offset units, already sign-converted from the
    /// event) has anywhere to go on this axis.
    ///
    /// A zero delta has room by definition — the phases that carry no
    /// movement (gesture start, lift) are part of a gesture this axis is
    /// handling, not evidence that it ran out.
    fn has_room(&self, delta: f32, max_scroll: f32) -> bool {
        // Against the clamped position, so an in-progress rubber-band bounce
        // is not mistaken for scrollable content.
        let position = self.raw_offset.clamp(0.0, max_scroll);
        if delta < 0.0 {
            position > 0.0
        } else if delta > 0.0 {
            position < max_scroll
        } else {
            true
        }
    }

    /// Updates the display offset from raw_offset.
    fn sync_display_offset(&mut self, max_scroll: f32, viewport_size: f32) {
        self.offset = self.display_offset(max_scroll, viewport_size);
    }

    /// Records a scroll delta sample and applies it directly to position.
    ///
    /// When overscrolling (past bounds), behavior depends on `overscroll_mode`:
    /// - **Bounce**: rubber-band overscroll resistance
    /// - **Clamp**: Hard stop at boundaries
    /// - **Glow**: Hard stop + tracks glow intensity for edge overlay
    ///
    /// # Arguments
    /// * `now` - Current clock time in seconds (from the owning [`Scroller`])
    /// * `delta` - Scroll delta in pixels
    /// * `precise` - Whether this is a precise (trackpad) event
    /// * `phase` - Scroll gesture phase from the platform
    /// * `momentum` - Whether this is OS-provided post-lift momentum (not an
    ///   active finger drag). Drives the overscroll guard below.
    /// * `max_scroll` - Maximum scroll offset (content_size - viewport_size)
    /// * `viewport_size` - Size of the viewport for rubber-band calculation
    /// * `overscroll_mode` - How to handle overscroll
    ///
    /// The `phase` field drives momentum behavior:
    /// - `Started`/`Moved`: Active input — apply deltas, estimate velocity
    /// - `Ended`: Finger lifted — begin momentum from estimated velocity
    /// - `Unknown`: No phase info (mouse wheel, some platforms) — use the
    ///   `precise` heuristic
    #[allow(clippy::too_many_arguments)]
    fn apply_delta(
        &mut self,
        now: f64,
        delta: f32,
        precise: bool,
        phase: ScrollPhase,
        momentum: bool,
        max_scroll: f32,
        viewport_size: f32,
        overscroll_mode: OverscrollMode,
    ) {
        // User interaction cancels any in-progress animated scroll
        self.scroll_target = None;

        // OS-provided momentum (post finger-lift), reconstructed in the winit layer
        // because winit collapses `momentumPhase` into plain `TouchPhase` (see
        // `ScrollEvent::momentum`). It drives position directly and never feeds
        // velocity estimation — the OS already shaped the decay curve.
        if momentum {
            // The momentum-begin (`Started`) supersedes any velocity our estimator
            // armed at the finger-lift `Ended`: kill it once, here, so it neither
            // double-integrates in-bounds nor seeds the bounce spring with the full
            // flick velocity. Crucially we do NOT re-zero on the following momentum
            // events — that would restart the spring every frame (a visible jitter).
            if phase == ScrollPhase::Started {
                self.velocity = 0.0;
                self.momentum_absorbed = false; // new stream
            }
            match overscroll_mode {
                OverscrollMode::Bounce => {
                    let is_overscrolled = self.raw_offset < 0.0 || self.raw_offset > max_scroll;
                    if is_overscrolled || self.momentum_absorbed {
                        // Once this stream overshoots, absorb the rest of it. Dropping
                        // only while `is_overscrolled` isn't enough: the bounce spring
                        // returns the offset in-bounds mid-stream, and the still-arriving
                        // momentum would push it back past the edge — a second bounce.
                        // The latch keeps dropping until the stream ends, leaving
                        // `velocity` to the spring so it isn't interrupted.
                        self.momentum_absorbed = true;
                    } else {
                        self.raw_offset += delta;
                        self.sync_display_offset(max_scroll, viewport_size);
                    }
                }
                OverscrollMode::Clamp => {
                    self.raw_offset = (self.raw_offset + delta).clamp(0.0, max_scroll);
                    self.offset = self.raw_offset;
                }
                OverscrollMode::Glow => {
                    self.apply_glow_delta(delta, max_scroll, viewport_size);
                }
            }
            return;
        }

        // --- Active input (finger on trackpad) or mouse wheel ---
        // A real gesture supersedes any prior momentum, including its absorb latch.
        self.momentum_absorbed = false;
        match overscroll_mode {
            OverscrollMode::Bounce => {
                // Apply to raw offset; the rubber-band formula maps it to display.
                self.raw_offset += delta;
                self.sync_display_offset(max_scroll, viewport_size);
            }
            OverscrollMode::Clamp => {
                self.raw_offset = (self.raw_offset + delta).clamp(0.0, max_scroll);
                self.offset = self.raw_offset;
            }
            OverscrollMode::Glow => {
                self.apply_glow_delta(delta, max_scroll, viewport_size);
            }
        }

        self.last_input_time = now;

        match phase {
            ScrollPhase::Started | ScrollPhase::Moved => {
                // Active gesture — record samples for velocity estimation,
                // but don't start momentum yet (finger is still on trackpad).
                self.record_sample(now, delta);
                // Keep velocity zeroed during active input — momentum hasn't started.
                self.velocity = 0.0;
            }
            ScrollPhase::Ended => {
                // Finger lifted — arm momentum from the estimated velocity. This is
                // the fallback the physics integrates when no OS momentum follows. If
                // the source does emit OS momentum, its momentum-begin (above)
                // supersedes this by zeroing the velocity — decided per gesture from
                // the event stream, never per platform.
                let estimated = self.estimate_velocity(now);
                self.velocity = estimated.clamp(-MAX_MOMENTUM_VELOCITY, MAX_MOMENTUM_VELOCITY);
                self.clear_samples();
            }
            ScrollPhase::Cancelled => {
                // Gesture cancelled — stop everything.
                self.velocity = 0.0;
                self.clear_samples();
            }
            ScrollPhase::Unknown => {
                // No phase info — fall back to precise/mouse-wheel heuristic.
                if precise {
                    // Precise event with no phase (rare/synthetic). Apply delta
                    // directly without arming our own momentum; don't clear
                    // velocity so any in-progress momentum keeps blending.
                } else {
                    // Mouse wheel: provide our own momentum.
                    self.record_sample(now, delta);

                    let estimated = self.estimate_velocity(now);
                    self.velocity = estimated.clamp(-MAX_MOMENTUM_VELOCITY, MAX_MOMENTUM_VELOCITY);
                }
            }
        }
    }

    /// Applies a delta in [`OverscrollMode::Glow`]: clamps to bounds and accrues
    /// edge-glow intensity from the attempted overscroll. Shared by the active and
    /// OS-momentum paths.
    fn apply_glow_delta(&mut self, delta: f32, max_scroll: f32, viewport_size: f32) {
        let new_offset = self.raw_offset + delta;
        if new_offset < 0.0 {
            let overscroll_amount = -new_offset;
            self.glow_start =
                (self.glow_start + overscroll_amount * GLOW_SENSITIVITY / viewport_size).min(1.0);
        } else if new_offset > max_scroll && max_scroll > 0.0 {
            let overscroll_amount = new_offset - max_scroll;
            self.glow_end =
                (self.glow_end + overscroll_amount * GLOW_SENSITIVITY / viewport_size).min(1.0);
        }
        self.raw_offset = new_offset.clamp(0.0, max_scroll);
        self.offset = self.raw_offset;
    }

    /// Records a sample for the release velocity, dropping those that have
    /// aged out of [`VELOCITY_WINDOW`].
    fn record_sample(&mut self, now: f64, delta: f32) {
        let cutoff = now - f64::from(VELOCITY_WINDOW);
        while self
            .samples
            .front()
            .is_some_and(|sample| sample.timestamp_secs < cutoff)
        {
            self.samples.pop_front();
        }
        self.samples.push_back(ScrollSample {
            timestamp_secs: now,
            delta,
        });
    }

    /// Velocity over the samples in the trailing [`VELOCITY_WINDOW`]: the
    /// distance moved after the oldest of them, over the time since it. The
    /// oldest sample's own delta is motion from before that span.
    fn estimate_velocity(&self, now: f64) -> f32 {
        let cutoff = now - f64::from(VELOCITY_WINDOW);
        let mut in_window = self
            .samples
            .iter()
            .filter(|sample| sample.timestamp_secs >= cutoff);
        let Some(oldest) = in_window.next() else {
            return 0.0;
        };

        let mut distance = 0.0;
        let mut newest = oldest.timestamp_secs;
        for sample in in_window {
            distance += sample.delta;
            newest = sample.timestamp_secs;
        }

        let span = (newest - oldest.timestamp_secs) as f32;
        // Under a millisecond, the quotient turns timing noise into huge
        // speeds.
        if span > 0.001 { distance / span } else { 0.0 }
    }

    /// Clears all samples (e.g., when programmatically setting offset).
    fn clear_samples(&mut self) {
        self.samples.clear();
    }

    /// Physics tick for this axis.
    fn is_at_rest(&self, max_scroll: f32, mode: OverscrollMode) -> bool {
        let overscrolled = mode == OverscrollMode::Bounce
            && (self.raw_offset < 0.0 || self.raw_offset > max_scroll);
        self.velocity == 0.0
            && self.scroll_target.is_none()
            && self.glow_start == 0.0
            && self.glow_end == 0.0
            && !overscrolled
    }

    fn tick(
        &mut self,
        now: f64,
        dt: f32,
        content_size: f32,
        viewport_size: f32,
        deceleration_rate: f32,
        overscroll_mode: OverscrollMode,
    ) {
        let max_scroll = (content_size - viewport_size).max(0.0);
        let time_since_input = (now - self.last_input_time) as f32;

        // Decay glow intensity (exponential: half-life ≈ 0.35s)
        if overscroll_mode == OverscrollMode::Glow {
            let glow_decay = (-dt * GLOW_DECAY_RATE).exp();
            self.glow_start *= glow_decay;
            self.glow_end *= glow_decay;
            if self.glow_start < 0.01 {
                self.glow_start = 0.0;
            }
            if self.glow_end < 0.01 {
                self.glow_end = 0.0;
            }
        }

        // Animated scroll-to target takes priority over everything else
        if let Some(target) = self.scroll_target {
            (self.raw_offset, self.velocity) =
                spring_step(self.raw_offset, self.velocity, target, SCROLL_TO_SPRING, dt);

            // Settle when close enough
            if (self.raw_offset - target).abs() < 0.5 && self.velocity.abs() < 0.5 {
                self.raw_offset = target;
                self.offset = target;
                self.velocity = 0.0;
                self.scroll_target = None;
            } else {
                self.offset = self.raw_offset;
            }
            return;
        }

        match overscroll_mode {
            OverscrollMode::Bounce => {
                if time_since_input > INPUT_GRACE_PERIOD {
                    // No active input — check if we need to bounce back or coast.
                    let is_overscrolled = self.raw_offset < 0.0 || self.raw_offset > max_scroll;

                    if is_overscrolled {
                        // Spring in DISPLAY space for consistent visual timing.
                        // The rubber-band formula compresses raw_offset nonlinearly,
                        // so springing raw_offset gives depth-dependent return times
                        // (deeper overscroll = slower return). Springing the display
                        // offset directly gives the same snap-back at any depth,
                        // matching standard momentum scroll behavior.
                        let display_target = self.offset.clamp(0.0, max_scroll);
                        (self.offset, self.velocity) = spring_step(
                            self.offset,
                            self.velocity,
                            display_target,
                            BOUNCE_BACK_SPRING,
                            dt,
                        );

                        // Settle when close enough
                        if (self.offset - display_target).abs() < 0.5 && self.velocity.abs() < 0.5 {
                            self.offset = display_target;
                            self.raw_offset = display_target;
                            self.velocity = 0.0;
                        } else {
                            // Keep raw_offset in sync: if user grabs during bounce-back,
                            // apply_delta will start from current raw_offset, so set it
                            // to match the display (undoing rubber-band compression).
                            self.raw_offset = self.offset;
                        }
                    } else {
                        // In-bounds momentum: integrate raw_offset, then decay velocity.
                        self.raw_offset += self.velocity * dt;
                        let decay = deceleration_rate.powf(dt * 1000.0);
                        self.velocity *= decay;

                        if self.velocity.abs() < VELOCITY_THRESHOLD {
                            self.velocity = 0.0;
                        }
                        // Route through the rubber-band display map: a fast own-momentum
                        // frame can carry raw_offset across the edge in one step, and the
                        // display offset must never leak that uncompressed value (the next
                        // tick's spring would otherwise snap back from a too-deep offset).
                        self.offset = self.display_offset(max_scroll, viewport_size);
                    }
                }
            }
            OverscrollMode::Clamp | OverscrollMode::Glow => {
                if time_since_input > INPUT_GRACE_PERIOD {
                    // Momentum phase: integrate raw_offset, then decay velocity.
                    self.raw_offset += self.velocity * dt;
                    let decay = deceleration_rate.powf(dt * 1000.0);
                    self.velocity *= decay;

                    // Glow: momentum hitting the edge creates a glow burst
                    if overscroll_mode == OverscrollMode::Glow {
                        if self.raw_offset <= 0.0 && self.velocity < -VELOCITY_THRESHOLD {
                            self.glow_start = (self.glow_start
                                + self.velocity.abs() * dt * GLOW_SENSITIVITY / viewport_size)
                                .min(1.0);
                        }
                        if self.raw_offset >= max_scroll && self.velocity > VELOCITY_THRESHOLD {
                            self.glow_end = (self.glow_end
                                + self.velocity.abs() * dt * GLOW_SENSITIVITY / viewport_size)
                                .min(1.0);
                        }
                    }

                    // Clamp to bounds and stop velocity at edges
                    if self.raw_offset < 0.0 {
                        self.raw_offset = 0.0;
                        self.velocity = 0.0;
                    } else if self.raw_offset > max_scroll {
                        self.raw_offset = max_scroll;
                        self.velocity = 0.0;
                    }

                    self.offset = self.raw_offset;

                    if self.velocity.abs() < VELOCITY_THRESHOLD {
                        self.velocity = 0.0;
                    }
                }
            }
        }
        // During grace period: no momentum applied, position already updated by apply_delta
    }
}

// =============================================================================
// Scroller
// =============================================================================

/// Scroll physics state with velocity estimation and spring momentum.
///
/// Turns scroll input into a scroll offset:
/// - Deltas are applied directly to position
/// - Velocity is estimated from the rate of incoming deltas
/// - When input stops, momentum is simulated using exponential deceleration constants
/// - Overscroll behavior depends on the mode (bounce, clamp, or glow)
///
/// Supports both vertical and horizontal scrolling. The primary entry point is
/// [`apply_event`](Self::apply_event) (and its per-axis variants), which read
/// delta, `precise`, `phase`, and `momentum` straight off a [`ScrollEvent`] so
/// consumers don't re-derive direction or momentum at the call site. The
/// lower-level [`apply_delta`](Self::apply_delta) variants remain for
/// programmatic and test callers.
#[derive(Debug, Clone)]
pub struct Scroller {
    /// Vertical axis state.
    vertical: AxisState,
    /// Horizontal axis state.
    horizontal: AxisState,
    /// Monotonic time source (wall clock in production, manual in tests).
    clock: Clock,
    /// Deceleration rate (per millisecond). Default is DECELERATION_NORMAL.
    deceleration_rate: f32,
    /// Content height for rubber-band calculation.
    content_height: f32,
    /// Viewport height for rubber-band calculation.
    viewport_height: f32,
    /// Content width for rubber-band calculation.
    content_width: f32,
    /// Viewport width for rubber-band calculation.
    viewport_width: f32,
    /// Overscroll behavior (bounce, clamp, glow).
    overscroll_mode: OverscrollMode,
    /// Inline direction of the scroll container (LTR: right overflow, rest at
    /// left edge; RTL: left overflow, rest at right edge).
    direction: ResolvedDirection,
}

impl Default for Scroller {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for Scroller {
    fn eq(&self, other: &Self) -> bool {
        // Compare observable state, configuration, AND bounds.
        // Signal::set() skips updates when PartialEq returns true, so every field
        // that affects scroll behavior must be compared here. The clock is a time
        // source, not observable state, and is deliberately excluded.
        self.overscroll_mode == other.overscroll_mode
            && self.direction == other.direction
            && (self.vertical.offset - other.vertical.offset).abs() < 0.001
            && (self.vertical.velocity - other.vertical.velocity).abs() < 0.1
            && (self.horizontal.offset - other.horizontal.offset).abs() < 0.001
            && (self.horizontal.velocity - other.horizontal.velocity).abs() < 0.1
            && self.vertical.scroll_target == other.vertical.scroll_target
            && self.horizontal.scroll_target == other.horizontal.scroll_target
            && (self.vertical.glow_start - other.vertical.glow_start).abs() < 0.001
            && (self.vertical.glow_end - other.vertical.glow_end).abs() < 0.001
            && (self.horizontal.glow_start - other.horizontal.glow_start).abs() < 0.001
            && (self.horizontal.glow_end - other.horizontal.glow_end).abs() < 0.001
            && (self.content_height - other.content_height).abs() < 0.5
            && (self.viewport_height - other.viewport_height).abs() < 0.5
            && (self.content_width - other.content_width).abs() < 0.5
            && (self.viewport_width - other.viewport_width).abs() < 0.5
    }
}

impl Scroller {
    /// Creates a new scroller at offset 0.
    pub fn new() -> Self {
        Self {
            vertical: AxisState::new(),
            horizontal: AxisState::new(),
            clock: Clock::default(),
            deceleration_rate: DECELERATION_NORMAL,
            content_height: 0.0,
            viewport_height: 0.0,
            content_width: 0.0,
            viewport_width: 0.0,
            overscroll_mode: OverscrollMode::default(),
            direction: ResolvedDirection::Ltr,
        }
    }

    /// Creates a scroller at a specific vertical offset.
    pub fn at(offset: f32) -> Self {
        Self {
            vertical: AxisState::at(offset),
            ..Self::new()
        }
    }

    /// Creates a scroller at specific offsets.
    pub fn at_xy(offset_x: f32, offset_y: f32) -> Self {
        Self {
            vertical: AxisState::at(offset_y),
            horizontal: AxisState::at(offset_x),
            ..Self::new()
        }
    }

    /// Sets the deceleration rate. Use DECELERATION_NORMAL or DECELERATION_FAST.
    pub fn with_deceleration(mut self, rate: f32) -> Self {
        self.deceleration_rate = rate;
        self
    }

    /// Sets the overscroll behavior.
    pub fn with_overscroll(mut self, mode: OverscrollMode) -> Self {
        self.overscroll_mode = mode;
        self
    }

    /// Sets the overscroll mode (mutating).
    pub fn set_overscroll_mode(&mut self, mode: OverscrollMode) {
        self.overscroll_mode = mode;
    }

    /// Returns the current overscroll mode.
    pub fn overscroll_mode(&self) -> OverscrollMode {
        self.overscroll_mode
    }

    /// Sets the inline direction for horizontal scrolling (builder).
    ///
    /// In [`ResolvedDirection::Rtl`], rest offset `0.0` shows the rightmost
    /// (inline-start) content, positive `offset_x` scrolls toward the left
    /// (inline-end) overflow, physical horizontal pan deltas flip sign so
    /// dragging right reveals content on the left, and
    /// [`child_translation_x`](Self::child_translation_x) is positive.
    pub fn with_direction(mut self, direction: ResolvedDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Sets the inline direction for horizontal scrolling (mutating).
    pub fn set_direction(&mut self, direction: ResolvedDirection) {
        self.direction = direction;
    }

    /// Returns the inline direction for horizontal scrolling.
    pub fn direction(&self) -> ResolvedDirection {
        self.direction
    }

    /// Maximum reachable horizontal scroll distance in logical pixels.
    #[inline]
    pub fn max_scroll_x(&self) -> f32 {
        (self.content_width - self.viewport_width).max(0.0)
    }

    /// Maximum reachable vertical scroll distance in logical pixels.
    #[inline]
    pub fn max_scroll_y(&self) -> f32 {
        (self.content_height - self.viewport_height).max(0.0)
    }

    /// Physical horizontal translation to pass to [`ViewTree::set_scroll_offset`](crate::layout::ViewTree::set_scroll_offset).
    ///
    /// Returns `-offset_x()` in LTR (shifting children left to reveal right
    /// overflow) and `+offset_x()` in RTL (shifting children right to reveal
    /// left overflow).
    #[inline]
    pub fn child_translation_x(&self) -> f32 {
        if self.direction.is_rtl() {
            self.horizontal.offset
        } else {
            -self.horizontal.offset
        }
    }

    /// Physical `(x, y)` child translation to pass to
    /// [`ViewTree::set_scroll_offset`](crate::layout::ViewTree::set_scroll_offset).
    #[inline]
    pub fn child_translation(&self) -> (f32, f32) {
        (self.child_translation_x(), -self.vertical.offset)
    }

    /// Sets the content and viewport dimensions for rubber-band physics.
    ///
    /// Call this when dimensions change (e.g., after layout or content updates).
    pub fn set_bounds(
        &mut self,
        content_width: f32,
        viewport_width: f32,
        content_height: f32,
        viewport_height: f32,
    ) {
        self.content_width = content_width;
        self.viewport_width = viewport_width;
        self.content_height = content_height;
        self.viewport_height = viewport_height;
    }

    /// Sets the vertical bounds for rubber-band physics.
    pub fn set_vertical_bounds(&mut self, content_height: f32, viewport_height: f32) {
        self.content_height = content_height;
        self.viewport_height = viewport_height;
    }

    /// Sets the horizontal bounds for rubber-band physics.
    pub fn set_horizontal_bounds(&mut self, content_width: f32, viewport_width: f32) {
        self.content_width = content_width;
        self.viewport_width = viewport_width;
    }

    /// Current vertical scroll offset in pixels.
    pub fn offset(&self) -> f32 {
        self.vertical.offset
    }

    /// Current vertical scroll velocity in pixels/second.
    pub fn velocity(&self) -> f32 {
        self.vertical.velocity
    }

    /// Current horizontal scroll offset in pixels.
    pub fn offset_x(&self) -> f32 {
        self.horizontal.offset
    }

    /// Current horizontal scroll velocity in pixels/second.
    pub fn velocity_x(&self) -> f32 {
        self.horizontal.velocity
    }

    /// Current 2D scroll offset `(x, y)` in pixels.
    pub fn offset_2d(&self) -> (f32, f32) {
        (self.horizontal.offset, self.vertical.offset)
    }

    /// Returns the viewport height.
    pub fn viewport_height(&self) -> f32 {
        self.viewport_height
    }

    /// Returns the viewport width.
    pub fn viewport_width(&self) -> f32 {
        self.viewport_width
    }

    /// Returns the content height.
    pub fn content_height(&self) -> f32 {
        self.content_height
    }

    /// Returns the content width.
    pub fn content_width(&self) -> f32 {
        self.content_width
    }

    /// Current vertical scroll target for an in-flight animated scroll, if any.
    pub fn scroll_target(&self) -> Option<f32> {
        self.vertical.scroll_target
    }

    /// Shifts the vertical scroll coordinate system by `delta` pixels without
    /// interrupting momentum, gesture samples, or an in-flight animated scroll.
    ///
    /// Use this when content above the viewport changes height (such as a
    /// virtualized list replacing an estimated row height with a measured one,
    /// or prepending items) so visible content stays stationary on screen.
    /// Update [`set_vertical_bounds`](Self::set_vertical_bounds) with the new
    /// content height first so clamping uses the updated range.
    pub fn shift_vertical_offset(&mut self, delta: f32) {
        if !delta.is_finite() || delta == 0.0 {
            return;
        }
        let max_scroll = (self.content_height - self.viewport_height).max(0.0);
        let overscrolled = (self.vertical.offset - self.vertical.raw_offset).abs() > 0.001;
        if overscrolled {
            self.vertical.raw_offset += delta;
            self.vertical.offset = self
                .vertical
                .display_offset(max_scroll, self.viewport_height);
        } else {
            let shifted = (self.vertical.raw_offset + delta).clamp(0.0, max_scroll);
            self.vertical.raw_offset = shifted;
            self.vertical.offset = shifted;
        }
        if let Some(target) = self.vertical.scroll_target.as_mut() {
            *target = (*target + delta).clamp(0.0, max_scroll);
        }
    }

    /// Sets the vertical scroll offset directly (stops any momentum).
    #[doc(hidden)]
    pub fn set_offset(&mut self, offset: f32) {
        self.vertical.offset = offset;
        self.vertical.raw_offset = offset;
        self.vertical.velocity = 0.0;
        self.vertical.clear_samples();
    }

    #[doc(hidden)]
    pub fn set_velocity(&mut self, velocity: f32) {
        self.vertical.velocity = velocity;
    }

    #[doc(hidden)]
    pub fn set_offset_x(&mut self, offset: f32) {
        self.horizontal.offset = offset;
        self.horizontal.raw_offset = offset;
        self.horizontal.velocity = 0.0;
        self.horizontal.clear_samples();
    }

    #[doc(hidden)]
    pub fn set_velocity_x(&mut self, velocity: f32) {
        self.horizontal.velocity = velocity;
    }

    /// Applies a scroll event to both axes.
    ///
    /// The primary entry point for scroll input. Reads delta, `precise`,
    /// `phase`, and `momentum` straight off the event. Vertical movement uses
    /// [`ScrollEvent::scroll_up_amount`] (a scroll container moves *opposite*
    /// the scroll direction); horizontal uses `delta_x` directly.
    ///
    /// For single-axis containers, prefer [`apply_event_vertical`](Self::apply_event_vertical)
    /// or [`apply_event_horizontal`](Self::apply_event_horizontal): they avoid
    /// touching the unused axis and, for horizontal, fold the mouse-wheel
    /// `delta_y` into horizontal motion.
    pub fn apply_event(&mut self, event: &ScrollEvent) {
        let now = self.clock.now();
        let max_h = self.max_scroll_x();
        let h_delta = if self.direction.is_rtl() {
            event.delta_x
        } else {
            -event.delta_x
        };
        self.horizontal.apply_delta(
            now,
            h_delta,
            event.precise,
            event.phase,
            event.momentum,
            max_h,
            self.viewport_width,
            self.overscroll_mode,
        );
        let max_v = self.max_scroll_y();
        self.vertical.apply_delta(
            now,
            -event.scroll_up_amount(),
            event.precise,
            event.phase,
            event.momentum,
            max_v,
            self.viewport_height,
            self.overscroll_mode,
        );
    }

    /// Applies a scroll event to the vertical axis only.
    pub fn apply_event_vertical(&mut self, event: &ScrollEvent) {
        let now = self.clock.now();
        let max_scroll = (self.content_height - self.viewport_height).max(0.0);
        self.vertical.apply_delta(
            now,
            -event.scroll_up_amount(),
            event.precise,
            event.phase,
            event.momentum,
            max_scroll,
            self.viewport_height,
            self.overscroll_mode,
        );
    }

    /// Applies a scroll event to the horizontal axis only.
    ///
    /// A plain mouse wheel reports only `delta_y`; a horizontal container should
    /// still scroll from it, so the larger-magnitude of `delta_x`/`delta_y` is
    /// used as the horizontal delta.
    pub fn apply_event_horizontal(&mut self, event: &ScrollEvent) {
        let now = self.clock.now();
        let delta = self.horizontal_event_delta(event);
        let max_scroll = self.max_scroll_x();
        self.horizontal.apply_delta(
            now,
            delta,
            event.precise,
            event.phase,
            event.momentum,
            max_scroll,
            self.viewport_width,
            self.overscroll_mode,
        );
    }

    /// Resolves a [`ScrollEvent`] into a logical horizontal scroll delta
    /// (positive = advance toward inline-end).
    ///
    /// Physical horizontal trackpad/wheel deltas (`delta_x`) flip sign in RTL
    /// so dragging content right reveals overflowing items on the left; a
    /// vertical mouse wheel folded onto a horizontal container (`delta_y`)
    /// always maps scrolling down to advancing toward inline-end.
    #[inline]
    fn horizontal_event_delta(&self, event: &ScrollEvent) -> f32 {
        if event.delta_x.abs() > event.delta_y.abs() {
            if self.direction.is_rtl() {
                event.delta_x
            } else {
                -event.delta_x
            }
        } else {
            -event.delta_y
        }
    }

    /// Whether a vertical `event` can still move this scroller, i.e. it is not
    /// already pinned at the bound the event pushes toward.
    ///
    /// This is the honest answer for an `on_scroll` handler's [`EventResult`](crate::EventResult):
    /// a scroller that cannot move should return
    /// [`Propagate`](crate::EventResult::Propagate) rather than claim the gesture, so
    /// an outer recognizer — a sheet's dismiss pan, an ancestor scroller — can
    /// take the drag over at the content edge the way iOS and Android do. The
    /// engine's touch layer arbitrates on exactly that signal.
    ///
    /// Judged on the clamped offset, so an overscroll bounce does not read as
    /// room: rubber-banding an inner list is not a reason to hold a gesture
    /// the surface behind it should be receiving.
    pub fn can_consume_vertical(&self, event: &ScrollEvent) -> bool {
        let max_scroll = (self.content_height - self.viewport_height).max(0.0);
        self.vertical
            .has_room(-event.scroll_up_amount(), max_scroll)
    }

    /// Whether a horizontal `event` can still move this scroller. Mirrors
    /// [`can_consume_vertical`](Self::can_consume_vertical), including the
    /// mouse-wheel `delta_y` fold that
    /// [`apply_event_horizontal`](Self::apply_event_horizontal) applies.
    pub fn can_consume_horizontal(&self, event: &ScrollEvent) -> bool {
        let delta = self.horizontal_event_delta(event);
        let max_scroll = self.max_scroll_x();
        self.horizontal.has_room(delta, max_scroll)
    }

    /// Whether `event` can move this scroller on **either** axis — the
    /// two-axis counterpart of [`can_consume_vertical`](Self::can_consume_vertical),
    /// matching [`apply_event`](Self::apply_event).
    pub fn can_consume(&self, event: &ScrollEvent) -> bool {
        self.can_consume_vertical(event) || self.can_consume_horizontal(event)
    }

    /// Applies a raw vertical scroll delta (programmatic / non-event callers).
    ///
    /// `momentum` is treated as `false` — programmatic deltas are never OS
    /// momentum. Event-driven callers should use [`apply_event_vertical`](Self::apply_event_vertical)
    /// so the momentum signal is honored.
    pub fn apply_delta(&mut self, delta: f32, precise: bool, phase: ScrollPhase) {
        let now = self.clock.now();
        let max_scroll = (self.content_height - self.viewport_height).max(0.0);
        self.vertical.apply_delta(
            now,
            delta,
            precise,
            phase,
            false,
            max_scroll,
            self.viewport_height,
            self.overscroll_mode,
        );
    }

    /// Applies a raw horizontal scroll delta (programmatic / non-event callers).
    pub fn apply_delta_x(&mut self, delta: f32, precise: bool, phase: ScrollPhase) {
        let now = self.clock.now();
        let max_scroll = (self.content_width - self.viewport_width).max(0.0);
        self.horizontal.apply_delta(
            now,
            delta,
            precise,
            phase,
            false,
            max_scroll,
            self.viewport_width,
            self.overscroll_mode,
        );
    }

    /// Applies raw horizontal and vertical scroll deltas (programmatic callers).
    pub fn apply_delta_xy(
        &mut self,
        delta_x: f32,
        delta_y: f32,
        precise: bool,
        phase: ScrollPhase,
    ) {
        self.apply_delta_x(delta_x, precise, phase);
        self.apply_delta(delta_y, precise, phase);
    }

    /// Advances the physics by `dt` seconds on both axes.
    ///
    /// Uses the stored bounds (set via [`set_bounds`](Self::set_bounds) and
    /// friends) and deceleration rate. Call this in your physics tick loop
    /// (e.g. 240Hz via `Engine::consume_tick`). Ticking an axis with zero
    /// scrollable range is inert, so a single-axis consumer can call this
    /// unconditionally.
    pub fn tick(&mut self, dt: f32) {
        let now = self.clock.now();
        let mode = self.overscroll_mode;
        let dr = self.deceleration_rate;
        self.horizontal
            .tick(now, dt, self.content_width, self.viewport_width, dr, mode);
        self.vertical
            .tick(now, dt, self.content_height, self.viewport_height, dr, mode);
    }

    /// Whether a tick would change nothing: no velocity, no animated target,
    /// no glow decaying, and — under [`OverscrollMode::Bounce`] — nothing held
    /// past an edge that the spring still has to return. A loop that wakes
    /// only for work can sleep while this holds.
    pub fn is_at_rest(&self) -> bool {
        let mode = self.overscroll_mode;
        self.vertical
            .is_at_rest((self.content_height - self.viewport_height).max(0.0), mode)
            && self
                .horizontal
                .is_at_rest((self.content_width - self.viewport_width).max(0.0), mode)
    }

    /// Returns the vertical glow intensities (top, bottom) for [`OverscrollMode::Glow`].
    ///
    /// Both values range from 0.0 (no glow) to 1.0 (maximum glow).
    /// Only meaningful when `overscroll_mode` is `Glow`; always (0, 0) otherwise.
    pub fn glow_vertical(&self) -> (f32, f32) {
        (self.vertical.glow_start, self.vertical.glow_end)
    }

    /// Returns the horizontal glow intensities (left, right) for [`OverscrollMode::Glow`].
    pub fn glow_horizontal(&self) -> (f32, f32) {
        (self.horizontal.glow_start, self.horizontal.glow_end)
    }

    /// Scrolls to an arbitrary vertical offset.
    ///
    /// When `animated` is true, uses spring physics for a smooth transition.
    /// When false, the scroll is instant. The target is clamped to valid bounds.
    pub fn scroll_to(&mut self, y: f32, animated: bool) {
        let max_scroll = (self.content_height - self.viewport_height).max(0.0);
        let target = y.clamp(0.0, max_scroll);
        if animated {
            self.vertical.scroll_target = Some(target);
        } else {
            self.vertical.offset = target;
            self.vertical.raw_offset = target;
            self.vertical.velocity = 0.0;
            self.vertical.clear_samples();
            self.vertical.scroll_target = None;
        }
    }

    /// Scrolls to an arbitrary horizontal offset.
    ///
    /// When `animated` is true, uses spring physics for a smooth transition.
    /// When false, the scroll is instant. The target is clamped to valid bounds.
    pub fn scroll_to_x(&mut self, x: f32, animated: bool) {
        let max_scroll = (self.content_width - self.viewport_width).max(0.0);
        let target = x.clamp(0.0, max_scroll);
        if animated {
            self.horizontal.scroll_target = Some(target);
        } else {
            self.horizontal.offset = target;
            self.horizontal.raw_offset = target;
            self.horizontal.velocity = 0.0;
            self.horizontal.clear_samples();
            self.horizontal.scroll_target = None;
        }
    }

    /// Scrolls to an arbitrary 2D offset.
    ///
    /// When `animated` is true, both axes animate with spring physics
    /// independently. When false, both snap instantly.
    pub fn scroll_to_xy(&mut self, x: f32, y: f32, animated: bool) {
        self.scroll_to_x(x, animated);
        self.scroll_to(y, animated);
    }

    /// Applies a physical `(dx, dy)` delta returned by [`reveal_delta`] or
    /// [`reveal_delta_for`], converting physical `dx` into this scroller's
    /// logical inline offset (`+dx` in LTR, `-dx` in RTL).
    pub fn apply_reveal_delta(&mut self, dx: f32, dy: f32, animated: bool) {
        let logical_dx = if self.direction.is_rtl() { -dx } else { dx };
        if logical_dx != 0.0 {
            self.scroll_to_x(self.horizontal.offset + logical_dx, animated);
        }
        if dy != 0.0 {
            self.scroll_to(self.vertical.offset + dy, animated);
        }
    }

    /// Scrolls to ensure an item is visible (instant).
    pub fn scroll_to_item(&mut self, index: usize, item_height: f32, viewport_height: f32) {
        self.scroll_to_item_ex(index, item_height, viewport_height, false);
    }

    /// Scrolls to ensure an item is visible, optionally with smooth animation.
    ///
    /// When `animated` is true, the scroll uses spring physics for a smooth
    /// transition (spring-damped). When false, the scroll is instant.
    pub fn scroll_to_item_ex(
        &mut self,
        index: usize,
        item_height: f32,
        viewport_height: f32,
        animated: bool,
    ) {
        let item_top = index as f32 * item_height;
        let item_bottom = item_top + item_height;

        let target = if item_top < self.vertical.offset {
            Some(item_top)
        } else if item_bottom > self.vertical.offset + viewport_height {
            Some(item_bottom - viewport_height)
        } else {
            None // Already visible
        };

        if let Some(target) = target {
            if animated {
                self.vertical.scroll_target = Some(target);
            } else {
                self.vertical.offset = target;
                self.vertical.raw_offset = target;
                self.vertical.velocity = 0.0;
                self.vertical.clear_samples();
                self.vertical.scroll_target = None;
            }
        }
    }

    /// Switches this scroller to a manual (test) clock starting at `t = 0`.
    ///
    /// Lets tests replay an event stream deterministically: advance the clock
    /// with [`advance_time`](Self::advance_time) between `apply_*`/`tick` calls
    /// instead of relying on wall-clock timing.
    #[doc(hidden)]
    pub fn with_manual_clock(mut self) -> Self {
        self.clock = Clock::Manual { now: 0.0 };
        self
    }

    /// Advances a manual clock by `dt` seconds. No-op on the wall clock.
    #[doc(hidden)]
    pub fn advance_time(&mut self, dt: f32) {
        self.clock.advance(dt);
    }
}

// =============================================================================
// Reveal geometry
// =============================================================================

/// Computes the scroll-offset delta that brings `target` inside `region`.
///
/// Returns `(dx, dy)` where positive values scroll forward (down/right —
/// content moves up/left) and zero means that axis is already visible.
/// Callers apply the delta to the scroll offset of the container whose
/// viewport is `region`, then shift `target` by `(-dx, -dy)` before
/// consulting the next enclosing container.
///
/// `margin` is breathing room kept between the target and the region edge
/// (a field flush against the keyboard reads as clipped). Per axis:
///
/// - Fully visible (with margin): no movement.
/// - Larger than the region: align the leading edge — the start of a field
///   matters more than its end.
/// - Otherwise: the minimal delta that brings it fully inside.
///
/// This is the per-container step of platform reveal behavior
/// (`scrollIntoView`, `scrollRectToVisible`); the ancestor walk lives with
/// the caller.
pub fn reveal_delta(target: Rect, region: Rect, margin: f32) -> (f32, f32) {
    reveal_delta_for(target, region, margin, ResolvedDirection::Ltr)
}

/// Direction-aware counterpart of [`reveal_delta`].
///
/// Behaves identically to [`reveal_delta`] except when `target` is wider than
/// `region`: in [`ResolvedDirection::Rtl`], aligns the target's inline-start
/// (right) edge with `region`'s right edge instead of aligning the left edge.
pub fn reveal_delta_for(
    target: Rect,
    region: Rect,
    margin: f32,
    direction: ResolvedDirection,
) -> (f32, f32) {
    (
        reveal_axis_delta_directed(
            target.x,
            target.x + target.width,
            region.x,
            region.x + region.width,
            margin,
            direction.is_rtl(),
        ),
        reveal_axis_delta_directed(
            target.y,
            target.y + target.height,
            region.y,
            region.y + region.height,
            margin,
            false,
        ),
    )
}

/// One axis of [`reveal_delta_for`]: positive scrolls content left/up, negative right/down.
fn reveal_axis_delta_directed(
    start: f32,
    end: f32,
    region_start: f32,
    region_end: f32,
    margin: f32,
    align_end_when_oversized: bool,
) -> f32 {
    // Cap the margin so a small region doesn't invert its own bounds.
    let margin = margin.min((region_end - region_start).max(0.0) / 2.0);
    let visible_start = region_start + margin;
    let visible_end = region_end - margin;

    if start >= visible_start && end <= visible_end {
        0.0
    } else if end - start > visible_end - visible_start {
        // Too large to fit: align the inline-start edge (left in LTR, right in RTL).
        if align_end_when_oversized {
            end - visible_end
        } else {
            start - visible_start
        }
    } else if end > visible_end {
        end - visible_end
    } else {
        start - visible_start
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::*;

    const REGION: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 600.0,
    };

    #[test]
    fn visible_target_needs_no_scroll() {
        let target = Rect::new(50.0, 100.0, 200.0, 40.0);
        assert_eq!(reveal_delta(target, REGION, 8.0), (0.0, 0.0));
    }

    #[test]
    fn target_below_region_scrolls_down() {
        // Field at y=700 in a 600-tall region: bottom edge is 140 past the
        // visible bottom (592 with margin).
        let target = Rect::new(50.0, 700.0, 200.0, 40.0);
        let (dx, dy) = reveal_delta(target, REGION, 8.0);
        assert_eq!(dx, 0.0);
        assert_eq!(dy, 740.0 - 592.0);
    }

    #[test]
    fn target_above_region_scrolls_up() {
        let target = Rect::new(50.0, -100.0, 200.0, 40.0);
        let (_, dy) = reveal_delta(target, REGION, 8.0);
        assert_eq!(dy, -108.0); // -100 - (0 + 8)
    }

    #[test]
    fn oversized_target_aligns_leading_edge() {
        // Taller than the region: reveal its top, not its bottom.
        let target = Rect::new(50.0, 300.0, 200.0, 900.0);
        let (_, dy) = reveal_delta(target, REGION, 8.0);
        assert_eq!(dy, 300.0 - 8.0);
    }

    #[test]
    fn margin_keeps_breathing_room() {
        // Just barely inside the raw region, but within the margin band.
        let target = Rect::new(50.0, 596.0, 200.0, 4.0);
        let (_, dy) = reveal_delta(target, REGION, 8.0);
        assert!(
            dy > 0.0,
            "target inside the margin band should still scroll"
        );
    }

    #[test]
    fn degenerate_region_caps_margin() {
        let tiny = Rect::new(0.0, 0.0, 10.0, 10.0);
        let target = Rect::new(0.0, 2.0, 6.0, 6.0);
        // Margin larger than the region must not invert the bounds.
        let (dx, dy) = reveal_delta(target, tiny, 100.0);
        assert!(dx.is_finite() && dy.is_finite());
    }

    #[test]
    fn horizontal_axis_mirrors_vertical() {
        let target = Rect::new(500.0, 100.0, 100.0, 40.0);
        let (dx, dy) = reveal_delta(target, REGION, 8.0);
        assert_eq!(dy, 0.0);
        assert_eq!(dx, 600.0 - 392.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_rest_reports_pending_motion() {
        let mut s = Scroller::new();
        s.set_bounds(0.0, 0.0, 1000.0, 300.0);
        assert!(s.is_at_rest(), "fresh scroller");

        s.scroll_to(200.0, true);
        assert!(!s.is_at_rest(), "an animated target is pending");
        s.scroll_to(200.0, false);
        assert!(s.is_at_rest(), "an instant jump settles at once");

        s.set_velocity(50.0);
        assert!(!s.is_at_rest(), "momentum is pending");
        s.set_velocity(0.0);

        s.set_overscroll_mode(OverscrollMode::Bounce);
        s.set_offset(750.0);
        assert!(!s.is_at_rest(), "held past the edge, the bounce is pending");
        s.set_overscroll_mode(OverscrollMode::Clamp);
        assert!(s.is_at_rest(), "clamp mode has no bounce to run");
    }

    // =========================================================================
    // Apply / momentum / overscroll modes
    // =========================================================================

    #[test]
    fn apply_delta_moves_offset() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(1000.0, 300.0);
        // Mouse-wheel-style input (precise=false, Unknown phase).
        scroll.apply_delta(100.0, false, ScrollPhase::Unknown);
        for _ in 0..20 {
            scroll.tick(0.016);
        }
        assert!(scroll.offset() > 0.0, "offset should have moved");
    }

    #[test]
    fn scroll_to_item_visible_is_noop() {
        let mut scroll = Scroller::at(100.0);
        // Item 3 at height 40: y=120..160. Viewport at offset 100 shows 100..400.
        // Item is visible, so no change.
        scroll.scroll_to_item(3, 40.0, 300.0);
        assert!(
            (scroll.offset() - 100.0).abs() < 0.01,
            "offset should stay at 100, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn clamp_prevents_overscroll() {
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        scroll.set_vertical_bounds(1000.0, 300.0);
        // Try to scroll past the top (negative)
        scroll.apply_delta(-100.0, false, ScrollPhase::Unknown);
        assert!(
            scroll.offset().abs() < 0.01,
            "Clamp should prevent negative offset, got {}",
            scroll.offset()
        );

        // Scroll to end
        let max = 700.0; // 1000 - 300
        scroll.set_offset(max);
        scroll.apply_delta(100.0, false, ScrollPhase::Unknown);
        assert!(
            (scroll.offset() - max).abs() < 0.01,
            "Clamp should prevent overscroll past max, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn clamp_allows_normal_scrolling() {
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.apply_delta(50.0, false, ScrollPhase::Unknown);
        assert!(
            (scroll.offset() - 50.0).abs() < 0.01,
            "Clamp should allow normal scrolling, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn glow_tracks_overscroll_intensity() {
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Glow);
        scroll.set_vertical_bounds(1000.0, 300.0);
        // Glow should start at zero
        let (top, bottom) = scroll.glow_vertical();
        assert!(top < 0.01 && bottom < 0.01, "Glow should start at zero");

        // Scroll past top edge — should create top glow
        scroll.apply_delta(-60.0, false, ScrollPhase::Unknown);
        let (top, _) = scroll.glow_vertical();
        assert!(
            top > 0.0,
            "Scrolling past top should create glow, got {top}"
        );
        // Offset should be clamped to 0
        assert!(
            scroll.offset().abs() < 0.01,
            "Glow should clamp offset to bounds, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn glow_decays_over_time() {
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Glow);
        scroll.set_vertical_bounds(1000.0, 300.0);
        // Create glow
        scroll.apply_delta(-60.0, false, ScrollPhase::Unknown);
        let (initial_glow, _) = scroll.glow_vertical();
        assert!(initial_glow > 0.0);

        // Tick many times — glow should decay
        for _ in 0..1000 {
            scroll.tick(1.0 / 240.0);
        }
        let (decayed_glow, _) = scroll.glow_vertical();
        assert!(
            decayed_glow < initial_glow * 0.1,
            "Glow should have decayed significantly: {initial_glow} -> {decayed_glow}"
        );
    }

    #[test]
    fn bounce_allows_overscroll() {
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Bounce);
        scroll.set_vertical_bounds(1000.0, 300.0);
        // Bounce allows scrolling past bounds (rubber-band)
        scroll.apply_delta(-100.0, false, ScrollPhase::Unknown);
        assert!(
            scroll.offset() < 0.0,
            "Bounce should allow negative offset, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn with_overscroll_builder() {
        let scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        assert_eq!(scroll.overscroll_mode(), OverscrollMode::Clamp);

        let scroll = Scroller::new().with_overscroll(OverscrollMode::Glow);
        assert_eq!(scroll.overscroll_mode(), OverscrollMode::Glow);
    }

    #[test]
    fn with_deceleration_controls_momentum_travel() {
        // Faster deceleration decays velocity quicker, so the same launch
        // velocity coasts a shorter distance before coming to rest.
        let travel = |rate: f32| {
            let mut s = Scroller::new().with_deceleration(rate).with_manual_clock();
            s.set_vertical_bounds(1_000_000.0, 300.0);
            s.set_velocity(8000.0);
            // Momentum only integrates past the input grace period.
            s.advance_time(0.06);
            for _ in 0..240 {
                s.tick(1.0 / 240.0);
            }
            s.offset()
        };
        let normal = travel(DECELERATION_NORMAL);
        let fast = travel(DECELERATION_FAST);
        assert!(fast > 0.0, "should still coast, got {fast}");
        assert!(
            fast < normal,
            "faster deceleration should travel less: fast={fast}, normal={normal}"
        );
    }

    // =========================================================================
    // Horizontal axis (mirrors the vertical apply/glow/velocity coverage above;
    // these paths — apply_event_horizontal, apply_event, set_velocity_x,
    // glow_horizontal — otherwise had no tests)
    // =========================================================================

    #[test]
    fn apply_event_horizontal_scrolls_from_plain_wheel_delta_y() {
        // A plain mouse wheel reports only delta_y. A horizontal container must
        // still scroll from it — the unique fallback in apply_event_horizontal.
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        scroll.set_horizontal_bounds(1000.0, 300.0);
        // delta_x = 0, delta_y = -100 (wheel toward content end). The larger
        // magnitude axis (delta_y) drives horizontal motion: apply_delta(+100).
        let wheel = ScrollEvent::new(0.0, 0.0, 0.0, -100.0);
        scroll.apply_event_horizontal(&wheel);
        assert!(
            (scroll.offset_x() - 100.0).abs() < 0.01,
            "plain wheel delta_y should scroll the horizontal container, got {}",
            scroll.offset_x()
        );
        // The vertical axis is untouched by the horizontal-only path.
        assert_eq!(scroll.offset(), 0.0);
    }

    #[test]
    fn apply_event_horizontal_uses_the_larger_magnitude_axis() {
        // delta_x wins when its magnitude is larger, even with a competing
        // delta_y of the opposite sign — the chosen axis is visible in the sign.
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        scroll.set_horizontal_bounds(1000.0, 300.0);
        // |delta_x| > |delta_y|: uses delta_x = -100 → apply_delta(+100).
        // If delta_y (+20) were chosen instead, offset would clamp to 0.
        scroll.apply_event_horizontal(&ScrollEvent::new(0.0, 0.0, -100.0, 20.0));
        assert!(
            (scroll.offset_x() - 100.0).abs() < 0.01,
            "delta_x should win when larger, got {}",
            scroll.offset_x()
        );

        // |delta_y| > |delta_x|: uses delta_y = -100 → apply_delta(+100). If
        // delta_x (+20) were chosen, offset would clamp to 0 instead of moving.
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        scroll.set_horizontal_bounds(1000.0, 300.0);
        scroll.apply_event_horizontal(&ScrollEvent::new(0.0, 0.0, 20.0, -100.0));
        assert!(
            (scroll.offset_x() - 100.0).abs() < 0.01,
            "delta_y should win when larger, got {}",
            scroll.offset_x()
        );
    }

    #[test]
    fn apply_event_scrolls_both_axes() {
        // The combined dispatcher moves horizontal by -delta_x and vertical by
        // -scroll_up_amount() (= -delta_y), independently.
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Clamp);
        scroll.set_horizontal_bounds(1000.0, 300.0);
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.apply_event(&ScrollEvent::new(0.0, 0.0, -50.0, -70.0));
        assert!(
            (scroll.offset_x() - 50.0).abs() < 0.01,
            "horizontal should move by -delta_x, got {}",
            scroll.offset_x()
        );
        assert!(
            (scroll.offset() - 70.0).abs() < 0.01,
            "vertical should move by -delta_y, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn set_velocity_x_drives_horizontal_momentum() {
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Clamp)
            .with_manual_clock();
        scroll.set_horizontal_bounds(1000.0, 300.0);
        scroll.set_velocity_x(600.0);
        // Momentum only integrates once past the input grace period (50ms).
        scroll.advance_time(0.06);
        for _ in 0..20 {
            scroll.tick(0.016);
        }
        assert!(
            scroll.offset_x() > 0.0,
            "horizontal velocity should carry the offset, got {}",
            scroll.offset_x()
        );
        // Momentum on one axis leaves the other inert.
        assert_eq!(scroll.offset(), 0.0);
    }

    #[test]
    fn glow_horizontal_tracks_left_edge_overscroll() {
        let mut scroll = Scroller::new().with_overscroll(OverscrollMode::Glow);
        scroll.set_horizontal_bounds(1000.0, 300.0);
        // No overscroll yet — both edges dark.
        let (left, right) = scroll.glow_horizontal();
        assert!(left < 0.01 && right < 0.01, "glow should start at zero");

        // Push past the left edge; the offset clamps to 0 but the glow lights.
        scroll.apply_delta_x(-60.0, false, ScrollPhase::Unknown);
        let (left, _) = scroll.glow_horizontal();
        assert!(
            left > 0.0,
            "overscrolling left should light the glow, got {left}"
        );
        assert!(
            scroll.offset_x().abs() < 0.01,
            "glow mode still clamps the offset, got {}",
            scroll.offset_x()
        );
    }

    // =========================================================================
    // Rubber-band formula
    // =========================================================================

    #[test]
    fn rubber_band_zero_overscroll_returns_zero() {
        let result = AxisState::rubber_band_position(0.0, 600.0);
        assert!(
            result.abs() < 0.001,
            "Zero overscroll should give zero display: {result}"
        );
    }

    #[test]
    fn rubber_band_zero_viewport_returns_zero() {
        let result = AxisState::rubber_band_position(100.0, 0.0);
        assert_eq!(result, 0.0, "Zero viewport should return zero");
    }

    #[test]
    fn rubber_band_is_asymptotic_to_viewport() {
        let viewport = 600.0;
        // Even extreme overscroll should not exceed viewport
        let result = AxisState::rubber_band_position(100_000.0, viewport);
        assert!(
            result < viewport,
            "Rubber-band should be asymptotic to viewport: got {result} (viewport {viewport})"
        );
        assert!(
            result > viewport * 0.9,
            "Extreme overscroll should be close to viewport: got {result}"
        );
    }

    #[test]
    fn rubber_band_preserves_sign() {
        let pos = AxisState::rubber_band_position(100.0, 600.0);
        let neg = AxisState::rubber_band_position(-100.0, 600.0);
        assert!(
            pos > 0.0,
            "Positive overscroll should give positive display"
        );
        assert!(
            neg < 0.0,
            "Negative overscroll should give negative display"
        );
        assert!(
            (pos + neg).abs() < 0.001,
            "Symmetric overscroll should give symmetric display: {pos} vs {neg}"
        );
    }

    #[test]
    fn rubber_band_is_monotonic() {
        let viewport = 600.0;
        let mut prev = 0.0;
        for x in (10..=500).step_by(10) {
            let result = AxisState::rubber_band_position(x as f32, viewport);
            assert!(
                result > prev,
                "Rubber-band should be monotonically increasing: {result} <= {prev} at x={x}"
            );
            prev = result;
        }
    }

    #[test]
    fn rubber_band_path_independence() {
        // Key property: applying delta all at once vs incrementally should give
        // the same display offset, because the formula operates on position, not deltas.
        let mut scroll_a = Scroller::new().with_overscroll(OverscrollMode::Bounce);
        scroll_a.set_vertical_bounds(1000.0, 300.0);

        let mut scroll_b = Scroller::new().with_overscroll(OverscrollMode::Bounce);
        scroll_b.set_vertical_bounds(1000.0, 300.0);

        // A: one big delta past the top
        scroll_a.apply_delta(-200.0, false, ScrollPhase::Unknown);

        // B: many small deltas totaling the same
        for _ in 0..20 {
            scroll_b.apply_delta(-10.0, false, ScrollPhase::Unknown);
        }

        let diff = (scroll_a.offset() - scroll_b.offset()).abs();
        assert!(
            diff < 0.1,
            "Path-independent rubber-band: single={}, incremental={}, diff={diff}",
            scroll_a.offset(),
            scroll_b.offset()
        );
    }

    #[test]
    fn rubber_band_bounce_back_settles_at_bounds() {
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Bounce)
            .with_manual_clock();
        scroll.set_vertical_bounds(1000.0, 300.0);
        // Overscroll past top
        scroll.apply_delta(-200.0, false, ScrollPhase::Unknown);
        assert!(scroll.offset() < 0.0);

        // Advance past INPUT_GRACE_PERIOD (50ms) so the bounce-back spring activates.
        scroll.advance_time(0.06);

        // Tick until settled (simulate 2 seconds at 240Hz)
        for _ in 0..480 {
            scroll.tick(1.0 / 240.0);
        }
        assert!(
            scroll.offset().abs() < 1.0,
            "Bounce-back should settle at 0, got {}",
            scroll.offset()
        );
    }

    // =========================================================================
    // Phase-aware momentum
    // =========================================================================

    #[test]
    fn phase_ended_triggers_momentum() {
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Clamp)
            .with_manual_clock();
        scroll.set_vertical_bounds(10000.0, 300.0);

        // Simulate trackpad gesture: Started -> multiple Moved -> Ended, advancing
        // the clock between samples so velocity estimation sees real time spans.
        scroll.apply_delta(10.0, true, ScrollPhase::Started);
        for _ in 0..5 {
            scroll.advance_time(0.016);
            scroll.apply_delta(20.0, true, ScrollPhase::Moved);
        }
        scroll.apply_delta(0.0, true, ScrollPhase::Ended);

        assert!(
            scroll.velocity().abs() > 0.0,
            "Ended phase should trigger momentum, velocity={}",
            scroll.velocity()
        );
    }

    /// The velocity a trackpad gesture moving at `speed` px/s for 200 ms,
    /// delivered at `input_hz`, releases on a scroller `uptime` seconds old.
    fn release_velocity(uptime: f32, input_hz: f32, speed: f32) -> f32 {
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Clamp)
            .with_manual_clock();
        scroll.set_vertical_bounds(100_000.0, 300.0);
        scroll.advance_time(uptime);

        let interval = 1.0 / input_hz;
        scroll.apply_delta(speed * interval, true, ScrollPhase::Started);
        for _ in 0..(0.2 * input_hz) as usize {
            scroll.advance_time(interval);
            scroll.apply_delta(speed * interval, true, ScrollPhase::Moved);
        }
        scroll.apply_delta(0.0, true, ScrollPhase::Ended);
        scroll.velocity()
    }

    #[test]
    fn release_velocity_is_the_gesture_speed_at_any_input_rate() {
        for input_hz in [60.0, 120.0, 240.0, 1000.0] {
            let released = release_velocity(0.0, input_hz, 600.0);
            assert!(
                (released - 600.0).abs() < 0.5,
                "a 600 px/s gesture at {input_hz} Hz releases at {released} px/s"
            );
        }
    }

    #[test]
    fn release_velocity_holds_after_a_week_of_uptime() {
        let fresh = release_velocity(0.0, 120.0, 600.0);
        let week_old = release_velocity(7.0 * 24.0 * 3600.0, 120.0, 600.0);
        assert!(fresh > 0.0, "a fresh scroller releases at {fresh} px/s");
        assert!(
            (week_old - fresh).abs() < fresh * 1e-3,
            "a week-old scroller releases at {week_old} px/s, a fresh one at {fresh}"
        );
    }

    /// Regression test for the runaway-overscroll bug: OS momentum past an edge
    /// must not accumulate beyond the active-drag rubber-band envelope.
    ///
    /// Replays the macOS event stream — an active drag past the top to the
    /// rubber-band cap, finger lift, then a decaying OS-momentum glide
    /// (`momentum: true`) interleaved with ticks — and asserts the post-lift
    /// overscroll peak stays within the active-drag peak. Before the fix the
    /// dead `precise && phase == Unknown` guard let momentum pour past the edge
    /// to ~−100px; now the `momentum` flag drops it at the edge.
    #[test]
    fn momentum_does_not_accumulate_past_edge() {
        let viewport = 300.0;
        let content = 1000.0;
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Bounce)
            .with_manual_clock();
        scroll.set_vertical_bounds(content, viewport);

        // Phase 1: active drag UP past the top edge (finger on trackpad).
        // delta_y > 0 = "scroll up"; the container moves opposite, so we feed
        // negative deltas to drive the offset below zero (overscroll at top).
        scroll.advance_time(0.0);
        scroll.apply_event_vertical(&drag(0.0, ScrollPhase::Started));
        for _ in 0..3 {
            scroll.advance_time(0.008);
            scroll.apply_event_vertical(&drag(15.0, ScrollPhase::Moved)); // up → offset down
        }
        scroll.advance_time(0.008);
        scroll.apply_event_vertical(&drag(0.0, ScrollPhase::Ended)); // finger lift

        // Raw overscroll of −45px compresses to roughly −23px of display at this
        // viewport — the rubber-band cap the plan documents for an active drag.
        let active_peak = scroll.offset();
        assert!(
            active_peak < 0.0 && active_peak > -40.0,
            "active drag should rubber-band past the top, got {active_peak}"
        );

        // Phase 2: OS momentum glide (finger up), momentum=true, interleaved with tick().
        let mut overall_peak = active_peak;
        scroll.advance_time(0.008);
        scroll.apply_event_vertical(&momentum(20.0, ScrollPhase::Started));
        scroll.tick(0.008);
        overall_peak = overall_peak.min(scroll.offset());

        let mut d = 20.0_f32;
        for _ in 0..30 {
            d *= 0.9; // decaying momentum, as the OS sends
            scroll.advance_time(0.008);
            scroll.apply_event_vertical(&momentum(d, ScrollPhase::Moved));
            scroll.tick(0.008);
            overall_peak = overall_peak.min(scroll.offset());
        }
        scroll.advance_time(0.008);
        scroll.apply_event_vertical(&momentum(0.0, ScrollPhase::Ended));
        scroll.tick(0.008);
        overall_peak = overall_peak.min(scroll.offset());

        // The fix: momentum past the edge is dropped, so the overall overscroll
        // peak never meaningfully exceeds the active-drag peak. (A small epsilon
        // covers the single edge-crossing momentum event before the guard trips.)
        assert!(
            overall_peak >= active_peak - 12.0,
            "OS momentum accumulated past the active-drag envelope: active={active_peak:.2}, \
             overall={overall_peak:.2} (regression: runaway overscroll is back)"
        );

        // And it must spring back to rest at the top.
        for _ in 0..200 {
            scroll.advance_time(0.008);
            scroll.tick(0.008);
        }
        assert!(
            scroll.offset().abs() < 0.5,
            "should settle back to the top edge, got {}",
            scroll.offset()
        );
    }

    /// The reversal-halt scenario at the physics layer: while overscrolled past the
    /// top, an *active* drag back toward content must move the offset (only OS
    /// momentum is dropped at an edge). Before the reconstruction fix, the reversal
    /// drag was misflagged as momentum and dropped here — the felt halt.
    #[test]
    fn active_drag_while_overscrolled_follows_finger() {
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Bounce)
            .with_manual_clock();
        scroll.set_vertical_bounds(1000.0, 300.0);

        // Drag up past the top edge into overscroll.
        scroll.advance_time(0.0);
        scroll.apply_event_vertical(&drag(0.0, ScrollPhase::Started));
        scroll.advance_time(0.008);
        scroll.apply_event_vertical(&drag(60.0, ScrollPhase::Moved));
        let overscrolled = scroll.offset();
        assert!(overscrolled < 0.0, "should be overscrolled past the top");

        // Reverse: an active drag back toward content must be applied, not dropped.
        scroll.advance_time(0.008);
        scroll.apply_event_vertical(&drag(-40.0, ScrollPhase::Moved));
        assert!(
            scroll.offset() > overscrolled,
            "active reversal drag must move the offset (got {} from {overscrolled})",
            scroll.offset()
        );
    }

    /// A momentum stream that overshoots an edge must bounce exactly once, even
    /// though the OS keeps sending momentum for the rest of the (decaying) stream.
    /// Without the absorb latch the spring returns the offset in-bounds mid-stream
    /// and the leftover momentum pushes it back over — a second, delayed bounce.
    #[test]
    fn momentum_does_not_double_bounce() {
        let mut scroll = Scroller::new()
            .with_overscroll(OverscrollMode::Bounce)
            .with_manual_clock();
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.scroll_to(200.0, false); // mid-content

        // Brief active touch to establish the gesture lifecycle, then lift.
        scroll.advance_time(0.0);
        scroll.apply_event_vertical(&drag(0.0, ScrollPhase::Started));
        scroll.advance_time(0.016);
        scroll.apply_event_vertical(&drag(0.0, ScrollPhase::Ended));

        // A strong, long upward momentum stream: glides in-bounds, overshoots the
        // top, and keeps arriving for the rest of the decaying stream.
        let mut d = 100.0_f32;
        scroll.advance_time(0.016);
        scroll.apply_event_vertical(&momentum(d, ScrollPhase::Started));

        let mut episodes = 0;
        let mut was_over = false;
        for _ in 0..60 {
            d *= 0.92;
            scroll.advance_time(0.016);
            scroll.apply_event_vertical(&momentum(d, ScrollPhase::Moved));
            for _ in 0..4 {
                scroll.advance_time(0.004);
                scroll.tick(0.004);
            }
            let over = scroll.offset() < -1.0;
            if over && !was_over {
                episodes += 1; // counted a fresh entry into overscroll
            }
            was_over = over;
        }
        // Let any residual settle.
        for _ in 0..200 {
            scroll.advance_time(0.008);
            scroll.tick(0.008);
        }

        assert!(
            episodes <= 1,
            "overscroll must bounce once, not repeatedly (episodes={episodes})"
        );
        assert!(
            scroll.offset().abs() < 0.5,
            "should settle at the top edge, got {}",
            scroll.offset()
        );
    }

    // =========================================================================
    // scroll_to / scroll_to_x / scroll_to_xy
    // =========================================================================

    #[test]
    fn scroll_to_instant_sets_offset() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.scroll_to(200.0, false);
        assert!((scroll.offset() - 200.0).abs() < 0.1);
    }

    #[test]
    fn scroll_to_x_instant_sets_offset() {
        let mut scroll = Scroller::new();
        scroll.set_horizontal_bounds(1000.0, 300.0);
        scroll.scroll_to_x(150.0, false);
        assert!((scroll.offset_x() - 150.0).abs() < 0.1);
    }

    #[test]
    fn scroll_to_xy_instant_sets_both_offsets() {
        let mut scroll = Scroller::new();
        scroll.set_bounds(1000.0, 300.0, 800.0, 200.0);
        scroll.scroll_to_xy(100.0, 250.0, false);
        assert!((scroll.offset_x() - 100.0).abs() < 0.1);
        assert!((scroll.offset() - 250.0).abs() < 0.1);
    }

    #[test]
    fn scroll_to_instant_clamps_to_bounds() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(500.0, 300.0);
        // max scroll = 500 - 300 = 200
        scroll.scroll_to(999.0, false);
        assert!((scroll.offset() - 200.0).abs() < 0.1);

        scroll.scroll_to(-50.0, false);
        assert!(scroll.offset().abs() < 0.1);
    }

    #[test]
    fn scroll_to_x_instant_clamps_to_bounds() {
        let mut scroll = Scroller::new();
        scroll.set_horizontal_bounds(400.0, 300.0);
        // max scroll = 400 - 300 = 100
        scroll.scroll_to_x(500.0, false);
        assert!((scroll.offset_x() - 100.0).abs() < 0.1);

        scroll.scroll_to_x(-10.0, false);
        assert!(scroll.offset_x().abs() < 0.1);
    }

    #[test]
    fn scroll_to_animated_sets_target() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.scroll_to(400.0, true);
        // Offset should NOT have moved yet — target is set for tick() to animate
        assert!(
            scroll.offset().abs() < 0.1,
            "offset should still be 0 before tick"
        );
        assert!(scroll.vertical.scroll_target.is_some());
        assert!((scroll.vertical.scroll_target.unwrap() - 400.0).abs() < 0.1);
    }

    #[test]
    fn scroll_to_animated_converges_after_ticks() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.scroll_to(300.0, true);

        // Simulate ~1 second of physics ticks at 60fps
        for _ in 0..60 {
            scroll.tick(1.0 / 60.0);
        }

        // Should have converged to target (within 1px)
        assert!(
            (scroll.offset() - 300.0).abs() < 1.0,
            "Expected ~300, got {}",
            scroll.offset()
        );
        // Target should be cleared after convergence
        assert!(scroll.vertical.scroll_target.is_none());
    }

    #[test]
    fn scroll_to_x_animated_converges_after_ticks() {
        let mut scroll = Scroller::new();
        scroll.set_horizontal_bounds(1000.0, 300.0);
        scroll.scroll_to_x(250.0, true);

        // Simulate ~1 second of physics ticks at 60fps
        for _ in 0..60 {
            scroll.tick(1.0 / 60.0);
        }

        assert!(
            (scroll.offset_x() - 250.0).abs() < 1.0,
            "Expected ~250, got {}",
            scroll.offset_x()
        );
        assert!(scroll.horizontal.scroll_target.is_none());
    }

    #[test]
    fn scroll_to_xy_animated_converges_both_axes() {
        let mut scroll = Scroller::new();
        scroll.set_bounds(1000.0, 300.0, 800.0, 200.0);
        scroll.scroll_to_xy(200.0, 350.0, true);

        // Simulate ~1 second at 60fps
        for _ in 0..60 {
            scroll.tick(1.0 / 60.0);
        }

        assert!(
            (scroll.offset_x() - 200.0).abs() < 1.0,
            "Expected x ~200, got {}",
            scroll.offset_x()
        );
        assert!(
            (scroll.offset() - 350.0).abs() < 1.0,
            "Expected y ~350, got {}",
            scroll.offset()
        );
    }

    #[test]
    fn scroll_to_animated_cancelled_by_user_input() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(1000.0, 300.0);
        scroll.scroll_to(400.0, true);
        assert!(scroll.vertical.scroll_target.is_some());

        // User scrolls — should cancel the animation
        scroll.apply_delta(10.0, false, ScrollPhase::Unknown);
        assert!(scroll.vertical.scroll_target.is_none());
    }

    #[test]
    fn scroll_to_instant_clears_velocity() {
        let mut scroll = Scroller::new();
        scroll.set_vertical_bounds(1000.0, 300.0);

        // Give it some velocity
        scroll.apply_delta(50.0, false, ScrollPhase::Unknown);
        assert!(scroll.velocity().abs() > 0.0 || scroll.offset() > 0.0);

        // Instant scroll_to should zero velocity
        scroll.scroll_to(100.0, false);
        assert!(scroll.velocity().abs() < 0.1);
        assert!((scroll.offset() - 100.0).abs() < 0.1);
    }

    // -------------------------------------------------------------------------
    // Edge reporting — what an `on_scroll` handler answers with
    // -------------------------------------------------------------------------

    /// A 1000 px list in a 200 px viewport: 800 px of vertical room.
    fn list() -> Scroller {
        let mut scroll = Scroller::new();
        scroll.set_bounds(200.0, 200.0, 1000.0, 200.0);
        scroll
    }

    #[test]
    fn mid_content_has_room_in_both_directions() {
        let mut scroll = list();
        scroll.set_offset(400.0);
        assert!(scroll.can_consume_vertical(&drag(50.0, ScrollPhase::Moved)));
        assert!(scroll.can_consume_vertical(&drag(-50.0, ScrollPhase::Moved)));
    }

    #[test]
    fn at_top_only_downward_content_remains() {
        let scroll = list();
        // Finger pulling down (positive scroll-up) asks for content above the
        // top — there is none.
        assert!(!scroll.can_consume_vertical(&drag(50.0, ScrollPhase::Moved)));
        assert!(scroll.can_consume_vertical(&drag(-50.0, ScrollPhase::Moved)));
    }

    #[test]
    fn at_bottom_only_upward_content_remains() {
        let mut scroll = list();
        scroll.set_offset(800.0);
        assert!(!scroll.can_consume_vertical(&drag(-50.0, ScrollPhase::Moved)));
        assert!(scroll.can_consume_vertical(&drag(50.0, ScrollPhase::Moved)));
    }

    #[test]
    fn content_shorter_than_viewport_never_has_room() {
        let mut scroll = Scroller::new();
        scroll.set_bounds(200.0, 200.0, 100.0, 200.0);
        assert!(!scroll.can_consume_vertical(&drag(50.0, ScrollPhase::Moved)));
        assert!(!scroll.can_consume_vertical(&drag(-50.0, ScrollPhase::Moved)));
    }

    #[test]
    fn a_rubber_band_bounce_is_not_room() {
        let mut scroll = list().with_overscroll(OverscrollMode::Bounce);
        // Drag past the top so the axis is overscrolled and visibly moving.
        for _ in 0..5 {
            scroll.apply_event_vertical(&drag(40.0, ScrollPhase::Moved));
        }
        assert!(
            scroll.offset() < 0.0,
            "precondition: the bounce should have carried the display offset past the top"
        );
        assert!(
            !scroll.can_consume_vertical(&drag(40.0, ScrollPhase::Moved)),
            "stretching past the top is not content to scroll — the surface \
             behind should be getting this drag"
        );
    }

    #[test]
    fn zero_delta_phases_stay_with_the_scroller() {
        let scroll = list();
        // Pinned at the top, but a gesture start or lift carries no movement
        // and must not read as running out of room.
        assert!(scroll.can_consume_vertical(&drag(0.0, ScrollPhase::Started)));
        assert!(scroll.can_consume_vertical(&drag(0.0, ScrollPhase::Ended)));
    }

    #[test]
    fn horizontal_room_folds_the_wheel_axis_like_apply_does() {
        let mut scroll = Scroller::new();
        scroll.set_bounds(1000.0, 200.0, 200.0, 200.0);
        scroll.set_offset_x(800.0);
        // A plain wheel reports only delta_y; the horizontal arm scrolls from
        // it, so its room question must read the same axis.
        let wheel_toward_end = ScrollEvent::new(0.0, 0.0, 0.0, -50.0);
        let wheel_toward_start = ScrollEvent::new(0.0, 0.0, 0.0, 50.0);
        assert!(!scroll.can_consume_horizontal(&wheel_toward_end));
        assert!(scroll.can_consume_horizontal(&wheel_toward_start));
    }

    #[test]
    fn both_axes_report_room_when_either_axis_has_it() {
        let mut scroll = Scroller::new();
        scroll.set_bounds(1000.0, 200.0, 100.0, 200.0);
        // Vertical content fits, horizontal does not.
        let event = ScrollEvent::new(0.0, 0.0, -50.0, -50.0);
        assert!(!scroll.can_consume_vertical(&event));
        assert!(scroll.can_consume_horizontal(&event));
        assert!(scroll.can_consume(&event));
    }

    #[test]
    fn shift_vertical_offset_preserves_momentum_and_target() {
        let mut scroll = Scroller::new().with_manual_clock();
        scroll.set_vertical_bounds(1000.0, 200.0);
        scroll.set_offset(300.0);
        scroll.set_velocity(-450.0);
        scroll.scroll_to(100.0, true);
        assert_eq!(scroll.scroll_target(), Some(100.0));

        // Content above grew by 80px: update bounds, then shift coordinate space.
        scroll.set_vertical_bounds(1080.0, 200.0);
        scroll.shift_vertical_offset(80.0);

        assert_eq!(scroll.offset(), 380.0);
        assert_eq!(scroll.velocity(), -450.0);
        assert_eq!(scroll.scroll_target(), Some(180.0));

        // Shrinking content above clamps cleanly at 0 without overscroll bounce.
        scroll.set_vertical_bounds(600.0, 200.0);
        scroll.shift_vertical_offset(-500.0);
        assert_eq!(scroll.offset(), 0.0);
        assert_eq!(scroll.scroll_target(), Some(0.0));

        // Non-finite or zero deltas are no-ops.
        scroll.set_offset(120.0);
        scroll.shift_vertical_offset(f32::NAN);
        scroll.shift_vertical_offset(f32::INFINITY);
        scroll.shift_vertical_offset(0.0);
        assert_eq!(scroll.offset(), 120.0);
    }

    #[test]
    fn rtl_horizontal_scroller_origin_clamping_and_input_signs() {
        let mut scroller = Scroller::new()
            .with_direction(ResolvedDirection::Rtl)
            .with_manual_clock();
        scroller.set_bounds(500.0, 200.0, 200.0, 200.0);

        assert_eq!(scroller.direction(), ResolvedDirection::Rtl);
        assert_eq!(scroller.max_scroll_x(), 300.0);
        assert_eq!(scroller.offset_x(), 0.0);
        assert_eq!(scroller.child_translation_x(), 0.0);

        // At rest (right/inline-start edge), swiping left (delta_x < 0) cannot
        // consume further past inline-start; swiping right (delta_x > 0) drags
        // content rightwards to reveal overflowing items on the left.
        let swipe_left = ScrollEvent::new(0.0, 0.0, -40.0, 0.0)
            .with_precise(true)
            .with_phase(ScrollPhase::Moved);
        let swipe_right = ScrollEvent::new(0.0, 0.0, 40.0, 0.0)
            .with_precise(true)
            .with_phase(ScrollPhase::Moved);
        assert!(!scroller.can_consume_horizontal(&swipe_left));
        assert!(scroller.can_consume_horizontal(&swipe_right));

        scroller.apply_event_horizontal(&swipe_right);
        assert!((scroller.offset_x() - 40.0).abs() < 0.01);
        assert!(
            (scroller.child_translation_x() - 40.0).abs() < 0.01,
            "RTL child translation must be positive to shift left-overflowing content right"
        );

        // Plain mouse wheel down (delta_y < 0) still advances forward toward inline-end.
        let wheel_down = ScrollEvent::new(0.0, 0.0, 0.0, -60.0);
        scroller.apply_event_horizontal(&wheel_down);
        assert!((scroller.offset_x() - 100.0).abs() < 0.01);

        // Clamps cleanly at max_scroll_x (300.0).
        scroller.scroll_to_x(999.0, false);
        assert_eq!(scroller.offset_x(), 300.0);
        assert_eq!(scroller.child_translation_x(), 300.0);
        assert!(!scroller.can_consume_horizontal(&swipe_right));
        assert!(scroller.can_consume_horizontal(&swipe_left));

        // reveal_delta_for aligns an oversized horizontal target to the right
        // (inline-start) edge in RTL, and apply_reveal_delta converts physical
        // dx to logical RTL offset.
        let viewport = Rect::new(0.0, 0.0, 200.0, 100.0);
        let oversized = Rect::new(-120.0, 10.0, 400.0, 40.0);
        let (dx, dy) = reveal_delta_for(oversized, viewport, 8.0, ResolvedDirection::Rtl);
        assert_eq!(dy, 0.0);
        // Oversized right edge is 280.0; visible_end is 192.0 -> dx = +88.0.
        assert!((dx - 88.0).abs() < 0.01);

        // Target hidden to the left (-80..0) produces negative physical dx (-88),
        // which increases RTL logical offset_x by +88 (moving children right).
        scroller.scroll_to_x(0.0, false);
        let left_hidden = Rect::new(-80.0, 10.0, 60.0, 40.0);
        let (dx_left, _) = reveal_delta_for(left_hidden, viewport, 8.0, ResolvedDirection::Rtl);
        assert!(dx_left < 0.0);
        scroller.apply_reveal_delta(dx_left, 0.0, false);
        assert!((scroller.offset_x() - 88.0).abs() < 0.01);
        assert!((scroller.child_translation_x() - 88.0).abs() < 0.01);
    }

    #[test]
    fn momentum_velocity_clamps_fast_fling_to_max() {
        // Fast positive fling (500 px over 10 ms = 50,000 px/s) clamps to +MAX_MOMENTUM_VELOCITY.
        let mut s = Scroller::new().with_manual_clock();
        s.set_vertical_bounds(50_000.0, 400.0);
        s.apply_delta(10.0, true, ScrollPhase::Started);
        s.advance_time(0.01);
        s.apply_delta(500.0, true, ScrollPhase::Moved);
        s.advance_time(0.001);
        s.apply_delta(0.0, true, ScrollPhase::Ended);
        assert_eq!(s.velocity(), MAX_MOMENTUM_VELOCITY);

        // Fast negative fling clamps to -MAX_MOMENTUM_VELOCITY.
        let mut neg = Scroller::new().with_manual_clock();
        neg.set_vertical_bounds(50_000.0, 400.0);
        neg.scroll_to(25_000.0, false);
        neg.apply_delta(-10.0, true, ScrollPhase::Started);
        neg.advance_time(0.01);
        neg.apply_delta(-500.0, true, ScrollPhase::Moved);
        neg.advance_time(0.001);
        neg.apply_delta(0.0, true, ScrollPhase::Ended);
        assert_eq!(neg.velocity(), -MAX_MOMENTUM_VELOCITY);

        // Fast mouse-wheel burst (ScrollPhase::Unknown, precise = false) also clamps.
        let mut wheel = Scroller::new().with_manual_clock();
        wheel.set_vertical_bounds(50_000.0, 400.0);
        wheel.apply_delta(120.0, false, ScrollPhase::Unknown);
        wheel.advance_time(0.01);
        wheel.apply_delta(120.0, false, ScrollPhase::Unknown);
        assert_eq!(wheel.velocity(), MAX_MOMENTUM_VELOCITY);
    }

    // -------------------------------------------------------------------------
    // Test helpers
    // -------------------------------------------------------------------------

    /// A `delta_y` (scroll-up amount) as an active finger drag.
    fn drag(scroll_up: f32, phase: ScrollPhase) -> ScrollEvent {
        ScrollEvent::new(0.0, 0.0, 0.0, scroll_up)
            .with_precise(true)
            .with_phase(phase)
    }

    /// A `delta_y` as OS-provided post-lift momentum.
    fn momentum(scroll_up: f32, phase: ScrollPhase) -> ScrollEvent {
        drag(scroll_up, phase).with_momentum(true)
    }
}
