//! A classic Breakout game built with Lumina.
//!
//! Demonstrates real-time game rendering using Lumina's quad-based pipeline:
//! per-frame physics, keyboard/mouse input, AABB collision detection, and
//! text rendering for HUD elements.
//!
//! Controls:
//! - Arrow keys / A,D: Move paddle
//! - Mouse: Move paddle (tracks cursor x)
//! - Space: Launch ball / restart after game over
//! - Q/Escape: Quit

use std::sync::Arc;

use web_time::Instant;

use lumina::{Color, Quad, Renderer, Shape, Style};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const WINDOW_W: f32 = 800.0;
const WINDOW_H: f32 = 600.0;

const PADDLE_W: f32 = 100.0;
const PADDLE_H: f32 = 14.0;
const PADDLE_Y: f32 = WINDOW_H - 40.0;
const PADDLE_SPEED: f32 = 500.0;
const PADDLE_RADIUS: f32 = 7.0;

const BALL_SIZE: f32 = 12.0;
const BALL_SPEED: f32 = 350.0;

const BRICK_COLS: usize = 10;
const BRICK_ROWS: usize = 6;
const BRICK_W: f32 = 64.0;
const BRICK_H: f32 = 20.0;
const BRICK_PAD: f32 = 6.0;
const BRICK_RADIUS: f32 = 4.0;
const BRICK_TOP: f32 = 60.0;

const STARTING_LIVES: u32 = 3;

// ---------------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------------

const BG_COLOR: Color = Color::rgb(12, 12, 20);

const PADDLE_COLOR: Color = Color::rgb(200, 220, 255);

const BALL_COLOR: Color = Color::rgb(255, 255, 255);

const WALL_COLOR: Color = Color::rgb(40, 42, 54);

const ROW_COLORS: [Color; BRICK_ROWS] = [
    Color::rgb(255, 85, 85),
    Color::rgb(255, 150, 50),
    Color::rgb(255, 220, 50),
    Color::rgb(80, 250, 123),
    Color::rgb(80, 200, 255),
    Color::rgb(180, 130, 255),
];

// ---------------------------------------------------------------------------
// Game state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// Ball stuck to paddle, waiting for launch.
    Ready,
    /// Ball in play.
    Playing,
    /// All bricks cleared.
    Won,
    /// No lives remaining.
    GameOver,
}

struct Ball {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
}

struct Brick {
    x: f32,
    y: f32,
    alive: bool,
    row: usize,
}

struct Game {
    paddle_x: f32,
    ball: Ball,
    bricks: Vec<Brick>,
    score: u32,
    lives: u32,
    phase: Phase,
    /// Keyboard-driven paddle movement: -1 left, 0 still, +1 right.
    paddle_dir: f32,
    /// Mouse x in logical pixels (None until first CursorMoved).
    mouse_x: Option<f32>,
    /// Whether the paddle is being driven by mouse this frame.
    using_mouse: bool,
}

impl Game {
    fn new() -> Self {
        let bricks = Self::create_bricks();
        let paddle_x = (WINDOW_W - PADDLE_W) / 2.0;
        Self {
            paddle_x,
            ball: Ball {
                x: paddle_x + PADDLE_W / 2.0 - BALL_SIZE / 2.0,
                y: PADDLE_Y - BALL_SIZE - 1.0,
                vx: 0.0,
                vy: 0.0,
            },
            bricks,
            score: 0,
            lives: STARTING_LIVES,
            phase: Phase::Ready,
            paddle_dir: 0.0,
            mouse_x: None,
            using_mouse: false,
        }
    }

    fn create_bricks() -> Vec<Brick> {
        let grid_w = BRICK_COLS as f32 * (BRICK_W + BRICK_PAD) - BRICK_PAD;
        let offset_x = (WINDOW_W - grid_w) / 2.0;
        let mut bricks = Vec::with_capacity(BRICK_COLS * BRICK_ROWS);
        for row in 0..BRICK_ROWS {
            for col in 0..BRICK_COLS {
                bricks.push(Brick {
                    x: offset_x + col as f32 * (BRICK_W + BRICK_PAD),
                    y: BRICK_TOP + row as f32 * (BRICK_H + BRICK_PAD),
                    alive: true,
                    row,
                });
            }
        }
        bricks
    }

