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
//! - Dispatch into a view tree: `ViewTree::handle_evdev_event`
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
//! let mut input = InputProcessor::new(mode.width, mode.height)?;
//!
//! loop {
//!     for event in input.poll() {
//!         match event {
//!             InputEvent::KeyPress { key, .. } => println!("Key pressed: {}", key),
//!             InputEvent::PointerMotion { x, y, .. } => println!("Pointer at: {}, {}", x, y),
//!             InputEvent::TouchGesture(gesture) => println!("Gesture: {:?}", gesture),
//!             _ => {}
//!         }
//!     }
//! }
//! ```

mod decoder;
pub mod keymap;
mod processor;
pub mod touch;

/// The `evdev` crate, whose raw events [`EvdevDecoder::push`] consumes.
pub use ::evdev;

pub use decoder::{AbsoluteRole, AxisRange, EvdevDecoder};
pub use processor::{InputError, InputEvent, InputProcessor, TouchEventType, buttons, keys};
pub use touch::{GestureRecognizer, TouchGesture, TouchState};
