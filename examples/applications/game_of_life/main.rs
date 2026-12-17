//! Conway's Game of Life — and five other cellular automaton worlds.
//!
//! Demonstrates a CPU simulation driving the instanced quad pipeline: one
//! quad per live cell, thousands per frame, stepped on the paced frame
//! clock. The simulation lives in the `automata` module; its `Rule` trait
//! covers life-like B/S rules, multi-state Generations rules, and the
//! non-totalistic Wireworld.
//!
//! Controls:
//! - 1-6: Select world (Conway, HighLife, Day & Night, Seeds,
//!   Brian's Brain, Wireworld)
//! - Space: Pause/resume · S: Single step while paused
//! - R: Reseed · C: Clear
//! - B: Toggle boundary (torus wrap vs dead edges)
//! - Up/Down: Simulation speed
//! - Left drag: Paint cells · Right drag: Erase
//! - E: Inject a Wireworld electron head at the cursor
//! - Q/Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod automata;

use automata::{Boundary, CellGrid, Generations, LifeLike, Rule, Wireworld};
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Quad};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

const GRID_W: usize = 120;
const GRID_H: usize = 84;
const CELL: f32 = 8.0;
const HUD_H: f32 = 48.0;

const WINDOW_W: f32 = GRID_W as f32 * CELL;
const WINDOW_H: f32 = GRID_H as f32 * CELL + HUD_H;

const BG_COLOR: Color = Color::rgb(10, 11, 16);
const HUD_COLOR: Color = Color::rgb(18, 20, 28);

/// Available generations-per-second settings, stepped with Up/Down.
const SPEEDS: [f32; 7] = [2.0, 4.0, 8.0, 15.0, 30.0, 60.0, 120.0];
const DEFAULT_SPEED_IDX: usize = 3;

// ---------------------------------------------------------------------------
// Worlds
// ---------------------------------------------------------------------------

/// How a world populates a fresh grid.
enum Seed {
    /// Random soup: each cell independently becomes `state` with
    /// probability `density`.
    Soup { density: f32, state: u8 },
    /// A hand-built Wireworld circuit: conductor loops with orbiting
    /// electrons.
    Circuit,
}

/// One selectable automaton: rule, seeding strategy, and palette.
struct World {
    name: &'static str,
    /// Surfaced only through the HUD, which the `text` feature gates.
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    notation: &'static str,
    rule: Box<dyn Rule>,
    seed: Seed,
    /// Cell colors indexed by state (index 0 unused — state 0 is not drawn).
    palette: Vec<Color>,
    /// The state painted by left-drag.
    brush: u8,
}

/// A life-like world defined entirely by its rulestring — the notation
/// shown in the HUD is the same string the rule is parsed from.
fn life_world(name: &'static str, rulestring: &'static str, density: f32, alive: Color) -> World {
    World {
        name,
        notation: rulestring,
        rule: Box::new(LifeLike::from_rulestring(rulestring).expect("rulestring is well-formed")),
        seed: Seed::Soup { density, state: 1 },
        palette: vec![Color::BLACK, alive],
        brush: 1,
    }
}

fn worlds() -> Vec<World> {
    let worlds = vec![
        life_world("Conway's Life", "B3/S23", 0.18, Color::rgb(120, 240, 160)),
        life_world("HighLife", "B36/S23", 0.18, Color::rgb(255, 200, 80)),
        life_world("Day & Night", "B3678/S34678", 0.5, Color::rgb(90, 190, 255)),
        life_world("Seeds", "B2/S", 0.04, Color::rgb(255, 110, 220)),
        World {
            name: "Brian's Brain",
            notation: "B2/S/3",
            rule: Box::new(Generations::new(&[2], &[], 3)),
            seed: Seed::Soup {
                density: 0.12,
                state: 1,
            },
            palette: vec![
                Color::BLACK,
                Color::rgb(245, 245, 255), // firing
                Color::rgb(80, 120, 255),  // dying
            ],
            brush: 1,
        },
        World {
            name: "Wireworld",
            notation: "4-state",
            rule: Box::new(Wireworld),
            seed: Seed::Circuit,
            palette: vec![
                Color::BLACK,
                Color::rgb(160, 220, 255), // electron head
                Color::rgb(255, 100, 70),  // electron tail
                Color::rgb(255, 190, 60),  // conductor
            ],
            brush: Wireworld::CONDUCTOR,
        },
    ];
    for world in &worlds {
        debug_assert_eq!(
            world.palette.len(),
            world.rule.states() as usize,
            "every state of {} needs a palette entry",
            world.name,
        );
    }
    worlds
}

// ---------------------------------------------------------------------------
// Seeding
// ---------------------------------------------------------------------------

/// xorshift64* — deterministic, dependency-free randomness for soups.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    /// True with probability `p`.
    fn chance(&mut self, p: f32) -> bool {
        let unit = (self.next() >> 40) as f32 / (1u64 << 24) as f32;
        unit < p
    }
}

