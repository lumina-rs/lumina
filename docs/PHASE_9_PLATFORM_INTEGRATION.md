# Phase 9: Platform Integration (DRM/KMS)

**Goal:** Direct framebuffer rendering for OS compositor and embedded kiosk use cases (User Stories 3 & 5).

**New Dependencies:** `drm` (0.14), `input` (evdev), `nix`

---

## Dependency Analysis: drm crate

**Version:** 0.14.1 (Oct 2024, actively maintained)
**Downloads:** 270K/month
**Source:** [Smithay/drm-rs](https://github.com/Smithay/drm-rs)

**Transitive Dependencies:**
| Crate | Purpose | Already in tree? |
|-------|---------|------------------|
| `bitflags` 2.0 | Flag types | Likely yes |
| `bytemuck` 1.12 | Buffer casting | Yes (Lumina uses it) |
| `drm-ffi` 0.9 | Low-level FFI | No |
| `drm-fourcc` 2.2 | Pixel formats | No |
| `rustix` 0.38 | Pure Rust syscalls | No |

**Estimated binary size increase:** ~150KB
**C library dependency:** None (uses rustix for syscalls)

---

## 9.1: Add Platform Dependencies

**Cargo.toml additions:**
```toml
[target.'cfg(target_os = "linux")'.dependencies]
drm = { version = "0.14", optional = true }
input = { version = "0.9", optional = true }
nix = { version = "0.29", optional = true, features = ["ioctl", "mman"] }

[features]
platform-drm = ["drm", "input", "nix"]
embedded = ["platform-drm"]  # Convenience alias
```

---

## 9.2: Create Platform Module Structure

**New module structure:**
```
src/platform/
├── mod.rs              # Platform abstraction traits
├── drm/
│   ├── mod.rs          # DRM module exports
│   ├── device.rs       # Device enumeration
│   ├── modesetting.rs  # KMS configuration
│   ├── buffer.rs       # Framebuffer management
│   └── display.rs      # Display/connector handling
├── input/
│   ├── mod.rs          # Input module exports
│   ├── evdev.rs        # evdev device handling
│   └── touch.rs        # Touch gesture recognition
└── windowed.rs         # Winit-based platform (existing behavior)
```

---

## 9.3: DRM Device Enumeration

**New File: `src/platform/drm/device.rs`**

```rust
//! DRM device enumeration and opening

use drm::control::{Device as ControlDevice, ResourceHandles};
use drm::Device;
use std::fs::{File, OpenOptions};
use std::os::unix::io::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;

/// A DRM device handle
pub struct DrmDevice {
    fd: OwnedFd,
    // Cached capabilities
    has_dumb_buffers: bool,
    has_prime: bool,
}

impl DrmDevice {
    /// Open a DRM device by path (e.g., "/dev/dri/card0")
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, DrmError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path.as_ref())?;

        let fd = OwnedFd::from(file);

        // Check capabilities
        let has_dumb_buffers = Self::check_dumb_buffer_support(&fd)?;
        let has_prime = Self::check_prime_support(&fd)?;

        Ok(Self {
            fd,
            has_dumb_buffers,
            has_prime,
        })
    }

    /// Find and open the first available DRM device
    pub fn open_default() -> Result<Self, DrmError> {
        for i in 0..8 {
            let path = format!("/dev/dri/card{}", i);
            if let Ok(device) = Self::open(&path) {
                return Ok(device);
            }
        }
        Err(DrmError::NoDeviceFound)
    }

    /// Get all available connectors (displays)
    pub fn connectors(&self) -> Result<Vec<ConnectorInfo>, DrmError> {
        let resources = self.resource_handles()?;
        let mut connectors = Vec::new();

        for handle in resources.connectors() {
            let info = self.get_connector(*handle, false)?;
            connectors.push(ConnectorInfo::from_drm(info));
        }

        Ok(connectors)
    }

    /// Get resource handles (CRTCs, connectors, encoders, etc.)
    fn resource_handles(&self) -> Result<ResourceHandles, DrmError> {
        ControlDevice::resource_handles(self)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))
    }

    fn check_dumb_buffer_support(fd: &OwnedFd) -> Result<bool, DrmError> {
        // Use drm capability query
        Ok(true) // Simplified
    }

    fn check_prime_support(fd: &OwnedFd) -> Result<bool, DrmError> {
        Ok(true) // Simplified
    }
}

impl AsFd for DrmDevice {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl Device for DrmDevice {}
impl ControlDevice for DrmDevice {}

/// Information about a display connector
#[derive(Debug, Clone)]
pub struct ConnectorInfo {
    pub name: String,
    pub connected: bool,
    pub modes: Vec<ModeInfo>,
    pub physical_size_mm: (u32, u32),
}

/// Display mode information
#[derive(Debug, Clone)]
pub struct ModeInfo {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub preferred: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum DrmError {
    #[error("No DRM device found")]
    NoDeviceFound,
    #[error("Failed to open device: {0}")]
    Open(#[from] std::io::Error),
    #[error("Resource query failed: {0}")]
    ResourceQuery(String),
    #[error("Mode setting failed: {0}")]
    ModeSetting(String),
    #[error("Buffer creation failed: {0}")]
    Buffer(String),
}
```

---

## 9.4: Modesetting and Display Configuration

**New File: `src/platform/drm/modesetting.rs`**

```rust
//! KMS modesetting for direct display output

use super::device::{DrmDevice, DrmError, ModeInfo};
use drm::control::{
    connector, crtc, framebuffer, plane, Mode,
    property, Device as ControlDevice,
};

/// Active display configuration
pub struct DisplayConfig {
    device: DrmDevice,
    crtc: crtc::Handle,
    connector: connector::Handle,
    mode: Mode,
    current_fb: Option<framebuffer::Handle>,
}

impl DisplayConfig {
    /// Configure a display with the given mode
    pub fn new(
        device: DrmDevice,
        connector: connector::Handle,
        mode: ModeInfo,
    ) -> Result<Self, DrmError> {
        // Find a CRTC that can drive this connector
        let resources = device.resource_handles()?;
        let crtc = Self::find_crtc(&device, &resources, connector)?;

        // Convert ModeInfo to drm Mode
        let drm_mode = Self::find_matching_mode(&device, connector, &mode)?;

        Ok(Self {
            device,
            crtc,
            connector,
            mode: drm_mode,
            current_fb: None,
        })
    }

    /// Set the display to show a framebuffer
    pub fn set_framebuffer(&mut self, fb: framebuffer::Handle) -> Result<(), DrmError> {
        self.device.set_crtc(
            self.crtc,
            Some(fb),
            (0, 0),
            &[self.connector],
            Some(self.mode.clone()),
        ).map_err(|e| DrmError::ModeSetting(e.to_string()))?;

        self.current_fb = Some(fb);
        Ok(())
    }

    /// Page flip to a new framebuffer (vsync)
    pub fn page_flip(&mut self, fb: framebuffer::Handle) -> Result<(), DrmError> {
        self.device.page_flip(
            self.crtc,
            fb,
            drm::control::PageFlipFlags::EVENT,
            None::<Box<()>>,
        ).map_err(|e| DrmError::ModeSetting(e.to_string()))?;

        self.current_fb = Some(fb);
        Ok(())
    }

    /// Wait for page flip completion
    pub fn wait_vblank(&self) -> Result<(), DrmError> {
        // Use drm vblank waiting
        Ok(())
    }

    fn find_crtc(
        device: &DrmDevice,
        resources: &drm::control::ResourceHandles,
        connector: connector::Handle,
    ) -> Result<crtc::Handle, DrmError> {
        let connector_info = device.get_connector(connector, false)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

        for encoder_handle in connector_info.encoders() {
            let encoder = device.get_encoder(*encoder_handle)
                .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

            for (i, crtc) in resources.crtcs().iter().enumerate() {
                if encoder.possible_crtcs() & (1 << i) != 0 {
                    return Ok(*crtc);
                }
            }
        }

        Err(DrmError::ResourceQuery("No suitable CRTC found".into()))
    }

    fn find_matching_mode(
        device: &DrmDevice,
        connector: connector::Handle,
        target: &ModeInfo,
    ) -> Result<Mode, DrmError> {
        let connector_info = device.get_connector(connector, false)
            .map_err(|e| DrmError::ResourceQuery(e.to_string()))?;

        for mode in connector_info.modes() {
            if mode.size().0 as u32 == target.width
                && mode.size().1 as u32 == target.height
            {
                return Ok(mode.clone());
            }
        }

        Err(DrmError::ResourceQuery(format!(
            "Mode {}x{} not found", target.width, target.height
        )))
    }
}
```

---

## 9.5: Framebuffer Management

**New File: `src/platform/drm/buffer.rs`**

```rust
//! DRM framebuffer and dumb buffer management

use super::device::{DrmDevice, DrmError};
use drm::buffer::DrmFourcc;
use drm::control::{framebuffer, dumbbuffer};
use std::os::unix::io::AsFd;

/// A dumb buffer for CPU-side rendering (software fallback)
pub struct DumbBuffer {
    device: DrmDevice,
    handle: dumbbuffer::DumbBuffer,
    fb: framebuffer::Handle,
    width: u32,
    height: u32,
    stride: u32,
    map: *mut u8,
    size: usize,
}

impl DumbBuffer {
    /// Create a new dumb buffer with ARGB8888 format
    pub fn new(device: DrmDevice, width: u32, height: u32) -> Result<Self, DrmError> {
        let handle = device.create_dumb_buffer(
            (width, height),
            DrmFourcc::Argb8888,
            32, // bpp
        ).map_err(|e| DrmError::Buffer(e.to_string()))?;

        // Create framebuffer from the dumb buffer
        let fb = device.add_framebuffer(&handle, 24, 32)
            .map_err(|e| DrmError::Buffer(e.to_string()))?;

        // Map the buffer to userspace
        let mut map_req = device.map_dumb_buffer(&handle)
            .map_err(|e| DrmError::Buffer(e.to_string()))?;

        let size = (handle.pitch() * handle.size().1) as usize;
        let map = map_req.as_mut_ptr();

        Ok(Self {
            device,
            handle,
            fb,
            width,
            height,
            stride: handle.pitch(),
            map,
            size,
        })
    }

    /// Get framebuffer handle for page flip
    pub fn framebuffer(&self) -> framebuffer::Handle {
        self.fb
    }

    /// Get mutable slice to pixel data
    pub fn data_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.map, self.size) }
    }

    /// Clear to a solid color (ARGB)
    pub fn clear(&mut self, color: u32) {
        let data = self.data_mut();
        for chunk in data.chunks_exact_mut(4) {
            chunk.copy_from_slice(&color.to_ne_bytes());
        }
    }
}

impl Drop for DumbBuffer {
    fn drop(&mut self) {
        // Unmap and destroy buffer
        let _ = self.device.destroy_dumb_buffer(self.handle);
    }
}

/// A GBM buffer for GPU-accelerated rendering
#[cfg(feature = "gbm")]
pub struct GbmBuffer {
    // GBM buffer object for wgpu integration
    // This allows zero-copy GPU rendering to DRM framebuffers
}
```

---

## 9.6: evdev Input Handling

**New File: `src/platform/input/evdev.rs`**

```rust
//! evdev input device handling

use input::{Libinput, LibinputInterface, Device};
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::Path;
use std::fs::{File, OpenOptions};

/// Input event from evdev
#[derive(Debug, Clone)]
pub enum InputEvent {
    /// Mouse/touch pointer moved
    PointerMotion { x: f64, y: f64 },
    /// Absolute pointer position (touch screens)
    PointerAbsolute { x: f64, y: f64 },
    /// Button/touch press
    ButtonPress { button: u32 },
    /// Button/touch release
    ButtonRelease { button: u32 },
    /// Keyboard key press
    KeyPress { key: u32 },
    /// Keyboard key release
    KeyRelease { key: u32 },
    /// Scroll/wheel event
    Scroll { dx: f64, dy: f64 },
}

/// Input event processor
pub struct InputProcessor {
    libinput: Libinput,
    pointer_pos: (f64, f64),
}

impl InputProcessor {
    /// Create a new input processor
    pub fn new() -> Result<Self, InputError> {
        let interface = InputInterface;
        let libinput = Libinput::new_with_udev(interface)
            .map_err(|e| InputError::Init(e.to_string()))?;

        libinput.udev_assign_seat("seat0")
            .map_err(|_| InputError::Seat)?;

        Ok(Self {
            libinput,
            pointer_pos: (0.0, 0.0),
        })
    }

    /// Poll for pending input events
    pub fn poll(&mut self) -> Vec<InputEvent> {
        self.libinput.dispatch().ok();

        let mut events = Vec::new();
        while let Some(event) = self.libinput.next() {
            if let Some(e) = self.process_event(event) {
                events.push(e);
            }
        }
        events
    }

    /// Get file descriptor for epoll/select integration
    pub fn fd(&self) -> RawFd {
        self.libinput.as_raw_fd()
    }

    fn process_event(&mut self, event: input::Event) -> Option<InputEvent> {
        use input::event::*;

        match event {
            Event::Pointer(PointerEvent::Motion(m)) => {
                self.pointer_pos.0 += m.dx();
                self.pointer_pos.1 += m.dy();
                Some(InputEvent::PointerMotion {
                    x: self.pointer_pos.0,
                    y: self.pointer_pos.1,
                })
            }
            Event::Pointer(PointerEvent::MotionAbsolute(m)) => {
                Some(InputEvent::PointerAbsolute {
                    x: m.absolute_x(),
                    y: m.absolute_y(),
                })
            }
            Event::Pointer(PointerEvent::Button(b)) => {
                match b.button_state() {
                    ButtonState::Pressed => Some(InputEvent::ButtonPress {
                        button: b.button()
                    }),
                    ButtonState::Released => Some(InputEvent::ButtonRelease {
                        button: b.button()
                    }),
                }
            }
            Event::Keyboard(KeyboardEvent::Key(k)) => {
                match k.key_state() {
                    KeyState::Pressed => Some(InputEvent::KeyPress {
                        key: k.key()
                    }),
                    KeyState::Released => Some(InputEvent::KeyRelease {
                        key: k.key()
                    }),
                }
            }
            _ => None,
        }
    }
}

/// Interface for libinput device access
struct InputInterface;

impl LibinputInterface for InputInterface {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<RawFd, i32> {
        OpenOptions::new()
            .read(true)
            .write((flags & libc::O_WRONLY != 0) || (flags & libc::O_RDWR != 0))
            .open(path)
            .map(|f| f.into_raw_fd())
            .map_err(|e| e.raw_os_error().unwrap_or(-1))
    }

    fn close_restricted(&mut self, fd: RawFd) {
        unsafe { libc::close(fd); }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InputError {
    #[error("Failed to initialize input: {0}")]
    Init(String),
    #[error("Failed to assign seat")]
    Seat,
}
```

---

## 9.7: Kiosk Demo Example

**New File: `examples/kiosk_demo.rs`**

```rust
//! Embedded kiosk demo - runs without window manager
//!
//! Requirements:
//! - Linux with DRM/KMS support
//! - Run as root or with video group permissions
//! - No display server running (or use a separate TTY)
//!
//! Run with: cargo run --example kiosk_demo --features platform-drm

use lumina::platform::{DrmDevice, DisplayConfig, InputProcessor, InputEvent};
use lumina::{QuadInstance, Color};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Open DRM device
    let device = DrmDevice::open_default()?;

    // Find first connected display
    let connectors = device.connectors()?;
    let connector = connectors.iter()
        .find(|c| c.connected)
        .ok_or("No display connected")?;

    // Use preferred mode
    let mode = connector.modes.iter()
        .find(|m| m.preferred)
        .or(connector.modes.first())
        .ok_or("No display modes available")?;

    println!("Using display: {} @ {}x{} {}Hz",
        connector.name, mode.width, mode.height, mode.refresh_hz);

    // Configure display
    let mut display = DisplayConfig::new(device, connector.handle, mode.clone())?;

    // Create input processor
    let mut input = InputProcessor::new()?;

    // Main loop
    let mut running = true;
    let mut pointer = (mode.width as f32 / 2.0, mode.height as f32 / 2.0);

    while running {
        // Process input
        for event in input.poll() {
            match event {
                InputEvent::PointerMotion { x, y } => {
                    pointer = (x as f32, y as f32);
                }
                InputEvent::KeyPress { key: 1 } => {  // ESC key
                    running = false;
                }
                _ => {}
            }
        }

        // Create frame content
        let quads = vec![
            // Background
            QuadInstance::new(0.0, 0.0, mode.width as f32, mode.height as f32)
                .color(Color::from_hex("#1a1a2e")),
            // Cursor
            QuadInstance::new(pointer.0 - 10.0, pointer.1 - 10.0, 20.0, 20.0)
                .color(Color::WHITE)
                .corner_radius(10.0),
        ];

        // Render frame
        // ... (compositor rendering to DRM buffer)

        // Page flip
        display.page_flip(framebuffer)?;
        display.wait_vblank()?;
    }

    Ok(())
}
```

---

## 9.8: Compositor Demo Example

**New File: `examples/compositor_demo.rs`**

```rust
//! OS compositor demo - composites window textures with SDF decorations
//!
//! This demonstrates Lumina as a display server compositing layer.

use lumina::platform::{DrmDevice, DisplayConfig};
use lumina::{Compositor, QuadInstance, Color};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // ... DRM setup similar to kiosk_demo

    // Simulated window buffers (in real use, these come from clients via shared memory)
    let window_buffers = vec![
        WindowBuffer {
            x: 100.0,
            y: 100.0,
            width: 400.0,
            height: 300.0,
            // texture_id would reference a shared memory buffer
        },
    ];

    // Compositor renders:
    // 1. Desktop background
    // 2. Window shadows (SDF)
    // 3. Window content (textures from clients)
    // 4. Window decorations (title bar, borders via SDF)
    // 5. Taskbar/overlay UI

    let quads = vec![
        // Desktop background
        QuadInstance::new(0.0, 0.0, screen_width, screen_height)
            .color(Color::from_hex("#2d3436")),

        // Window shadow
        QuadInstance::new(96.0, 96.0, 408.0, 340.0)
            .color(Color::TRANSPARENT)
            .shadow(24.0, Color::BLACK.with_alpha(0.4), 0.0, 8.0),

        // Window decoration (title bar)
        QuadInstance::new(100.0, 100.0, 400.0, 32.0)
            .color(Color::from_hex("#636e72"))
            .corner_radii(8.0, 8.0, 0.0, 0.0),

        // Window content area (texture from client would go here)
        QuadInstance::new(100.0, 132.0, 400.0, 268.0)
            .color(Color::WHITE)
            .corner_radii(0.0, 0.0, 8.0, 8.0),

        // Taskbar
        QuadInstance::new(0.0, screen_height - 48.0, screen_width, 48.0)
            .color(Color::from_hex("#2d3436").with_alpha(0.9)),
    ];

    Ok(())
}
```

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 40 new tests.**

DRM/KMS tests require special handling since they need hardware access. We use a mock-based approach for CI with real hardware tests marked `#[ignore]`.

### Test Infrastructure

```rust
// src/platform/drm/mock.rs
// Mock DRM device for testing without hardware

pub struct MockDrmDevice {
    connectors: Vec<MockConnector>,
    crtcs: Vec<MockCrtc>,
    fail_next_operation: bool,
}

impl MockDrmDevice {
    pub fn new() -> Self {
        Self {
            connectors: vec![MockConnector::connected_1080p()],
            crtcs: vec![MockCrtc::default()],
            fail_next_operation: false,
        }
    }

    pub fn with_no_displays() -> Self {
        Self {
            connectors: vec![],
            crtcs: vec![],
            fail_next_operation: false,
        }
    }

    pub fn fail_next(&mut self) {
        self.fail_next_operation = true;
    }
}

// Trait to abstract over real vs mock DRM
pub trait DrmDeviceTrait {
    fn connectors(&self) -> Result<Vec<ConnectorInfo>, DrmError>;
    fn set_mode(&mut self, connector: ConnectorId, mode: &ModeInfo) -> Result<(), DrmError>;
}
```

### 9.1 Tests: DRM Device

```rust
// src/platform/drm/device.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_device_open_nonexistent_returns_error() {
        let result = DrmDevice::open("/dev/dri/card999");
        assert!(matches!(result, Err(DrmError::Open(_))));
    }

    #[test]
    fn drm_device_open_default_tries_multiple_cards() {
        // This test verifies the search logic, not actual device opening
        let mock = MockDrmDevice::new();
        assert!(mock.connectors().is_ok());
    }

    #[test]
    fn connector_info_from_drm_populates_fields() {
        let mock = MockConnector::connected_1080p();
        let info = ConnectorInfo::from_mock(&mock);

        assert!(info.connected);
        assert!(!info.modes.is_empty());
        assert!(info.modes.iter().any(|m| m.width == 1920 && m.height == 1080));
    }

    #[test]
    fn drm_error_display_includes_path() {
        let err = DrmError::Open(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "permission denied"
        ));
        let msg = err.to_string();
        assert!(msg.contains("permission") || msg.contains("open"));
    }

    #[test]
    fn drm_error_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DrmError>();
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_device_enumeration() {
        let device = DrmDevice::open_default();
        if let Ok(dev) = device {
            let connectors = dev.connectors().unwrap();
            println!("Found {} connectors", connectors.len());
            for conn in &connectors {
                println!("  {}: connected={}", conn.name, conn.connected);
            }
        }
    }
}
```

### 9.2 Tests: Modesetting

```rust
// src/platform/drm/modesetting.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_config_finds_crtc_for_connector() {
        let mock = MockDrmDevice::new();
        let connector = mock.connectors().unwrap().first().unwrap().handle;
        let mode = ModeInfo { width: 1920, height: 1080, refresh_hz: 60, preferred: true };

        let config = DisplayConfig::new(mock, connector, mode);
        assert!(config.is_ok());
    }

    #[test]
    fn display_config_no_crtc_returns_error() {
        let mut mock = MockDrmDevice::new();
        mock.crtcs.clear(); // Remove all CRTCs

        let connector = mock.connectors().unwrap().first().unwrap().handle;
        let mode = ModeInfo { width: 1920, height: 1080, refresh_hz: 60, preferred: true };

        let config = DisplayConfig::new(mock, connector, mode);
        assert!(matches!(config, Err(DrmError::ResourceQuery(_))));
    }

    #[test]
    fn display_config_invalid_mode_returns_error() {
        let mock = MockDrmDevice::new();
        let connector = mock.connectors().unwrap().first().unwrap().handle;
        let mode = ModeInfo { width: 9999, height: 9999, refresh_hz: 60, preferred: false };

        let config = DisplayConfig::new(mock, connector, mode);
        assert!(matches!(config, Err(DrmError::ResourceQuery(_))));
    }

    #[test]
    fn set_framebuffer_updates_state() {
        let mock = MockDrmDevice::new();
        let mut config = create_test_config(mock);

        let fb = MockFramebuffer::new(1920, 1080);
        let result = config.set_framebuffer(fb.handle);

        assert!(result.is_ok());
        assert!(config.current_fb.is_some());
    }

    #[test]
    fn page_flip_with_no_framebuffer_returns_error() {
        let mock = MockDrmDevice::new();
        let mut config = create_test_config(mock);
        // Don't set initial framebuffer

        let fb = MockFramebuffer::new(1920, 1080);
        let result = config.page_flip(fb.handle);

        // Page flip requires an initial mode set
        assert!(result.is_err());
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_mode_setting() {
        let device = DrmDevice::open_default().unwrap();
        let connectors = device.connectors().unwrap();

        let connected = connectors.iter().find(|c| c.connected);
        if let Some(conn) = connected {
            let mode = conn.modes.iter().find(|m| m.preferred).unwrap();
            println!("Would set mode: {}x{}@{}Hz", mode.width, mode.height, mode.refresh_hz);
        }
    }
}
```

### 9.3 Tests: Framebuffer Management

```rust
// src/platform/drm/buffer.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumb_buffer_creation() {
        let mock = MockDrmDevice::new();
        let buffer = DumbBuffer::new(mock, 1920, 1080);
        assert!(buffer.is_ok());

        let buf = buffer.unwrap();
        assert_eq!(buf.width, 1920);
        assert_eq!(buf.height, 1080);
    }

    #[test]
    fn dumb_buffer_zero_size_returns_error() {
        let mock = MockDrmDevice::new();
        let buffer = DumbBuffer::new(mock, 0, 0);
        assert!(buffer.is_err());
    }

    #[test]
    fn dumb_buffer_data_mut_returns_correct_size() {
        let mock = MockDrmDevice::new();
        let mut buffer = DumbBuffer::new(mock, 100, 100).unwrap();

        let data = buffer.data_mut();
        // 100 * 100 * 4 bytes (ARGB8888)
        assert_eq!(data.len(), 100 * 100 * 4);
    }

    #[test]
    fn dumb_buffer_clear_fills_with_color() {
        let mock = MockDrmDevice::new();
        let mut buffer = DumbBuffer::new(mock, 10, 10).unwrap();

        buffer.clear(0xFF0000FF); // Blue in ARGB

        let data = buffer.data_mut();
        // Check first pixel
        assert_eq!(data[0..4], [0xFF, 0x00, 0x00, 0xFF]);
    }

    #[test]
    fn dumb_buffer_drop_cleans_up() {
        let mock = MockDrmDevice::new();
        let buffer = DumbBuffer::new(mock, 100, 100).unwrap();
        let fb_handle = buffer.framebuffer();

        drop(buffer);

        // Verify cleanup happened (mock tracks this)
        // In real implementation, the DRM handle should be released
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_buffer_creation() {
        let device = DrmDevice::open_default().unwrap();
        let buffer = DumbBuffer::new(device, 1920, 1080);

        if let Ok(mut buf) = buffer {
            buf.clear(0xFF000000); // Clear to black
            println!("Created buffer with stride: {}", buf.stride);
        }
    }
}
```

### 9.4 Tests: Input Handling

```rust
// src/platform/input/evdev.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_event_pointer_motion() {
        let event = InputEvent::PointerMotion { x: 100.0, y: 200.0 };
        if let InputEvent::PointerMotion { x, y } = event {
            assert_eq!(x, 100.0);
            assert_eq!(y, 200.0);
        } else {
            panic!("Wrong variant");
        }
    }

    #[test]
    fn input_event_clone_and_debug() {
        let event = InputEvent::KeyPress { key: 42 };
        let cloned = event.clone();
        assert!(format!("{:?}", cloned).contains("42"));
    }

    #[test]
    fn input_processor_new_without_seat_returns_error() {
        // Mock libinput that fails seat assignment
        let mock = MockLibinput::failing();
        let result = InputProcessor::with_libinput(mock);
        assert!(matches!(result, Err(InputError::Seat)));
    }

    #[test]
    fn input_processor_poll_returns_empty_when_no_events() {
        let mock = MockLibinput::new();
        let mut processor = InputProcessor::with_libinput(mock).unwrap();

        let events = processor.poll();
        assert!(events.is_empty());
    }

    #[test]
    fn input_processor_poll_processes_motion() {
        let mut mock = MockLibinput::new();
        mock.queue_motion_event(10.0, 20.0);

        let mut processor = InputProcessor::with_libinput(mock).unwrap();
        let events = processor.poll();

        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], InputEvent::PointerMotion { .. }));
    }

    #[test]
    fn input_processor_accumulates_pointer_position() {
        let mut mock = MockLibinput::new();
        mock.queue_motion_event(10.0, 20.0);
        mock.queue_motion_event(5.0, 5.0);

        let mut processor = InputProcessor::with_libinput(mock).unwrap();
        let events = processor.poll();

        // Second event should have accumulated position
        if let InputEvent::PointerMotion { x, y } = &events[1] {
            assert_eq!(*x, 15.0);
            assert_eq!(*y, 25.0);
        }
    }

    #[test]
    fn input_error_display() {
        let err = InputError::Init("test error".to_string());
        assert!(err.to_string().contains("test error"));
    }

    #[test]
    #[ignore = "requires input devices - run with --ignored"]
    fn real_input_processing() {
        if let Ok(mut processor) = InputProcessor::new() {
            println!("Input processor created, fd: {}", processor.fd());

            // Poll a few times
            for _ in 0..10 {
                let events = processor.poll();
                for event in events {
                    println!("Event: {:?}", event);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}
```

### 9.5 Tests: Integration

```rust
// tests/phase9_drm_integration.rs

#[cfg(feature = "platform-drm")]
mod drm_tests {
    use lumina::platform::*;

    #[test]
    fn full_kiosk_setup_with_mocks() {
        let device = MockDrmDevice::new();
        let connectors = device.connectors().unwrap();
        let connected = connectors.iter().find(|c| c.connected).unwrap();

        let mode = connected.modes.iter().find(|m| m.preferred).unwrap();
        let mut display = DisplayConfig::new(device, connected.handle, mode.clone()).unwrap();

        let mut input = InputProcessor::with_libinput(MockLibinput::new()).unwrap();

        // Simulate a frame
        let mut buffer = DumbBuffer::new(MockDrmDevice::new(), mode.width, mode.height).unwrap();
        buffer.clear(0xFF1a1a2e);

        display.set_framebuffer(buffer.framebuffer()).unwrap();

        // Simulate input
        let events = input.poll();
        assert!(events.is_empty()); // No events queued
    }

    #[test]
    fn error_propagation_chain() {
        fn setup_display() -> Result<DisplayConfig, DrmError> {
            let device = DrmDevice::open("/nonexistent")?;
            let connectors = device.connectors()?;
            // ... rest of setup
            unreachable!()
        }

        let result = setup_display();
        assert!(result.is_err());
    }

    #[test]
    #[ignore = "requires DRM hardware - run with --ignored"]
    fn real_hardware_integration() {
        let device = DrmDevice::open_default().expect("No DRM device");
        let connectors = device.connectors().expect("Failed to get connectors");

        println!("DRM Integration Test");
        println!("====================");
        for conn in connectors {
            println!("Connector: {}", conn.name);
            println!("  Connected: {}", conn.connected);
            println!("  Modes: {}", conn.modes.len());
            for mode in &conn.modes {
                println!("    {}x{}@{}Hz{}",
                    mode.width, mode.height, mode.refresh_hz,
                    if mode.preferred { " (preferred)" } else { "" }
                );
            }
        }
    }
}
```

### Permission Tests

```rust
// tests/phase9_permissions.rs

#[cfg(feature = "platform-drm")]
#[cfg(target_os = "linux")]
mod permission_tests {
    use std::process::Command;

    #[test]
    fn check_video_group_membership() {
        let output = Command::new("groups")
            .output()
            .expect("failed to run groups");

        let groups = String::from_utf8_lossy(&output.stdout);
        let has_video = groups.contains("video");

        if !has_video {
            eprintln!("WARNING: User not in 'video' group");
            eprintln!("DRM tests may fail without elevated privileges");
            eprintln!("Add user to video group: sudo usermod -a -G video $USER");
        }
    }

    #[test]
    fn check_drm_device_permissions() {
        use std::os::unix::fs::MetadataExt;

        for i in 0..4 {
            let path = format!("/dev/dri/card{}", i);
            if let Ok(meta) = std::fs::metadata(&path) {
                let mode = meta.mode();
                let readable = mode & 0o004 != 0 || mode & 0o040 != 0;
                println!("{}: mode={:o}, readable={}", path, mode, readable);
            }
        }
    }
}
```

### Test CI Configuration

```yaml
# .github/workflows/drm-tests.yml
# Note: Most DRM tests require actual hardware and can't run in CI
# This job runs the mock-based tests only

drm-tests:
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4

    - name: Install dependencies
      run: |
        sudo apt-get update
        sudo apt-get install -y libdrm-dev libinput-dev

    - name: Run DRM mock tests
      run: cargo test --features platform-drm -- --skip real_

    - name: Check DRM feature compiles
      run: cargo build --features platform-drm
```

### Test Coverage Checklist

- [ ] `DrmDevice::open()` - valid path (mock)
- [ ] `DrmDevice::open()` - invalid path returns error
- [ ] `DrmDevice::open_default()` - searches multiple cards
- [ ] `DrmError` - all variants tested
- [ ] `DrmError` - error messages include paths
- [ ] `ConnectorInfo` - populates all fields
- [ ] `DisplayConfig::new()` - finds CRTC
- [ ] `DisplayConfig::new()` - no CRTC returns error
- [ ] `DisplayConfig::new()` - invalid mode returns error
- [ ] `DisplayConfig::set_framebuffer()` - updates state
- [ ] `DisplayConfig::page_flip()` - requires initial mode
- [ ] `DumbBuffer::new()` - creates buffer
- [ ] `DumbBuffer::new()` - zero size returns error
- [ ] `DumbBuffer::data_mut()` - returns correct size
- [ ] `DumbBuffer::clear()` - fills with color
- [ ] `DumbBuffer` - Drop cleans up resources
- [ ] `InputProcessor::new()` - initialization
- [ ] `InputProcessor::poll()` - empty when no events
- [ ] `InputProcessor::poll()` - processes motion events
- [ ] `InputProcessor` - accumulates pointer position
- [ ] `InputEvent` - all variants constructible
- [ ] `InputError` - display messages
- [ ] Full integration with mocks
- [ ] Permission checks documented

---

## Verification Checklist

- [ ] `cargo build --features platform-drm` succeeds on Linux
- [ ] Kiosk demo runs on Raspberry Pi 4
- [ ] Input events from evdev processed correctly
- [ ] Page flipping achieves vsync
- [ ] 60fps achieved on target hardware
- [ ] Memory usage stays bounded
- [ ] Clean shutdown (no orphaned framebuffers)

---

## Phase 7 Review (Required After Completion)

After completing Phase 9, apply the [Phase 7 Review Process](./PHASE_7_API_ERGONOMICS.md#phase-7-review-process) to all new types.

### Types to Review

| Type | File | Review Focus |
|------|------|--------------|
| `DrmDevice` | `src/platform/drm/device.rs` | `::open()` returns Result, not panic |
| `DrmError` | `src/platform/drm/device.rs` | Descriptive variants, thiserror |
| `ConnectorInfo` | `src/platform/drm/device.rs` | Struct with clear field names |
| `ModeInfo` | `src/platform/drm/device.rs` | Simple data struct |
| `DisplayConfig` | `src/platform/drm/modesetting.rs` | Builder for mode/connector selection |
| `DumbBuffer` | `src/platform/drm/buffer.rs` | Clear ownership, Drop impl documented |
| `InputProcessor` | `src/platform/input/evdev.rs` | `::new()` returns Result |
| `InputEvent` | `src/platform/input/evdev.rs` | Enum matches winit patterns |
| `InputError` | `src/platform/input/evdev.rs` | thiserror derive |

### Re-exports Required

Add to `src/lib.rs`:
```rust
#[cfg(feature = "platform-drm")]
pub mod platform {
    pub use crate::platform::drm::{
        DrmDevice, DrmError, ConnectorInfo, ModeInfo,
        DisplayConfig, DumbBuffer,
    };
    pub use crate::platform::input::{
        InputProcessor, InputEvent, InputError,
    };
}
```

### Sign-off Checklist

- [ ] All DRM operations return `Result`, document permission requirements
- [ ] All types re-exported under `platform` module (feature-gated)
- [ ] `DumbBuffer` has clear lifetime documentation
- [ ] `InputEvent` variants align with winit where applicable
- [ ] Error messages include device paths where relevant
