//! A batteries-included native event loop for simple compositor apps.
//!
//! [`AppLoop`] owns the winit event loop, the window, the [`Renderer`], and
//! a [`FramePacer`], so an example or shell reduces to one [`App`]
//! implementation — no hand-rolled `ApplicationHandler`, no surface-state
//! bookkeeping, no busy-poll redraw. Rendering is occlusion-aware and
//! idle-suppressed by construction: the loop sleeps when nothing changed
//! and stops entirely while the window is hidden.
//!
//! This is deliberately *not* the widget runner. It knows about GPU frames
//! and window visibility, not tooltips, scroll physics, or a view tree.
//! Apps that need those build on lumina-ui; apps embedding the
//! [`Compositor`](crate::Compositor) directly (game engines, OS shells)
//! keep their own loop and use [`FramePacer`] as a standalone primitive.
//!
//! # Platform scope
//!
//! Native only. The web target does not drive a winit event loop — it runs
//! on `requestAnimationFrame` through [`LuminaApp`](crate::web) — and the
//! browser already throttles a hidden tab's frame callbacks. The
//! cross-platform pacing primitive is [`FramePacer`]; this convenience
//! runner around it is native.
//!
//! # Example
//!
//! ```no_run
//! use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
//! use lumina::{Color, Quad};
//! use lumina::backend::RenderError;
//! use winit::event::WindowEvent;
//! use winit::keyboard::{KeyCode, PhysicalKey};
//!
//! struct Demo {
//!     quads: Vec<Quad>,
//! }
//!
//! impl App for Demo {
//!     fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
//!         if let WindowEvent::KeyboardInput { event, .. } = event {
//!             if event.state.is_pressed()
//!                 && event.physical_key == PhysicalKey::Code(KeyCode::Escape)
//!             {
//!                 cx.exit();
//!             }
//!         }
//!     }
//!
//!     fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
//!         let clear = wgpu::Color { r: 0.05, g: 0.05, b: 0.08, a: 1.0 };
//!         frame
//!             .renderer
//!             .frame(clear, frame.time)?
//!             .quads(&self.quads)
//!             .present()?;
//!         Ok(())
//!     }
//! }
//!
//! # fn build_quads() -> Vec<Quad> { Vec::new() }
//! AppLoop::new("Demo")
//!     .size(1280, 800)
//!     .run(Demo { quads: build_quads() })
//!     .expect("event loop failed");
//! ```

use std::sync::Arc;

use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::backend::{RenderError, Renderer};
use crate::engine::{DecideInputs, FramePacer, Pace};

