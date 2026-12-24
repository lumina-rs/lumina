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
//! `Inspector` overlay: element bounds, padding and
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
//! # Profiler Overlay
//!
//! Built with the `profiler` feature, the runner owns an F9 performance
//! overlay (frame-time bar chart, FPS, CPU/GPU summary) drawn in the
//! top-right corner above the app's content. Every `AppLoop` app gets it
//! automatically with zero boilerplate; set `LUMINA_PROFILER=1` to open it
//! at startup.
//!
//! ```bash
//! cargo run --release --features profiler --example backdrop_demo
//! ```
//!
//! # Platform scope
//!
//! Native only. The web target does not drive a winit event loop — it runs
//! on `requestAnimationFrame` through `web::LuminaApp` — and the
//! browser already throttles a hidden tab's frame callbacks. The
//! cross-platform pacing primitive is [`FramePacer`]; this convenience
//! runner around it is native.
//!
//! # Headless Capture
//!
//! Pass `--snap <path>` (or set `LUMINA_CAPTURE_PNG=<path>`) and [`AppLoop::run`]
//! renders directly into an offscreen GPU target on a deterministic virtual
//! clock — without creating an event loop or OS window — writes the PNG
//! atomically, and exits. Optional flags control scale (`--scale`), logical
//! viewport size (`--size WxH`), virtual simulation time (`--after-ms`), frame
//! rate (`--fps`), and per-frame PNG sequences (`--video <dir>`), with matching
//! `LUMINA_CAPTURE_*` environment fallbacks. Programmatic callers can use
//! [`AppLoop::render_to_png`] and [`AppLoop::render_to_png_bytes`] directly.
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
//!
//! # Window
//!
//! [`AppLoop::window_attributes`] shapes the window before it exists, and
//! [`EventCx::window`] reaches it afterwards. A borderless panel that floats
//! above other windows and moves when dragged by its body:
//!
//! ```no_run
//! use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
//! use lumina::backend::RenderError;
//! use winit::event::{ElementState, MouseButton, WindowEvent};
//! use winit::window::WindowLevel;
//!
//! struct Panel;
//!
//! impl App for Panel {
//!     fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
//!         if let WindowEvent::MouseInput {
//!             state: ElementState::Pressed,
//!             button: MouseButton::Left,
//!             ..
//!         } = event
//!         {
//!             // Fails only where the platform cannot move windows for an
//!             // app; the panel then stays where it is.
//!             let _ = cx.window.drag_window();
//!         }
//!     }
//!
//!     fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
//!         let clear = wgpu::Color { r: 0.1, g: 0.1, b: 0.12, a: 1.0 };
//!         frame.renderer.frame(clear, frame.time)?.present()?;
//!         Ok(())
//!     }
//! }
//!
//! AppLoop::new("Panel")
//!     .size(780, 56)
//!     .window_attributes(|attrs| {
//!         attrs
//!             .with_decorations(false)
//!             .with_window_level(WindowLevel::AlwaysOnTop)
//!     })
//!     .run(Panel)
//!     .expect("event loop failed");
//! ```

use std::sync::Arc;

use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
#[cfg(feature = "png")]
use winit::dpi::Size;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::backend::{RenderError, Renderer, RendererConfig};
use crate::engine::{DecideInputs, FramePacer, Pace};
use crate::layout::ViewTree;
#[cfg(feature = "devtools")]
use crate::tools::Inspector;

#[cfg(feature = "devtools")]
mod devtools;
#[cfg(feature = "png")]
mod headless;

#[cfg(feature = "png")]
pub use headless::{
    CAPTURE_AFTER_MS_ENV, CAPTURE_PNG_ENV, CAPTURE_SCALE_ENV, CAPTURE_SIZE_ENV, CAPTURE_VIDEO_ENV,
    SnapConfig,
};

/// Errors that end an [`AppLoop::run`] before the window closes normally.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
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
    /// A headless or `--snap` capture could not be produced.
    #[error("frame capture failed: {0}")]
    Capture(String),
}

