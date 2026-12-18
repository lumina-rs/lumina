//! Animation event callbacks and Signal integration.
//!
//! This module provides callback support for animations, enabling:
//! - Chaining animations in sequence (play B when A completes)
//! - Triggering actions on completion (hide element, update state)
//! - Synchronizing effects with animation lifecycle
//! - Reactive patterns via Signal integration
//!
//! # Callback Patterns
//!
//! Callbacks can be added to any animation using the builder pattern:
//!
//! ```ignore
//! use lumina::math::keyframe::{KeyframeAnimation, RepeatMode};
//! use lumina::math::animation_events::AnimationCallbacks;
//!
//! let mut fade_in = KeyframeAnimation::new(0.5)
//!     .keyframe(0.0, 0.0_f32)
//!     .keyframe(1.0, 1.0)
//!     .on_start(|| println!("Fade started"))
//!     .on_complete(|| println!("Fade complete"));
//! ```
//!
//! # Signal Integration
//!
//! For reactive patterns, animations can emit events to a Signal:
//!
//! ```ignore
//! use lumina::{Signal, Effect};
//! use lumina::math::animation_events::{AnimationEvent, AnimationSignal};
//!
//! let events = AnimationSignal::new();
//!
//! let _effect = Effect::new({
//!     let events = events.clone();
//!     move || {
//!         match events.get() {
//!             AnimationEvent::Completed => { /* start next animation */ }
//!             AnimationEvent::Repeated { iteration } => { /* log progress */ }
//!             _ => {}
//!         }
//!     }
//! });
//!
//! // Connect animation to signal
//! let mut anim = KeyframeAnimation::new(1.0)
//!     .keyframe(0.0, 0.0_f32)
//!     .keyframe(1.0, 100.0)
//!     .with_events_signal(events);
//! ```

use std::rc::Rc;

/// Events emitted during animation lifecycle.
///
/// These events can be handled via callbacks or observed through a Signal.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum AnimationEvent {
    /// Animation has started playing.
    Started,

    /// Animation has completed (reached the end without looping).
    Completed,

    /// Animation has repeated (for Loop/PingPong modes).
    Repeated {
        /// The iteration number (1-indexed: first repeat is 1, second is 2, etc.)
        iteration: u32,
    },

    /// Animation progress updated.
    ///
    /// Emitted every update. Use sparingly as this fires frequently.
    Updated {
        /// Normalized progress (0.0 to 1.0)
        progress: f32,
    },

    /// Animation was cancelled/reset before completion.
    Cancelled,

    /// No event (default state for Signals).
    #[default]
    None,
}

/// Type alias for animation event signals.
///
/// Use `animation_signal()` to create one.
pub type AnimationSignal = crate::api::Signal<AnimationEvent>;

/// Creates a new animation event signal.
pub fn animation_signal() -> AnimationSignal {
    crate::api::Signal::new(AnimationEvent::None)
}

/// Container for animation callbacks.
///
/// This is used internally by animation types. Users should use the
/// builder methods like `.on_complete()` instead of constructing this directly.
#[derive(Default)]
pub struct AnimationCallbacks {
    on_start: Option<Rc<dyn Fn()>>,
    on_complete: Option<Rc<dyn Fn()>>,
    on_repeat: Option<Rc<dyn Fn(u32)>>,
    on_update: Option<Rc<dyn Fn(f32)>>,
    on_cancel: Option<Rc<dyn Fn()>>,
    events_signal: Option<AnimationSignal>,
}