/// Draws the border of a rectangle in conductor cells.
fn conductor_ring(grid: &mut CellGrid, x0: usize, y0: usize, x1: usize, y1: usize) {
    for x in x0..=x1 {
        grid.set(x, y0, Wireworld::CONDUCTOR);
        grid.set(x, y1, Wireworld::CONDUCTOR);
    }
    for y in y0..=y1 {
        grid.set(x0, y, Wireworld::CONDUCTOR);
        grid.set(x1, y, Wireworld::CONDUCTOR);
    }
}

/// Places a tail+head pair on a ring's top edge, sending a pulse clockwise.
fn electron(grid: &mut CellGrid, x: usize, y: usize) {
    grid.set(x, y, Wireworld::TAIL);
    grid.set(x + 1, y, Wireworld::HEAD);
}

fn seed_grid(grid: &mut CellGrid, seed: &Seed, rng: &mut Rng) {
    match *seed {
        Seed::Soup { density, state } => {
            grid.fill_with(|_, _| if rng.chance(density) { state } else { 0 });
        }
        Seed::Circuit => {
            grid.clear();
            // Three disjoint loops with different perimeters, so the
            // orbiting pulses drift out of phase.
            conductor_ring(grid, 8, 8, 50, 44);
            conductor_ring(grid, 60, 10, 110, 44);
            conductor_ring(grid, 20, 52, 110, 76);
            electron(grid, 20, 8);
            electron(grid, 70, 10);
            electron(grid, 90, 10); // second pulse on the middle loop
            electron(grid, 40, 52);
        }
    }
}

// ---------------------------------------------------------------------------
// Application
// ---------------------------------------------------------------------------

struct LifeApp {
    worlds: Vec<World>,
    current: usize,
    grid: CellGrid,
    rng: Rng,
    generation: u64,
    paused: bool,
    speed_idx: usize,
    /// Fractional generations owed, accumulated from frame deltas.
    step_debt: f32,
    /// Cursor position in cell coordinates, if over the grid.
    cursor_cell: Option<(usize, usize)>,
    /// Cell painted most recently in the current drag, for interpolation.
    last_painted: Option<(usize, usize)>,
    /// State being painted while a mouse button is held.
    painting: Option<u8>,
}

impl LifeApp {
    fn new() -> Self {
        let worlds = worlds();
        let mut rng = Rng(0x9E3779B97F4A7C15);
        let mut grid = CellGrid::new(GRID_W, GRID_H);
        seed_grid(&mut grid, &worlds[0].seed, &mut rng);
        Self {
            worlds,
            current: 0,
            grid,
            rng,
            generation: 0,
            paused: false,
            speed_idx: DEFAULT_SPEED_IDX,
            step_debt: 0.0,
            cursor_cell: None,
            last_painted: None,
            painting: None,
        }
    }

    fn world(&self) -> &World {
        &self.worlds[self.current]
    }

    fn select_world(&mut self, index: usize) {
        if index < self.worlds.len() {
            self.current = index;
            self.reseed();
        }
    }

    fn reseed(&mut self) {
        seed_grid(
            &mut self.grid,
            &self.worlds[self.current].seed,
            &mut self.rng,
        );
        self.generation = 0;
        self.step_debt = 0.0;
    }

    fn step_once(&mut self) {
        self.grid.step(self.worlds[self.current].rule.as_ref());
        self.generation += 1;
    }

    /// Paints a line of cells from the previous drag position to `to`, so
    /// fast cursor motion leaves no gaps.
    fn paint_to(&mut self, to: (usize, usize), state: u8) {
        let from = self.last_painted.unwrap_or(to);
        let (x0, y0) = (from.0 as f32, from.1 as f32);
        let (x1, y1) = (to.0 as f32, to.1 as f32);
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = (x0 + (x1 - x0) * t).round() as usize;
            let y = (y0 + (y1 - y0) * t).round() as usize;
            self.grid.set(x, y, state);
        }
        self.last_painted = Some(to);
    }
}

impl App for LifeApp {
    fn on_ready(&mut self, _renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        println!("Lumina v{} — Game of Life & friends", lumina::VERSION);
        println!(
            "1-6 worlds · Space pause · S step · R reseed · C clear · B boundary · \
             Up/Down speed · left-drag paint · right-drag erase · E electron (Wireworld) · Q/Esc quit"
        );
        Ok(())
    }

