//! Compositor rendering demo - demonstrates window decoration rendering.
//!
//! This example shows how Lumina could be used as the rendering layer
//! for a Wayland compositor or window manager. It demonstrates:
//!
//! - Window shadows using SDF
//! - Title bar decorations and traffic-light controls (close, minimize, maximize)
//! - Taskbar with window focus/restore and launcher button
//! - Window stacking and compositing
//!
//! Controls:
//! - Drag title bars to move windows
//! - Click traffic-light buttons: green (maximize), yellow (minimize), red (close)
//! - Click taskbar buttons to focus/restore windows, or launcher button to restore all
//! - Q/Escape to quit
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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

fn main() {
    use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
    use lumina::backend::RenderError;
    use lumina::{Color, Quad};
    use winit::event::{ElementState, MouseButton, WindowEvent};
    use winit::keyboard::{KeyCode, PhysicalKey};

    const TITLE_BAR_HEIGHT: f32 = 32.0;
    const TASKBAR_HEIGHT: f32 = 48.0;
    const BUTTON_SIZE: f32 = 16.0;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TitleButton {
        Close,
        Minimize,
        Maximize,
    }

    /// A draggable window in the compositor
    #[derive(Clone)]
    struct DemoWindow {
        id: usize,
        title: &'static str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        title_color: [f32; 4],
        content_color: [f32; 4],
        active: bool,
        minimized: bool,
        closed: bool,
        restore_rect: Option<(f32, f32, f32, f32)>,
    }

    impl DemoWindow {
        fn new(
            id: usize,
            title: &'static str,
            (x, y): (f32, f32),
            (width, height): (f32, f32),
            title_color: [f32; 4],
            content_color: [f32; 4],
        ) -> Self {
            Self {
                id,
                title,
                x,
                y,
                width,
                height,
                title_color,
                content_color,
                active: false,
                minimized: false,
                closed: false,
                restore_rect: None,
            }
        }

        fn is_visible(&self) -> bool {
            !self.minimized && !self.closed
        }

        fn hit_test_button(&self, px: f32, py: f32) -> Option<TitleButton> {
            if !self.is_visible() {
                return None;
            }
            let button_y = self.y + 8.0;
            if py < button_y || py > button_y + BUTTON_SIZE {
                return None;
            }
            let close_x = self.x + self.width - 28.0;
            let min_x = self.x + self.width - 52.0;
            let max_x = self.x + self.width - 76.0;
            if px >= close_x && px <= close_x + BUTTON_SIZE {
                Some(TitleButton::Close)
            } else if px >= min_x && px <= min_x + BUTTON_SIZE {
                Some(TitleButton::Minimize)
            } else if px >= max_x && px <= max_x + BUTTON_SIZE {
                Some(TitleButton::Maximize)
            } else {
                None
            }
        }

        fn hit_test_title_bar(&self, px: f32, py: f32) -> bool {
            self.is_visible()
                && px >= self.x
                && px <= self.x + self.width
                && py >= self.y
                && py <= self.y + TITLE_BAR_HEIGHT
        }

        fn hit_test(&self, px: f32, py: f32) -> bool {
            self.is_visible()
                && px >= self.x
                && px <= self.x + self.width
                && py >= self.y
                && py <= self.y + TITLE_BAR_HEIGHT + self.height
        }

        fn toggle_maximize(&mut self, screen_w: f32, screen_h: f32) {
            if let Some((rx, ry, rw, rh)) = self.restore_rect.take() {
                self.x = rx;
                self.y = ry;
                self.width = rw;
                self.height = rh;
            } else {
                self.restore_rect = Some((self.x, self.y, self.width, self.height));
                self.x = 0.0;
                self.y = 0.0;
                self.width = screen_w;
                self.height = (screen_h - TASKBAR_HEIGHT - TITLE_BAR_HEIGHT).max(100.0);
            }
        }
    }

    fn srgba_array(c: [f32; 4]) -> Color {
        Color::srgba(c[0], c[1], c[2], c[3])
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
                    0,
                    "Editor",
                    (100.0, 100.0),
                    (600.0, 400.0),
                    [0.36, 0.42, 0.75, 1.0], // indigo
                    [0.98, 0.98, 0.98, 1.0], // light
                ),
                DemoWindow::new(
                    1,
                    "Terminal",
                    (300.0, 200.0),
                    (500.0, 300.0),
                    [0.39, 0.43, 0.45, 1.0], // gray
                    [0.12, 0.12, 0.12, 1.0], // dark
                ),
                DemoWindow::new(
                    2,
                    "Notes",
                    (500.0, 150.0),
                    (450.0, 350.0),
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

        fn update_active_topmost(&mut self) {
            let top_visible = self.windows.iter().rposition(DemoWindow::is_visible);
            for (i, w) in self.windows.iter_mut().enumerate() {
                w.active = Some(i) == top_visible;
            }
        }

        fn bring_to_front(&mut self, idx: usize) {
            if idx < self.windows.len() - 1 {
                let win = self.windows.remove(idx);
                self.windows.push(win);
            }
            self.update_active_topmost();
        }

        /// Returns window indices sorted by stable `id` for taskbar layout.
        fn taskbar_order(&self) -> Vec<usize> {
            let mut order: Vec<usize> = (0..self.windows.len()).collect();
            order.sort_by_key(|&i| self.windows[i].id);
            order
        }

        fn handle_taskbar_click(&mut self, x: f32, y: f32, screen_h: f32) -> bool {
            if y < screen_h - TASKBAR_HEIGHT {
                return false;
            }

            // Launcher button: restore all minimized/closed windows, or cycle focus
            if (8.0..=52.0).contains(&x) && (screen_h - 42.0..=screen_h - 6.0).contains(&y) {
                let mut restored_any = false;
                for w in &mut self.windows {
                    if w.minimized || w.closed {
                        w.minimized = false;
                        w.closed = false;
                        restored_any = true;
                    }
                }
                if restored_any {
                    self.update_active_topmost();
                    println!("Restored all windows");
                } else if self.windows.len() > 1 {
                    self.bring_to_front(0);
                }
                return true;
            }

            // Window buttons in stable id order
            let mut button_x = 60.0;
            for idx in self.taskbar_order() {
                if x >= button_x
                    && x <= button_x + 112.0
                    && (screen_h - 42.0..=screen_h - 6.0).contains(&y)
                {
                    let win = &mut self.windows[idx];
                    if win.closed {
                        win.closed = false;
                        win.minimized = false;
                        println!("Reopened {}", win.title);
                        self.bring_to_front(idx);
                    } else if win.minimized {
                        win.minimized = false;
                        println!("Restored {}", win.title);
                        self.bring_to_front(idx);
                    } else if win.active {
                        win.minimized = true;
                        println!("Minimized {}", win.title);
                        self.update_active_topmost();
                    } else {
                        self.bring_to_front(idx);
                    }
                    return true;
                }
                button_x += 120.0;
            }

            true
        }

        fn create_scene(&self, screen_w: f32, screen_h: f32) -> Vec<Quad> {
            let mut quads = Vec::new();

            // Desktop background
            quads.push(
                Quad::new()
                    .at(0.0, 0.0)
                    .z(0.0)
                    .size(screen_w, screen_h)
                    .color(Color::srgba(0.176, 0.204, 0.212, 1.0)),
            );

            // Draw visible windows back-to-front with distinct z layers so
            // upper windows cleanly cover lower windows' title text.
            for (order, win) in self.windows.iter().filter(|w| w.is_visible()).enumerate() {
                let base_z = (order + 1) as f32 * 10.0;
                let total_height = win.height + TITLE_BAR_HEIGHT;
                let corner = if win.restore_rect.is_some() { 0.0 } else { 8.0 };

                // Window shadow
                let shadow_alpha = if win.active { 0.5 } else { 0.3 };
                let shadow_softness = if win.active { 20.0 } else { 12.0 };
                quads.push(
                    Quad::new()
                        .at(win.x - 4.0, win.y - 4.0)
                        .z(base_z)
                        .size(win.width + 8.0, total_height + 8.0)
                        .color(Color::TRANSPARENT)
                        .corner_radius(corner)
                        .shadow(
                            shadow_softness,
                            Color::srgba(0.0, 0.0, 0.0, shadow_alpha),
                            [0.0, 8.0],
                        ),
                );

                // Title bar (consistent sRGB space for both active and inactive)
                let title_color = if win.active {
                    srgba_array(win.title_color)
                } else {
                    let gray = (win.title_color[0] + win.title_color[1] + win.title_color[2]) / 3.0;
                    let blend = 0.45;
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
                        .z(base_z + 1.0)
                        .size(win.width, TITLE_BAR_HEIGHT)
                        .color(title_color)
                        .corner_radii([corner, corner, 0.0, 0.0]),
                );

                // Traffic-light window buttons (right-to-left: close, minimize, maximize)
                let button_y = win.y + 8.0;

                quads.push(
                    Quad::new()
                        .at(win.x + win.width - 28.0, button_y)
                        .z(base_z + 2.0)
                        .size(BUTTON_SIZE, BUTTON_SIZE)
                        .color(Color::srgba(0.91, 0.30, 0.24, 1.0))
                        .corner_radius(8.0),
                );
                quads.push(
                    Quad::new()
                        .at(win.x + win.width - 52.0, button_y)
                        .z(base_z + 2.0)
                        .size(BUTTON_SIZE, BUTTON_SIZE)
                        .color(Color::srgba(0.95, 0.61, 0.07, 1.0))
                        .corner_radius(8.0),
                );
                quads.push(
                    Quad::new()
                        .at(win.x + win.width - 76.0, button_y)
                        .z(base_z + 2.0)
                        .size(BUTTON_SIZE, BUTTON_SIZE)
                        .color(Color::srgba(0.15, 0.68, 0.38, 1.0))
                        .corner_radius(8.0),
                );

                // Content area
                quads.push(
                    Quad::new()
                        .at(win.x, win.y + TITLE_BAR_HEIGHT)
                        .z(base_z + 1.0)
                        .size(win.width, win.height)
                        .color(srgba_array(win.content_color))
                        .corner_radii([0.0, 0.0, corner, corner]),
                );
            }

            // Taskbar
            quads.push(
                Quad::new()
                    .at(0.0, screen_h - TASKBAR_HEIGHT)
                    .z(100.0)
                    .size(screen_w, TASKBAR_HEIGHT)
                    .color(Color::srgba(0.125, 0.125, 0.14, 0.96)),
            );

            // Launcher button (restores all / cycles focus)
            quads.push(
                Quad::new()
                    .at(8.0, screen_h - 42.0)
                    .z(101.0)
                    .size(44.0, 36.0)
                    .color(Color::srgba(0.29, 0.62, 1.0, 1.0))
                    .corner_radius(4.0),
            );

            // Taskbar window buttons in stable order
            let mut button_x = 60.0;
            for idx in self.taskbar_order() {
                let win = &self.windows[idx];
                let (button_color, border_color) = if win.active && win.is_visible() {
                    (
                        srgba_array(win.title_color),
                        Color::srgba(1.0, 1.0, 1.0, 0.45),
                    )
                } else if win.minimized {
                    (
                        Color::srgba(0.20, 0.22, 0.26, 1.0),
                        Color::srgba(0.95, 0.61, 0.07, 0.7),
                    )
                } else if win.closed {
                    (
                        Color::srgba(0.15, 0.15, 0.17, 1.0),
                        Color::srgba(0.5, 0.5, 0.55, 0.35),
                    )
                } else {
                    (
                        Color::srgba(0.25, 0.25, 0.28, 1.0),
                        Color::srgba(1.0, 1.0, 1.0, 0.15),
                    )
                };
                quads.push(
                    Quad::new()
                        .at(button_x, screen_h - 42.0)
                        .z(101.0)
                        .size(112.0, 36.0)
                        .color(button_color)
                        .corner_radius(4.0)
                        .border(1.0, border_color),
                );
                button_x += 120.0;
            }

            quads
        }
    }

    impl App for CompositorApp {
        fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
            self.update_active_topmost();

            println!("Lumina Compositor Demo (Windowed)");
            println!("==================================");
            println!("Drag title bars to move windows.");
            println!(
                "Click traffic-light buttons: green (maximize), yellow (minimize), red (close)."
            );
            println!(
                "Click taskbar buttons to focus/restore, or the blue launcher to restore all."
            );
            println!("Press Q or Escape to quit.");
            Ok(())
        }

        fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
            match event {
                WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                    if let PhysicalKey::Code(KeyCode::KeyQ | KeyCode::Escape) = event.physical_key {
                        cx.exit();
                    }
                }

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
                        let (screen_w, screen_h) = cx.renderer.size();

                        if self.handle_taskbar_click(x, y, screen_h) {
                            return;
                        }

                        if let Some(idx) = self.title_bar_at(x, y) {
                            if let Some(btn) = self.windows[idx].hit_test_button(x, y) {
                                match btn {
                                    TitleButton::Close => {
                                        self.windows[idx].closed = true;
                                        self.windows[idx].restore_rect = None;
                                        println!(
                                            "Closed {} (click taskbar to reopen)",
                                            self.windows[idx].title
                                        );
                                        self.update_active_topmost();
                                    }
                                    TitleButton::Minimize => {
                                        self.windows[idx].minimized = true;
                                        println!("Minimized {}", self.windows[idx].title);
                                        self.update_active_topmost();
                                    }
                                    TitleButton::Maximize => {
                                        self.windows[idx].toggle_maximize(screen_w, screen_h);
                                        self.bring_to_front(idx);
                                    }
                                }
                                return;
                            }

                            // Unmaximize cleanly if the user starts dragging a maximized window
                            if self.windows[idx].restore_rect.is_some() {
                                self.windows[idx].toggle_maximize(screen_w, screen_h);
                                self.windows[idx].x = (x - self.windows[idx].width * 0.5).max(0.0);
                                self.windows[idx].y = (y - TITLE_BAR_HEIGHT * 0.5).max(0.0);
                            }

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

            #[cfg(feature = "text")]
            {
                for (order, win) in self.windows.iter().filter(|w| w.is_visible()).enumerate() {
                    let base_z = (order + 1) as f32 * 10.0;
                    frame
                        .renderer
                        .text(win.title)
                        .at(win.x + 12.0, win.y + 8.0)
                        .size(14.0)
                        .color(Color::WHITE)
                        .z(base_z + 2.5)
                        .queue();
                }

                // Taskbar launcher & window labels
                frame
                    .renderer
                    .text("All")
                    .at(19.0, frame.height - 31.0)
                    .size(13.0)
                    .color(Color::WHITE)
                    .z(102.0)
                    .queue();

                let mut button_x = 60.0;
                for idx in self.taskbar_order() {
                    let win = &self.windows[idx];
                    let label = if win.closed {
                        format!("{} (off)", win.title)
                    } else if win.minimized {
                        format!("{} (-)", win.title)
                    } else {
                        win.title.to_string()
                    };
                    let color = if win.closed {
                        Color::srgba(0.6, 0.6, 0.65, 1.0)
                    } else {
                        Color::WHITE
                    };
                    frame
                        .renderer
                        .text(&label)
                        .at(button_x + 10.0, frame.height - 31.0)
                        .size(13.0)
                        .color(color)
                        .z(102.0)
                        .queue();
                    button_x += 120.0;
                }

                let hint = "Drag title bars | Click traffic lights / taskbar | Q/Esc: Quit";
                let hint_x = (frame.width - 420.0).max(button_x + 16.0);
                frame
                    .renderer
                    .text(hint)
                    .at(hint_x, frame.height - 31.0)
                    .size(12.0)
                    .color(Color::srgba(0.75, 0.78, 0.85, 0.9))
                    .z(102.0)
                    .queue();
            }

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
