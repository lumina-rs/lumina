//! Input handling via evdev for DRM/KMS mode.
//!
//! This module provides input device handling using the Linux evdev
//! interface, enabling keyboard, mouse, and touchscreen input without
//! a display server.
//!
//! # Features
//!
//! - Keyboard input with key press/release events
//! - Mouse/pointer motion and button events
//! - Touchscreen multi-touch with gesture recognition
//! - Device hotplug detection
//!
//! # Permissions
//!
//! Accessing input devices requires membership in the `input` group:
//!
//! ```bash
//! sudo usermod -a -G input $USER
//! ```
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::platform::input::{InputProcessor, InputEvent};
//!
//! let mut input = InputProcessor::new()?;
//!
//! loop {
//!     for event in input.poll() {
//!         match event {
//!             InputEvent::KeyPress { key, .. } => println!("Key pressed: {}", key),
//!             InputEvent::PointerMotion { x, y } => println!("Pointer at: {}, {}", x, y),
//!             InputEvent::TouchGesture(gesture) => println!("Gesture: {:?}", gesture),
//!             _ => {}
//!         }
//!     }
//! }
//! ```

mod evdev;
mod touch;

pub use evdev::{InputProcessor, InputEvent, InputError};
pub use touch::{TouchGesture, TouchState, GestureRecognizer};

#[cfg(test)]
pub mod mock;

#[cfg(test)]
pub use mock::{MockInputDevice, MockInputEvent};
