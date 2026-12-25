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

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Quad, Shape, Style};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const DEFAULT_WINDOW_W: f32 = 800.0;
const DEFAULT_WINDOW_H: f32 = 600.0;

const PADDLE_W: f32 = 100.0;
const PADDLE_H: f32 = 14.0;
const PADDLE_BOTTOM_MARGIN: f32 = 46.0;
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
    col: usize,
    row: usize,
    alive: bool,
}

impl Brick {
    fn rect(&self, window_w: f32) -> (f32, f32) {
        let grid_w = BRICK_COLS as f32 * (BRICK_W + BRICK_PAD) - BRICK_PAD;
        let offset_x = (window_w - grid_w) / 2.0;
        let x = offset_x + self.col as f32 * (BRICK_W + BRICK_PAD);
        let y = BRICK_TOP + self.row as f32 * (BRICK_H + BRICK_PAD);
        (x, y)
    }
}

fn paddle_y(window_h: f32) -> f32 {
    (window_h - PADDLE_BOTTOM_MARGIN).max(BRICK_TOP + 100.0)
}

struct Game {
    width: f32,
    height: f32,
    paddle_x: f32,
    ball: Ball,
    bricks: Vec<Brick>,
    score: u32,
    lives: u32,
    phase: Phase,
    left_held: bool,
    right_held: bool,
    /// Mouse x in logical pixels (None until first CursorMoved).
    mouse_x: Option<f32>,
    /// Whether the paddle is being driven by mouse this frame.
    using_mouse: bool,
}

impl Game {
    fn new() -> Self {
        let bricks = Self::create_bricks();
        let paddle_x = (DEFAULT_WINDOW_W - PADDLE_W) / 2.0;
        Self {
            width: DEFAULT_WINDOW_W,
            height: DEFAULT_WINDOW_H,
            paddle_x,
            ball: Ball {
                x: paddle_x + PADDLE_W / 2.0 - BALL_SIZE / 2.0,
                y: paddle_y(DEFAULT_WINDOW_H) - BALL_SIZE - 1.0,
                vx: 0.0,
                vy: 0.0,
            },
            bricks,
            score: 0,
            lives: STARTING_LIVES,
            phase: Phase::Ready,
            left_held: false,
            right_held: false,
            mouse_x: None,
            using_mouse: false,
        }
    }