/// Errors that end an [`AppLoop::run`] before the window closes normally.
#[derive(Debug, thiserror::Error)]
pub enum AppLoopError {
    /// The winit event loop could not be created or ran into an OS error.
    #[error("event loop error: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),
    /// The window could not be created.
    #[error("window creation failed: {0}")]
    WindowCreation(#[from] winit::error::OsError),
    /// Renderer initialization failed.
    #[error("renderer init failed: {0}")]
    Renderer(#[from] RenderError),
}

/// What a frame's render callback needs: the renderer plus this frame's
/// paced timing.
pub struct FrameCx<'a, 'window> {
    /// The renderer. Call `renderer.frame(clear, cx.time)?…present()`.
    pub renderer: &'a mut Renderer<'window>,
    /// Seconds of *visible* time (see [`FramePacer::time`]) — pass this as
    /// the `time` argument to [`Renderer::frame`]. Frozen across any
    /// interval the window was hidden, so animations resume in place.
    pub time: f32,
    /// Visible seconds elapsed since the previous rendered frame. Zero on
    /// the first frame and on the frame immediately after a reveal.
    pub dt: f32,
    /// Logical window size in pixels.
    pub width: f32,
    /// Logical window size in pixels.
    pub height: f32,
}

/// What an event callback can do to the loop: read the renderer, ask to
/// quit, or force a redraw for state the pacer can't observe.
pub struct EventCx<'a, 'window> {
    /// The renderer, for queries like [`Renderer::size`].
    pub renderer: &'a mut Renderer<'window>,
    exit: &'a mut bool,
    activity_frame_requested: &'a mut bool,
}

impl EventCx<'_, '_> {
    /// Requests the loop exit after this event is handled.
    pub fn exit(&mut self) {
        *self.exit = true;
    }

    /// Forces a redraw next cycle for a change the pacer didn't see —
    /// external data arriving, an app-driven mode switch. Input events and
    /// resizes already schedule a frame automatically; you rarely need this.
    pub fn request_frame(&mut self) {
        *self.activity_frame_requested = true;
    }
}

/// An application driven by [`AppLoop`].
///
/// [`render`](App::render) is the only required method. The window,
/// renderer, event loop, occlusion handling, and idle suppression are the
/// runner's job — implementors handle input and produce frames.
pub trait App {
    /// Called once, after the renderer exists but before the first frame.
    /// Use it for renderer-level setup (blur algorithms, presentation
    /// mode). The default does nothing.
    fn on_ready(&mut self, _renderer: &mut Renderer) -> Result<(), RenderError> {
        Ok(())
    }

    /// Whether the app has an ongoing animation and wants a frame every
    /// cycle while the window is visible. Time-driven demos return `true`
    /// (and `false` while paused, so the loop idles); input-driven UIs
    /// leave it `false` and rely on events to schedule frames. Occlusion
    /// still wins: an animating app renders nothing while hidden.
    fn is_animating(&self) -> bool {
        false
    }

    /// Called for every window event. `CursorMoved`, `Resized`, and other
    /// events that affect rendering are already fed to the pacer and
    /// renderer by the runner; this is for application logic (key bindings,
    /// mode toggles). The default does nothing.
    fn on_event(&mut self, _event: &WindowEvent, _cx: &mut EventCx) {}

    /// Produces and presents one frame. Return the result of the
    /// `renderer.frame(…)…present()` chain — the runner inspects it to
    /// track surface occlusion (a `SurfaceOccluded`/timeout result is not
    /// an error the runner reports, it is how hidden windows are inferred
    /// on platforms without an occlusion event).
    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError>;
}

/// Builder for a native, occlusion-aware event loop. See the
/// [module docs](self).
pub struct AppLoop {
    title: String,
    width: u32,
    height: u32,
}

impl AppLoop {
    /// Starts a loop builder with the given window title and a default
    /// 1280×800 size.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            width: 1280,
            height: 800,
        }
    }

    /// Sets the initial logical window size.
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Runs `app` until the window closes or it asks to exit. Blocks the
    /// calling thread for the lifetime of the window.
    pub fn run<A: App>(self, app: A) -> Result<(), AppLoopError> {
        let event_loop = EventLoop::new()?;
        event_loop.set_control_flow(ControlFlow::Wait);
        let mut runner = Runner {
            config: self,
            window: None,
            renderer: None,
            pacer: None,
            app,
            last_time: 0.0,
            startup_error: None,
        };
        event_loop.run_app(&mut runner)?;
        match runner.startup_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

/// Maps a pacing decision to the concrete loop actions: whether to request
/// a redraw this cycle and what `ControlFlow` to set next.
///
/// Split out from the winit glue so the render/wait/sleep mapping is
/// unit-testable without a live event loop.
fn control_flow_for(pace: Pace) -> (bool, ControlFlow) {
    match pace {
        Pace::Render => (true, ControlFlow::Wait),
        Pace::WakeAt(instant) => (false, ControlFlow::WaitUntil(instant)),
        Pace::Sleep => (false, ControlFlow::Wait),
    }
}

/// The winit `ApplicationHandler` backing [`AppLoop::run`]. Holds the
/// window/renderer/pacer and delegates rendering and input to the [`App`].
struct Runner<A: App> {
    config: AppLoop,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    pacer: Option<FramePacer>,
    app: A,
    /// Visible time of the previous rendered frame, for `FrameCx::dt`.
    last_time: f32,
    /// Set if renderer init fails in `resumed`; surfaced from `run`.
    startup_error: Option<AppLoopError>,
}

impl<A: App> Runner<A> {
    /// Feeds `decide()` and applies the result to the event loop.
    fn schedule(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            return;
        };
        // This runner owns no spring/timer engine, so `animations_active`
        // (spring/timer liveness) is never set here. The one frame driver
        // beyond latched input/resize/requests is the app declaring itself
        // animating — a continuous, time-driven redraw the pacer gates on
        // visibility like any other.
        let (redraw, control) = control_flow_for(pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: self.app.is_animating(),
                external_deadline: None,
            },
        ));
        event_loop.set_control_flow(control);
        if redraw {
            window.request_redraw();
        }
    }
}

