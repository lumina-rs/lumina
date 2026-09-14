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
//! and window visibility, not tooltips, scroll physics, or laying out a view
//! tree. Apps that need those build on lumina-ui; apps embedding the
//! [`Compositor`](crate::Compositor) directly (game engines, OS shells)
//! keep their own loop and use [`FramePacer`] as a standalone primitive.
//!
//! # Inspector
//!
//! Built with the `devtools` feature, the runner owns an F12
//! [`Inspector`](crate::Inspector) overlay: element bounds, padding and
//! margin on hover, click to select and print. An app opts in by returning
//! its tree from [`App::view_tree`] — the toggle, the hit-testing, and
//! drawing the overlay above the app's own frame are all the runner's, so
//! that one method is the entire integration.
//!
//! Selecting an element also logs its full metrics through `tracing`, which
//! needs a subscriber installed to be visible; the on-screen panel does not.
//!
//! ```bash
//! cargo run --release --features devtools --example backdrop_demo
//! ```
//!
//! # Platform scope
//!
//! Native only. The web target does not drive a winit event loop — it runs
//! on `requestAnimationFrame` through [`LuminaApp`](crate::web) — and the
//! browser already throttles a hidden tab's frame callbacks. The
//! cross-platform pacing primitive is [`FramePacer`]; this convenience
//! runner around it is native.
//!
//! # Self-capture
//!
//! Set `LUMINA_CAPTURE_PNG=<path>` and the runner writes the frame
//! presented `LUMINA_CAPTURE_AFTER_MS` (default 1000) milliseconds after
//! startup to that path, then exits. The pixels are read back from the
//! app's own swapchain ([`Renderer::request_screenshot`]), so this works
//! on every display server — including Wayland, where no external tool can
//! find the window — and is what `scripts/capture_example.sh` uses.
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

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::backend::{RenderError, Renderer};
use crate::engine::{DecideInputs, FramePacer, Pace};
use crate::layout::ViewTree;
#[cfg(feature = "devtools")]
use crate::tools::Inspector;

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
    /// A `LUMINA_CAPTURE_PNG` self-capture could not be produced.
    #[error("frame capture failed: {0}")]
    Capture(String),
}

/// Environment variable naming the PNG a self-capturing run writes.
pub const CAPTURE_PNG_ENV: &str = "LUMINA_CAPTURE_PNG";
/// Environment variable giving the self-capture delay in milliseconds.
pub const CAPTURE_AFTER_MS_ENV: &str = "LUMINA_CAPTURE_AFTER_MS";
const DEFAULT_CAPTURE_AFTER: Duration = Duration::from_millis(1000);

/// A pending `LUMINA_CAPTURE_PNG` request: capture one frame after a
/// delay, write it, exit.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CaptureRequest {
    path: PathBuf,
    after: Duration,
}

impl CaptureRequest {
    fn from_env() -> Result<Option<Self>, AppLoopError> {
        Self::parse(
            std::env::var_os(CAPTURE_PNG_ENV).map(PathBuf::from),
            std::env::var(CAPTURE_AFTER_MS_ENV).ok().as_deref(),
        )
    }

    /// `None` when no path is set. A malformed delay is an error rather
    /// than a silent default: the caller asked for a specific frame.
    fn parse(path: Option<PathBuf>, after_ms: Option<&str>) -> Result<Option<Self>, AppLoopError> {
        let Some(path) = path else {
            return Ok(None);
        };
        let after = match after_ms {
            None => DEFAULT_CAPTURE_AFTER,
            Some(text) => Duration::from_millis(text.trim().parse().map_err(|_| {
                AppLoopError::Capture(format!(
                    "{CAPTURE_AFTER_MS_ENV}={text:?} is not a whole number of milliseconds"
                ))
            })?),
        };
        Ok(Some(Self { path, after }))
    }

    /// Writes the PNG through a sibling temp file so a reader polling for
    /// `path` never sees a partial image.
    fn write(&self, png: &[u8]) -> Result<(), AppLoopError> {
        let partial = self.path.with_extension("png.partial");
        std::fs::write(&partial, png)
            .and_then(|()| std::fs::rename(&partial, &self.path))
            .map_err(|e| {
                AppLoopError::Capture(format!("could not write {}: {e}", self.path.display()))
            })
    }
}

