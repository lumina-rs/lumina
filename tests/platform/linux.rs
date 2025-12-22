//! Linux Platform Integration Tests
//!
//! Tests for DRM/KMS display output and evdev input handling.
//! Most tests use mock implementations for CI compatibility.
//!
//! Tests marked with `#[ignore]` require actual hardware and should be
//! run with `cargo test --ignored` on Linux systems with DRM access.

#![cfg(all(target_os = "linux", feature = "platform-drm"))]

use lumina::platform::drm::mock::{MockConnector, MockDrmDevice, MockDumbBuffer, MockMode};
use lumina::platform::drm::{ConnectorType, DrmError};
use lumina::platform::input::mock::{MockInputDevice, MockInputEvent, MockInputProcessor};
use lumina::platform::input::touch::{GestureRecognizer, SwipeDirection, TouchGesture, TouchState};
use lumina::platform::input::{InputEvent, TouchEventType};

// ============================================================================
// DRM Device Tests
// ============================================================================

#[test]
fn mock_device_default_has_single_display() {
    let device = MockDrmDevice::new();
    let connectors = device.connectors().unwrap();
    assert_eq!(connectors.len(), 1);
}

#[test]
fn mock_device_default_display_is_connected() {
    let device = MockDrmDevice::new();
    let connectors = device.connectors().unwrap();
    assert!(connectors[0].connected);
}

#[test]
fn mock_device_default_has_hdmi_connector() {
    let device = MockDrmDevice::new();
    let connectors = device.connectors().unwrap();
    assert_eq!(connectors[0].connector_type, ConnectorType::Hdmi);
}

#[test]
fn mock_device_no_displays_has_disconnected_connector() {
    let device = MockDrmDevice::with_no_displays();
    let connectors = device.connectors().unwrap();
    assert!(!connectors[0].connected);
}

#[test]
fn mock_device_multiple_displays() {
    let device = MockDrmDevice::with_displays(vec![
        MockConnector::connected_1080p(),
        MockConnector::connected_4k(),
        MockConnector::connected_144hz(),
    ]);
    let connectors = device.connectors().unwrap();
    assert_eq!(connectors.len(), 3);
}

#[test]
fn mock_device_fail_next_causes_error() {
    let mut device = MockDrmDevice::new();
    device.fail_next();
    assert!(device.connectors().is_err());
}

#[test]
fn mock_connector_1080p_has_correct_resolution() {
    let connector = MockConnector::connected_1080p();
    let preferred = connector.modes.iter().find(|m| m.preferred).unwrap();
    assert_eq!(preferred.width, 1920);
    assert_eq!(preferred.height, 1080);
    assert_eq!(preferred.refresh_hz, 60);
}

#[test]
fn mock_connector_4k_has_correct_resolution() {
    let connector = MockConnector::connected_4k();
    let preferred = connector.modes.iter().find(|m| m.preferred).unwrap();
    assert_eq!(preferred.width, 3840);
    assert_eq!(preferred.height, 2160);
}

#[test]
fn mock_connector_144hz_has_high_refresh() {
    let connector = MockConnector::connected_144hz();
    let preferred = connector.modes.iter().find(|m| m.preferred).unwrap();
    assert_eq!(preferred.refresh_hz, 144);
}

#[test]
fn mock_connector_laptop_is_edp() {
    let connector = MockConnector::laptop_display();
    assert_eq!(connector.connector_type, ConnectorType::Edp);
}

#[test]
fn mock_connector_disconnected_has_no_modes() {
    let connector = MockConnector::disconnected();
    assert!(!connector.connected);
    assert!(connector.modes.is_empty());
}

// ============================================================================
// Mode Tests
// ============================================================================

#[test]
fn mock_mode_1080p60_values() {
    let mode = MockMode::mode_1080p60();
    assert_eq!(mode.width, 1920);
    assert_eq!(mode.height, 1080);
    assert_eq!(mode.refresh_hz, 60);
    assert!(mode.preferred);
}

#[test]
fn mock_mode_4k60_values() {
    let mode = MockMode::mode_4k60();
    assert_eq!(mode.width, 3840);
    assert_eq!(mode.height, 2160);
    assert_eq!(mode.refresh_hz, 60);
}

#[test]
fn mock_mode_720p_values() {
    let mode = MockMode::mode_720p();
    assert_eq!(mode.width, 1280);
    assert_eq!(mode.height, 720);
}

#[test]
fn mock_mode_1440p144_values() {
    let mode = MockMode::mode_1440p144();
    assert_eq!(mode.width, 2560);
    assert_eq!(mode.height, 1440);
    assert_eq!(mode.refresh_hz, 144);
}

// ============================================================================
// Dumb Buffer Tests
// ============================================================================

#[test]
fn mock_dumb_buffer_creation() {
    let buffer = MockDumbBuffer::new(1920, 1080, 32);
    assert_eq!(buffer.width, 1920);
    assert_eq!(buffer.height, 1080);
    assert_eq!(buffer.bpp, 32);
}

