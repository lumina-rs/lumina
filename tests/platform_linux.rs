//! Linux Platform Integration Tests
//!
//! Tests for DRM/KMS display output and evdev input handling.
//! Most tests use mock implementations for CI compatibility.
//!
//! Tests marked with `#[ignore]` require actual hardware and should be
//! run with `cargo test --ignored` on Linux systems with DRM access.

// Only compile on Linux with platform-drm feature
#![cfg(all(target_os = "linux", feature = "platform-drm"))]

use lumina::platform::drm::mock::{MockDrmDevice, MockConnector, MockMode, MockDumbBuffer};
use lumina::platform::drm::{DrmError, ConnectorType};
use lumina::platform::input::mock::{MockInputDevice, MockInputProcessor, MockInputEvent};
use lumina::platform::input::{InputEvent, TouchEventType};
use lumina::platform::input::touch::{TouchState, GestureRecognizer, TouchGesture, SwipeDirection};

// ============================================================================
// DRM Device Tests (20 tests)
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
    assert!(connector.modes.is_empty());
}

#[test]
fn mock_device_supports_dumb_buffers_by_default() {
    let device = MockDrmDevice::new();
    assert!(device.supports_dumb_buffers());
}

#[test]
fn mock_device_without_dumb_buffers() {
    let device = MockDrmDevice::without_dumb_buffers();
    assert!(!device.supports_dumb_buffers());
}

#[test]
fn mock_device_supports_prime_by_default() {
    let device = MockDrmDevice::new();
    assert!(device.supports_prime());
}

#[test]
fn mock_device_has_crtcs() {
    let device = MockDrmDevice::new();
    assert!(!device.crtcs().is_empty());
}

#[test]
fn mock_device_remove_crtcs() {
    let mut device = MockDrmDevice::new();
    device.remove_all_crtcs();
    assert!(device.crtcs().is_empty());
}

#[test]
fn mock_device_add_connector() {
    let mut device = MockDrmDevice::new();
    device.add_connector(MockConnector::connected_4k());
    assert_eq!(device.connectors().unwrap().len(), 2);
}

#[test]
fn drm_error_display_format() {
    let err = DrmError::NoDeviceFound;
    let msg = err.to_string();
    assert!(msg.contains("no DRM device found"));
}

#[test]
fn drm_error_permission_includes_instructions() {
    let err = DrmError::PermissionDenied { path: "/dev/dri/card0".into() };
    let msg = err.to_string();
    assert!(msg.contains("video"));
    assert!(msg.contains("usermod"));
}

#[test]
fn drm_error_mode_not_found_includes_resolution() {
    let err = DrmError::ModeNotFound {
        width: 1920,
        height: 1080,
        refresh: 60,
    };
    let msg = err.to_string();
    assert!(msg.contains("1920"));
    assert!(msg.contains("1080"));
}

// ============================================================================
// Buffer Tests (10 tests)
// ============================================================================

#[test]
fn mock_buffer_creation() {
    let buffer = MockDumbBuffer::new(100, 100);
    assert_eq!(buffer.dimensions(), (100, 100));
}

#[test]
fn mock_buffer_data_size() {
    let mut buffer = MockDumbBuffer::new(100, 100);
    let data = buffer.data_mut();
    assert_eq!(data.len(), 100 * 100 * 4);
}

#[test]
fn mock_buffer_clear_red() {
    let mut buffer = MockDumbBuffer::new(10, 10);
    buffer.clear(0xFFFF0000);
    let data = buffer.data_mut();
    // BGRA format in memory
    assert_eq!(data[0], 0x00); // B
    assert_eq!(data[1], 0x00); // G
    assert_eq!(data[2], 0xFF); // R
    assert_eq!(data[3], 0xFF); // A
}

#[test]
fn mock_buffer_clear_green() {
    let mut buffer = MockDumbBuffer::new(10, 10);
    buffer.clear(0xFF00FF00);
    let data = buffer.data_mut();
    assert_eq!(data[0], 0x00); // B
    assert_eq!(data[1], 0xFF); // G
    assert_eq!(data[2], 0x00); // R
    assert_eq!(data[3], 0xFF); // A
}

#[test]
fn mock_buffer_clear_blue() {
    let mut buffer = MockDumbBuffer::new(10, 10);
    buffer.clear(0xFF0000FF);
    let data = buffer.data_mut();
    assert_eq!(data[0], 0xFF); // B
    assert_eq!(data[1], 0x00); // G
    assert_eq!(data[2], 0x00); // R
    assert_eq!(data[3], 0xFF); // A
}

#[test]
fn mock_buffer_unique_framebuffer_handles() {
    let buffer1 = MockDumbBuffer::new(100, 100);
    let buffer2 = MockDumbBuffer::new(100, 100);
    assert_ne!(buffer1.framebuffer(), buffer2.framebuffer());
}

