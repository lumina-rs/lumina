//! Perspective Fold — the Ubuntu Unity launcher "conveyor belt"
//!
//! More icons than fit vertically: instead of scrolling, the icons at the
//! top and bottom **fold back into the screen in 3D**, foreshortened toward
//! one shared vanishing point. Moving the pointer along the strip rolls the
//! belt — icons near the pointer unfold flat while icons at the far ends
//! roll away.
//!
//! ## The primitive
//!
//! A perspective camera projects 3D-rotated quads toward a vanishing point
//! (CSS `perspective` on a container + `rotateX` on children):
//!
//! ```ignore
//! // ViewTree path — the container declares the camera, children rotate:
//! let launcher = View::new()
//!     .with_style(|s| s.perspective(900.0))       // camera distance (px)
//!     .child(icon.with_style(|s| s.rotation_3d(Rotation3D::rotate_x(60.0))));
//!
//! // Direct-quad path (this example) — attach the resolved camera by hand:
//! let icon = Quad::new()
//!     .rotation_3d(Rotation3D::rotate_x(60.0))
//!     .camera(PerspectiveCamera { distance: 900.0, vanishing_point });
//! ```
//!
//! Every icon shares ONE camera, so the whole strip reads as a single 3D
//! surface — per-icon vanishing points would shatter the illusion.
//!
//! Controls:
//! - **Move the pointer vertically** over the strip to roll the belt
//! - **Q/Escape**: Quit

use std::sync::Arc;
use std::time::Instant;

use lumina::math::spring_step;
use lumina::{Color, PerspectiveCamera, Quad, Renderer, Rotation3D};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const WINDOW_WIDTH: u32 = 420;
const WINDOW_HEIGHT: u32 = 780;

const ICON_COUNT: usize = 16;
const ICON_SIZE: f32 = 56.0;
const ICON_GAP: f32 = 10.0;
const STRIP_X: f32 = 24.0;
const STRIP_PAD: f32 = 14.0;
/// Camera distance in px — the CSS `perspective` value for the strip.
const CAMERA_DISTANCE: f32 = 900.0;
/// Icons within this many slots of the focus stay completely flat.
const FLAT_RADIUS: f32 = 2.0;
/// Hard cap on the fold, shy of edge-on.
const MAX_FOLD_DEG: f32 = 78.0;

/// Fold angle (degrees, unsigned) for an icon `dist` slots from the focus,
/// with `strength` scaling how fast the fold ramps past the flat window.
fn fold_angle(dist: f32, strength: f32) -> f32 {
    ((dist - FLAT_RADIUS).max(0.0) * strength).min(MAX_FOLD_DEG)
}

/// Vertical space the strip occupies when each icon `i` folds by
/// `fold_angle(|i - focus|, strength)`: a folded icon contributes its
/// projected height `size·cos(θ)`.
fn strip_height(focus: f32, strength: f32) -> f32 {
    (0..ICON_COUNT)
        .map(|i| {
            let theta = fold_angle((i as f32 - focus).abs(), strength).to_radians();
            ICON_SIZE * theta.cos()
        })
        .sum::<f32>()
        + ICON_GAP * (ICON_COUNT - 1) as f32
}

/// Solves the Unity fold constraint: find the fold strength (degrees per
/// slot) that makes the belt exactly fill the available height. Flat icons
/// near the focus stay flat; everything else folds just enough to fit.
fn solve_fold_strength(focus: f32, available: f32) -> f32 {
    if strip_height(focus, 0.0) <= available {
        return 0.0; // Everything fits flat — no fold needed.
    }
    let (mut lo, mut hi) = (0.0f32, 90.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if strip_height(focus, mid) > available {
            lo = mid; // Still too tall — fold harder.
        } else {
            hi = mid;
        }
    }
    hi
}

/// Icon accent colors — a hue wheel so each slot reads distinctly.
fn icon_color(i: usize) -> Color {
    let hue = i as f32 / ICON_COUNT as f32 * std::f32::consts::TAU;
    let r = 0.55 + 0.42 * hue.cos();
    let g = 0.55 + 0.42 * (hue + 2.094).cos();
    let b = 0.55 + 0.42 * (hue + 4.189).cos();
    Color::srgba(
        r.clamp(0.08, 0.97),
        g.clamp(0.08, 0.97),
        b.clamp(0.08, 0.97),
        1.0,
    )
}

