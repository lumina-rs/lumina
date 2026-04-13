//! Touchscreen gesture recognition.
//!
//! This module provides gesture recognition for multi-touch touchscreens,
//! converting raw touch events into high-level gestures like pinch, rotate,
//! and swipe.
//!
//! # Supported Gestures
//!
//! - **Tap**: Quick touch and release at the same position
//! - **Long Press**: Touch held in place for a period
//! - **Swipe**: Single-finger quick motion in a direction
//! - **Pan**: Single-finger slow drag
//! - **Pinch**: Two-finger distance change (zoom)
//! - **Rotate**: Two-finger rotation around center
//! - **Two-Finger Tap**: Quick two-finger touch
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::platform::input::{GestureRecognizer, TouchState, TouchGesture};
//!
//! let mut recognizer = GestureRecognizer::new();
//!
//! // Feed touch state each frame
//! let state = TouchState {
//!     touch_count: 2,
//!     positions: vec![(0.3, 0.5), (0.6, 0.5)],
//! };
//!
//! if let Some(gesture) = recognizer.update(&state) {
//!     match gesture {
//!         TouchGesture::Pinch { scale, .. } => println!("Pinch: {}", scale),
//!         TouchGesture::Rotate { angle, .. } => println!("Rotate: {} rad", angle),
//!         _ => {}
//!     }
//! }
//! ```

use std::time::{Duration, Instant};

/// Recognized touch gesture.
#[derive(Debug, Clone)]
pub enum TouchGesture {
    /// Single tap at a point.
    Tap {
        /// X position (0.0 - 1.0).
        x: f64,
        /// Y position (0.0 - 1.0).
        y: f64,
    },

    /// Long press at a point.
    LongPress {
        /// X position.
        x: f64,
        /// Y position.
        y: f64,
        /// Duration of the press.
        duration: Duration,
    },

    /// Single-finger swipe.
    Swipe {
        /// Starting X.
        start_x: f64,
        /// Starting Y.
        start_y: f64,
        /// Ending X.
        end_x: f64,
        /// Ending Y.
        end_y: f64,
        /// Swipe direction.
        direction: SwipeDirection,
        /// Velocity in normalized units per second.
        velocity: f64,
    },

    /// Single-finger pan (drag).
    Pan {
        /// X delta since gesture start.
        dx: f64,
        /// Y delta since gesture start.
        dy: f64,
        /// Current X position.
        x: f64,
        /// Current Y position.
        y: f64,
        /// Gesture state.
        state: GestureState,
    },

    /// Two-finger pinch (zoom).
    Pinch {
        /// Scale factor (1.0 = no change, >1 = zoom in, <1 = zoom out).
        scale: f64,
        /// Center X of the pinch.
        center_x: f64,
        /// Center Y of the pinch.
        center_y: f64,
        /// Gesture state.
        state: GestureState,
    },

    /// Two-finger rotation.
    Rotate {
        /// Rotation angle in radians (positive = clockwise).
        angle: f64,
        /// Center X of the rotation.
        center_x: f64,
        /// Center Y of the rotation.
        center_y: f64,
        /// Gesture state.
        state: GestureState,
    },

    /// Two-finger tap.
    TwoFingerTap {
        /// Center X.
        x: f64,
        /// Center Y.
        y: f64,
    },

    /// Three-finger swipe.
    ThreeFingerSwipe {
        /// Swipe direction.
        direction: SwipeDirection,
    },
}

/// Swipe direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwipeDirection {
    /// Swipe to the left.
    Left,
    /// Swipe to the right.
    Right,
    /// Swipe upward.
    Up,
    /// Swipe downward.
    Down,
}

/// State of an ongoing gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureState {
    /// Gesture just started.
    Began,
    /// Gesture is in progress.
    Changed,
    /// Gesture completed.
    Ended,
    /// Gesture was cancelled.
    Cancelled,
}

/// Current touch state.
#[derive(Debug, Clone, Default)]
pub struct TouchState {
    /// Number of active touches.
    pub touch_count: usize,
    /// Positions of each touch (normalized 0.0 - 1.0).
    pub positions: Vec<(f64, f64)>,
}

impl TouchState {
    /// Create an empty touch state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if any touches are active.
    pub fn is_active(&self) -> bool {
        self.touch_count > 0
    }

    /// Get the center point of all touches.
    pub fn center(&self) -> Option<(f64, f64)> {
        if self.positions.is_empty() {
            return None;
        }

        let sum_x: f64 = self.positions.iter().map(|(x, _)| x).sum();
        let sum_y: f64 = self.positions.iter().map(|(_, y)| y).sum();
        let count = self.positions.len() as f64;

        Some((sum_x / count, sum_y / count))
    }