/// Where a self-capture is in its lifecycle.
#[derive(Debug)]
enum CaptureState {
    /// Waiting for the delay to elapse.
    Armed {
        request: CaptureRequest,
        deadline: Instant,
    },
    /// The screenshot was requested; the next presented frame carries it.
    Requested { request: CaptureRequest },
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

    /// The view tree this app renders, if it has one.
    ///
    /// Returning `Some` is the whole opt-in for runner-level developer
    /// tooling: with the `devtools` feature on, the runner then owns the
    /// F12 [`Inspector`](crate::Inspector) — the toggle, hover and click
    /// hit-testing, and drawing the overlay above the app's own frame —
    /// and the app writes none of it. The default returns `None`, and
    /// without `devtools` nothing reads this at all.
    ///
    /// The borrow is read-only by construction: layout, animation, and
    /// widget hit-testing stay the app's job. This runner still does not
    /// drive a view tree, it only lets a tool look at one.
    ///
    /// The overlay also needs the `text` feature — most of what it draws is
    /// labels — so a `devtools` build without `text` gets the toggle and the
    /// hit-testing but paints nothing.
    fn view_tree(&self) -> Option<&ViewTree> {
        None
    }

    /// Called for every window event. `CursorMoved`, `Resized`, and other
    /// events that affect rendering are already fed to the pacer and
    /// renderer by the runner; this is for application logic (key bindings,
    /// mode toggles). The default does nothing.
    ///
    /// An event the inspector consumes (its toggle key, and clicks while it
    /// is enabled) never reaches here — while you are inspecting, clicks
    /// select elements rather than driving the app.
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
    app_id: Option<String>,
}

impl AppLoop {
    /// Starts a loop builder with the given window title and a default
    /// 1280×800 size.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            width: 1280,
            height: 800,
            app_id: None,
        }
    }

    /// Sets the initial logical window size.
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// Sets the application id the desktop uses to identify this window —
    /// its icon, its taskbar grouping, and the `.desktop` entry that
    /// `StartupWMClass` matches it to.
    ///
    /// Defaults to the executable's file name, which groups a binary with
    /// itself and nothing else. A packaged application should set this to the
    /// stem of its `.desktop` file, conventionally reverse-DNS
    /// (`org.example.Editor`), or the desktop falls back to a generic icon.
    ///
    /// Only X11 and Wayland read it; see
    /// [`platform::winit::apply_desktop_identity`](crate::platform::winit::apply_desktop_identity).
    pub fn app_id(mut self, app_id: impl Into<String>) -> Self {
        self.app_id = Some(app_id.into());
        self
    }

    /// Runs `app` until the window closes or it asks to exit. Blocks the
    /// calling thread for the lifetime of the window.
    pub fn run<A: App>(self, app: A) -> Result<(), AppLoopError> {
        let capture = CaptureRequest::from_env()?;
        let event_loop = EventLoop::new()?;
        event_loop.set_control_flow(ControlFlow::Wait);
        let mut runner = Runner {
            config: self,
            window: None,
            renderer: None,
            pacer: None,
            app,
            last_time: 0.0,
            capture: None,
            pending_capture: capture,
            error: None,
            #[cfg(feature = "devtools")]
            inspector: Inspector::new(),
        };
        event_loop.run_app(&mut runner)?;
        match runner.error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

/// The executable's own file name, the default application id for an app that
/// does not name itself. It groups a binary's windows with each other and with
/// nothing else — the most a runner can infer without being told.
fn executable_name() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?;
    Some(stem.to_string_lossy().into_owned())
}

/// One input the inspector might act on, decoded from a window event.
///
/// Splitting the rules from the winit decoding keeps them testable without a
/// window — winit's `KeyEvent` cannot be constructed outside the platform
/// layer, so a test drives this instead.
#[cfg(feature = "devtools")]
#[derive(Debug, Clone, Copy, PartialEq)]
enum DevtoolsInput {
    /// A key press, already mapped to lumina's [`Key`](crate::Key).
    Key(crate::Key),
    /// The cursor moved, in logical pixels.
    Hover { x: f32, y: f32 },
    /// The primary mouse button went down.
    Click,
}

