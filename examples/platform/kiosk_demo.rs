//! Embedded kiosk demo - runs without a window manager.
//!
//! This example demonstrates how to use Lumina in DRM/KMS mode for
//! embedded kiosk applications, digital signage, or industrial HMIs.
//!
//! # Requirements
//!
//! - Linux with DRM/KMS support
//! - User must be in the `video` and `input` groups
//! - No display server running (or use a separate TTY)
//!
//! # Permissions
//!
//! ```bash
//! sudo usermod -a -G video,input $USER
//! # Log out and back in for group changes to take effect
//! ```
//!
//! # Running
//!
//! ```bash
//! # Build with platform-drm feature
//! cargo build --example kiosk_demo --features platform-drm
//!
//! # Run from a virtual console (Ctrl+Alt+F3)
//! cargo run --example kiosk_demo --features platform-drm
//! ```
//!
//! Press ESC to exit.

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use lumina::platform::input::keys::KEY_ESC;
    use lumina::platform::{DisplayConfig, DrmDevice, DumbBuffer, InputEvent, InputProcessor};

    println!("Lumina Kiosk Demo");
    println!("=================\n");

    // Open DRM device
    println!("Opening DRM device...");
    let device = DrmDevice::open_default()?;
    println!("  Device: {}", device.path());
    println!("  Dumb buffers: {}", device.supports_dumb_buffers());
    println!("  PRIME: {}", device.supports_prime());

    // Find connected displays
    println!("\nEnumerating displays...");
    let connectors = device.connectors()?;

    for conn in &connectors {
        println!("  {}: {:?}", conn.name, conn.connector_type);
        println!("    Connected: {}", conn.connected);
        println!("    Physical size: {:?} mm", conn.physical_size_mm);
        for mode in &conn.modes {
            let pref = if mode.preferred { " (preferred)" } else { "" };
            println!(
                "    Mode: {}x{}@{}Hz{}",
                mode.width, mode.height, mode.refresh_hz, pref
            );
        }
    }

    // Find first connected display with modes
    let conn = connectors
        .iter()
        .find(|c| c.connected && !c.modes.is_empty())
        .ok_or("No display connected")?;

    // Use preferred mode or first available
    let mode = conn
        .modes
        .iter()
        .find(|m| m.preferred)
        .or(conn.modes.first())
        .ok_or("No display modes available")?;

    println!(
        "\nUsing: {} at {}x{}@{}Hz",
        conn.name, mode.width, mode.height, mode.refresh_hz
    );

    // Configure display
    println!("Configuring display output...");
    let mut display = DisplayConfig::new(&device, conn.handle, mode.clone())?;

    // Create double-buffered framebuffers
    println!("Creating framebuffers...");
    let mut buffer_a = DumbBuffer::new(&device, mode.width, mode.height)?;
    let mut buffer_b = DumbBuffer::new(&device, mode.width, mode.height)?;
    let mut use_buffer_a = true;

    // Initialize input
    println!("Initializing input devices...");
    let mut input = match InputProcessor::with_screen_size(mode.width, mode.height) {
        Ok(i) => {
            println!("  Found {} input devices", i.device_count());
            Some(i)
        }
        Err(e) => {
            println!("  Warning: Could not initialize input: {}", e);
            println!("  Running in display-only mode");
            None
        }
    };

    // Set initial framebuffer
    buffer_a.clear(0xFF1a1a2e); // Dark blue background
    display.set_framebuffer(buffer_a.framebuffer())?;

    println!("\nRunning! Press ESC to exit.\n");

    // Animation state
    let mut frame = 0u64;
    let mut pointer = (mode.width as f32 / 2.0, mode.height as f32 / 2.0);
    let mut running = true;

    // Main loop
    while running {
        // Process input
        if let Some(ref mut processor) = input {
            for event in processor.poll() {
                match event {
                    InputEvent::KeyPress { key, .. } if key == KEY_ESC => {
                        println!("ESC pressed, exiting...");
                        running = false;
                    }
                    InputEvent::PointerMotion { x, y, .. } => {
                        pointer = (x as f32, y as f32);
                    }
                    InputEvent::Touch { x, y, .. } => {
                        pointer = (
                            (x * mode.width as f64) as f32,
                            (y * mode.height as f64) as f32,
                        );
                    }
                    _ => {}
                }
            }
        }

        // Get the back buffer
        let buffer = if use_buffer_a {
            &mut buffer_a
        } else {
            &mut buffer_b
        };

        // Clear to background color
        buffer.clear(0xFF1a1a2e);

        // Draw animated content
        let w = mode.width;
        let h = mode.height;

        // Animated rectangle (bouncing)
        let time = frame as f32 * 0.02;
        let rect_x = ((time.sin() * 0.5 + 0.5) * (w as f32 - 200.0)) as u32;
        let rect_y = ((time.cos() * 0.5 + 0.5) * (h as f32 - 150.0)) as u32;
        buffer.fill_rect(rect_x, rect_y, 200, 150, 0xFF4a9eff); // Blue rectangle

        // Secondary animated rectangle
        let rect2_x = (((time * 1.3).cos() * 0.5 + 0.5) * (w as f32 - 150.0)) as u32;
        let rect2_y = (((time * 1.7).sin() * 0.5 + 0.5) * (h as f32 - 100.0)) as u32;
        buffer.fill_rect(rect2_x, rect2_y, 150, 100, 0xFFff6b6b); // Red rectangle

        // Draw cursor/pointer
        let cursor_x = pointer.0 as u32;
        let cursor_y = pointer.1 as u32;
        if cursor_x >= 10 && cursor_y >= 10 && cursor_x < w - 10 && cursor_y < h - 10 {
            buffer.fill_rect(cursor_x - 10, cursor_y - 10, 20, 20, 0xFFffffff);
        }

        // Present the frame
        if display.is_mode_set() {
            display.page_flip(buffer.framebuffer())?;
        } else {
            display.set_framebuffer(buffer.framebuffer())?;
        }

        // Swap buffers
        use_buffer_a = !use_buffer_a;
        frame += 1;

        // Simple frame pacing (vsync via page flip, but add a small sleep for CPU)
        std::thread::sleep(std::time::Duration::from_micros(1000));
    }

    println!("Kiosk demo finished.");
    Ok(())
}

#[cfg(not(all(target_os = "linux", feature = "platform-drm")))]
fn main() {
    eprintln!("This example requires Linux with the platform-drm feature enabled.");
    eprintln!();
    eprintln!("Build with:");
    eprintln!("  cargo build --example kiosk_demo --features platform-drm");
    eprintln!();
    eprintln!("Run from a virtual console (Ctrl+Alt+F3) on Linux.");
    std::process::exit(1);
}
