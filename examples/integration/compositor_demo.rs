//! Compositor rendering demo - demonstrates window decoration rendering.
//!
//! This example shows how Lumina could be used as the rendering layer
//! for a Wayland compositor or window manager. It demonstrates:
//!
//! - Window shadows using SDF
//! - Title bar decorations
//! - Backdrop blur effects for panels
//! - Window stacking and compositing
//!
//! Note: This is a rendering demo only. It does not implement actual
//! Wayland protocol handling - that would require additional crates
//! like `wayland-server`.
//!
//! # Running
//!
//! On Linux with DRM/KMS:
//! ```bash
//! cargo run --example compositor_demo --features platform-drm
//! ```
//!
//! Or in a window (for development):
//! ```bash
//! cargo run --example compositor_demo
//! ```

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use lumina::platform::input::keys::KEY_ESC;
    use lumina::platform::{DisplayConfig, DrmDevice, DumbBuffer, InputEvent, InputProcessor};

    println!("Lumina Compositor Demo (DRM/KMS)");
    println!("================================\n");

    // Setup DRM
    let device = DrmDevice::open_default()?;
    let connectors = device.connectors()?;
    let conn = connectors
        .iter()
        .find(|c| c.connected && !c.modes.is_empty())
        .ok_or("No display connected")?;
    let mode = conn
        .modes
        .iter()
        .find(|m| m.preferred)
        .or(conn.modes.first())
        .ok_or("No modes")?;

    println!(
        "Display: {} at {}x{}@{}Hz",
        conn.name, mode.width, mode.height, mode.refresh_hz
    );

    let mut display = DisplayConfig::new(&device, conn.handle, mode.clone())?;
    let mut buffer = DumbBuffer::new(&device, mode.width, mode.height)?;

    let mut input = InputProcessor::with_screen_size(mode.width, mode.height).ok();

    // Simulated windows
    let windows = vec![
        SimulatedWindow {
            title: "Terminal",
            x: 100,
            y: 80,
            width: 600,
            height: 400,
            content_color: 0xFF1e1e1e, // Dark terminal
            active: false,
        },
        SimulatedWindow {
            title: "File Manager",
            x: 300,
            y: 200,
            width: 700,
            height: 500,
            content_color: 0xFFfafafa, // Light app
            active: true,
        },
        SimulatedWindow {
            title: "Settings",
            x: 500,
            y: 150,
            width: 500,
            height: 400,
            content_color: 0xFFf5f5f5,
            active: false,
        },
    ];

    let w = mode.width;
    let h = mode.height;
    let mut running = true;

    while running {
        // Process input
        if let Some(ref mut proc) = input {
            for event in proc.poll() {
                if matches!(event, InputEvent::KeyPress { key, .. } if key == KEY_ESC) {
                    running = false;
                }
            }
        }

        // Clear to desktop background
        buffer.clear(0xFF2d3436); // Dark gray desktop

        // Draw desktop pattern (simple grid)
        for y in (0..h).step_by(50) {
            for x in (0..w).step_by(50) {
                buffer.set_pixel(x, y, 0xFF3d4446);
            }
        }

        // Draw windows (back to front)
        for window in &windows {
            draw_window(&mut buffer, window, w, h);
        }

        // Draw taskbar
        draw_taskbar(&mut buffer, w, h, &windows);

        // Present
        if display.is_mode_set() {
            display.page_flip(buffer.framebuffer())?;
        } else {
            display.set_framebuffer(buffer.framebuffer())?;
        }

        std::thread::sleep(std::time::Duration::from_millis(16));
    }

    Ok(())
}

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
struct SimulatedWindow {
    title: &'static str,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    content_color: u32,
    active: bool,
}

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
fn draw_window(
    buffer: &mut lumina::platform::DumbBuffer,
    window: &SimulatedWindow,
    _screen_w: u32,
    _screen_h: u32,
) {
    let title_height = 32;
    let shadow_size = 8;
    let border_radius = 8;

    // Draw shadow (simplified - just darker rectangles)
    for i in 0..shadow_size {
        let alpha = 30 - (i * 3);
        let shadow_color = 0x00000000 | ((alpha as u32) << 24);
        // We can't do proper alpha blending in dumb buffer mode,
        // so we'll use a gradient of grays
        let gray = 40 - (i * 5);
        let shadow_color = 0xFF000000 | (gray << 16) | (gray << 8) | gray;

        buffer.fill_rect(
            window.x + i,
            window.y + i + 4, // Shadow offset
            window.width + shadow_size - i * 2,
            window.height + title_height + shadow_size - i * 2,
            shadow_color,
        );
    }

    // Draw title bar
    let title_color = if window.active {
        0xFF5c6bc0
    } else {
        0xFF636e72
    };
    buffer.fill_rect(window.x, window.y, window.width, title_height, title_color);

    // Draw window buttons (close, minimize, maximize)
    let button_y = window.y + 8;
    let button_size = 16;

    // Close button (red)
    buffer.fill_rect(
        window.x + window.width - 28,
        button_y,
        button_size,
        button_size,
        0xFFe74c3c,
    );
    // Maximize button (yellow/orange)
    buffer.fill_rect(
        window.x + window.width - 52,
        button_y,
        button_size,
        button_size,
        0xFFf39c12,
    );
    // Minimize button (green)
    buffer.fill_rect(
        window.x + window.width - 76,
        button_y,
        button_size,
        button_size,
        0xFF27ae60,
    );

    // Draw content area
    buffer.fill_rect(
        window.x,
        window.y + title_height,
        window.width,
        window.height,
        window.content_color,
    );

    // Draw border
    let border_color = if window.active {
        0xFF7986cb
    } else {
        0xFF4a5568
    };
    // Top
    buffer.fill_rect(window.x, window.y, window.width, 1, border_color);
    // Bottom
    buffer.fill_rect(
        window.x,
        window.y + title_height + window.height - 1,
        window.width,
        1,
        border_color,
    );
    // Left
    for y in window.y..(window.y + title_height + window.height) {
        buffer.set_pixel(window.x, y, border_color);
    }
    // Right
    for y in window.y..(window.y + title_height + window.height) {
        buffer.set_pixel(window.x + window.width - 1, y, border_color);
    }
}

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
fn draw_taskbar(
    buffer: &mut lumina::platform::DumbBuffer,
    screen_w: u32,
    screen_h: u32,
    windows: &[SimulatedWindow],
) {
    let taskbar_height = 48;
    let taskbar_y = screen_h - taskbar_height;

    // Taskbar background (semi-transparent effect via solid color)
    buffer.fill_rect(0, taskbar_y, screen_w, taskbar_height, 0xE0202020);

    // Draw window buttons in taskbar
    let button_width = 150;
    let button_height = 36;
    let button_y = taskbar_y + 6;
    let mut button_x = 60; // Start after launcher

    for window in windows {
        let button_color = if window.active {
            0xFF5c6bc0
        } else {
            0xFF404040
        };
        buffer.fill_rect(
            button_x,
            button_y,
            button_width,
            button_height,
            button_color,
        );
        button_x += button_width + 8;
    }

    // Application launcher button
    buffer.fill_rect(8, button_y, 44, button_height, 0xFF4a9eff);

    // Clock area (right side)
    buffer.fill_rect(screen_w - 100, button_y, 92, button_height, 0xFF303030);
}

