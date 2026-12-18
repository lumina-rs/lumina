//! evdev input device handling.
//!
//! This module provides input processing using the Linux evdev interface,
//! a pure Rust implementation without C library dependencies.

use super::decoder::{AbsoluteRole, EvdevDecoder};
use super::touch::{GestureRecognizer, TouchGesture, TouchState};
use std::collections::BTreeMap;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use thiserror::Error;

use evdev::{Device, KeyCode, PropType};

/// Input events from devices. Positions are physical pixels on the screen
/// the [`InputProcessor`] was sized for, origin top-left.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum InputEvent {
    /// Mouse/pointer relative motion.
    PointerMotion {
        /// Pointer X after the motion.
        x: f64,
        /// Pointer Y after the motion.
        y: f64,
        /// Motion along X, unclamped.
        dx: f64,
        /// Motion along Y, unclamped.
        dy: f64,
    },

    /// Absolute pointer position (graphics tablet, virtual machine pointer).
    /// Touchscreens report [`InputEvent::Touch`] instead.
    PointerAbsolute {
        /// X position.
        x: f64,
        /// Y position.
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
        /// Wheel clicks, positive to the right.
        dx: f64,
        /// Wheel clicks, positive away from the user.
        dy: f64,
    },

    /// Touch event.
    Touch {
        /// Slot the contact occupies; stable from `Down` to `Up`.
        slot: u32,
        /// Touch state.
        state: TouchEventType,
        /// X position.
        x: f64,
        /// Y position.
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
#[non_exhaustive]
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
/// Reads every `/dev/input/event*` device without blocking and produces
/// unified input events.
///
/// # Example
///
/// ```rust,ignore
/// let mut input = InputProcessor::new(mode.width, mode.height)?;
///
/// loop {
///     for event in input.poll() {
///         println!("{:?}", event);
///     }
///     std::thread::sleep(std::time::Duration::from_millis(16));
/// }
/// ```
pub struct InputProcessor {
    devices: BTreeMap<PathBuf, OpenDevice>,
    pointer_pos: (f64, f64),
    screen_size: (u32, u32),
    gesture_recognizer: GestureRecognizer,
}

struct OpenDevice {
    device: Device,
    decoder: EvdevDecoder,
}

impl InputProcessor {
    /// Open every readable input device, positioning onto a screen of
    /// `width` x `height` physical pixels.
    ///
    /// # Errors
    ///
    /// Returns `InputError::PermissionDenied` if no device could be opened
    /// and at least one refused for lack of permission, and
    /// `InputError::NoDevicesFound` if there were none to open.
    pub fn new(width: u32, height: u32) -> Result<Self, InputError> {
        let mut devices = BTreeMap::new();
        let mut permission_denied = false;

        for entry in
            std::fs::read_dir("/dev/input").map_err(|e| InputError::Enumeration(e.to_string()))?
        {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let is_event_node = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("event"));
            if !is_event_node {
                continue;
            }

            match Self::open_device(&path, (width, height)) {
                Ok(device) => {
                    devices.insert(path, device);
                }
                Err(e) => permission_denied |= e.kind() == std::io::ErrorKind::PermissionDenied,
            }
        }

        if devices.is_empty() {
            return Err(if permission_denied {
                InputError::PermissionDenied
            } else {
                InputError::NoDevicesFound
            });
        }

        Ok(Self {
            devices,
            pointer_pos: (0.0, 0.0),
            screen_size: (width, height),
            gesture_recognizer: GestureRecognizer::new(),
        })
    }

    /// A processor with no devices, for a caller that adds them itself
    /// through [`add_device`](Self::add_device) — the logind route, where
    /// every node comes from `TakeDevice` rather than from opening
    /// `/dev/input`.
    pub fn empty(width: u32, height: u32) -> Self {
        Self {
            devices: BTreeMap::new(),
            pointer_pos: (0.0, 0.0),
            screen_size: (width, height),
            gesture_recognizer: GestureRecognizer::new(),
        }
    }

    /// Add a device from a descriptor someone else opened, keyed by the
    /// node's path. A device already registered under `path` is replaced,
    /// which is what a logind `ResumeDevice` needs: the descriptor it delivers
    /// is a fresh one and the old one is dead.
    ///
    /// # Errors
    ///
    /// The descriptor is not an evdev device, or its capabilities cannot be
    /// read.
    pub fn add_device(&mut self, path: impl Into<PathBuf>, fd: OwnedFd) -> std::io::Result<()> {
        let device = Self::prepare(Device::from_fd(fd)?, self.screen_size)?;
        self.devices.insert(path.into(), device);
        Ok(())
    }

    /// Drop the device registered under `path`, if any. Anything it held —
    /// keys, buttons, touches — is not released here; that is the session
    /// state machine's cancel path.
    pub fn remove_device(&mut self, path: &Path) -> bool {
        self.devices.remove(path).is_some()
    }

    fn open_device(path: &PathBuf, screen: (u32, u32)) -> std::io::Result<OpenDevice> {
        Self::prepare(Device::open(path)?, screen)
    }

    fn prepare(device: Device, screen: (u32, u32)) -> std::io::Result<OpenDevice> {
        // `poll` runs inside a render loop; a blocking read would stall it
        // until the next key or touch.
        device.set_nonblocking(true)?;

        let has_btn_touch = device
            .supported_keys()
            .is_some_and(|keys| keys.contains(KeyCode::BTN_TOUCH));
        let direct = device.properties().contains(PropType::DIRECT);
        let role = AbsoluteRole::classify(device.get_absinfo()?, has_btn_touch, direct);

        Ok(OpenDevice {
            device,
            decoder: EvdevDecoder::new(role, screen),
        })
    }

    /// Update the screen size for coordinate scaling.
    pub fn set_screen_size(&mut self, width: u32, height: u32) {
        self.screen_size = (width, height);
        for open in self.devices.values_mut() {
            open.decoder.set_screen_size(width, height);
        }
    }

    /// Get the current pointer position in physical pixels.
    pub fn pointer_position(&self) -> (f64, f64) {
        self.pointer_pos
    }

    /// Poll for input events.
    ///
    /// Returns all pending events from all devices without blocking.
    pub fn poll(&mut self) -> Vec<InputEvent> {
        let mut events = Vec::new();

        for open in self.devices.values_mut() {
            // A device with nothing to say reports `WouldBlock`; an unplugged
            // one reports `ENODEV`. Neither has events to decode.
            let Ok(raw) = open.device.fetch_events() else {
                continue;
            };
            for event in raw {
                open.decoder.push(event, &mut self.pointer_pos, &mut events);
            }
        }

        if let Some(gesture) = self.gesture_recognizer.update(&self.touch_state()) {
            events.push(InputEvent::TouchGesture(gesture));
        }

        events
    }

    /// Contacts across every touchscreen, in the recognizer's units: a
    /// fraction of the screen along each axis.
    fn touch_state(&self) -> TouchState {
        let (width, height) = (
            f64::from(self.screen_size.0.max(1)),
            f64::from(self.screen_size.1.max(1)),
        );
        let positions: Vec<_> = self
            .devices
            .values()
            .flat_map(|open| open.decoder.contacts())
            .map(|(x, y)| (x / width, y / height))
            .collect();

        TouchState {
            touch_count: positions.len(),
            positions,
        }
    }

    /// Get the number of connected input devices.
    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    /// Get paths of all connected devices.
    pub fn device_paths(&self) -> Vec<&PathBuf> {
        self.devices.keys().collect()
    }
}

/// Well-known key codes for convenience.
pub mod keys {
    /// Escape key.
    pub const KEY_ESC: u32 = 1;
    /// Left Alt.
    pub const KEY_LEFTALT: u32 = 56;
    /// Right Control.
    pub const KEY_RIGHTCTRL: u32 = 97;
    /// Right Alt (AltGr on many layouts).
    pub const KEY_RIGHTALT: u32 = 100;
    /// F11; F1–F10 are contiguous from [`KEY_F1`], F11 and F12 are not.
    pub const KEY_F11: u32 = 87;
    /// F12.
    pub const KEY_F12: u32 = 88;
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
    fn real_input_polling_does_not_block() {
        let mut processor = InputProcessor::new(1920, 1080).expect("no readable input device");
        println!("Found {} input devices:", processor.device_count());
        for path in processor.device_paths() {
            println!("  {:?}", path);
        }

        let started = std::time::Instant::now();
        let events = processor.poll();
        println!("Polled {} events", events.len());
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }
}