impl AnimationCallbacks {
    /// Creates a new empty callback container.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the callback to run when the animation starts.
    pub fn on_start<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.on_start = Some(Rc::new(f));
        self
    }

    /// Sets the callback to run when the animation completes.
    pub fn on_complete<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.on_complete = Some(Rc::new(f));
        self
    }

    /// Sets the callback to run when the animation repeats.
    ///
    /// The callback receives the iteration number (1-indexed).
    pub fn on_repeat<F: Fn(u32) + 'static>(mut self, f: F) -> Self {
        self.on_repeat = Some(Rc::new(f));
        self
    }

    /// Sets the callback to run on every update.
    ///
    /// The callback receives the normalized progress (0.0 to 1.0).
    /// Use sparingly as this fires every frame.
    pub fn on_update<F: Fn(f32) + 'static>(mut self, f: F) -> Self {
        self.on_update = Some(Rc::new(f));
        self
    }

    /// Sets the callback to run when the animation is cancelled.
    pub fn on_cancel<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    /// Connects an events signal for reactive patterns.
    pub fn with_signal(mut self, signal: AnimationSignal) -> Self {
        self.events_signal = Some(signal);
        self
    }

    /// Emits the Started event.
    pub(crate) fn emit_started(&self) {
        crate::api::batch(|| {
            if let Some(ref f) = self.on_start {
                f();
            }
            if let Some(ref signal) = self.events_signal {
                signal.set_unchecked(AnimationEvent::Started);
            }
        });
    }

    /// Emits the Completed event.
    pub(crate) fn emit_completed(&self) {
        crate::api::batch(|| {
            if let Some(ref f) = self.on_complete {
                f();
            }
            if let Some(ref signal) = self.events_signal {
                signal.set_unchecked(AnimationEvent::Completed);
            }
        });
    }

    /// Emits the Repeated event.
    pub(crate) fn emit_repeated(&self, iteration: u32) {
        crate::api::batch(|| {
            if let Some(ref f) = self.on_repeat {
                f(iteration);
            }
            if let Some(ref signal) = self.events_signal {
                signal.set_unchecked(AnimationEvent::Repeated { iteration });
            }
        });
    }

    /// Emits the Updated event.
    pub(crate) fn emit_updated(&self, progress: f32) {
        crate::api::batch(|| {
            if let Some(ref f) = self.on_update {
                f(progress);
            }
            if let Some(ref signal) = self.events_signal {
                signal.set_unchecked(AnimationEvent::Updated { progress });
            }
        });
    }

    /// Emits the Cancelled event.
    pub(crate) fn emit_cancelled(&self) {
        crate::api::batch(|| {
            if let Some(ref f) = self.on_cancel {
                f();
            }
            if let Some(ref signal) = self.events_signal {
                signal.set_unchecked(AnimationEvent::Cancelled);
            }
        });
    }

    /// Returns whether any callbacks or signal are registered.
    pub fn has_any(&self) -> bool {
        self.on_start.is_some()
            || self.on_complete.is_some()
            || self.on_repeat.is_some()
            || self.on_update.is_some()
            || self.on_cancel.is_some()
            || self.events_signal.is_some()
    }
}

impl Clone for AnimationCallbacks {
    fn clone(&self) -> Self {
        Self {
            on_start: self.on_start.clone(),
            on_complete: self.on_complete.clone(),
            on_repeat: self.on_repeat.clone(),
            on_update: self.on_update.clone(),
            on_cancel: self.on_cancel.clone(),
            events_signal: self.events_signal.clone(),
        }
    }
}

impl std::fmt::Debug for AnimationCallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimationCallbacks")
            .field("on_start", &self.on_start.is_some())
            .field("on_complete", &self.on_complete.is_some())
            .field("on_repeat", &self.on_repeat.is_some())
            .field("on_update", &self.on_update.is_some())
            .field("on_cancel", &self.on_cancel.is_some())
            .finish()
    }
}

/// Trait for animations that support event callbacks.
///
/// This trait provides builder methods for adding callbacks to any animation type.
pub trait WithCallbacks: Sized {
    /// Returns a mutable reference to the animation's callbacks.
    fn callbacks_mut(&mut self) -> &mut AnimationCallbacks;