    /// Get the distance between two touch points.
    pub fn two_finger_distance(&self) -> Option<f64> {
        if self.positions.len() < 2 {
            return None;
        }

        let (x1, y1) = self.positions[0];
        let (x2, y2) = self.positions[1];
        let dx = x2 - x1;
        let dy = y2 - y1;

        Some((dx * dx + dy * dy).sqrt())
    }

    /// Get the angle between two touch points.
    pub fn two_finger_angle(&self) -> Option<f64> {
        if self.positions.len() < 2 {
            return None;
        }

        let (x1, y1) = self.positions[0];
        let (x2, y2) = self.positions[1];
        let dx = x2 - x1;
        let dy = y2 - y1;

        Some(dy.atan2(dx))
    }
}

/// Gesture recognizer that processes touch state into gestures.
pub struct GestureRecognizer {
    /// Previous touch state.
    prev_state: TouchState,
    /// When the current gesture started.
    gesture_start: Option<Instant>,
    /// Starting positions for the current gesture.
    start_positions: Vec<(f64, f64)>,
    /// Initial two-finger distance (for pinch).
    initial_distance: Option<f64>,
    /// Initial two-finger angle (for rotation).
    initial_angle: Option<f64>,
    /// Whether we're in an active gesture.
    active_gesture: Option<ActiveGesture>,
    /// Threshold for detecting a swipe (normalized distance).
    swipe_threshold: f64,
    /// Minimum velocity for a swipe (normalized units per second).
    swipe_velocity_threshold: f64,
    /// Threshold for long press detection.
    long_press_duration: Duration,
    /// Maximum tap duration.
    tap_max_duration: Duration,
    /// Maximum tap movement.
    tap_max_movement: f64,
}

#[derive(Debug, Clone, Copy)]
enum ActiveGesture {
    Pan,
    Pinch,
    Rotate,
    PinchRotate, // Combined
}

impl Default for GestureRecognizer {
    fn default() -> Self {
        Self::new()
    }
}

impl GestureRecognizer {
    /// Create a new gesture recognizer with default thresholds.
    pub fn new() -> Self {
        Self {
            prev_state: TouchState::new(),
            gesture_start: None,
            start_positions: Vec::new(),
            initial_distance: None,
            initial_angle: None,
            active_gesture: None,
            swipe_threshold: 0.1,          // 10% of screen
            swipe_velocity_threshold: 0.5, // 50% of screen per second
            long_press_duration: Duration::from_millis(500),
            tap_max_duration: Duration::from_millis(200),
            tap_max_movement: 0.02, // 2% of screen
        }
    }

    /// Set the swipe detection threshold.
    pub fn with_swipe_threshold(mut self, threshold: f64) -> Self {
        self.swipe_threshold = threshold;
        self
    }

    /// Set the long press duration.
    pub fn with_long_press_duration(mut self, duration: Duration) -> Self {
        self.long_press_duration = duration;
        self
    }

    /// Update the recognizer with new touch state and return any recognized gesture.
    pub fn update(&mut self, state: &TouchState) -> Option<TouchGesture> {
        let now = Instant::now();
        let was_active = self.prev_state.is_active();
        let is_active = state.is_active();

        let gesture = if !was_active && is_active {
            // Touch began
            self.gesture_start = Some(now);
            self.start_positions = state.positions.clone();
            self.initial_distance = state.two_finger_distance();
            self.initial_angle = state.two_finger_angle();
            self.active_gesture = None;
            None
        } else if was_active && !is_active {
            // Touch ended - check for completed gestures
            self.recognize_completed_gesture(state, now)
        } else if is_active {
            // Touch continuing - check for ongoing gestures
            self.recognize_ongoing_gesture(state, now)
        } else {
            None
        };

        self.prev_state = state.clone();
        gesture
    }

