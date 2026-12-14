//! Windowed integration test for [`Renderer::release_surface`],
//! [`Renderer::resume_surface`], and [`Renderer::resume_window`].
//!
//! Uses `harness = false` so winit's `EventLoop` runs on the OS main thread
//! (required by macOS AppKit), and `test = false` so display-less CI runners
//! do not launch it during `cargo test`.
//!
//! Drives the 3-stage cycle from `WindowEvent::RedrawRequested` (not
//! synchronously inside `resumed()`) so WindowServer/CAMetalLayer has mapped
//! the window's backing store before swapchain acquisition:
//! 1. Render frame 1 on initial window with a loaded texture, release surface,
//!    verify detached invariants (`!has_surface`, `SurfaceDetached`, detached
//!    resize), then `resume_surface` onto the same window at a new size.
//! 2. Render frame 2 with the pre-suspend texture, release surface, drop the
//!    old window, and attach a brand-new OS window via `resume_window`.
//! 3. Render frame 3 on the new window with the pre-suspend texture and exit.
//!
//! Run on a desktop with a display:
//! ```bash
//! cargo test --test surface_lifecycle_windowed
//! ```

use std::sync::Arc;

use lumina::api::{Color, Quad, TextureId};
use lumina::backend::{RenderError, Renderer, RendererConfig};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    InitialFrame,
    ResumedSameWindow,
    ResumedNewWindow,
    Done,
}

struct Probe {
    stage: Stage,
    renderer: Option<Renderer<'static>>,
    window: Option<Arc<Window>>,
    tex_id: Option<TextureId>,
    quads: Vec<Quad>,
    outcome: Option<Result<(), String>>,
}

impl Probe {
    fn fail(&mut self, event_loop: &ActiveEventLoop, msg: impl Into<String>) {
        self.outcome = Some(Err(msg.into()));
        self.stage = Stage::Done;
        event_loop.exit();
    }
}

impl ApplicationHandler for Probe {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Lumina Surface Lifecycle Test")
            .with_inner_size(LogicalSize::new(320u32, 240u32));

        let (mut renderer, window) = match pollster::block_on(Renderer::create_window_with_config(
            attrs,
            event_loop,
            RendererConfig::default(),
        )) {
            Ok(pair) => pair,
            Err(err) => {
                self.fail(event_loop, format!("initial create_window failed: {err}"));
                return;
            }
        };

        if !renderer.has_surface() {
            self.fail(
                event_loop,
                "expected has_surface() == true after create_window",
            );
            return;
        }

        // Upload a 2x2 RGBA texture before suspend to verify TextureManager
        // survives across surface release/resume intact.
        let rgba = [255u8, 0, 128, 255].repeat(4);
        let tex_id = match renderer.load_rgba_texture(2, 2, &rgba, Some("lifecycle-test")) {
            Some(Ok(id)) => id,
            Some(Err(err)) => {
                self.fail(event_loop, format!("load_rgba_texture failed: {err}"));
                return;
            }
            None => {
                self.fail(event_loop, "compositor not initialized");
                return;
            }
        };

        self.quads = vec![
            Quad::new()
                .at(16.0, 16.0)
                .size(64.0, 64.0)
                .color(Color::WHITE)
                .with_texture(tex_id, 1.0),
        ];
        self.tex_id = Some(tex_id);
        window.request_redraw();
        self.window = Some(window);
        self.renderer = Some(renderer);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.stage == Stage::Done {
            return;
        }
        let WindowEvent::RedrawRequested = event else {
            return;
        };

        let (Some(renderer), Some(tex_id)) = (self.renderer.as_mut(), self.tex_id) else {
            return;
        };

        let time = match self.stage {
            Stage::InitialFrame => 0.0,
            Stage::ResumedSameWindow => 0.032,
            Stage::ResumedNewWindow => 0.048,
            Stage::Done => return,
        };

