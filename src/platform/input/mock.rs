//! Mock input types for testing without hardware.
//!
//! This module provides mock implementations of input types for use
//! in unit tests and CI environments.

use super::evdev::{InputEvent, TouchEventType};
use super::touch::{TouchGesture, TouchState};
use std::collections::VecDeque;

/// A mock input device for testing.
#[derive(Debug)]
pub struct MockInputDevice {
    events: VecDeque<MockInputEvent>,
    name: String,
}

impl Default for MockInputDevice {
    fn default() -> Self {
        Self::new("Mock Device")
    }
}

impl MockInputDevice {
    /// Create a new mock input device.
    pub fn new(name: &str) -> Self {
        Self {
            events: VecDeque::new(),
            name: name.to_string(),
        }
    }

    /// Create a keyboard device.
    pub fn keyboard() -> Self {
        Self::new("Mock Keyboard")
    }

    /// Create a mouse device.
    pub fn mouse() -> Self {
        Self::new("Mock Mouse")
    }

    /// Create a touchscreen device.
    pub fn touchscreen() -> Self {
        Self::new("Mock Touchscreen")
    }

    /// Queue a key press event.
    pub fn press_key(&mut self, key: u32) {
        self.events.push_back(MockInputEvent::KeyPress { key, repeat: false });
    }

    /// Queue a key release event.
    pub fn release_key(&mut self, key: u32) {
        self.events.push_back(MockInputEvent::KeyRelease { key });
    }

    /// Queue a mouse motion event.
    pub fn move_mouse(&mut self, dx: f64, dy: f64) {
        self.events.push_back(MockInputEvent::PointerMotion { dx, dy });
    }

    /// Queue a mouse button press.
    pub fn press_button(&mut self, button: u32) {
        self.events.push_back(MockInputEvent::ButtonPress { button });
    }

    /// Queue a mouse button release.
    pub fn release_button(&mut self, button: u32) {
        self.events.push_back(MockInputEvent::ButtonRelease { button });
    }

    /// Queue a touch event.
    pub fn touch(&mut self, slot: u32, state: TouchEventType, x: f64, y: f64) {
        self.events.push_back(MockInputEvent::Touch { slot, state, x, y });
    }

    /// Queue a scroll event.
    pub fn scroll(&mut self, dx: f64, dy: f64) {
        self.events.push_back(MockInputEvent::Scroll { dx, dy });
    }

    /// Poll for the next event.
    pub fn poll(&mut self) -> Option<MockInputEvent> {
        self.events.pop_front()
    }

    /// Check if there are pending events.
    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// Get the device name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Clear all queued events.
    pub fn clear(&mut self) {
        self.events.clear();
    }
}

/// A mock input event.
#[derive(Debug, Clone)]
pub enum MockInputEvent {
    /// Key press.
    KeyPress { key: u32, repeat: bool },
    /// Key release.
    KeyRelease { key: u32 },
    /// Pointer motion.
    PointerMotion { dx: f64, dy: f64 },
    /// Absolute pointer position.
    PointerAbsolute { x: f64, y: f64 },
    /// Button press.
    ButtonPress { button: u32 },
    /// Button release.
    ButtonRelease { button: u32 },
    /// Scroll.
    Scroll { dx: f64, dy: f64 },
    /// Touch.
    Touch { slot: u32, state: TouchEventType, x: f64, y: f64 },
}

impl MockInputEvent {
    /// Convert to an InputEvent.
    pub fn to_input_event(&self, pointer_pos: &mut (f64, f64)) -> InputEvent {
        match self {
            MockInputEvent::KeyPress { key, repeat } => {
                InputEvent::KeyPress { key: *key, repeat: *repeat }
            }
            MockInputEvent::KeyRelease { key } => {
                InputEvent::KeyRelease { key: *key }
            }
            MockInputEvent::PointerMotion { dx, dy } => {
                pointer_pos.0 += dx;
                pointer_pos.1 += dy;
                InputEvent::PointerMotion {
                    x: pointer_pos.0,
                    y: pointer_pos.1,
                    dx: *dx,
                    dy: *dy,
                }
            }
            MockInputEvent::PointerAbsolute { x, y } => {
                InputEvent::PointerAbsolute { x: *x, y: *y }
            }
            MockInputEvent::ButtonPress { button } => {
                InputEvent::ButtonPress { button: *button }
            }
            MockInputEvent::ButtonRelease { button } => {
                InputEvent::ButtonRelease { button: *button }
            }
            MockInputEvent::Scroll { dx, dy } => {
                InputEvent::Scroll { dx: *dx, dy: *dy }
            }
            MockInputEvent::Touch { slot, state, x, y } => {
                InputEvent::Touch {
                    slot: *slot,
                    state: *state,
                    x: *x,
                    y: *y,
                }
            }
        }
    }
}

/// A mock input processor for testing.
#[derive(Debug)]
pub struct MockInputProcessor {
    devices: Vec<MockInputDevice>,
    pointer_pos: (f64, f64),
    touch_state: TouchState,
}

impl Default for MockInputProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl MockInputProcessor {
    /// Create a new mock input processor.
    pub fn new() -> Self {
        Self {
            devices: vec![
                MockInputDevice::keyboard(),
                MockInputDevice::mouse(),
            ],
            pointer_pos: (0.0, 0.0),
            touch_state: TouchState::new(),
        }
    }