/// What a frame's render callback needs: the renderer plus this frame's
/// paced timing.
#[non_exhaustive]
pub struct FrameCx<'a, 'window> {
    /// The renderer. Call `renderer.frame(clear, cx.time)?…present()`.
    pub renderer: &'a mut Renderer<'window>,
    /// Seconds of *visible* time (see [`FramePacer::time`]) — pass this as
    /// the `time` argument to [`Renderer::frame`]. Frozen across any
    /// interval the window was hidden, so animations resume in place.
    pub time: f64,
    /// Visible seconds elapsed since the previous rendered frame. Zero on
    /// the first frame and on the frame immediately after a reveal.
    pub dt: f32,
    /// Logical window size in pixels.
    pub width: f32,
    /// Logical window size in pixels.
    pub height: f32,
}

impl FrameCx<'_, '_> {
    /// Frame delta time clamped to `[0.0, 0.1]` seconds (zero if non-finite),
    /// preventing animation jumps after a stall or window pause.
    #[inline]
    pub fn clamped_dt(&self) -> f32 {
        if self.dt.is_finite() {
            self.dt.clamp(0.0, 0.1)
        } else {
            0.0
        }
    }
}

/// What an event callback can do to the loop: reach the window and the
/// renderer, ask to quit, or force a redraw for state the pacer can't observe.
pub struct EventCx<'a, 'window> {
    /// The window, for what the renderer does not cover: moving a borderless
    /// window ([`Window::drag_window`]), showing and hiding it, changing its
    /// level.
    ///
    /// Ask for frames with [`request_frame`](Self::request_frame), not
    /// [`Window::request_redraw`]: the pacer decides when to draw, and a
    /// redraw requested past it renders even while the window is hidden.
    pub window: &'a Window,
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
    /// F12 `Inspector` — the toggle, hover and click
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

    /// Called for every window event but `CloseRequested`, which ends the
    /// loop. `CursorMoved`, `Resized`, and other events that affect rendering
    /// are already fed to the pacer and renderer by the runner; this is for
    /// application logic (key bindings, mode toggles). `RedrawRequested`
    /// arrives here just before [`render`](App::render). The default does
    /// nothing.
    ///
    /// An app with a [`ViewTree`] delivers input to it here with
    /// [`cx.renderer.dispatch_to_tree(tree, event)`](Renderer::dispatch_to_tree),
    /// for every event: the runner has already given the renderer its part,
    /// which `dispatch_event` would repeat.
    ///
    /// An event the inspector consumes (its toggle key, and clicks while it
    /// is enabled, each with its release) never reaches here — while you are
    /// inspecting, clicks select elements rather than driving the app.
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
    window: WindowAttributes,
    app_id: Option<String>,
    renderer_config: RendererConfig,
}