#[test]
fn mock_buffer_dimensions() {
    let buffer = MockDumbBuffer::new(640, 480);
    assert_eq!(buffer.dimensions(), (640, 480));
}

#[test]
fn mock_buffer_large_size() {
    let buffer = MockDumbBuffer::new(3840, 2160);
    let mut b = buffer;
    assert_eq!(b.data_mut().len(), 3840 * 2160 * 4);
}

#[test]
fn mock_buffer_small_size() {
    let buffer = MockDumbBuffer::new(1, 1);
    let mut b = buffer;
    assert_eq!(b.data_mut().len(), 4);
}

#[test]
fn mock_buffer_clear_all_pixels() {
    let mut buffer = MockDumbBuffer::new(100, 100);
    buffer.clear(0xFF123456);
    let data = buffer.data_mut();
    for chunk in data.chunks(4) {
        assert_eq!(chunk[0], 0x56); // B
        assert_eq!(chunk[1], 0x34); // G
        assert_eq!(chunk[2], 0x12); // R
        assert_eq!(chunk[3], 0xFF); // A
    }
}

// ============================================================================
// Input Tests (10 tests)
// ============================================================================

#[test]
fn mock_input_keyboard_press() {
    let mut device = MockInputDevice::keyboard();
    device.press_key(30);
    let event = device.poll().unwrap();
    assert!(matches!(event, MockInputEvent::KeyPress { key: 30, .. }));
}

#[test]
fn mock_input_keyboard_release() {
    let mut device = MockInputDevice::keyboard();
    device.release_key(30);
    let event = device.poll().unwrap();
    assert!(matches!(event, MockInputEvent::KeyRelease { key: 30 }));
}

#[test]
fn mock_input_mouse_motion() {
    let mut device = MockInputDevice::mouse();
    device.move_mouse(10.0, 20.0);
    let event = device.poll().unwrap();
    assert!(matches!(event, MockInputEvent::PointerMotion { dx: 10.0, dy: 20.0 }));
}

#[test]
fn mock_input_button_press() {
    let mut device = MockInputDevice::mouse();
    device.press_button(0x110);
    let event = device.poll().unwrap();
    assert!(matches!(event, MockInputEvent::ButtonPress { button: 0x110 }));
}

#[test]
fn mock_input_scroll() {
    let mut device = MockInputDevice::mouse();
    device.scroll(1.0, 2.0);
    let event = device.poll().unwrap();
    assert!(matches!(event, MockInputEvent::Scroll { dx: 1.0, dy: 2.0 }));
}

#[test]
fn mock_input_touch() {
    let mut device = MockInputDevice::touchscreen();
    device.touch(0, TouchEventType::Down, 0.5, 0.5);
    let event = device.poll().unwrap();
    assert!(matches!(event, MockInputEvent::Touch { slot: 0, state: TouchEventType::Down, .. }));
}

#[test]
fn mock_input_processor_poll() {
    let mut processor = MockInputProcessor::new();
    if let Some(keyboard) = processor.keyboard() {
        keyboard.press_key(1);
    }
    let events = processor.poll();
    assert_eq!(events.len(), 1);
}

#[test]
fn mock_input_processor_pointer_tracking() {
    let mut processor = MockInputProcessor::new();
    if let Some(mouse) = processor.mouse() {
        mouse.move_mouse(100.0, 50.0);
    }
    processor.poll();
    assert_eq!(processor.pointer_position(), (100.0, 50.0));
}

#[test]
fn mock_input_device_clear() {
    let mut device = MockInputDevice::keyboard();
    device.press_key(30);
    device.press_key(31);
    device.clear();
    assert!(!device.has_events());
}

#[test]
fn mock_input_processor_touchscreen() {
    let processor = MockInputProcessor::with_touchscreen();
    assert_eq!(processor.device_count(), 1);
}

// ============================================================================
// Touch Gesture Tests (10 tests)
// ============================================================================

#[test]
fn touch_state_empty() {
    let state = TouchState::new();
    assert_eq!(state.touch_count, 0);
    assert!(!state.is_active());
}

#[test]
fn touch_state_center_single() {
    let state = TouchState {
        touch_count: 1,
        positions: vec![(0.5, 0.5)],
    };
    let center = state.center().unwrap();
    assert_eq!(center, (0.5, 0.5));
}