        match renderer.frame(wgpu::Color::BLACK, time) {
            Ok(frame) => {
                if let Err(err) = frame.quads(&self.quads).present() {
                    self.fail(event_loop, format!("present failed: {err}"));
                    return;
                }
            }
            Err(RenderError::SurfaceOccluded) => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                return;
            }
            Err(err) => {
                self.fail(event_loop, format!("frame failed: {err}"));
                return;
            }
        }

        match self.stage {
            Stage::InitialFrame => {
                // Release surface and verify detached invariants.
                renderer.release_surface();
                // Idempotent second call must remain a clean no-op.
                renderer.release_surface();

                if renderer.has_surface() {
                    self.fail(
                        event_loop,
                        "expected has_surface() == false after release_surface",
                    );
                    return;
                }
                if !renderer.available_present_modes().is_empty() {
                    self.fail(event_loop, "expected no present modes while detached");
                    return;
                }
                if renderer.screenshot_supported() {
                    self.fail(
                        event_loop,
                        "expected screenshot_supported() == false while detached",
                    );
                    return;
                }
                match renderer.frame(wgpu::Color::BLACK, 0.016) {
                    Err(RenderError::SurfaceDetached) => {}
                    Err(other) => {
                        self.fail(
                            event_loop,
                            format!("expected SurfaceDetached while detached, got {other}"),
                        );
                        return;
                    }
                    Ok(_) => {
                        self.fail(event_loop, "expected frame() to fail while detached");
                        return;
                    }
                }

                // Resize while detached must record dimensions without panicking.
                renderer.resize(400, 300);
                let detached_size = renderer.physical_size();
                if detached_size != (400, 300) {
                    self.fail(
                        event_loop,
                        format!(
                            "expected physical_size (400, 300) while detached, got {detached_size:?}"
                        ),
                    );
                    return;
                }

                // Resume onto the same window at a new size (simulating rotation / fold).
                let Some(window) = self.window.as_ref() else {
                    self.fail(event_loop, "window missing before resume_surface");
                    return;
                };
                if let Err(err) = renderer.resume_surface(Arc::clone(window), 480, 320) {
                    self.fail(event_loop, format!("resume_surface failed: {err}"));
                    return;
                }
                renderer.set_window(Arc::clone(window));

                if !renderer.has_surface() {
                    self.fail(
                        event_loop,
                        "expected has_surface() == true after resume_surface",
                    );
                    return;
                }
                let resumed_size = renderer.physical_size();
                if resumed_size != (480, 320) {
                    self.fail(
                        event_loop,
                        format!(
                            "expected physical_size (480, 320) after resume_surface, got {resumed_size:?}"
                        ),
                    );
                    return;
                }
                if renderer.textures().dimensions(tex_id) != Some((2, 2)) {
                    self.fail(
                        event_loop,
                        "texture uploaded before release_surface disappeared on resume",
                    );
                    return;
                }

                self.stage = Stage::ResumedSameWindow;
                window.request_redraw();
            }
            Stage::ResumedSameWindow => {
                // Drop the old window completely and attach a brand-new OS window
                // via `resume_window` (Android suspend -> resume lifecycle).
                renderer.release_surface();
                self.window = None;

                let attrs2 = Window::default_attributes()
                    .with_title("Lumina Surface Lifecycle Test (Resumed)")
                    .with_inner_size(LogicalSize::new(360u32, 260u32));
                let window2 = match renderer.resume_window(attrs2, event_loop) {
                    Ok(w) => w,
                    Err(err) => {
                        self.fail(event_loop, format!("resume_window failed: {err}"));
                        return;
                    }
                };

                if !renderer.has_surface() {
                    self.fail(
                        event_loop,
                        "expected has_surface() == true after resume_window",
                    );
                    return;
                }
                if renderer.textures().dimensions(tex_id) != Some((2, 2)) {
                    self.fail(event_loop, "texture disappeared after resume_window");
                    return;
                }

                self.stage = Stage::ResumedNewWindow;
                window2.request_redraw();
                self.window = Some(window2);
            }
            Stage::ResumedNewWindow => {
                self.stage = Stage::Done;
                self.outcome = Some(Ok(()));
                event_loop.exit();
            }
            Stage::Done => {}
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("skipping windowed surface lifecycle test: no DISPLAY or WAYLAND_DISPLAY");
        return;
    }

    let event_loop = EventLoop::new().expect("create winit EventLoop on main thread");
    let mut probe = Probe {
        stage: Stage::InitialFrame,
        renderer: None,
        window: None,
        tex_id: None,
        quads: Vec::new(),
        outcome: None,
    };
    event_loop.run_app(&mut probe).expect("event loop run");
    probe
        .outcome
        .expect("probe exited without outcome")
        .expect("windowed surface lifecycle probe failed");
    println!("surface_lifecycle_windowed: ok");
}