    fn create_bricks() -> Vec<Brick> {
        let mut bricks = Vec::with_capacity(BRICK_COLS * BRICK_ROWS);
        for row in 0..BRICK_ROWS {
            for col in 0..BRICK_COLS {
                bricks.push(Brick {
                    col,
                    row,
                    alive: true,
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
        self.ball.y = paddle_y(self.height) - BALL_SIZE - 1.0;
    }

    fn launch(&mut self) {
        if self.phase == Phase::Ready {
            // Deflect slightly based on where the paddle is — centered paddle
            // launches straight up, off-center paddles angle the ball.
            let offset = (self.paddle_x + PADDLE_W / 2.0 - self.width / 2.0) / self.width.max(1.0);
            let angle = offset * 0.8; // small deflection in radians
            self.ball.vx = BALL_SPEED * angle.sin();
            self.ball.vy = -BALL_SPEED * angle.cos();
            self.phase = Phase::Playing;
        }
    }

    fn update(&mut self, dt: f32, window_w: f32, window_h: f32) {
        self.width = window_w;
        self.height = window_h;
        let py = paddle_y(window_h);

        // --- Paddle movement ---
        if self.using_mouse {
            if let Some(mx) = self.mouse_x {
                self.paddle_x = (mx - PADDLE_W / 2.0).clamp(0.0, (window_w - PADDLE_W).max(0.0));
            }
        } else {
            let paddle_dir = (self.right_held as i32 - self.left_held as i32) as f32;
            self.paddle_x += paddle_dir * PADDLE_SPEED * dt;
            self.paddle_x = self.paddle_x.clamp(0.0, (window_w - PADDLE_W).max(0.0));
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
            self.ball.x = (window_w - BALL_SIZE).max(0.0);
            self.ball.vx = -self.ball.vx.abs();
        }
        if self.ball.y <= 0.0 {
            self.ball.y = 0.0;
            self.ball.vy = self.ball.vy.abs();
        }

        // Bottom — lose a life
        if self.ball.y + BALL_SIZE >= window_h {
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
            if (py..=py + PADDLE_H).contains(&by)
                && bx >= self.paddle_x
                && bx <= self.paddle_x + PADDLE_W
            {
                // Reflect with angle based on hit position.
                let hit = (bx - self.paddle_x) / PADDLE_W; // 0..1
                let angle = (hit - 0.5) * 1.2; // ±0.6 radians
                let speed = (self.ball.vx * self.ball.vx + self.ball.vy * self.ball.vy).sqrt();
                self.ball.vx = speed * angle.sin();
                self.ball.vy = -speed * angle.cos().abs();
                self.ball.y = py - BALL_SIZE - 0.1;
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
            let (brick_x, brick_y) = brick.rect(window_w);
            // AABB overlap test
            if bx + bw > brick_x
                && bx < brick_x + BRICK_W
                && by + bh > brick_y
                && by < brick_y + BRICK_H
            {
                brick.alive = false;
                hit_any = true;

                // Points: higher rows (closer to top) are worth more.
                self.score += (BRICK_ROWS - brick.row) as u32 * 10;

                // Determine reflection axis by overlap depth.
                let overlap_left = (bx + bw) - brick_x;
                let overlap_right = (brick_x + BRICK_W) - bx;
                let overlap_top = (by + bh) - brick_y;
                let overlap_bottom = (brick_y + BRICK_H) - by;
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

fn build_quads(game: &Game, width: f32, height: f32, time: f64) -> Vec<Quad> {
    let mut q = Vec::with_capacity(4 + game.bricks.len() + 10);

    // Background
    q.push(Quad::new().at(0.0, 0.0).size(width, height).color(BG_COLOR));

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
        let (brick_x, brick_y) = brick.rect(width);
        let row_color = ROW_COLORS[brick.row];
        q.push(
            Quad::new()
                .at(brick_x, brick_y)
                .size(BRICK_W, BRICK_H)
                .color(row_color)
                .corner_radius(BRICK_RADIUS)
                .shadow(4.0, Color::srgba(0.0, 0.0, 0.0, 0.3), [0.0, 2.0]),
        );
    }

    // Paddle
    let paddle_glow = (time * 3.0).sin() as f32 * 0.08 + 0.15;
    q.push(
        Quad::new()
            .at(game.paddle_x, paddle_y(height))
            .size(PADDLE_W, PADDLE_H)
            .color(PADDLE_COLOR)
            .corner_radius(PADDLE_RADIUS)
            .shadow(10.0, Color::srgba(0.5, 0.6, 1.0, paddle_glow), [0.0, 0.0]),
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

    // SDF life pips in top-right HUD (replacing Unicode heart glyph dependency).
    for i in 0..game.lives {
        let pip_x = width - 88.0 + i as f32 * 22.0;
        q.push(
            Quad::new().at(pip_x, 16.0).size(14.0, 14.0).with_style(
                Style::new()
                    .shape(Shape::Ellipse)
                    .background(Color::srgba(1.0, 0.36, 0.42, 1.0))
                    .border(1.5, Color::srgba(1.0, 0.72, 0.76, 0.85)),
            ),
        );
    }

    q
}

// ---------------------------------------------------------------------------
// Application
// ---------------------------------------------------------------------------

struct BreakoutApp {
    game: Game,
}

impl BreakoutApp {
    fn new() -> Self {
        Self { game: Game::new() }
    }
}

impl App for BreakoutApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} — Breakout", lumina::VERSION);
        println!("Arrows / A,D / Mouse: Paddle | Space: Launch | Q/Esc: Quit");
        Ok(())
    }

    // Real-time physics; redraw every visible frame.
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state.is_pressed();
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) if pressed => {
                        cx.exit();
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft | KeyCode::KeyA) => {
                        self.game.using_mouse = false;
                        self.game.left_held = pressed;
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight | KeyCode::KeyD) => {
                        self.game.using_mouse = false;
                        self.game.right_held = pressed;
                    }
                    PhysicalKey::Code(KeyCode::Space) if pressed => match self.game.phase {
                        Phase::Ready => self.game.launch(),
                        Phase::Won | Phase::GameOver => self.game.reset(),
                        _ => {}
                    },
                    _ => {}
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let scale = cx.renderer.size().0 / cx.renderer.physical_size().0 as f32;
                self.game.mouse_x = Some(position.x as f32 * scale);
                self.game.using_mouse = true;
            }

            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        // Physics steps on the clamped delta (guards against a large catch-up
        // step tunneling the ball); the visual clock tracks the full paced dt.
        let dt = frame.dt.min(0.05);
        let time = frame.time;

        let (w, h) = (frame.width, frame.height);
        self.game.update(dt, w, h);

        // --- Build quads ---
        let quads = build_quads(&self.game, w, h, time);

        // --- Queue HUD text ---
        #[cfg(feature = "text")]
        {
            frame
                .renderer
                .text(&format!("SCORE: {}", self.game.score))
                .at(16.0, 12.0)
                .size(20.0)
                .color(Color::WHITE)
                .queue();

            frame
                .renderer
                .text("LIVES:")
                .at(w - 156.0, 12.0)
                .size(20.0)
                .color(Color::srgba(1.0, 0.72, 0.76, 1.0))
                .queue();

            // Controls hint along bottom margin
            frame
                .renderer
                .text("Arrows / A,D / Mouse: Paddle | Space: Launch | Q/Esc: Quit")
                .at((w / 2.0 - 200.0).max(16.0), (h - 22.0).max(40.0))
                .size(12.0)
                .color(Color::srgba(0.65, 0.7, 0.8, 0.75))
                .queue();

            // Phase banners
            match self.game.phase {
                Phase::Ready => {
                    frame
                        .renderer
                        .text("SPACE to launch")
                        .at(w / 2.0 - 90.0, h / 2.0 + 40.0)
                        .size(22.0)
                        .color(Color::srgba(
                            1.0,
                            1.0,
                            1.0,
                            0.6 + (time * 2.5).sin() as f32 * 0.4,
                        ))
                        .queue();
                }
                Phase::Won => {
                    frame
                        .renderer
                        .text("YOU WIN!")
                        .at(w / 2.0 - 80.0, h / 2.0 - 30.0)
                        .size(48.0)
                        .color(Color::rgb(80, 250, 123))
                        .queue();
                    frame
                        .renderer
                        .text("SPACE to play again")
                        .at(w / 2.0 - 110.0, h / 2.0 + 30.0)
                        .size(22.0)
                        .color(Color::srgba(1.0, 1.0, 1.0, 0.7))
                        .queue();
                }
                Phase::GameOver => {
                    frame
                        .renderer
                        .text("GAME OVER")
                        .at(w / 2.0 - 100.0, h / 2.0 - 30.0)
                        .size(48.0)
                        .color(Color::rgb(255, 85, 85))
                        .queue();
                    frame
                        .renderer
                        .text(&format!("Final score: {}", self.game.score))
                        .at(w / 2.0 - 90.0, h / 2.0 + 30.0)
                        .size(22.0)
                        .color(Color::srgba(1.0, 1.0, 1.0, 0.7))
                        .queue();
                    frame
                        .renderer
                        .text("SPACE to restart")
                        .at(w / 2.0 - 95.0, h / 2.0 + 60.0)
                        .size(20.0)
                        .color(Color::srgba(1.0, 1.0, 1.0, 0.5))
                        .queue();
                }
                Phase::Playing => {}
            }
        }

        // --- Render ---
        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.047,
                    g: 0.047,
                    b: 0.078,
                    a: 1.0,
                },
                time,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina — Breakout")
        .size(DEFAULT_WINDOW_W as u32, DEFAULT_WINDOW_H as u32)
        .run(BreakoutApp::new())
        .expect("event loop failed");
}