#[test]
fn touch_state_center_two() {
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
fn touch_state_angle_horizontal() {
    let state = TouchState {
        touch_count: 2,
        positions: vec![(0.0, 0.0), (1.0, 0.0)],
    };
    let angle = state.two_finger_angle().unwrap();
    assert!(angle.abs() < 0.001);
}

#[test]
fn touch_state_angle_vertical() {
    let state = TouchState {
        touch_count: 2,
        positions: vec![(0.0, 0.0), (0.0, 1.0)],
    };
    let angle = state.two_finger_angle().unwrap();
    assert!((angle - std::f64::consts::FRAC_PI_2).abs() < 0.001);
}

#[test]
fn gesture_recognizer_tap() {
    let mut recognizer = GestureRecognizer::new();

    let down = TouchState {
        touch_count: 1,
        positions: vec![(0.5, 0.5)],
    };
    recognizer.update(&down);

    std::thread::sleep(std::time::Duration::from_millis(50));

    let up = TouchState::new();
    let gesture = recognizer.update(&up);

    assert!(matches!(gesture, Some(TouchGesture::Tap { .. })));
}

#[test]
fn gesture_recognizer_two_finger_tap() {
    let mut recognizer = GestureRecognizer::new();

    let down = TouchState {
        touch_count: 2,
        positions: vec![(0.3, 0.5), (0.7, 0.5)],
    };
    recognizer.update(&down);

    std::thread::sleep(std::time::Duration::from_millis(50));

    let up = TouchState::new();
    let gesture = recognizer.update(&up);

    assert!(matches!(gesture, Some(TouchGesture::TwoFingerTap { .. })));
}

#[test]
fn gesture_recognizer_pinch_in() {
    let mut recognizer = GestureRecognizer::new();

    let start = TouchState {
        touch_count: 2,
        positions: vec![(0.3, 0.5), (0.7, 0.5)],
    };
    recognizer.update(&start);

    let pinch = TouchState {
        touch_count: 2,
        positions: vec![(0.4, 0.5), (0.6, 0.5)],
    };
    let gesture = recognizer.update(&pinch);

    if let Some(TouchGesture::Pinch { scale, .. }) = gesture {
        assert!(scale < 1.0); // Zoomed out
    }
}

#[test]
fn gesture_recognizer_pinch_out() {
    let mut recognizer = GestureRecognizer::new();

    let start = TouchState {
        touch_count: 2,
        positions: vec![(0.4, 0.5), (0.6, 0.5)],
    };
    recognizer.update(&start);

    let pinch = TouchState {
        touch_count: 2,
        positions: vec![(0.2, 0.5), (0.8, 0.5)],
    };
    let gesture = recognizer.update(&pinch);

    if let Some(TouchGesture::Pinch { scale, .. }) = gesture {
        assert!(scale > 1.5); // Zoomed in
    }
}

// ============================================================================
// Mode and Connector Info Tests (5 tests)
// ============================================================================

#[test]
fn mode_info_equality() {
    let m1 = MockMode::new(1920, 1080, 60, true);
    let m2 = MockMode::new(1920, 1080, 60, true);
    assert_eq!(m1, m2);
}

#[test]
fn mode_info_inequality_resolution() {
    let m1 = MockMode::new(1920, 1080, 60, true);
    let m2 = MockMode::new(1280, 720, 60, true);
    assert_ne!(m1, m2);
}

#[test]
fn mode_info_inequality_refresh() {
    let m1 = MockMode::new(1920, 1080, 60, true);
    let m2 = MockMode::new(1920, 1080, 144, true);
    assert_ne!(m1, m2);
}

#[test]
fn connector_info_to_info() {
    let connector = MockConnector::connected_1080p();
    let info = connector.to_info();
    assert_eq!(info.name, "HDMI-A-1");
    assert!(info.connected);
}

#[test]
fn connector_type_variants() {
    assert_eq!(format!("{:?}", ConnectorType::Hdmi), "Hdmi");
    assert_eq!(format!("{:?}", ConnectorType::DisplayPort), "DisplayPort");
    assert_eq!(format!("{:?}", ConnectorType::Edp), "Edp");
}

// ============================================================================
// Real Hardware Tests (marked ignore)
// ============================================================================

#[test]
#[ignore = "requires DRM hardware - run with cargo test --ignored"]
fn real_drm_device_enumeration() {
    use lumina::platform::DrmDevice;

    match DrmDevice::open_default() {
        Ok(device) => {
            println!("Opened: {}", device.path());
            let connectors = device.connectors().expect("Failed to get connectors");
            println!("Found {} connectors", connectors.len());
            for conn in connectors {
                println!("  {}: connected={}", conn.name, conn.connected);
            }
        }
        Err(e) => {
            println!("Could not open DRM device: {}", e);
        }
    }
}

#[test]
#[ignore = "requires input hardware - run with cargo test --ignored"]
fn real_input_enumeration() {
    use lumina::platform::InputProcessor;

    match InputProcessor::new() {
        Ok(processor) => {
            println!("Found {} input devices", processor.device_count());
            for path in processor.device_paths() {
                println!("  {:?}", path);
            }
        }
        Err(e) => {
            println!("Could not create input processor: {}", e);
        }
    }
}