    /// Create a processor with a touchscreen.
    pub fn with_touchscreen() -> Self {
        Self {
            devices: vec![MockInputDevice::touchscreen()],
            pointer_pos: (0.0, 0.0),
            touch_state: TouchState::new(),
        }
    }

    /// Add a device to the processor.
    pub fn add_device(&mut self, device: MockInputDevice) {
        self.devices.push(device);
    }

    /// Get a mutable reference to the keyboard device (if any).
    pub fn keyboard(&mut self) -> Option<&mut MockInputDevice> {
        self.devices.iter_mut().find(|d| d.name().contains("Keyboard"))
    }

    /// Get a mutable reference to the mouse device (if any).
    pub fn mouse(&mut self) -> Option<&mut MockInputDevice> {
        self.devices.iter_mut().find(|d| d.name().contains("Mouse"))
    }

    /// Get a mutable reference to the touchscreen device (if any).
    pub fn touchscreen(&mut self) -> Option<&mut MockInputDevice> {
        self.devices.iter_mut().find(|d| d.name().contains("Touchscreen"))
    }

    /// Poll for events from all devices.
    pub fn poll(&mut self) -> Vec<InputEvent> {
        let mut events = Vec::new();

        for device in &mut self.devices {
            while let Some(mock_event) = device.poll() {
                let event = mock_event.to_input_event(&mut self.pointer_pos);
                events.push(event);
            }
        }

        events
    }

    /// Get the current pointer position.
    pub fn pointer_position(&self) -> (f64, f64) {
        self.pointer_pos
    }

    /// Set the pointer position.
    pub fn set_pointer_position(&mut self, x: f64, y: f64) {
        self.pointer_pos = (x, y);
    }

    /// Get the current touch state.
    pub fn touch_state(&self) -> &TouchState {
        &self.touch_state
    }

    /// Set the touch state.
    pub fn set_touch_state(&mut self, state: TouchState) {
        self.touch_state = state;
    }

    /// Get the number of devices.
    pub fn device_count(&self) -> usize {
        self.devices.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_device_keyboard() {
        let mut device = MockInputDevice::keyboard();
        assert!(device.name().contains("Keyboard"));

        device.press_key(30);
        device.release_key(30);

        assert_eq!(device.events.len(), 2);

        let event1 = device.poll().unwrap();
        assert!(matches!(event1, MockInputEvent::KeyPress { key: 30, .. }));

        let event2 = device.poll().unwrap();
        assert!(matches!(event2, MockInputEvent::KeyRelease { key: 30 }));

        assert!(device.poll().is_none());
    }

    #[test]
    fn mock_device_mouse() {
        let mut device = MockInputDevice::mouse();

        device.move_mouse(10.0, 20.0);
        device.press_button(0x110);
        device.release_button(0x110);

        assert_eq!(device.events.len(), 3);
    }

    #[test]
    fn mock_device_touch() {
        let mut device = MockInputDevice::touchscreen();

        device.touch(0, TouchEventType::Down, 0.5, 0.5);
        device.touch(0, TouchEventType::Move, 0.6, 0.5);
        device.touch(0, TouchEventType::Up, 0.6, 0.5);

        assert_eq!(device.events.len(), 3);
    }

    #[test]
    fn mock_event_conversion() {
        let mut pos = (0.0, 0.0);

        let motion = MockInputEvent::PointerMotion { dx: 10.0, dy: 20.0 };
        let event = motion.to_input_event(&mut pos);

        if let InputEvent::PointerMotion { x, y, dx, dy } = event {
            assert_eq!(x, 10.0);
            assert_eq!(y, 20.0);
            assert_eq!(dx, 10.0);
            assert_eq!(dy, 20.0);
        } else {
            panic!("Wrong event type");
        }

        assert_eq!(pos, (10.0, 20.0));
    }

    #[test]
    fn mock_processor_poll() {
        let mut processor = MockInputProcessor::new();

        if let Some(keyboard) = processor.keyboard() {
            keyboard.press_key(1); // ESC
        }

        if let Some(mouse) = processor.mouse() {
            mouse.move_mouse(5.0, 5.0);
        }

        let events = processor.poll();
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn mock_processor_pointer_tracking() {
        let mut processor = MockInputProcessor::new();

        if let Some(mouse) = processor.mouse() {
            mouse.move_mouse(100.0, 50.0);
        }

        processor.poll();
        assert_eq!(processor.pointer_position(), (100.0, 50.0));

        if let Some(mouse) = processor.mouse() {
            mouse.move_mouse(-50.0, 25.0);
        }

        processor.poll();
        assert_eq!(processor.pointer_position(), (50.0, 75.0));
    }

    #[test]
    fn mock_device_clear() {
        let mut device = MockInputDevice::keyboard();
        device.press_key(30);
        device.press_key(31);
        assert!(device.has_events());

        device.clear();
        assert!(!device.has_events());
    }

    #[test]
    fn mock_processor_with_touchscreen() {
        let mut processor = MockInputProcessor::with_touchscreen();
        assert_eq!(processor.device_count(), 1);
        assert!(processor.touchscreen().is_some());
        assert!(processor.keyboard().is_none());
    }
}