fn create_quads(height: f32, focus: f32) -> Vec<Quad> {
    let mut quads = Vec::with_capacity(ICON_COUNT + 1);

    // The strip background — an ordinary flat quad, no camera.
    quads.push(
        Quad::new()
            .at(STRIP_X - STRIP_PAD, 0.0)
            .z(0.1)
            .size(ICON_SIZE + STRIP_PAD * 2.0, height)
            .color(Color::srgba(0.09, 0.09, 0.12, 0.96))
            .corner_radius(0.0),
    );

    // ONE camera for the whole strip: distance like CSS perspective(900px),
    // vanishing point at the strip's center. This is what a ViewTree gets
    // automatically from `Style::perspective(900.0)` on the container.
    let camera = PerspectiveCamera {
        distance: CAMERA_DISTANCE,
        vanishing_point: [STRIP_X + ICON_SIZE * 0.5, height * 0.5],
    };

    let available = height - STRIP_PAD * 2.0;
    let strength = solve_fold_strength(focus, available);

    // Lay the belt out by accumulating projected heights, centered when it
    // underfills, pinned to the padding when the fold makes it exact-fit.
    let total = strip_height(focus, strength);
    let mut y = STRIP_PAD + ((available - total) * 0.5).max(0.0);

    for i in 0..ICON_COUNT {
        let offset = i as f32 - focus;
        let theta_deg = fold_angle(offset.abs(), strength);
        // Above the focus the top edge recedes (+rotate_x, CSS convention);
        // below it the bottom edge recedes. One coherent roll.
        let signed_deg = if offset < 0.0 { theta_deg } else { -theta_deg };
        let projected = ICON_SIZE * theta_deg.to_radians().cos();

        // The quad keeps its layout size; the *rotation* is what shrinks it
        // on screen. Position it so its projected extent sits at `y`.
        let quad_y = y + (projected - ICON_SIZE) * 0.5;
        quads.push(
            Quad::new()
                .at(STRIP_X, quad_y)
                .z(0.2)
                .size(ICON_SIZE, ICON_SIZE)
                .color(icon_color(i))
                .corner_radius(14.0)
                .rotation_3d(Rotation3D::rotate_x(signed_deg))
                .camera(camera),
        );

        y += projected + ICON_GAP;
    }

    quads
}

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    last_frame: Instant,
    /// Belt focus in icon slots, spring-smoothed toward the pointer.
    focus: f32,
    focus_velocity: f32,
    focus_target: f32,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            last_frame: Instant::now(),
            focus: ICON_COUNT as f32 * 0.5,
            focus_velocity: 0.0,
            focus_target: ICON_COUNT as f32 * 0.5,
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    WindowAttributes::default()
                        .with_title("Lumina - Perspective Fold")
                        .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT)),
                )
                .unwrap(),
        );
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
        self.last_frame = Instant::now();

        println!("Lumina v{} - Perspective Fold", lumina::VERSION);
        println!("Move the pointer vertically over the strip to roll the belt.");
        println!("Press Q or Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) = event.physical_key {
                    event_loop.exit();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(renderer) = &self.renderer {
                    let (_, y) = renderer.to_logical(position.x as f32, position.y as f32);
                    let (_, h) = renderer.size();
                    // Map pointer height onto belt slots: top of the window
                    // focuses the first icon, bottom the last.
                    self.focus_target = (y / h.max(1.0)).clamp(0.0, 1.0) * (ICON_COUNT - 1) as f32;
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let now = Instant::now();
                let dt = (now - self.last_frame).as_secs_f32().min(0.1);
                self.last_frame = now;

                // Spring the focus toward the pointer — the belt "rolls".
                (self.focus, self.focus_velocity) = spring_step(
                    self.focus,
                    self.focus_velocity,
                    self.focus_target,
                    170.0,
                    1.0,
                    dt,
                );

                let (_, h) = renderer.size();
                let quads = create_quads(h, self.focus);

                let result = renderer
                    .frame(
                        wgpu::Color {
                            r: 0.13,
                            g: 0.12,
                            b: 0.16,
                            a: 1.0,
                        },
                        now.elapsed().as_secs_f32(),
                    )
                    .map(|frame| frame.quads(&quads).present());

                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("Render error: {e}"),
                    Err(e) => eprintln!("Frame error: {e}"),
                }

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(ref window) = self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