// Windowed version for development - uses high-level Renderer API
#[cfg(not(all(target_os = "linux", feature = "platform-drm")))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use lumina::backend::RenderError;
    use lumina::{Color, Quad, Renderer};
    use std::sync::Arc;
    use winit::application::ApplicationHandler;
    use winit::event::{ElementState, MouseButton, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::window::{Window, WindowAttributes, WindowId};

    const TITLE_BAR_HEIGHT: f32 = 32.0;

    /// A draggable window in the compositor
    #[derive(Clone)]
    struct DemoWindow {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        title_color: [f32; 4],
        content_color: [f32; 4],
        active: bool,
    }

    impl DemoWindow {
        fn new(
            x: f32,
            y: f32,
            width: f32,
            height: f32,
            title_color: [f32; 4],
            content_color: [f32; 4],
        ) -> Self {
            Self {
                x,
                y,
                width,
                height,
                title_color,
                content_color,
                active: false,
            }
        }

        fn hit_test_title_bar(&self, px: f32, py: f32) -> bool {
            px >= self.x
                && px <= self.x + self.width
                && py >= self.y
                && py <= self.y + TITLE_BAR_HEIGHT
        }

        fn hit_test(&self, px: f32, py: f32) -> bool {
            px >= self.x
                && px <= self.x + self.width
                && py >= self.y
                && py <= self.y + TITLE_BAR_HEIGHT + self.height
        }
    }

    struct DragState {
        window_idx: usize,
        offset_x: f32,
        offset_y: f32,
    }

    struct App {
        window: Option<Arc<Window>>,
        renderer: Option<Renderer<'static>>,
        windows: Vec<DemoWindow>,
        drag_state: Option<DragState>,
    }

    impl App {
        fn new() -> Self {
            let windows = vec![
                DemoWindow::new(
                    100.0,
                    100.0,
                    600.0,
                    400.0,
                    [0.36, 0.42, 0.75, 1.0], // indigo
                    [0.98, 0.98, 0.98, 1.0], // light
                ),
                DemoWindow::new(
                    300.0,
                    200.0,
                    500.0,
                    300.0,
                    [0.39, 0.43, 0.45, 1.0], // gray
                    [0.12, 0.12, 0.12, 1.0], // dark
                ),
                DemoWindow::new(
                    500.0,
                    150.0,
                    450.0,
                    350.0,
                    [0.90, 0.30, 0.30, 1.0], // red
                    [0.95, 0.95, 0.92, 1.0], // cream
                ),
            ];

            Self {
                window: None,
                renderer: None,
                windows,
                drag_state: None,
            }
        }

        fn window_at(&self, x: f32, y: f32) -> Option<usize> {
            for (i, win) in self.windows.iter().enumerate().rev() {
                if win.hit_test(x, y) {
                    return Some(i);
                }
            }
            None
        }

        fn title_bar_at(&self, x: f32, y: f32) -> Option<usize> {
            for (i, win) in self.windows.iter().enumerate().rev() {
                if win.hit_test_title_bar(x, y) {
                    return Some(i);
                }
            }
            None
        }

        fn bring_to_front(&mut self, idx: usize) {
            if idx < self.windows.len() - 1 {
                let win = self.windows.remove(idx);
                self.windows.push(win);
            }
            let last_idx = self.windows.len() - 1;
            for (i, w) in self.windows.iter_mut().enumerate() {
                w.active = i == last_idx;
            }
        }

        fn create_scene(&self, screen_w: f32, screen_h: f32) -> Vec<Quad> {
            let mut quads = Vec::new();

            // Desktop background
            quads.push(
                Quad::new()
                    .at(0.0, 0.0)
                    .size(screen_w, screen_h)
                    .color(Color::srgba(0.176, 0.204, 0.212, 1.0)),
            );

            // Draw windows
            for win in &self.windows {
                let total_height = win.height + TITLE_BAR_HEIGHT;

                // Window shadow
                let shadow_alpha = if win.active { 0.5 } else { 0.3 };
                let shadow_softness = if win.active { 20.0 } else { 12.0 };
                quads.push(
                    Quad::new()
                        .at(win.x - 4.0, win.y - 4.0)
                        .size(win.width + 8.0, total_height + 8.0)
                        .color(Color::TRANSPARENT)
                        .corner_radius(8.0)
                        .shadow(
                            shadow_softness,
                            Color::srgba(0.0, 0.0, 0.0, shadow_alpha),
                            [0.0, 8.0],
                        ),
                );

                // Title bar
                let title_color = if win.active {
                    Color::from_linear_array(win.title_color)
                } else {
                    let gray = (win.title_color[0] + win.title_color[1] + win.title_color[2]) / 3.0;
                    let blend = 0.5;
                    Color::srgba(
                        win.title_color[0] * blend + gray * (1.0 - blend),
                        win.title_color[1] * blend + gray * (1.0 - blend),
                        win.title_color[2] * blend + gray * (1.0 - blend),
                        win.title_color[3],
                    )
                };

                quads.push(
                    Quad::new()
                        .at(win.x, win.y)
                        .size(win.width, TITLE_BAR_HEIGHT)
                        .color(title_color)
                        .corner_radii([8.0, 8.0, 0.0, 0.0]),
                );

                // Window buttons
                let button_y = win.y + 8.0;
                let button_size = 16.0;

                quads.push(
                    Quad::new()
                        .at(win.x + win.width - 28.0, button_y)
                        .size(button_size, button_size)
                        .color(Color::srgba(0.91, 0.30, 0.24, 1.0))
                        .corner_radius(8.0),
                );
                quads.push(
                    Quad::new()
                        .at(win.x + win.width - 52.0, button_y)
                        .size(button_size, button_size)
                        .color(Color::srgba(0.95, 0.61, 0.07, 1.0))
                        .corner_radius(8.0),
                );
                quads.push(
                    Quad::new()
                        .at(win.x + win.width - 76.0, button_y)
                        .size(button_size, button_size)
                        .color(Color::srgba(0.15, 0.68, 0.38, 1.0))
                        .corner_radius(8.0),
                );

                // Content area
                quads.push(
                    Quad::new()
                        .at(win.x, win.y + TITLE_BAR_HEIGHT)
                        .size(win.width, win.height)
                        .color(Color::from_linear_array(win.content_color))
                        .corner_radii([0.0, 0.0, 8.0, 8.0]),
                );
            }

            // Taskbar
            quads.push(
                Quad::new()
                    .at(0.0, screen_h - 48.0)
                    .size(screen_w, 48.0)
                    .color(Color::srgba(0.125, 0.125, 0.125, 0.95)),
            );

            // Launcher button
            quads.push(
                Quad::new()
                    .at(8.0, screen_h - 42.0)
                    .size(44.0, 36.0)
                    .color(Color::srgba(0.29, 0.62, 1.0, 1.0))
                    .corner_radius(4.0),
            );

            // Taskbar window buttons
            let mut button_x = 60.0;
            for win in &self.windows {
                let button_color = if win.active {
                    Color::from_linear_array(win.title_color)
                } else {
                    Color::srgba(0.25, 0.25, 0.25, 1.0)
                };
                quads.push(
                    Quad::new()
                        .at(button_x, screen_h - 42.0)
                        .size(100.0, 36.0)
                        .color(button_color)
                        .corner_radius(4.0),
                );
                button_x += 108.0;
            }

            quads
        }

        fn render(&mut self) -> Result<(), RenderError> {
            let (width, height) = match &self.renderer {
                Some(r) => r.size(),
                None => return Ok(()),
            };

            let quads = self.create_scene(width, height);

            let clear_color = wgpu::Color {
                r: 0.176,
                g: 0.204,
                b: 0.212,
                a: 1.0,
            };

            self.renderer
                .as_mut()
                .unwrap()
                .frame(clear_color, 0.0)?
                .quads(&quads)
                .present()?;
            Ok(())
        }
    }

    impl ApplicationHandler for App {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_some() {
                return;
            }

            let window_attrs = WindowAttributes::default()
                .with_title("Lumina Compositor Demo - Drag windows by their title bars!")
                .with_inner_size(winit::dpi::LogicalSize::new(1280, 800));

            let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
            let size = window.inner_size();

            let renderer = pollster::block_on(Renderer::from_arc_window(
                window.clone(),
                size.width,
                size.height,
                event_loop,
            ))
            .expect("Failed to create renderer");

            self.window = Some(window);
            self.renderer = Some(renderer);

            // Mark the topmost window as active
            if let Some(last) = self.windows.last_mut() {
                last.active = true;
            }

            println!("Lumina Compositor Demo (Windowed)");
            println!("==================================");
            println!("Drag windows by their title bars!");
            println!("Click anywhere on a window to bring it to front.");
            println!("Close the window to exit.");
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            _id: WindowId,
            event: WindowEvent,
        ) {
            // Let renderer handle resize, scale factor, and cursor updates
            if let Some(renderer) = &mut self.renderer {
                renderer.handle_window_event(&event);
            }

            match event {
                WindowEvent::CloseRequested => event_loop.exit(),

                WindowEvent::CursorMoved { .. } => {
                    // Cursor position is updated by handle_window_event
                    // Read it for drag handling
                    if let Some(ref drag) = self.drag_state {
                        if let Some(renderer) = &self.renderer {
                            let (x, y) = renderer.cursor().read();
                            if let Some(win) = self.windows.get_mut(drag.window_idx) {
                                win.x = x - drag.offset_x;
                                win.y = y - drag.offset_y;
                            }
                        }
                        if let Some(window) = &self.window {
                            window.request_redraw();
                        }
                    }
                }

                WindowEvent::MouseInput { state, button, .. } => {
                    if button == MouseButton::Left {
                        match state {
                            ElementState::Pressed => {
                                let (x, y) = self
                                    .renderer
                                    .as_ref()
                                    .map(|r| r.cursor().read())
                                    .unwrap_or((0.0, 0.0));

                                if let Some(idx) = self.title_bar_at(x, y) {
                                    let win = &self.windows[idx];
                                    self.drag_state = Some(DragState {
                                        window_idx: idx,
                                        offset_x: x - win.x,
                                        offset_y: y - win.y,
                                    });
                                    self.bring_to_front(idx);
                                    if let Some(ref mut drag) = self.drag_state {
                                        drag.window_idx = self.windows.len() - 1;
                                    }
                                } else if let Some(idx) = self.window_at(x, y) {
                                    self.bring_to_front(idx);
                                }

                                if let Some(window) = &self.window {
                                    window.request_redraw();
                                }
                            }
                            ElementState::Released => {
                                self.drag_state = None;
                            }
                        }
                    }
                }

                WindowEvent::RedrawRequested => {
                    if let Err(e) = self.render() {
                        eprintln!("Render error: {e}");
                    }
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }

                _ => {}
            }
        }
    }

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app)?;

    Ok(())
}
