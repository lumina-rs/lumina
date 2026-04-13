//! evdev input device handling.
//!
//! This module provides input processing using the Linux evdev interface,
//! a pure Rust implementation without C library dependencies.

use super::touch::{GestureRecognizer, TouchGesture, TouchState};
use std::collections::HashMap;
use std::path::PathBuf;
use thiserror::Error;

#[cfg(feature = "platform-drm")]
use evdev::{AbsoluteAxisType, Device, EventType, InputEventKind, Key, RelativeAxisType};

/// Input events from devices.
#[derive(Debug, Clone)]
pub enum InputEvent {
    /// Mouse/pointer relative motion.
    PointerMotion {
        /// Accumulated X position.
        x: f64,
        /// Accumulated Y position.
        y: f64,
        /// Delta X since last event.
        dx: f64,
        /// Delta Y since last event.
        dy: f64,
    },

    /// Absolute pointer position (touchscreen, tablet).
    PointerAbsolute {
        /// X position (0.0 - 1.0, normalized to screen).
        x: f64,
        /// Y position (0.0 - 1.0, normalized to screen).
        y: f64,
    },

    /// Mouse button press.
    ButtonPress {
        /// Button code (BTN_LEFT=0x110, BTN_RIGHT=0x111, etc.).
        button: u32,
    },

    /// Mouse button release.
    ButtonRelease {
        /// Button code.
        button: u32,
    },

    /// Keyboard key press.
    KeyPress {
        /// Linux key code (KEY_A=30, KEY_ESC=1, etc.).
        key: u32,
        /// Whether this is a repeat event.
        repeat: bool,
    },

    /// Keyboard key release.
    KeyRelease {
        /// Linux key code.
        key: u32,
    },

    /// Mouse scroll wheel.
    Scroll {
        /// Horizontal scroll delta.
        dx: f64,
        /// Vertical scroll delta.
        dy: f64,
    },

    /// Touch event.
    Touch {
        /// Touch slot/finger ID.
        slot: u32,
        /// Touch state.
        state: TouchEventType,
        /// X position (0.0 - 1.0, normalized).
        x: f64,
        /// Y position (0.0 - 1.0, normalized).
        y: f64,
    },

    /// Recognized touch gesture.
    TouchGesture(TouchGesture),

    /// Device connected.
    DeviceAdded {
        /// Path to the device.
        path: PathBuf,
        /// Device name.
        name: String,
    },

    /// Device disconnected.
    DeviceRemoved {
        /// Path to the device.
        path: PathBuf,
    },
}

/// Touch event type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchEventType {
    /// Finger touched the screen.
    Down,
    /// Finger moved on the screen.
    Move,
    /// Finger lifted from the screen.
    Up,
    /// Touch cancelled (e.g., palm rejection).
    Cancel,
}

/// Errors that can occur during input processing.
#[derive(Debug, Error)]
pub enum InputError {
    /// Failed to enumerate input devices.
    #[error("failed to enumerate input devices: {0}")]
    Enumeration(String),

    /// Failed to open input device.
    #[error("failed to open input device '{path}': {source}")]
    Open {
        /// Path that failed.
        path: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },

    /// Permission denied accessing input devices.
    #[error(
        "permission denied accessing input devices - add user to 'input' group: sudo usermod -a -G input $USER"
    )]
    PermissionDenied,

    /// No input devices found.
    #[error("no input devices found at /dev/input/event*")]
    NoDevicesFound,

    /// Failed to read from device.
    #[error("failed to read from input device: {0}")]
    Read(String),
}

/// Input device processor.
///
/// Handles reading from all available input devices and produces
/// unified input events.
///
/// # Example
///
/// ```rust,ignore
/// let mut input = InputProcessor::new()?;
///
/// loop {
///     for event in input.poll() {
///         println!("{:?}", event);
///     }
///     std::thread::sleep(std::time::Duration::from_millis(16));
/// }
/// ```
pub struct InputProcessor {
    #[cfg(feature = "platform-drm")]
    devices: HashMap<PathBuf, Device>,
    pointer_pos: (f64, f64),
    screen_size: (u32, u32),
    gesture_recognizer: GestureRecognizer,
    #[cfg(feature = "platform-drm")]
    touch_slots: HashMap<i32, TouchSlotState>,
}