    /// Recognize a gesture when touch ends.
    fn recognize_completed_gesture(
        &mut self,
        _state: &TouchState,
        now: Instant,
    ) -> Option<TouchGesture> {
        let start = self.gesture_start?;
        let duration = now.duration_since(start);

        // Check for tap
        if duration < self.tap_max_duration && self.start_positions.len() == 1 {
            let (x, y) = self.start_positions[0];

            // Verify minimal movement
            if let Some((prev_x, prev_y)) = self.prev_state.positions.first() {
                let dx = prev_x - x;
                let dy = prev_y - y;
                let movement = (dx * dx + dy * dy).sqrt();

                if movement < self.tap_max_movement {
                    self.reset();
                    return Some(TouchGesture::Tap { x, y });
                }
            }
        }

        // Check for two-finger tap
        if duration < self.tap_max_duration && self.start_positions.len() == 2 {
            let (x1, y1) = self.start_positions[0];
            let (x2, y2) = self.start_positions[1];
            self.reset();
            return Some(TouchGesture::TwoFingerTap {
                x: (x1 + x2) / 2.0,
                y: (y1 + y2) / 2.0,
            });
        }

        // Check for swipe
        if self.start_positions.len() == 1 {
            if let Some((end_x, end_y)) = self.prev_state.positions.first() {
                let (start_x, start_y) = self.start_positions[0];
                let dx = end_x - start_x;
                let dy = end_y - start_y;
                let distance = (dx * dx + dy * dy).sqrt();
                let velocity = distance / duration.as_secs_f64();

                if distance > self.swipe_threshold && velocity > self.swipe_velocity_threshold {
                    let direction = if dx.abs() > dy.abs() {
                        if dx > 0.0 {
                            SwipeDirection::Right
                        } else {
                            SwipeDirection::Left
                        }
                    } else {
                        if dy > 0.0 {
                            SwipeDirection::Down
                        } else {
                            SwipeDirection::Up
                        }
                    };

                    self.reset();
                    return Some(TouchGesture::Swipe {
                        start_x,
                        start_y,
                        end_x: *end_x,
                        end_y: *end_y,
                        direction,
                        velocity,
                    });
                }
            }
        }

        // End ongoing gestures
        if let Some(active) = self.active_gesture.take() {
            match active {
                ActiveGesture::Pan => {
                    if let Some((start_x, start_y)) = self.start_positions.first() {
                        if let Some((x, y)) = self.prev_state.positions.first() {
                            self.reset();
                            return Some(TouchGesture::Pan {
                                dx: x - start_x,
                                dy: y - start_y,
                                x: *x,
                                y: *y,
                                state: GestureState::Ended,
                            });
                        }
                    }
                }
                ActiveGesture::Pinch | ActiveGesture::PinchRotate => {
                    if let Some(center) = self.prev_state.center() {
                        self.reset();
                        return Some(TouchGesture::Pinch {
                            scale: 1.0,
                            center_x: center.0,
                            center_y: center.1,
                            state: GestureState::Ended,
                        });
                    }
                }
                ActiveGesture::Rotate => {
                    if let Some(center) = self.prev_state.center() {
                        self.reset();
                        return Some(TouchGesture::Rotate {
                            angle: 0.0,
                            center_x: center.0,
                            center_y: center.1,
                            state: GestureState::Ended,
                        });
                    }
                }
            }
        }

        self.reset();
        None
    }

    /// Recognize ongoing gestures.
    fn recognize_ongoing_gesture(
        &mut self,
        state: &TouchState,
        now: Instant,
    ) -> Option<TouchGesture> {
        let start = self.gesture_start?;
        let duration = now.duration_since(start);

        // Check for long press (single finger, not moved)
        if duration >= self.long_press_duration
            && self.start_positions.len() == 1
            && state.positions.len() == 1
            && self.active_gesture.is_none()
        {
            let (start_x, start_y) = self.start_positions[0];
            let (x, y) = state.positions[0];
            let movement = ((x - start_x).powi(2) + (y - start_y).powi(2)).sqrt();

            if movement < self.tap_max_movement {
                return Some(TouchGesture::LongPress { x, y, duration });
            }
        }

        // Two-finger gestures
        if state.positions.len() >= 2 {
            let current_distance = state.two_finger_distance()?;
            let current_angle = state.two_finger_angle()?;
            let center = state.center()?;

            // Initialize if this is the first two-finger state
            if self.initial_distance.is_none() {
                self.initial_distance = Some(current_distance);
                self.initial_angle = Some(current_angle);
                return None;
            }

            let Some(initial_dist) = self.initial_distance else {
                return None;
            };
            let Some(initial_ang) = self.initial_angle else {
                return None;
            };

            let scale = current_distance / initial_dist;
            let angle_delta = current_angle - initial_ang;

            // Detect which gesture
            let scale_change = (scale - 1.0).abs();
            let angle_change = angle_delta.abs();

            let gesture_state = if self.active_gesture.is_some() {
                GestureState::Changed
            } else {
                GestureState::Began
            };

            if scale_change > 0.05 || angle_change > 0.05 {
                if scale_change > angle_change * 2.0 {
                    self.active_gesture = Some(ActiveGesture::Pinch);
                    return Some(TouchGesture::Pinch {
                        scale,
                        center_x: center.0,
                        center_y: center.1,
                        state: gesture_state,
                    });
                } else if angle_change > scale_change * 2.0 {
                    self.active_gesture = Some(ActiveGesture::Rotate);
                    return Some(TouchGesture::Rotate {
                        angle: angle_delta,
                        center_x: center.0,
                        center_y: center.1,
                        state: gesture_state,
                    });
                } else {
                    // Combined pinch + rotate - report pinch
                    self.active_gesture = Some(ActiveGesture::PinchRotate);
                    return Some(TouchGesture::Pinch {
                        scale,
                        center_x: center.0,
                        center_y: center.1,
                        state: gesture_state,
                    });
                }
            }
        }

        // Single-finger pan
        if state.positions.len() == 1 && self.start_positions.len() == 1 {
            let (start_x, start_y) = self.start_positions[0];
            let (x, y) = state.positions[0];
            let dx = x - start_x;
            let dy = y - start_y;

            let movement = (dx * dx + dy * dy).sqrt();
            if movement > self.tap_max_movement {
                let gesture_state = if self.active_gesture.is_some() {
                    GestureState::Changed
                } else {
                    GestureState::Began
                };
                self.active_gesture = Some(ActiveGesture::Pan);
                return Some(TouchGesture::Pan {
                    dx,
                    dy,
                    x,
                    y,
                    state: gesture_state,
                });
            }
        }

        None
    }

