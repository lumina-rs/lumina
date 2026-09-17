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
//! ```bash
//! cargo run --example compositor_demo
//! ```
//!
//! For output on a bare DRM/KMS display, see `kiosk_demo`.

fn main() {
    use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
    use lumina::backend::RenderError;
    use lumina::{Color, Quad};
    use winit::event::{ElementState, MouseButton, WindowEvent};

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

    struct CompositorApp {
        windows: Vec<DemoWindow>,
        drag_state: Option<DragState>,
    }

    impl CompositorApp {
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
    }

    impl App for CompositorApp {
        fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
            // Mark the topmost window as active
            if let Some(last) = self.windows.last_mut() {
                last.active = true;
            }

            println!("Lumina Compositor Demo (Windowed)");
            println!("==================================");
            println!("Drag windows by their title bars!");
            println!("Click anywhere on a window to bring it to front.");
            println!("Close the window to exit.");
            Ok(())
        }

        fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
            match event {
                WindowEvent::CursorMoved { .. } => {
                    // Cursor position is latched by the runner; read it for drag handling.
                    if let Some(drag) = &self.drag_state {
                        let (x, y) = cx.renderer.cursor().read();
                        if let Some(win) = self.windows.get_mut(drag.window_idx) {
                            win.x = x - drag.offset_x;
                            win.y = y - drag.offset_y;
                        }
                    }
                }

                WindowEvent::MouseInput {
                    state,
                    button: MouseButton::Left,
                    ..
                } => match state {
                    ElementState::Pressed => {
                        let (x, y) = cx.renderer.cursor().read();

                        if let Some(idx) = self.title_bar_at(x, y) {
                            let win = &self.windows[idx];
                            self.drag_state = Some(DragState {
                                window_idx: idx,
                                offset_x: x - win.x,
                                offset_y: y - win.y,
                            });
                            self.bring_to_front(idx);
                            if let Some(drag) = &mut self.drag_state {
                                drag.window_idx = self.windows.len() - 1;
                            }
                        } else if let Some(idx) = self.window_at(x, y) {
                            self.bring_to_front(idx);
                        }
                    }
                    ElementState::Released => {
                        self.drag_state = None;
                    }
                },

                _ => {}
            }
        }

        fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
            let quads = self.create_scene(frame.width, frame.height);

            let clear_color = wgpu::Color {
                r: 0.176,
                g: 0.204,
                b: 0.212,
                a: 1.0,
            };

            frame
                .renderer
                .frame(clear_color, 0.0)?
                .quads(&quads)
                .present()?;
            Ok(())
        }
    }

    AppLoop::new("Lumina Compositor Demo - Drag windows by their title bars!")
        .size(1280, 800)
        .run(CompositorApp::new())
        .expect("event loop failed");
}