    // Continuous simulation while running; idle (event-driven) when paused.
    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ) => cx.exit(),
                    PhysicalKey::Code(KeyCode::Digit1) => self.select_world(0),
                    PhysicalKey::Code(KeyCode::Digit2) => self.select_world(1),
                    PhysicalKey::Code(KeyCode::Digit3) => self.select_world(2),
                    PhysicalKey::Code(KeyCode::Digit4) => self.select_world(3),
                    PhysicalKey::Code(KeyCode::Digit5) => self.select_world(4),
                    PhysicalKey::Code(KeyCode::Digit6) => self.select_world(5),
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.paused = !self.paused;
                        self.step_debt = 0.0;
                    }
                    PhysicalKey::Code(KeyCode::KeyS) if self.paused => {
                        self.step_once();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyR) => self.reseed(),
                    PhysicalKey::Code(KeyCode::KeyC) => {
                        self.grid.clear();
                        self.generation = 0;
                    }
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        let flipped = match self.grid.boundary() {
                            Boundary::Wrap => Boundary::Dead,
                            Boundary::Dead => Boundary::Wrap,
                        };
                        self.grid.set_boundary(flipped);
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.speed_idx = (self.speed_idx + 1).min(SPEEDS.len() - 1);
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.speed_idx = self.speed_idx.saturating_sub(1);
                    }
                    PhysicalKey::Code(KeyCode::KeyE) => {
                        // Only conductor can carry an electron — a head on
                        // empty cells would decay into stray conductor.
                        if let Some((x, y)) = self.cursor_cell
                            && self.grid.get(x, y) == Some(Wireworld::CONDUCTOR)
                        {
                            self.grid.set(x, y, Wireworld::HEAD);
                            cx.request_frame();
                        }
                    }
                    _ => {}
                }
            }

            WindowEvent::CursorMoved { position, .. } => {
                let scale = cx.renderer.size().0 / cx.renderer.physical_size().0 as f32;
                let (lx, ly) = (position.x as f32 * scale, position.y as f32 * scale);
                let (cx_f, cy_f) = (lx / CELL, (ly - HUD_H) / CELL);
                self.cursor_cell = (cx_f >= 0.0
                    && cy_f >= 0.0
                    && (cx_f as usize) < self.grid.width()
                    && (cy_f as usize) < self.grid.height())
                .then_some((cx_f as usize, cy_f as usize));
                if let (Some(cell), Some(state)) = (self.cursor_cell, self.painting) {
                    self.paint_to(cell, state);
                }
            }

            WindowEvent::MouseInput { state, button, .. } => {
                let brush = match button {
                    MouseButton::Left => Some(self.world().brush),
                    MouseButton::Right => Some(0),
                    _ => None,
                };
                if let Some(brush) = brush {
                    if *state == ElementState::Pressed {
                        self.painting = Some(brush);
                        if let Some(cell) = self.cursor_cell {
                            self.paint_to(cell, brush);
                        }
                    } else {
                        self.painting = None;
                        self.last_painted = None;
                    }
                }
            }

            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        // --- Advance the simulation on the paced clock ---
        if !self.paused {
            self.step_debt += frame.dt * SPEEDS[self.speed_idx];
            // Cap catch-up work so a long stall can't freeze the frame.
            let steps = (self.step_debt as usize).min(8);
            self.step_debt -= self.step_debt.floor();
            for _ in 0..steps {
                self.step_once();
            }
        }

        // --- Build quads: background, HUD bar, one quad per live cell ---
        let world = &self.worlds[self.current];
        let mut quads = Vec::with_capacity(self.grid.population() + 2);
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(frame.width, frame.height)
                .color(BG_COLOR),
        );
        quads.push(
            Quad::new()
                .at(0.0, 0.0)
                .size(frame.width, HUD_H)
                .color(HUD_COLOR),
        );

        let grid_w = self.grid.width();
        for (i, &state) in self.grid.cells().iter().enumerate() {
            if state == 0 {
                continue;
            }
            let x = (i % grid_w) as f32 * CELL;
            let y = (i / grid_w) as f32 * CELL + HUD_H;
            let color = world
                .palette
                .get(state as usize)
                .copied()
                .unwrap_or(Color::WHITE);
            quads.push(
                Quad::new()
                    .at(x, y)
                    .size(CELL - 1.0, CELL - 1.0)
                    .color(color)
                    .corner_radius(1.5),
            );
        }

        // --- HUD text ---
        #[cfg(feature = "text")]
        {
            let boundary = match self.grid.boundary() {
                Boundary::Wrap => "wrap",
                Boundary::Dead => "dead",
            };
            let paused = if self.paused { "  ·  PAUSED" } else { "" };
            frame
                .renderer
                .text(&format!(
                    "{}  ({})   gen {}   pop {}   {} gen/s{}",
                    world.name,
                    world.notation,
                    self.generation,
                    self.grid.population(),
                    SPEEDS[self.speed_idx],
                    paused,
                ))
                .at(12.0, 6.0)
                .size(16.0)
                .color(Color::WHITE)
                .queue();
            frame
                .renderer
                .text(&format!(
                    "1-6 world · space pause · s step · r reseed · c clear · \
                     b: {boundary} · up/down speed · left-drag paint · right-drag erase · e: electron (Wireworld)"
                ))
                .at(12.0, 28.0)
                .size(11.5)
                .color(Color::srgba(1.0, 1.0, 1.0, 0.45))
                .queue();
        }

        // --- Render ---
        frame
            .renderer
            .frame(
                wgpu::Color {
                    r: 0.039,
                    g: 0.043,
                    b: 0.063,
                    a: 1.0,
                },
                0.0,
            )?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina — Game of Life")
        .size(WINDOW_W as u32, WINDOW_H as u32)
        .run(LifeApp::new())
        .expect("event loop failed");
}