#[cfg(feature = "platform-drm")]
struct TouchSlotState {
    x: f64,
    y: f64,
    tracking_id: Option<i32>,
}

#[cfg(feature = "platform-drm")]
impl InputProcessor {
    /// Create a new input processor that opens all available input devices.
    ///
    /// # Errors
    ///
    /// Returns `InputError::PermissionDenied` if access is denied.
    /// Returns `InputError::NoDevicesFound` if no devices exist.
    pub fn new() -> Result<Self, InputError> {
        Self::with_screen_size(1920, 1080) // Default, should be updated
    }

    /// Create a new input processor with a specific screen size for normalization.
    ///
    /// Touch coordinates will be normalized relative to this size.
    pub fn with_screen_size(width: u32, height: u32) -> Result<Self, InputError> {
        let mut devices = HashMap::new();
        let mut permission_denied = false;

        // Enumerate all event devices
        for entry in
            std::fs::read_dir("/dev/input").map_err(|e| InputError::Enumeration(e.to_string()))?
        {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };

            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

            // Only open event devices
            if !name.starts_with("event") {
                continue;
            }

            match Device::open(&path) {
                Ok(device) => {
                    devices.insert(path, device);
                }
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        permission_denied = true;
                    }
                    // Continue trying other devices
                }
            }
        }

        if devices.is_empty() {
            if permission_denied {
                return Err(InputError::PermissionDenied);
            }
            return Err(InputError::NoDevicesFound);
        }

        Ok(Self {
            devices,
            pointer_pos: (0.0, 0.0),
            screen_size: (width, height),
            gesture_recognizer: GestureRecognizer::new(),
            touch_slots: HashMap::new(),
        })
    }

    /// Set the screen size for coordinate normalization.
    pub fn set_screen_size(&mut self, width: u32, height: u32) {
        self.screen_size = (width, height);
    }

    /// Get the current pointer position.
    pub fn pointer_position(&self) -> (f64, f64) {
        self.pointer_pos
    }

    /// Poll for pending input events.
    ///
    /// This is non-blocking - returns an empty vec if no events are available.
    pub fn poll(&mut self) -> Vec<InputEvent> {
        let mut events = Vec::new();

        for (path, device) in &mut self.devices {
            // Fetch events (non-blocking)
            if let Ok(ev_iter) = device.fetch_events() {
                for ev in ev_iter {
                    if let Some(event) = self.process_raw_event(path, &ev) {
                        events.push(event);
                    }
                }
            }
        }

        // Process touch state for gesture recognition
        if let Some(gesture) = self.gesture_recognizer.update(&self.touch_state()) {
            events.push(InputEvent::TouchGesture(gesture));
        }

        events
    }

    /// Get the current touch state.
    fn touch_state(&self) -> TouchState {
        let touches: Vec<_> = self
            .touch_slots
            .values()
            .filter(|s| s.tracking_id.is_some())
            .map(|s| (s.x, s.y))
            .collect();

        TouchState {
            touch_count: touches.len(),
            positions: touches,
        }
    }

    /// Process a raw evdev event into our InputEvent type.
    fn process_raw_event(&mut self, _path: &PathBuf, ev: &evdev::InputEvent) -> Option<InputEvent> {
        match ev.kind() {
            InputEventKind::RelAxis(axis) => {
                let value = ev.value() as f64;
                match axis {
                    RelativeAxisType::REL_X => {
                        self.pointer_pos.0 += value;
                        self.pointer_pos.0 =
                            self.pointer_pos.0.max(0.0).min(self.screen_size.0 as f64);
                        Some(InputEvent::PointerMotion {
                            x: self.pointer_pos.0,
                            y: self.pointer_pos.1,
                            dx: value,
                            dy: 0.0,
                        })
                    }
                    RelativeAxisType::REL_Y => {
                        self.pointer_pos.1 += value;
                        self.pointer_pos.1 =
                            self.pointer_pos.1.max(0.0).min(self.screen_size.1 as f64);
                        Some(InputEvent::PointerMotion {
                            x: self.pointer_pos.0,
                            y: self.pointer_pos.1,
                            dx: 0.0,
                            dy: value,
                        })
                    }
                    RelativeAxisType::REL_WHEEL => Some(InputEvent::Scroll { dx: 0.0, dy: value }),
                    RelativeAxisType::REL_HWHEEL => Some(InputEvent::Scroll { dx: value, dy: 0.0 }),
                    _ => None,
                }
            }

            InputEventKind::AbsAxis(axis) => self.process_abs_axis(axis, ev.value()),

            InputEventKind::Key(key) => {
                let key_code = key.code();

                // Check if it's a mouse button
                if key_code >= 0x110 && key_code <= 0x117 {
                    if ev.value() != 0 {
                        Some(InputEvent::ButtonPress {
                            button: key_code as u32,
                        })
                    } else {
                        Some(InputEvent::ButtonRelease {
                            button: key_code as u32,
                        })
                    }
                } else {
                    // Keyboard key
                    match ev.value() {
                        0 => Some(InputEvent::KeyRelease {
                            key: key_code as u32,
                        }),
                        1 => Some(InputEvent::KeyPress {
                            key: key_code as u32,
                            repeat: false,
                        }),
                        2 => Some(InputEvent::KeyPress {
                            key: key_code as u32,
                            repeat: true,
                        }),
                        _ => None,
                    }
                }
            }

            _ => None,
        }
    }

    /// Process absolute axis events (touchscreen, tablet).
    fn process_abs_axis(&mut self, axis: AbsoluteAxisType, value: i32) -> Option<InputEvent> {
        match axis {
            AbsoluteAxisType::ABS_X => {
                // Single-touch X
                let x = value as f64 / 32767.0; // Normalize (assuming max 32767)
                Some(InputEvent::PointerAbsolute {
                    x,
                    y: self.pointer_pos.1 / self.screen_size.1 as f64,
                })
            }
            AbsoluteAxisType::ABS_Y => {
                let y = value as f64 / 32767.0;
                Some(InputEvent::PointerAbsolute {
                    x: self.pointer_pos.0 / self.screen_size.0 as f64,
                    y,
                })
            }
            AbsoluteAxisType::ABS_MT_SLOT => {
                // Multi-touch slot selection
                let slot = value;
                self.touch_slots.entry(slot).or_insert(TouchSlotState {
                    x: 0.0,
                    y: 0.0,
                    tracking_id: None,
                });
                None
            }
            AbsoluteAxisType::ABS_MT_TRACKING_ID => {
                // Touch begin/end - a new ID means begin, -1 means end
                if let Some(slot) = self.current_slot() {
                    if let Some(state) = self.touch_slots.get_mut(&slot) {
                        let old_id = state.tracking_id;
                        state.tracking_id = if value >= 0 { Some(value) } else { None };

                        if old_id.is_none() && state.tracking_id.is_some() {
                            return Some(InputEvent::Touch {
                                slot: slot as u32,
                                state: TouchEventType::Down,
                                x: state.x,
                                y: state.y,
                            });
                        } else if old_id.is_some() && state.tracking_id.is_none() {
                            return Some(InputEvent::Touch {
                                slot: slot as u32,
                                state: TouchEventType::Up,
                                x: state.x,
                                y: state.y,
                            });
                        }
                    }
                }
                None
            }
            AbsoluteAxisType::ABS_MT_POSITION_X => {
                if let Some(slot) = self.current_slot() {
                    if let Some(state) = self.touch_slots.get_mut(&slot) {
                        state.x = value as f64 / 32767.0;
                        if state.tracking_id.is_some() {
                            return Some(InputEvent::Touch {
                                slot: slot as u32,
                                state: TouchEventType::Move,
                                x: state.x,
                                y: state.y,
                            });
                        }
                    }
                }
                None
            }
            AbsoluteAxisType::ABS_MT_POSITION_Y => {
                if let Some(slot) = self.current_slot() {
                    if let Some(state) = self.touch_slots.get_mut(&slot) {
                        state.y = value as f64 / 32767.0;
                        if state.tracking_id.is_some() {
                            return Some(InputEvent::Touch {
                                slot: slot as u32,
                                state: TouchEventType::Move,
                                x: state.x,
                                y: state.y,
                            });
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// Get the current multi-touch slot.
    fn current_slot(&self) -> Option<i32> {
        // The current slot is tracked by the last ABS_MT_SLOT event
        // For simplicity, we'll use slot 0 if not explicitly set
        Some(0) // TODO: track this properly
    }

    /// Get the number of connected devices.
    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    /// Get device paths.
    pub fn device_paths(&self) -> Vec<&PathBuf> {
        self.devices.keys().collect()
    }
}

/// Well-known key codes for convenience.
pub mod keys {
    /// Escape key.
    pub const KEY_ESC: u32 = 1;
    /// 1 key.
    pub const KEY_1: u32 = 2;
    /// 2 key.
    pub const KEY_2: u32 = 3;
    /// Enter key.
    pub const KEY_ENTER: u32 = 28;
    /// Left Control.
    pub const KEY_LEFTCTRL: u32 = 29;
    /// A key.
    pub const KEY_A: u32 = 30;
    /// Space key.
    pub const KEY_SPACE: u32 = 57;
    /// F1 key.
    pub const KEY_F1: u32 = 59;
    /// Up arrow.
    pub const KEY_UP: u32 = 103;
    /// Down arrow.
    pub const KEY_DOWN: u32 = 108;
    /// Left arrow.
    pub const KEY_LEFT: u32 = 105;
    /// Right arrow.
    pub const KEY_RIGHT: u32 = 106;
}

/// Well-known button codes for convenience.
pub mod buttons {
    /// Left mouse button.
    pub const BTN_LEFT: u32 = 0x110;
    /// Right mouse button.
    pub const BTN_RIGHT: u32 = 0x111;
    /// Middle mouse button.
    pub const BTN_MIDDLE: u32 = 0x112;
    /// Touch contact (touchscreen).
    pub const BTN_TOUCH: u32 = 0x14a;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_event_clone() {
        let event = InputEvent::PointerMotion {
            x: 100.0,
            y: 200.0,
            dx: 1.0,
            dy: 2.0,
        };
        let cloned = event.clone();
        if let InputEvent::PointerMotion { x, y, .. } = cloned {
            assert_eq!(x, 100.0);
            assert_eq!(y, 200.0);
        } else {
            panic!("Clone failed");
        }
    }

    #[test]
    fn input_event_debug() {
        let event = InputEvent::KeyPress {
            key: 30,
            repeat: false,
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("KeyPress"));
        assert!(debug.contains("30"));
    }

    #[test]
    fn touch_event_type_equality() {
        assert_eq!(TouchEventType::Down, TouchEventType::Down);
        assert_ne!(TouchEventType::Down, TouchEventType::Up);
    }

    #[test]
    fn input_error_display() {
        let err = InputError::PermissionDenied;
        let msg = err.to_string();
        assert!(msg.contains("input"));
        assert!(msg.contains("usermod"));
    }

    #[test]
    fn input_error_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<InputError>();
    }

    #[test]
    fn key_constants() {
        assert_eq!(keys::KEY_ESC, 1);
        assert_eq!(keys::KEY_A, 30);
        assert_eq!(keys::KEY_ENTER, 28);
    }

    #[test]
    fn button_constants() {
        assert_eq!(buttons::BTN_LEFT, 0x110);
        assert_eq!(buttons::BTN_RIGHT, 0x111);
    }

    #[test]
    #[ignore = "requires input devices - run with --ignored"]
    fn real_input_enumeration() {
        #[cfg(feature = "platform-drm")]
        {
            match InputProcessor::new() {
                Ok(processor) => {
                    println!("Found {} input devices:", processor.device_count());
                    for path in processor.device_paths() {
                        println!("  {:?}", path);
                    }
                }
                Err(e) => {
                    println!("Could not create processor: {}", e);
                }
            }
        }
    }

    #[test]
    #[ignore = "requires input devices - run with --ignored"]
    fn real_input_polling() {
        #[cfg(feature = "platform-drm")]
        {
            if let Ok(mut processor) = InputProcessor::new() {
                println!("Polling for 1 second...");
                let start = std::time::Instant::now();

                while start.elapsed() < std::time::Duration::from_secs(1) {
                    for event in processor.poll() {
                        println!("Event: {:?}", event);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    }
}