/// Applies one input to the inspector, returning whether it was consumed.
///
/// Consumed events do not reach the app: the toggle key is the runner's, and
/// a click while inspecting selects an element instead of driving the app.
/// Hover never consumes — an app keeps tracking the cursor while the
/// inspector highlights what is under it.
#[cfg(feature = "devtools")]
fn devtools_apply(
    inspector: &mut Inspector,
    view_tree: Option<&ViewTree>,
    input: DevtoolsInput,
) -> bool {
    match input {
        DevtoolsInput::Key(key) => inspector.handle_key(key),
        DevtoolsInput::Hover { x, y } => {
            if let Some(tree) = view_tree {
                inspector.update_hover(x, y, tree);
            }
            false
        }
        DevtoolsInput::Click => match view_tree {
            Some(tree) if inspector.is_enabled() => {
                inspector.handle_click(tree);
                true
            }
            _ => false,
        },
    }
}

/// Decodes a window event into the one input the inspector cares about, if
/// any. Cursor positions become logical pixels here, the space the view tree
/// was laid out in.
#[cfg(feature = "devtools")]
fn decode_devtools_input(event: &WindowEvent, renderer: &Renderer) -> Option<DevtoolsInput> {
    use winit::keyboard::PhysicalKey;
    match event {
        WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
            match event.physical_key {
                PhysicalKey::Code(code) => Some(DevtoolsInput::Key(code.into())),
                PhysicalKey::Unidentified(_) => None,
            }
        }
        WindowEvent::CursorMoved { position, .. } => {
            let (x, y) = renderer.to_logical(position.x as f32, position.y as f32);
            Some(DevtoolsInput::Hover { x, y })
        }
        WindowEvent::MouseInput {
            state,
            button: winit::event::MouseButton::Left,
            ..
        } if state.is_pressed() => Some(DevtoolsInput::Click),
        _ => None,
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
    /// A `LUMINA_CAPTURE_PNG` run in progress; `None` once written or
    /// when no capture was asked for.
    capture: Option<CaptureState>,
    /// The capture request until `resumed` can arm it against a clock.
    pending_capture: Option<CaptureRequest>,
    /// Set if renderer init or a capture fails; surfaced from `run`.
    error: Option<AppLoopError>,
    /// The F12 overlay. Inert until the app exposes a tree through
    /// [`App::view_tree`] and the user presses the toggle.
    #[cfg(feature = "devtools")]
    inspector: Inspector,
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
        // An armed self-capture is the one wall-clock deadline this runner
        // owes: the pacer wakes (and renders) when it elapses, and `draw`
        // requests the screenshot on that frame.
        let capture_deadline = match &self.capture {
            Some(CaptureState::Armed { deadline, .. }) => Some(*deadline),
            _ => None,
        };
        let (redraw, control) = control_flow_for(pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous: self.app.is_animating(),
                external_deadline: capture_deadline,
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
        let app_id = self.config.app_id.clone().or_else(executable_name);
        let attrs =
            crate::platform::winit::apply_desktop_identity(attrs, event_loop, app_id.as_deref());
        let window = match event_loop.create_window(attrs) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                self.error = Some(err.into());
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
                self.error = Some(err.into());
                event_loop.exit();
                return;
            }
        };

        if let Err(err) = self.app.on_ready(&mut renderer) {
            self.error = Some(err.into());
            event_loop.exit();
            return;
        }

        let now = Instant::now();
        self.pacer = Some(FramePacer::new(now));
        self.window = Some(window);
        self.renderer = Some(renderer);
        self.last_time = 0.0;
        self.capture = self
            .pending_capture
            .take()
            .map(|request| CaptureState::Armed {
                deadline: now + request.after,
                request,
            });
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
                if self.draw(now) {
                    event_loop.exit();
                }
                return;
            }
            _ => {}
        }

        let (Some(renderer), Some(pacer)) = (self.renderer.as_mut(), self.pacer.as_mut()) else {
            return;
        };

        // Developer tooling sees input first: it owns its toggle key, and
        // while it is enabled a click selects rather than clicks through.
        #[cfg(feature = "devtools")]
        if let Some(input) = decode_devtools_input(&event, renderer)
            && devtools_apply(&mut self.inspector, self.app.view_tree(), input)
        {
            // The overlay changed, and nothing else about the frame did —
            // the pacer would otherwise idle right through it.
            pacer.activity().request_frame();
            return;
        }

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
    ///
    /// Returns `true` when the loop should exit — a self-capture has been
    /// written (or failed, with the error recorded).
    fn draw(&mut self, now: Instant) -> bool {
        let (Some(renderer), Some(pacer)) = (self.renderer.as_mut(), self.pacer.as_mut()) else {
            return false;
        };

        // Ask for the screenshot before rendering so this very frame is the
        // one copied out of the swapchain.
        if let Some(CaptureState::Armed { deadline, .. }) = &self.capture
            && now >= *deadline
            && let Some(CaptureState::Armed { request, .. }) = self.capture.take()
        {
            renderer.request_screenshot();
            self.capture = Some(CaptureState::Requested { request });
        }

        let time = pacer.time(now);
        // A reveal resets the delta baseline so the resumed frame reports
        // dt = 0 rather than the whole hidden interval.
        let dt = if pacer.take_resume_pending() {
            0.0
        } else {
            (time - self.last_time).max(0.0)
        };
        self.last_time = time;

        // The app owns its frame chain through `present()`, so the overlay
        // is pushed into the renderer beforehand rather than appended after:
        // `present` drains it above the app's own content. Re-pushed every
        // frame — one frame, one overlay.
        #[cfg(all(feature = "devtools", feature = "text"))]
        if self.inspector.is_enabled()
            && let Some(tree) = self.app.view_tree()
        {
            let (w, h) = renderer.size();
            if let Some(measurer) = renderer.compositor_mut().text_renderer_mut() {
                let overlay = self.inspector.render_overlay(tree, w, h, measurer);
                renderer.set_devtools_overlay(overlay.quads, overlay.text);
            }
        }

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

        let Some(CaptureState::Requested { request }) = &self.capture else {
            return false;
        };
        // An occluded or lost surface presents nothing, so the request is
        // still pending inside the renderer; try again next frame.
        let Some(shot) = renderer.take_screenshot() else {
            return false;
        };
        let written = shot
            .map_err(|e| AppLoopError::Capture(e.to_string()))
            .and_then(|shot| {
                shot.to_png()
                    .map_err(|e| AppLoopError::Capture(e.to_string()))
            })
            .and_then(|png| request.write(&png));
        if let Err(err) = written {
            self.error = Some(err);
        }
        self.capture = None;
        true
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

    #[test]
    fn capture_request_absent_without_a_path() {
        assert_eq!(CaptureRequest::parse(None, Some("500")).unwrap(), None);
    }

    #[test]
    fn capture_request_defaults_the_delay() {
        let request = CaptureRequest::parse(Some("/tmp/x.png".into()), None)
            .unwrap()
            .unwrap();
        assert_eq!(request.path, PathBuf::from("/tmp/x.png"));
        assert_eq!(request.after, DEFAULT_CAPTURE_AFTER);
    }

    #[test]
    fn capture_request_parses_the_delay() {
        let request = CaptureRequest::parse(Some("out.png".into()), Some(" 2500 "))
            .unwrap()
            .unwrap();
        assert_eq!(request.after, Duration::from_millis(2500));
    }

    #[test]
    fn capture_request_rejects_a_malformed_delay() {
        let err = CaptureRequest::parse(Some("out.png".into()), Some("soon")).unwrap_err();
        assert!(matches!(err, AppLoopError::Capture(msg) if msg.contains("soon")));
    }

    #[test]
    fn capture_write_lands_atomically_at_the_path() {
        let dir = std::env::temp_dir().join(format!("lumina_capture_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let request = CaptureRequest {
            path: dir.join("frame.png"),
            after: Duration::ZERO,
        };
        request.write(b"png-bytes").unwrap();
        assert_eq!(std::fs::read(&request.path).unwrap(), b"png-bytes");
        assert!(!dir.join("frame.png.partial").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(feature = "devtools")]
    mod devtools {
        use super::super::{DevtoolsInput, devtools_apply};
        use crate::api::{Color, View};
        use crate::layout::ViewTree;
        use crate::tools::Inspector;
        use crate::{Key, api::shortcuts};

        /// A one-view tree, laid out, so hit-testing has something to hit.
        fn tree() -> ViewTree {
            let root = View::new().with_style(|s| {
                s.width(200.0)
                    .height(100.0)
                    .background(Color::srgb(0.2, 0.4, 0.8))
            });
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(200.0, 100.0).expect("layout");
            tree
        }

        #[test]
        fn the_toggle_key_is_consumed_and_flips_the_inspector() {
            let mut inspector = Inspector::new();
            assert!(!inspector.is_enabled());

            let tree = tree();
            assert!(devtools_apply(
                &mut inspector,
                Some(&tree),
                DevtoolsInput::Key(Key::F12)
            ));
            assert!(inspector.is_enabled());
            assert!(devtools_apply(
                &mut inspector,
                Some(&tree),
                DevtoolsInput::Key(Key::F12)
            ));
            assert!(!inspector.is_enabled());
        }

        #[test]
        fn the_toggle_works_without_a_tree() {
            // Nothing to inspect yet is not a reason to swallow the toggle:
            // an app builds its tree in on_ready, after the first events.
            let mut inspector = Inspector::new();
            assert!(devtools_apply(
                &mut inspector,
                None,
                DevtoolsInput::Key(Key::F12)
            ));
            assert!(inspector.is_enabled());
        }

        #[test]
        fn other_keys_pass_through_to_the_app() {
            let mut inspector = Inspector::new();
            let tree = tree();
            for key in [Key::Escape, Key::Space, shortcuts::Key::Q] {
                assert!(
                    !devtools_apply(&mut inspector, Some(&tree), DevtoolsInput::Key(key)),
                    "{key:?} must reach the app"
                );
            }
            assert!(!inspector.is_enabled());
        }

        #[test]
        fn hover_never_consumes() {
            let mut inspector = Inspector::new();
            let tree = tree();
            let hover = DevtoolsInput::Hover { x: 10.0, y: 10.0 };
            // Disabled and enabled alike: the app keeps tracking the cursor.
            assert!(!devtools_apply(&mut inspector, Some(&tree), hover));
            devtools_apply(&mut inspector, Some(&tree), DevtoolsInput::Key(Key::F12));
            assert!(!devtools_apply(&mut inspector, Some(&tree), hover));
            assert!(!devtools_apply(&mut inspector, None, hover));
        }

        #[test]
        fn clicks_reach_the_app_until_the_inspector_is_enabled() {
            let mut inspector = Inspector::new();
            let tree = tree();
            assert!(!devtools_apply(
                &mut inspector,
                Some(&tree),
                DevtoolsInput::Click
            ));

            devtools_apply(&mut inspector, Some(&tree), DevtoolsInput::Key(Key::F12));
            assert!(
                devtools_apply(&mut inspector, Some(&tree), DevtoolsInput::Click),
                "a click while inspecting selects an element instead"
            );
        }

        #[test]
        fn an_enabled_inspector_with_no_tree_still_passes_clicks() {
            let mut inspector = Inspector::new();
            devtools_apply(&mut inspector, None, DevtoolsInput::Key(Key::F12));
            assert!(inspector.is_enabled());
            assert!(!devtools_apply(&mut inspector, None, DevtoolsInput::Click));
        }

        #[test]
        fn hovering_an_element_selects_it_on_click() {
            let mut inspector = Inspector::new();
            let tree = tree();
            devtools_apply(&mut inspector, Some(&tree), DevtoolsInput::Key(Key::F12));
            devtools_apply(
                &mut inspector,
                Some(&tree),
                DevtoolsInput::Hover { x: 100.0, y: 50.0 },
            );
            devtools_apply(&mut inspector, Some(&tree), DevtoolsInput::Click);
            assert!(
                inspector.inspect_selected(&tree).is_some(),
                "the click should have selected the hovered view"
            );
        }
    }

    #[test]
    fn capture_write_reports_an_unwritable_path() {
        let request = CaptureRequest {
            path: PathBuf::from("/nonexistent-dir-for-lumina/frame.png"),
            after: Duration::ZERO,
        };
        assert!(matches!(request.write(b"x"), Err(AppLoopError::Capture(_))));
    }
}