impl AppLoop {
    /// Starts a loop builder with the given window title and a default
    /// 1280×800 size.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            window: WindowAttributes::default()
                .with_title(title)
                .with_inner_size(LogicalSize::new(1280, 800)),
            app_id: None,
            renderer_config: RendererConfig::default(),
        }
    }

    /// Sets the [`RendererConfig`] used to initialize the renderer in both
    /// windowed and headless runs.
    pub fn renderer_config(mut self, config: RendererConfig) -> Self {
        self.renderer_config = config;
        self
    }

    /// Returns the configured logical viewport size in logical pixels.
    #[cfg(feature = "png")]
    pub(crate) fn logical_size(&self) -> (u32, u32) {
        match self.window.inner_size {
            Some(Size::Logical(sz)) => (
                (sz.width.round() as u32).max(1),
                (sz.height.round() as u32).max(1),
            ),
            Some(Size::Physical(sz)) => (sz.width.max(1), sz.height.max(1)),
            None => (1280, 800),
        }
    }

    /// Sets the initial logical window size.
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.window = self.window.with_inner_size(LogicalSize::new(width, height));
        self
    }

    /// Requests a transparent OS window and transparent swapchain surface so
    /// frames cleared with alpha below `1.0` let the desktop show through.
    ///
    /// Configures both the `winit` window (`WindowAttributes::with_transparent`)
    /// and [`RendererConfig::transparent`]. Behind-window OS blur (vibrancy) is
    /// not enabled automatically.
    pub fn transparent(mut self, transparent: bool) -> Self {
        self.window = self.window.with_transparent(transparent);
        self.renderer_config.transparent = transparent;
        self
    }

    /// Requests a wide-gamut output color space such as
    /// [`ColorGamut::DisplayP3`](crate::ColorGamut::DisplayP3) on the window
    /// swapchain (see [`RendererConfig::color_gamut`](crate::RendererConfig::color_gamut)).
    ///
    /// Falls back cleanly to standard sRGB on surfaces that do not advertise
    /// wide-gamut support.
    pub fn color_gamut(mut self, gamut: crate::ColorGamut) -> Self {
        self.renderer_config.color_gamut = gamut;
        self
    }

    /// Shapes the window before it is created: decorations, level, resize
    /// limits, position, and the per-platform extensions such as
    /// `WindowAttributesExtMacOS`.
    ///
    /// `configure` receives the attributes as the builder has them so far —
    /// the title, size, and transparency — and returns the ones the window is
    /// created with, so it, [`size`](Self::size), and
    /// [`transparent`](Self::transparent) apply in the order they are called.
    /// On X11 and Wayland the runner then sets the application id and startup
    /// activation token over them; name the id with [`app_id`](Self::app_id).
    ///
    /// To make the window transparent, prefer [`transparent`](Self::transparent)
    /// (which configures both the OS window and the renderer's swapchain alpha
    /// mode) or also set [`RendererConfig::transparent`] when calling
    /// `WindowAttributes::with_transparent(true)`.
    pub fn window_attributes(
        mut self,
        configure: impl FnOnce(WindowAttributes) -> WindowAttributes,
    ) -> Self {
        self.window = configure(self.window);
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

    /// Renders `app` windowlessly into an offscreen GPU target and writes the
    /// configured PNG (and optional video frames) to disk without creating an
    /// OS window or event loop.
    #[cfg(feature = "png")]
    pub fn render_to_png<A: App>(self, app: A, config: SnapConfig) -> Result<(), AppLoopError> {
        if config.path.is_none() && config.video_dir.is_none() {
            return Err(AppLoopError::Capture(
                "render_to_png requires SnapConfig::path or SnapConfig::video_dir".into(),
            ));
        }
        headless::render_headless(self, app, config, true)?;
        Ok(())
    }

    /// Renders `app` windowlessly into an offscreen GPU target and returns the
    /// encoded PNG bytes in memory without touching the filesystem or creating
    /// a window.
    #[cfg(feature = "png")]
    pub fn render_to_png_bytes<A: App>(
        self,
        app: A,
        config: SnapConfig,
    ) -> Result<Vec<u8>, AppLoopError> {
        headless::render_headless(self, app, config, false)
    }

    /// Runs `app` until the window closes or it asks to exit. Blocks the
    /// calling thread for the lifetime of the window.
    ///
    /// When headless CLI flags (`--snap`, `--video`) or `LUMINA_CAPTURE_*`
    /// environment variables are present (and the `png` feature is enabled),
    /// renders offscreen on a virtual clock, writes the requested outputs, and
    /// exits without creating an OS window.
    pub fn run<A: App>(self, app: A) -> Result<(), AppLoopError> {
        #[cfg(feature = "png")]
        if let Some(snap) = SnapConfig::from_args_and_env()? {
            headless::render_headless(self, app, snap, true)?;
            return Ok(());
        }
        let event_loop = EventLoop::new()?;
        event_loop.set_control_flow(ControlFlow::Wait);
        let task_proxy = event_loop.create_proxy();
        crate::set_task_waker(Some(Arc::new(move || {
            let _ = task_proxy.send_event(());
        })));
        let mut runner = Runner {
            config: self,
            window: None,
            renderer: None,
            pacer: None,
            app,
            last_time: 0.0,
            rendering: false,
            error: None,
            #[cfg(feature = "devtools")]
            inspector: Inspector::new(),
            #[cfg(feature = "devtools")]
            devtools_held: devtools::HeldPresses::default(),
            #[cfg(feature = "profiler")]
            profiler_visible: profiler_env_enabled(),
            #[cfg(feature = "profiler")]
            profiler_key_held: false,
        };
        event_loop.run_app(&mut runner)?;
        crate::set_task_waker(None);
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
    last_time: f64,
    /// Re-entrancy guard: macOS can fire `frameDidChange:` during a render.
    rendering: bool,
    /// Set if renderer init fails; surfaced from `run`.
    error: Option<AppLoopError>,
    /// The F12 overlay. Inert until the app exposes a tree through
    /// [`App::view_tree`] and the user presses the toggle.
    #[cfg(feature = "devtools")]
    inspector: Inspector,
    #[cfg(feature = "devtools")]
    devtools_held: devtools::HeldPresses,
    /// The F9 profiler overlay. Active for every `AppLoop` app when built
    /// with the `profiler` feature.
    #[cfg(feature = "profiler")]
    profiler_visible: bool,
    #[cfg(feature = "profiler")]
    profiler_key_held: bool,
}

#[cfg(feature = "profiler")]
fn profiler_env_enabled() -> bool {
    std::env::var("LUMINA_PROFILER").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

impl<A: App> Runner<A> {
    /// Feeds `decide()` and applies the result to the event loop.
    fn schedule(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        };
        // This runner owns no spring/timer engine, so `animations_active`
        // (spring/timer liveness) is never set here. The one frame driver
        // beyond latched input/resize/requests is the app declaring itself
        // animating — a continuous, time-driven redraw the pacer gates on
        // visibility like any other.
        let now = Instant::now();
        let animated_deadline = self
            .renderer
            .as_ref()
            .and_then(|r| r.next_animated_texture_wake())
            .map(|d| now + d);
        let (redraw, control) = control_flow_for(pacer.decide(
            now,
            DecideInputs {
                animations_active: false,
                has_continuous: self.app.is_animating(),
                external_deadline: animated_deadline,
            },
        ));
        event_loop.set_control_flow(control);
        if redraw {
            window.request_redraw();
        }
    }
}

impl<A: App> ApplicationHandler for Runner<A> {
    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_suspended(Instant::now());
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.release_surface();
        }
        self.window = None;
        event_loop.set_control_flow(ControlFlow::Wait);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let app_id = self.config.app_id.clone().or_else(executable_name);
        let attrs = crate::platform::winit::apply_desktop_identity(
            self.config.window.clone(),
            event_loop,
            app_id.as_deref(),
        );

        if let Some(renderer) = self.renderer.as_mut() {
            match renderer.resume_window(attrs, event_loop) {
                Ok(window) => {
                    if let Some(pacer) = self.pacer.as_mut() {
                        pacer.observe_resumed(Instant::now());
                    }
                    window.request_redraw();
                    self.window = Some(window);
                }
                Err(err) => {
                    self.error = Some(match err {
                        RenderError::WindowCreation(err) => AppLoopError::WindowCreation(err),
                        err => err.into(),
                    });
                    event_loop.exit();
                }
            }
            return;
        }

        let (mut renderer, window) = match pollster::block_on(Renderer::create_window_with_config(
            attrs,
            event_loop,
            self.config.renderer_config.clone(),
        )) {
            Ok(created) => created,
            Err(err) => {
                self.error = Some(match err {
                    RenderError::WindowCreation(err) => AppLoopError::WindowCreation(err),
                    err => err.into(),
                });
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
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.handle_window_event(&event);
        }

        if let WindowEvent::CloseRequested = event {
            event_loop.exit();
            return;
        }

        let (Some(window), Some(renderer), Some(pacer)) = (
            self.window.as_deref(),
            self.renderer.as_mut(),
            self.pacer.as_mut(),
        ) else {
            return;
        };

        // Developer tooling sees input first: it owns its toggle keys, and
        // while the inspector is enabled a click selects rather than clicks through.
        #[cfg(feature = "profiler")]
        if let WindowEvent::KeyboardInput {
            event: key_event, ..
        } = &event
            && key_event.physical_key
                == winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::F9)
        {
            if key_event.state.is_pressed() {
                if !self.profiler_key_held {
                    self.profiler_key_held = true;
                    self.profiler_visible = !self.profiler_visible;
                    pacer.activity().request_frame();
                }
            } else {
                self.profiler_key_held = false;
            }
            return;
        }

        #[cfg(feature = "devtools")]
        if let Some(input) = devtools::decode(&event, renderer)
            && devtools::apply(
                &mut self.inspector,
                &mut self.devtools_held,
                self.app.view_tree(),
                input,
            )
        {
            // The overlay changed, and nothing else about the frame did —
            // the pacer would otherwise idle right through it.
            pacer.activity().request_frame();
            return;
        }

        let mut exit = false;
        let mut frame_requested = false;
        let mut cx = EventCx {
            window,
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
            return;
        }

        // The app sees the event before rendering it, so what it dispatches
        // for it (cursor/IME catch-up or resize handling) applies before this
        // frame. On `Resized`, render synchronously so AppKit's live-resize
        // CATransaction and Wayland's configure/ack commit receive a frame at
        // the exact new size on the same display refresh.
        match event {
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 && !self.rendering => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.sync_live_resize();
                }
                if let Some(pacer) = self.pacer.as_mut() {
                    pacer.activity().clear_pending();
                }
                self.draw(now);
            }
            WindowEvent::RedrawRequested if !self.rendering => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.sync_live_resize();
                }
                self.draw(now);
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: ()) {
        let completed = crate::drain_async_tasks();
        if completed > 0
            && let Some(window) = self.window.as_ref()
        {
            window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Restore pipelined presentation as soon as an interactive live-resize
        // modal loop exits (no `Resized` event fires on mouse release).
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.sync_live_resize();
        }
        let completed = crate::drain_async_tasks();
        if completed > 0
            && let Some(window) = self.window.as_ref()
        {
            window.request_redraw();
        }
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
            (time - self.last_time).max(0.0) as f32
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
        #[cfg(feature = "profiler")]
        {
            if self.profiler_visible {
                const PROFILER_MARGIN: f32 = 12.0;
                let target_fps = self
                    .window
                    .as_ref()
                    .and_then(|win| win.current_monitor())
                    .and_then(|mon| mon.refresh_rate_millihertz())
                    .map(|mh| mh as f32 / 1000.0)
                    .filter(|&fps| fps >= 1.0)
                    .unwrap_or(60.0);
                let cap = renderer.compositor().profiler().history().capacity();
                let overlay_w = crate::compositor::profiler::overlay::overlay_width(cap);
                let x = if width > overlay_w + PROFILER_MARGIN * 2.0 {
                    width - overlay_w - PROFILER_MARGIN
                } else {
                    PROFILER_MARGIN
                };
                renderer.push_profiler_overlay([x, PROFILER_MARGIN], target_fps, 1000.0);
            }
            renderer.begin_profiler_frame();
        }
        let _frame_span = crate::trace_frame_span(
            renderer.compositor().frame_number(),
            width.max(0.0) as u32,
            height.max(0.0) as u32,
        )
        .entered();
        let mut frame = FrameCx {
            renderer,
            time,
            dt,
            width,
            height,
        };
        self.rendering = true;
        let result = self.app.render(&mut frame);
        self.rendering = false;
        drop(_frame_span);

        pacer.observe_frame_result(&result, now);

        if let Err(err) = result {
            match err {
                // Transient/expected: hidden window (inference), lost or
                // reconfiguring surface. The renderer recovers on the next
                // frame; the pacer has already recorded any occlusion.
                RenderError::SurfaceOccluded
                | RenderError::SurfaceDetached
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
    use winit::dpi::Size;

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

    fn logical(width: f64, height: f64) -> Option<Size> {
        Some(Size::Logical(LogicalSize::new(width, height)))
    }

    #[test]
    fn builder_titles_and_sizes_the_window_by_default() {
        let window = AppLoop::new("Demo").window;
        assert_eq!(window.title, "Demo");
        assert_eq!(window.inner_size, logical(1280.0, 800.0));
        assert!(window.decorations);
    }

    #[test]
    fn window_attributes_build_on_the_title_and_size() {
        let window = AppLoop::new("Panel")
            .size(780, 56)
            .window_attributes(|attrs| attrs.with_decorations(false))
            .window;
        assert_eq!(window.title, "Panel");
        assert_eq!(window.inner_size, logical(780.0, 56.0));
        assert!(!window.decorations);
    }

    #[test]
    fn size_and_window_attributes_apply_in_call_order() {
        let sized_last = AppLoop::new("Demo")
            .window_attributes(|attrs| attrs.with_inner_size(LogicalSize::new(10, 10)))
            .size(780, 56)
            .window;
        assert_eq!(sized_last.inner_size, logical(780.0, 56.0));

        let configured_last = AppLoop::new("Demo")
            .size(780, 56)
            .window_attributes(|attrs| attrs.with_inner_size(LogicalSize::new(10, 10)))
            .window;
        assert_eq!(configured_last.inner_size, logical(10.0, 10.0));
    }
}