    /// Sets a callback to run when the animation starts.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(1.0, 100.0)
    ///     .on_start(|| println!("Animation started!"));
    /// ```
    fn on_start<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.callbacks_mut().on_start = Some(Rc::new(f));
        self
    }

    /// Sets a callback to run when the animation completes.
    ///
    /// This is called when the animation reaches its end and stops.
    /// For looping animations, this is only called when the loop count
    /// is reached (if set) or when explicitly stopped.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let anim = KeyframeAnimation::new(0.5)
    ///     .keyframe(0.0, 1.0_f32)
    ///     .keyframe(1.0, 0.0)
    ///     .on_complete(|| {
    ///         println!("Fade out complete, remove element");
    ///     });
    /// ```
    fn on_complete<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.callbacks_mut().on_complete = Some(Rc::new(f));
        self
    }

    /// Sets a callback to run when the animation repeats.
    ///
    /// Only called for animations with `RepeatMode::Loop` or `RepeatMode::PingPong`.
    /// The callback receives the iteration number (1-indexed: first repeat is 1).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(1.0, 360.0)
    ///     .repeat(RepeatMode::Loop)
    ///     .on_repeat(|iteration| {
    ///         println!("Completed rotation #{}", iteration);
    ///     });
    /// ```
    fn on_repeat<F: Fn(u32) + 'static>(mut self, f: F) -> Self {
        self.callbacks_mut().on_repeat = Some(Rc::new(f));
        self
    }

    /// Sets a callback to run on every animation update.
    ///
    /// The callback receives the normalized progress (0.0 to 1.0).
    ///
    /// **Warning**: This fires every frame. Use sparingly and avoid
    /// heavy computation in this callback.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let anim = KeyframeAnimation::new(2.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(1.0, 100.0)
    ///     .on_update(|progress| {
    ///         update_progress_bar(progress);
    ///     });
    /// ```
    fn on_update<F: Fn(f32) + 'static>(mut self, f: F) -> Self {
        self.callbacks_mut().on_update = Some(Rc::new(f));
        self
    }

    /// Sets a callback to run when the animation is cancelled.
    ///
    /// Called when `reset()` is called before the animation completes.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(1.0, 100.0)
    ///     .on_cancel(|| {
    ///         println!("Animation was interrupted");
    ///     });
    /// ```
    fn on_cancel<F: Fn() + 'static>(mut self, f: F) -> Self {
        self.callbacks_mut().on_cancel = Some(Rc::new(f));
        self
    }

    /// Connects an events signal for reactive patterns.
    ///
    /// All animation events will be emitted to the signal, allowing
    /// reactive effects to respond to animation lifecycle.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Signal, Effect};
    /// use lumina::math::animation_events::{AnimationEvent, animation_signal};
    ///
    /// let events = animation_signal();
    ///
    /// // React to animation events
    /// let _effect = Effect::new({
    ///     let events = events.clone();
    ///     move || {
    ///         if let AnimationEvent::Completed = events.get() {
    ///             // Start next animation or update state
    ///         }
    ///     }
    /// });
    ///
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(1.0, 100.0)
    ///     .with_events_signal(events);
    /// ```
    fn with_events_signal(mut self, signal: AnimationSignal) -> Self {
        self.callbacks_mut().events_signal = Some(signal);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn animation_event_default() {
        let event = AnimationEvent::default();
        assert_eq!(event, AnimationEvent::None);
    }

    #[test]
    fn callbacks_emit_start() {
        let called = Rc::new(Cell::new(false));
        let callbacks = AnimationCallbacks::new().on_start({
            let called = called.clone();
            move || called.set(true)
        });

        callbacks.emit_started();
        assert!(called.get());
    }

    #[test]
    fn callbacks_emit_complete() {
        let called = Rc::new(Cell::new(false));
        let callbacks = AnimationCallbacks::new().on_complete({
            let called = called.clone();
            move || called.set(true)
        });

        callbacks.emit_completed();
        assert!(called.get());
    }

    #[test]
    fn callbacks_emit_repeat() {
        let iteration = Rc::new(Cell::new(0_u32));
        let callbacks = AnimationCallbacks::new().on_repeat({
            let iteration = iteration.clone();
            move |i| iteration.set(i)
        });

        callbacks.emit_repeated(5);
        assert_eq!(iteration.get(), 5);
    }

    #[test]
    fn callbacks_emit_update() {
        let progress = Rc::new(Cell::new(0.0_f32));
        let callbacks = AnimationCallbacks::new().on_update({
            let progress = progress.clone();
            move |p| progress.set(p)
        });

        callbacks.emit_updated(0.75);
        assert!((progress.get() - 0.75).abs() < 0.001);
    }

    #[test]
    fn callbacks_emit_cancel() {
        let called = Rc::new(Cell::new(false));
        let callbacks = AnimationCallbacks::new().on_cancel({
            let called = called.clone();
            move || called.set(true)
        });

        callbacks.emit_cancelled();
        assert!(called.get());
    }

    #[test]
    fn callbacks_has_any() {
        let empty = AnimationCallbacks::new();
        assert!(!empty.has_any());

        let with_start = AnimationCallbacks::new().on_start(|| {});
        assert!(with_start.has_any());

        let with_complete = AnimationCallbacks::new().on_complete(|| {});
        assert!(with_complete.has_any());
    }

    #[test]
    fn callbacks_clone() {
        let counter = Rc::new(Cell::new(0_u32));
        let callbacks = AnimationCallbacks::new().on_complete({
            let counter = counter.clone();
            move || counter.set(counter.get() + 1)
        });

        let cloned = callbacks.clone();

        callbacks.emit_completed();
        cloned.emit_completed();

        assert_eq!(counter.get(), 2);
    }

    #[test]
    fn callbacks_with_signal() {
        let signal = animation_signal();
        let callbacks = AnimationCallbacks::new().with_signal(signal.clone());

        callbacks.emit_started();
        assert_eq!(signal.get_untracked(), AnimationEvent::Started);

        callbacks.emit_completed();
        assert_eq!(signal.get_untracked(), AnimationEvent::Completed);

        callbacks.emit_repeated(3);
        assert_eq!(
            signal.get_untracked(),
            AnimationEvent::Repeated { iteration: 3 }
        );
    }
}