    fn reset(&mut self) {
        self.bricks = Self::create_bricks();
        self.score = 0;
        self.lives = STARTING_LIVES;
        self.reset_ball();
    }

    fn reset_ball(&mut self) {
        self.phase = Phase::Ready;
        self.ball.vx = 0.0;
        self.ball.vy = 0.0;
        self.stick_ball_to_paddle();
    }

    fn stick_ball_to_paddle(&mut self) {
        self.ball.x = self.paddle_x + PADDLE_W / 2.0 - BALL_SIZE / 2.0;
        self.ball.y = PADDLE_Y - BALL_SIZE - 1.0;
    }

    fn launch(&mut self) {
        if self.phase == Phase::Ready {
            // Deflect slightly based on where the paddle is — centered paddle
            // launches straight up, off-center paddles angle the ball.
            let offset = (self.paddle_x + PADDLE_W / 2.0 - WINDOW_W / 2.0) / WINDOW_W;
            let angle = offset * 0.8; // small deflection in radians
            self.ball.vx = BALL_SPEED * angle.sin();
            self.ball.vy = -BALL_SPEED * angle.cos();
            self.phase = Phase::Playing;
        }
    }

    fn update(&mut self, dt: f32, window_w: f32) {
        // --- Paddle movement ---
        if self.using_mouse {
            if let Some(mx) = self.mouse_x {
                self.paddle_x = (mx - PADDLE_W / 2.0).clamp(0.0, window_w - PADDLE_W);
            }
        } else {
            self.paddle_x += self.paddle_dir * PADDLE_SPEED * dt;
            self.paddle_x = self.paddle_x.clamp(0.0, window_w - PADDLE_W);
        }

        if self.phase == Phase::Ready {
            self.stick_ball_to_paddle();
            return;
        }
        if self.phase != Phase::Playing {
            return;
        }

        // --- Ball movement ---
        self.ball.x += self.ball.vx * dt;
        self.ball.y += self.ball.vy * dt;

        // Wall collisions (left/right/top)
        if self.ball.x <= 0.0 {
            self.ball.x = 0.0;
            self.ball.vx = self.ball.vx.abs();
        }
        if self.ball.x + BALL_SIZE >= window_w {
            self.ball.x = window_w - BALL_SIZE;
            self.ball.vx = -self.ball.vx.abs();
        }
        if self.ball.y <= 0.0 {
            self.ball.y = 0.0;
            self.ball.vy = self.ball.vy.abs();
        }

        // Bottom — lose a life
        if self.ball.y + BALL_SIZE >= WINDOW_H {
            self.lives = self.lives.saturating_sub(1);
            if self.lives == 0 {
                self.phase = Phase::GameOver;
            } else {
                self.reset_ball();
            }
            return;
        }

        // --- Paddle collision ---
        if self.ball.vy > 0.0 {
            let bx = self.ball.x + BALL_SIZE / 2.0;
            let by = self.ball.y + BALL_SIZE;
            if by >= PADDLE_Y
                && by <= PADDLE_Y + PADDLE_H
                && bx >= self.paddle_x
                && bx <= self.paddle_x + PADDLE_W
            {
                // Reflect with angle based on hit position.
                let hit = (bx - self.paddle_x) / PADDLE_W; // 0..1
                let angle = (hit - 0.5) * 1.2; // ±0.6 radians
                let speed = (self.ball.vx * self.ball.vx + self.ball.vy * self.ball.vy).sqrt();
                self.ball.vx = speed * angle.sin();
                self.ball.vy = -speed * angle.cos().abs();
                self.ball.y = PADDLE_Y - BALL_SIZE - 0.1;
            }
        }

        // --- Brick collisions ---
        let bx = self.ball.x;
        let by = self.ball.y;
        let bw = BALL_SIZE;
        let bh = BALL_SIZE;
        let mut hit_any = false;

        for brick in &mut self.bricks {
            if !brick.alive {
                continue;
            }
            // AABB overlap test
            if bx + bw > brick.x
                && bx < brick.x + BRICK_W
                && by + bh > brick.y
                && by < brick.y + BRICK_H
            {
                brick.alive = false;
                hit_any = true;

                // Points: higher rows (closer to top) are worth more.
                self.score += (BRICK_ROWS - brick.row) as u32 * 10;

                // Determine reflection axis by overlap depth.
                let overlap_left = (bx + bw) - brick.x;
                let overlap_right = (brick.x + BRICK_W) - bx;
                let overlap_top = (by + bh) - brick.y;
                let overlap_bottom = (brick.y + BRICK_H) - by;
                let min_x = overlap_left.min(overlap_right);
                let min_y = overlap_top.min(overlap_bottom);

                if min_x < min_y {
                    self.ball.vx = -self.ball.vx;
                } else {
                    self.ball.vy = -self.ball.vy;
                }
                // Only process one brick collision per frame.
                break;
            }
        }

        if hit_any && self.bricks.iter().all(|b| !b.alive) {
            self.phase = Phase::Won;
        }
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn build_quads(game: &Game, width: f32, height: f32, time: f32) -> Vec<Quad> {
    let mut q = Vec::with_capacity(4 + game.bricks.len() + 10);

    // Background
    q.push(
        Quad::new()
            .at(0.0, 0.0)
            .size(width, height)
            .color(BG_COLOR),
    );

    // Subtle top/side walls
    q.push(Quad::new().at(0.0, 0.0).size(width, 2.0).color(WALL_COLOR));
    q.push(Quad::new().at(0.0, 0.0).size(2.0, height).color(WALL_COLOR));
    q.push(
        Quad::new()
            .at(width - 2.0, 0.0)
            .size(2.0, height)
            .color(WALL_COLOR),
    );

    // Bricks
    for brick in &game.bricks {
        if !brick.alive {
            continue;
        }
        let row_color = ROW_COLORS[brick.row];
        q.push(
            Quad::new()
                .at(brick.x, brick.y)
                .size(BRICK_W, BRICK_H)
                .color(row_color)
                .corner_radius(BRICK_RADIUS)
                .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [0.0, 2.0]),
        );
    }

    // Paddle
    let paddle_glow = (time * 3.0).sin() * 0.08 + 0.15;
    q.push(
        Quad::new()
            .at(game.paddle_x, PADDLE_Y)
            .size(PADDLE_W, PADDLE_H)
            .color(PADDLE_COLOR)
            .corner_radius(PADDLE_RADIUS)
            .shadow(
                10.0,
                Color::srgba(0.5, 0.6, 1.0, paddle_glow),
                [0.0, 0.0],
            ),
    );

    // Ball
    if game.phase == Phase::Playing || game.phase == Phase::Ready {
        q.push(
            Quad::new()
                .at(game.ball.x, game.ball.y)
                .size(BALL_SIZE, BALL_SIZE)
                .with_style(
                    Style::new()
                        .shape(Shape::Ellipse)
                        .background(BALL_COLOR)
                        .shadow(8.0, Color::srgba(1.0, 1.0, 1.0, 0.4), [0.0, 0.0]),
                ),
        );
    }

    q
}

// ---------------------------------------------------------------------------
// Application
// ---------------------------------------------------------------------------

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer<'static>>,
    start_time: Instant,
    last_frame: Instant,
    game: Game,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            start_time: Instant::now(),
            last_frame: Instant::now(),
            game: Game::new(),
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
                        .with_title("Lumina — Breakout")
                        .with_inner_size(winit::dpi::LogicalSize::new(
                            WINDOW_W as u32,
                            WINDOW_H as u32,
                        ))
                        .with_resizable(false),
                )
                .expect("failed to create window"),
        );
        let size = window.inner_size();

        let renderer = pollster::block_on(Renderer::from_arc_window(
            window.clone(),
            size.width,
            size.height,
            event_loop,
        ))
        .expect("failed to create renderer");

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.start_time = Instant::now();
        self.last_frame = Instant::now();

        println!("Lumina v{} — Breakout", lumina::VERSION);
        println!("Arrow keys / A,D to move · Space to launch · Q/Escape to quit");
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),

            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state.is_pressed();
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) if pressed => {
                        event_loop.exit();
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft | KeyCode::KeyA) => {
                        self.game.using_mouse = false;
                        self.game.paddle_dir = if pressed { -1.0 } else { 0.0 };
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight | KeyCode::KeyD) => {
                        self.game.using_mouse = false;
                        self.game.paddle_dir = if pressed { 1.0 } else { 0.0 };
                    }
                    PhysicalKey::Code(KeyCode::Space) if pressed => {
                        match self.game.phase {
                            Phase::Ready => self.game.launch(),
                            Phase::Won | Phase::GameOver => self.game.reset(),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                if let Some(renderer) = &self.renderer {
                    let scale = renderer.size().0 / renderer.physical_size().0 as f32;
                    self.game.mouse_x = Some(position.x as f32 * scale);
                    self.game.using_mouse = true;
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
                let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
                self.last_frame = now;
                let time = self.start_time.elapsed().as_secs_f32();

                let (w, h) = renderer.size();
                self.game.update(dt, w);

                // --- Build quads ---
                let quads = build_quads(&self.game, w, h, time);

                // --- Queue HUD text ---
                renderer
                    .text(&format!("SCORE: {}", self.game.score))
                    .at(16.0, 12.0)
                    .size(20.0)
                    .color(Color::WHITE)
                    .queue();

                // Lives as hearts
                let lives_str: String = (0..self.game.lives).map(|_| '\u{2665}').collect();
                renderer
                    .text(&format!("LIVES: {lives_str}"))
                    .at(w - 160.0, 12.0)
                    .size(20.0)
                    .color(Color::srgba(1.0, 0.4, 0.4, 1.0))
                    .queue();

                // Phase banners
                match self.game.phase {
                    Phase::Ready => {
                        renderer
                            .text("SPACE to launch")
                            .at(w / 2.0 - 90.0, h / 2.0 + 40.0)
                            .size(22.0)
                            .color(Color::srgba(1.0, 1.0, 1.0, 0.6 + (time * 2.5).sin() * 0.4))
                            .queue();
                    }
                    Phase::Won => {
                        renderer
                            .text("YOU WIN!")
                            .at(w / 2.0 - 80.0, h / 2.0 - 30.0)
                            .size(48.0)
                            .color(Color::rgb(80, 250, 123))
                            .queue();
                        renderer
                            .text("SPACE to play again")
                            .at(w / 2.0 - 110.0, h / 2.0 + 30.0)
                            .size(22.0)
                            .color(Color::srgba(1.0, 1.0, 1.0, 0.7))
                            .queue();
                    }
                    Phase::GameOver => {
                        renderer
                            .text("GAME OVER")
                            .at(w / 2.0 - 100.0, h / 2.0 - 30.0)
                            .size(48.0)
                            .color(Color::rgb(255, 85, 85))
                            .queue();
                        renderer
                            .text(&format!("Final score: {}", self.game.score))
                            .at(w / 2.0 - 90.0, h / 2.0 + 30.0)
                            .size(22.0)
                            .color(Color::srgba(1.0, 1.0, 1.0, 0.7))
                            .queue();
                        renderer
                            .text("SPACE to restart")
                            .at(w / 2.0 - 95.0, h / 2.0 + 60.0)
                            .size(20.0)
                            .color(Color::srgba(1.0, 1.0, 1.0, 0.5))
                            .queue();
                    }
                    Phase::Playing => {}
                }

                // --- Render ---
                let result = renderer
                    .frame(
                        wgpu::Color {
                            r: 0.047,
                            g: 0.047,
                            b: 0.078,
                            a: 1.0,
                        },
                        time,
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
    let event_loop = EventLoop::new().expect("failed to create event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("event loop failed");
}