    /// Reset the recognizer state.
    fn reset(&mut self) {
        self.gesture_start = None;
        self.start_positions.clear();
        self.initial_distance = None;
        self.initial_angle = None;
        self.active_gesture = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_state_center() {
        let state = TouchState {
            touch_count: 2,
            positions: vec![(0.0, 0.0), (1.0, 1.0)],
        };
        let center = state.center().unwrap();
        assert!((center.0 - 0.5).abs() < 0.001);
        assert!((center.1 - 0.5).abs() < 0.001);
    }

    #[test]
    fn touch_state_distance() {
        let state = TouchState {
            touch_count: 2,
            positions: vec![(0.0, 0.0), (1.0, 0.0)],
        };
        let dist = state.two_finger_distance().unwrap();
        assert!((dist - 1.0).abs() < 0.001);
    }

    #[test]
    fn touch_state_angle() {
        let state = TouchState {
            touch_count: 2,
            positions: vec![(0.0, 0.0), (1.0, 0.0)],
        };
        let angle = state.two_finger_angle().unwrap();
        assert!(angle.abs() < 0.001); // 0 radians

        let state2 = TouchState {
            touch_count: 2,
            positions: vec![(0.0, 0.0), (0.0, 1.0)],
        };
        let angle2 = state2.two_finger_angle().unwrap();
        assert!((angle2 - std::f64::consts::FRAC_PI_2).abs() < 0.001); // 90 degrees
    }

    #[test]
    fn gesture_recognizer_tap() {
        let mut recognizer = GestureRecognizer::new();

        // Touch down
        let down = TouchState {
            touch_count: 1,
            positions: vec![(0.5, 0.5)],
        };
        assert!(recognizer.update(&down).is_none());

        // Touch up quickly
        std::thread::sleep(std::time::Duration::from_millis(50));
        let up = TouchState::new();
        let gesture = recognizer.update(&up);

        assert!(matches!(gesture, Some(TouchGesture::Tap { .. })));
    }

    #[test]
    fn gesture_recognizer_two_finger_tap() {
        let mut recognizer = GestureRecognizer::new();

        // Two fingers down
        let down = TouchState {
            touch_count: 2,
            positions: vec![(0.3, 0.5), (0.7, 0.5)],
        };
        assert!(recognizer.update(&down).is_none());

        // Quick release
        std::thread::sleep(std::time::Duration::from_millis(50));
        let up = TouchState::new();
        let gesture = recognizer.update(&up);

        assert!(matches!(gesture, Some(TouchGesture::TwoFingerTap { .. })));
    }

    #[test]
    fn gesture_recognizer_pinch() {
        let mut recognizer = GestureRecognizer::new();

        // Two fingers at initial distance
        let start = TouchState {
            touch_count: 2,
            positions: vec![(0.4, 0.5), (0.6, 0.5)],
        };
        recognizer.update(&start);

        // Spread fingers apart
        let spread = TouchState {
            touch_count: 2,
            positions: vec![(0.2, 0.5), (0.8, 0.5)],
        };
        let gesture = recognizer.update(&spread);

        if let Some(TouchGesture::Pinch { scale, .. }) = gesture {
            assert!(scale > 1.5); // Zoomed in
        } else {
            panic!("Expected pinch gesture");
        }
    }

    #[test]
    fn swipe_direction_equality() {
        assert_eq!(SwipeDirection::Left, SwipeDirection::Left);
        assert_ne!(SwipeDirection::Left, SwipeDirection::Right);
    }

    #[test]
    fn gesture_state_equality() {
        assert_eq!(GestureState::Began, GestureState::Began);
        assert_ne!(GestureState::Began, GestureState::Ended);
    }

    #[test]
    fn touch_state_default() {
        let state = TouchState::default();
        assert_eq!(state.touch_count, 0);
        assert!(state.positions.is_empty());
        assert!(!state.is_active());
    }

    #[test]
    fn touch_gesture_debug() {
        let gesture = TouchGesture::Tap { x: 0.5, y: 0.5 };
        let debug = format!("{:?}", gesture);
        assert!(debug.contains("Tap"));
    }
}