#[test]
fn mock_dumb_buffer_stride_calculation() {
    let buffer = MockDumbBuffer::new(1920, 1080, 32);
    assert!(buffer.pitch >= 1920 * 4); // At least width * bytes_per_pixel
}

#[test]
fn mock_dumb_buffer_size_calculation() {
    let buffer = MockDumbBuffer::new(1920, 1080, 32);
    assert!(buffer.size >= 1920 * 1080 * 4);
}

// ============================================================================
// Input Device Tests
// ============================================================================

#[test]
fn mock_input_device_default_capabilities() {
    let device = MockInputDevice::keyboard();
    assert!(device.has_keys);
    assert!(!device.has_touch);
}

#[test]
fn mock_input_device_touchscreen() {
    let device = MockInputDevice::touchscreen();
    assert!(device.has_touch);
    assert!(!device.has_keys);
}

#[test]
fn mock_input_device_mouse() {
    let device = MockInputDevice::mouse();
    assert!(device.has_relative);
    assert!(!device.has_touch);
}

// ============================================================================
// Touch State Tests
// ============================================================================

#[test]
fn touch_state_initial_empty() {
    let state = TouchState::new();
    assert!(state.active_touches().is_empty());
}

#[test]
fn touch_state_touch_down() {
    let mut state = TouchState::new();
    state.touch_down(0, 100.0, 200.0, 0);
    assert_eq!(state.active_touches().len(), 1);
}

#[test]
fn touch_state_touch_move() {
    let mut state = TouchState::new();
    state.touch_down(0, 100.0, 200.0, 0);
    state.touch_move(0, 150.0, 250.0, 1);
    let touches = state.active_touches();
    assert_eq!(touches[0].current_x, 150.0);
    assert_eq!(touches[0].current_y, 250.0);
}

#[test]
fn touch_state_touch_up() {
    let mut state = TouchState::new();
    state.touch_down(0, 100.0, 200.0, 0);
    state.touch_up(0, 1);
    assert!(state.active_touches().is_empty());
}

#[test]
fn touch_state_multitouch() {
    let mut state = TouchState::new();
    state.touch_down(0, 100.0, 200.0, 0);
    state.touch_down(1, 300.0, 400.0, 0);
    assert_eq!(state.active_touches().len(), 2);
}

// ============================================================================
// Gesture Recognition Tests
// ============================================================================

#[test]
fn gesture_recognizer_tap() {
    let mut recognizer = GestureRecognizer::new();
    let mut state = TouchState::new();

    state.touch_down(0, 100.0, 100.0, 0);
    assert!(recognizer.process(&state).is_none());

    state.touch_up(0, 100);
    let gesture = recognizer.process(&state);
    assert!(matches!(gesture, Some(TouchGesture::Tap { .. })));
}

#[test]
fn gesture_recognizer_swipe_right() {
    let mut recognizer = GestureRecognizer::new();
    let mut state = TouchState::new();

    state.touch_down(0, 100.0, 100.0, 0);
    recognizer.process(&state);

    state.touch_move(0, 300.0, 100.0, 50);
    recognizer.process(&state);

    state.touch_up(0, 100);
    let gesture = recognizer.process(&state);

    match gesture {
        Some(TouchGesture::Swipe { direction, .. }) => {
            assert_eq!(direction, SwipeDirection::Right);
        }
        _ => panic!("Expected swipe right gesture"),
    }
}

#[test]
fn gesture_recognizer_swipe_down() {
    let mut recognizer = GestureRecognizer::new();
    let mut state = TouchState::new();

    state.touch_down(0, 100.0, 100.0, 0);
    recognizer.process(&state);

    state.touch_move(0, 100.0, 300.0, 50);
    recognizer.process(&state);

    state.touch_up(0, 100);
    let gesture = recognizer.process(&state);

    match gesture {
        Some(TouchGesture::Swipe { direction, .. }) => {
            assert_eq!(direction, SwipeDirection::Down);
        }
        _ => panic!("Expected swipe down gesture"),
    }
}

#[test]
fn gesture_recognizer_pinch_zoom() {
    let mut recognizer = GestureRecognizer::new();
    let mut state = TouchState::new();

    // Two fingers starting close
    state.touch_down(0, 100.0, 100.0, 0);
    state.touch_down(1, 120.0, 100.0, 0);
    recognizer.process(&state);

    // Move fingers apart
    state.touch_move(0, 50.0, 100.0, 50);
    state.touch_move(1, 170.0, 100.0, 50);
    let gesture = recognizer.process(&state);

    match gesture {
        Some(TouchGesture::Pinch { scale, .. }) => {
            assert!(scale > 1.0); // Zooming out
        }
        _ => panic!("Expected pinch gesture"),
    }
}