impl<A: App> ApplicationHandler for Runner<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = WindowAttributes::default()
            .with_title(self.config.title.clone())
            .with_inner_size(winit::dpi::LogicalSize::new(
                self.config.width,
                self.config.height,
            ));
        let window = match event_loop.create_window(attrs) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                self.startup_error = Some(err.into());
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();

        let mut renderer = match pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        )) {
            Ok(renderer) => renderer,
            Err(err) => {
                self.startup_error = Some(err.into());
                event_loop.exit();
                return;
            }
        };

        if let Err(err) = self.app.on_ready(&mut renderer) {
            self.startup_error = Some(err.into());
            event_loop.exit();
            return;
        }

        self.pacer = Some(FramePacer::new(Instant::now()));
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.last_time = 0.0;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.handle_window_event(&event);
        }

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
                return;
            }
            WindowEvent::RedrawRequested => {
                self.draw(now);
                return;
            }
            _ => {}
        }

        let (Some(renderer), Some(pacer)) = (self.renderer.as_mut(), self.pacer.as_mut()) else {
            return;
        };
        let mut exit = false;
        let mut frame_requested = false;
        let mut cx = EventCx {
            renderer,
            exit: &mut exit,
            activity_frame_requested: &mut frame_requested,
        };
        self.app.on_event(&event, &mut cx);
        if frame_requested {
            pacer.activity().request_frame();
        }
        if exit {
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.schedule(event_loop);
    }
}

impl<A: App> Runner<A> {
    /// Renders one frame: computes paced timing, calls [`App::render`], and
    /// feeds the result back to the pacer for occlusion inference.
    fn draw(&mut self, now: Instant) {
        let (Some(renderer), Some(pacer)) = (self.renderer.as_mut(), self.pacer.as_mut()) else {
            return;
        };

        let time = pacer.time(now);
        // A reveal resets the delta baseline so the resumed frame reports
        // dt = 0 rather than the whole hidden interval.
        let dt = if pacer.take_resume_pending() {
            0.0
        } else {
            (time - self.last_time).max(0.0)
        };
        self.last_time = time;

        let (width, height) = renderer.size();
        let mut frame = FrameCx {
            renderer,
            time,
            dt,
            width,
            height,
        };
        let result = self.app.render(&mut frame);

        pacer.observe_frame_result(&result, now);

        if let Err(err) = result {
            match err {
                // Transient/expected: hidden window (inference), lost or
                // reconfiguring surface. The renderer recovers on the next
                // frame; the pacer has already recorded any occlusion.
                RenderError::SurfaceOccluded
                | RenderError::SurfaceAcquire(
                    crate::backend::SurfaceFailure::Lost | crate::backend::SurfaceFailure::Outdated,
                ) => {}
                other => eprintln!("Render error: {other}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn render_requests_redraw_and_waits() {
        let (redraw, control) = control_flow_for(Pace::Render);
        assert!(redraw);
        assert_eq!(control, ControlFlow::Wait);
    }

    #[test]
    fn sleep_neither_redraws_nor_wakes() {
        let (redraw, control) = control_flow_for(Pace::Sleep);
        assert!(!redraw);
        assert_eq!(control, ControlFlow::Wait);
    }

    #[test]
    fn wake_at_schedules_deadline_without_redraw() {
        let deadline = Instant::now() + Duration::from_millis(200);
        let (redraw, control) = control_flow_for(Pace::WakeAt(deadline));
        assert!(!redraw);
        assert_eq!(control, ControlFlow::WaitUntil(deadline));
    }
}
