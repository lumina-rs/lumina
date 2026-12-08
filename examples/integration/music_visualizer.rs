//! Music Visualizer Demo - Flowing Winamp-style Visualization
//!
//! A layered, flowing visualizer inspired by classic Winamp/iTunes aesthetics,
//! showcasing Lumina's shape primitives and visual effects:
//!
//! - **Multiple depth layers** - Parallax effect with far/mid/near particles
//! - **Flowing motion** - Particles drift across the entire screen
//! - **Backdrop blur** - Frosted glass panels that blur the scene behind
//! - **Geometric overlays** - Pulsing rings, rotating hexagons, diamond accents
//! - **Trail effects** - Particles leave fading ribbons
//! - **Shape primitives** - Stars, diamonds, hexagons, and triangles
//! - **Burst particles** - Bass-triggered explosions of rotating shapes
//! - **Central star** - Animated star that pulses with bass
//! - **Triangle indicators** - Directional markers showing audio flow
//! - **Feedback effects** - Tunnel, trails, psychedelic, ripple modes
//!
//! Controls:
//!   Up/Down    - Adjust complexity (particle count)
//!   Left/Right - Change color theme
//!   Space      - Pause/resume
//!   1/2/3      - Audio pattern: Ambient / Pulse / Chaos
//!   T          - Toggle trails
//!   G          - Toggle geometric overlay
//!   B          - Toggle blur panels
//!   F          - Cycle feedback mode (Off/Tunnel/Trails/Psychedelic/Ripple)
//!   Q/Escape   - Quit

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;

#[cfg(feature = "text")]
use lumina::RenderLayer;
use lumina::api::Color;
use lumina::backend::{PresentationMode, RenderError, SurfaceFailure};
use lumina::compositor::{
    BackdropConfig, BackdropRegion, BackdropRequest, Compositor, FeedbackConfig, RenderRequest,
};
use lumina::engine::Engine;
use lumina::math::spring_step;
use lumina::{
    CLASSIC_STAR_RATIO, DecideInputs, FramePacer, Pace, Quad, Rotation3D, Shape, Style, Transition,
    TriangleDirection,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

// ============================================================================
// Configuration
// ============================================================================

const TRAIL_LENGTH: usize = 12;
const RING_COUNT: usize = 5;
const RADIAL_LINE_COUNT: usize = 16;
const FPS_UPDATE_INTERVAL: f32 = 0.5; // Update FPS display every 0.5 seconds

// Complexity levels (particle counts scale with level)
const COMPLEXITY_LEVELS: [(usize, usize, usize, usize); 5] = [
    // (far, mid, near, wanderers)
    (10, 50, 20, 5),    // Level 1: Minimal
    (25, 120, 50, 12),  // Level 2: Light
    (40, 200, 80, 20),  // Level 3: Medium (default)
    (60, 350, 120, 35), // Level 4: Heavy
    (80, 500, 160, 50), // Level 5: Intense
];

// ============================================================================
// Audio Simulation
// ============================================================================

/// The ripple's wave phase `time` seconds in, advancing a radian a second,
/// reduced to one turn in f64 before it narrows to the config's f32.
fn ripple_phase(time: f64) -> f32 {
    time.rem_euclid(std::f64::consts::TAU) as f32
}

#[derive(Debug, Clone)]
struct AudioSimulator {
    time: f64,
    pattern: AudioPattern,
    bass: f32,
    mids: f32,
    highs: f32,
    bass_vel: f32,
    mids_vel: f32,
    highs_vel: f32,
    energy: f32,
    energy_vel: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum AudioPattern {
    Ambient,
    Pulse,
    Chaos,
}

impl AudioPattern {
    fn name(self) -> &'static str {
        match self {
            Self::Ambient => "Ambient",
            Self::Pulse => "Pulse",
            Self::Chaos => "Chaos",
        }
    }
}

/// Feedback effect modes for the visualizer
#[derive(Debug, Clone, Copy, PartialEq)]
enum FeedbackMode {
    Off,
    Tunnel,
    Trails,
    Psychedelic,
    Ripple,
}

impl FeedbackMode {
    fn next(self) -> Self {
        match self {
            Self::Off => Self::Tunnel,
            Self::Tunnel => Self::Trails,
            Self::Trails => Self::Psychedelic,
            Self::Psychedelic => Self::Ripple,
            Self::Ripple => Self::Off,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Tunnel => "Tunnel",
            Self::Trails => "Trails",
            Self::Psychedelic => "Psychedelic",
            Self::Ripple => "Ripple",
        }
    }

    fn to_config(self, time: f64) -> Option<FeedbackConfig> {
        match self {
            Self::Off => None,
            Self::Tunnel => Some(FeedbackConfig::tunnel()),
            Self::Trails => Some(FeedbackConfig::trails()),
            Self::Psychedelic => Some(FeedbackConfig::psychedelic()),
            Self::Ripple => Some(FeedbackConfig::ripple(ripple_phase(time))),
        }
    }
}

impl AudioSimulator {
    fn new() -> Self {
        Self {
            time: 0.0,
            pattern: AudioPattern::Pulse,
            bass: 0.0,
            mids: 0.0,
            highs: 0.0,
            bass_vel: 0.0,
            mids_vel: 0.0,
            highs_vel: 0.0,
            energy: 0.0,
            energy_vel: 0.0,
        }
    }

    fn update(&mut self, dt: f32) {
        self.time += f64::from(dt);

        // Waves are taken in f64 and narrowed after: an f32 phase grown from
        // hours of uptime moves in visible steps.
        let time = self.time;
        let wave = |rate: f64, offset: f64| (time * rate + offset).sin() as f32;
        let (tb, tm, th) = match self.pattern {
            AudioPattern::Ambient => {
                let wave1 = wave(0.3, 0.0) * 0.5 + 0.5;
                let wave2 = wave(0.5, 1.0) * 0.5 + 0.5;
                let wave3 = wave(0.7, 2.0) * 0.5 + 0.5;
                (wave1 * 0.6 + 0.2, wave2 * 0.5 + 0.3, wave3 * 0.4 + 0.2)
            }
            AudioPattern::Pulse => {
                let beat = wave(std::f64::consts::TAU, 0.0);
                let beat_env = (beat * 0.5 + 0.5).powf(3.0);
                // A quarter beat late at twice the rate: (t + 0.25)·4π.
                let offbeat = wave(2.0 * std::f64::consts::TAU, std::f64::consts::PI);
                let offbeat_env = (offbeat * 0.5 + 0.5).powf(6.0);
                let melody = wave(1.2, 0.0) * 0.5 + 0.5;
                (
                    beat_env * 0.8 + 0.15,
                    melody * 0.6 + 0.2,
                    offbeat_env * 0.6 + 0.15,
                )
            }
            AudioPattern::Chaos => {
                let f1 = wave(2.3, 0.0);
                let f2 = wave(3.7, 0.0);
                let f3 = wave(5.1, 0.0);
                let f4 = wave(7.3, 0.0);
                let bass = ((f1 + f2 * 0.5) * 0.33 + 0.5).powf(2.0);
                let mids = ((f2 + f3 * 0.6) * 0.33 + 0.5).clamp(0.0, 1.0);
                let highs = ((f3 + f4 * 0.7) * 0.33 + 0.5).clamp(0.0, 1.0);
                (bass, mids, highs)
            }
        };

        let follow = |level, velocity, target, millis, bounce| {
            spring_step(
                level,
                velocity,
                target,
                Transition::spring(Duration::from_millis(millis), bounce),
                dt,
            )
        };
        (self.bass, self.bass_vel) = follow(self.bass, self.bass_vel, tb, 470, 0.25);
        (self.mids, self.mids_vel) = follow(self.mids, self.mids_vel, tm, 510, 0.2);
        (self.highs, self.highs_vel) = follow(self.highs, self.highs_vel, th, 420, 0.3);

        let target_energy = (self.bass * 0.5 + self.mids * 0.3 + self.highs * 0.2).clamp(0.0, 1.0);
        (self.energy, self.energy_vel) =
            follow(self.energy, self.energy_vel, target_energy, 810, 0.1);
    }

    fn bass(&self) -> f32 {
        self.bass
    }
    fn mids(&self) -> f32 {
        self.mids
    }
    fn highs(&self) -> f32 {
        self.highs
    }
    fn energy(&self) -> f32 {
        self.energy
    }
}

// ============================================================================
// Particle System
// ============================================================================

#[derive(Clone, Copy)]
enum ParticleLayer {
    Far,
    Mid,
    Near,
}

/// Orbital particle - orbits around center
struct OrbitalParticle {
    angle: f32,
    distance: f32,
    angular_velocity: f32,
    radial_velocity: f32,
    base_distance: f32,
    target_angular_vel: f32,
    size: f32,
    base_size: f32,
    alpha: f32,
    hue_offset: f32,
    layer: ParticleLayer,
    frequency_band: u8,
    trail: VecDeque<(f32, f32)>,
}

/// Wandering particle - moves freely across the entire screen
struct WanderingParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    target_vx: f32,
    target_vy: f32,
    size: f32,
    base_size: f32,
    alpha: f32,
    hue_offset: f32,
    frequency_band: u8,
    trail: VecDeque<(f32, f32)>,
    // Perlin-like movement
    noise_offset: f32,
}

impl OrbitalParticle {
    fn new_far(index: usize, total: usize, max_radius: f32) -> Self {
        let i = index as u32;
        let angle = (index as f32 / total as f32) * std::f32::consts::TAU + hash_float2(i, 0) * 0.5;
        let distance = max_radius * (0.3 + hash_float2(i, 1) * 0.6);
        let base_angular_vel = 0.02 + hash_float2(i, 2) * 0.03;
        let base_size = 30.0 + hash_float2(i, 3) * 40.0;

        Self {
            angle,
            distance,
            angular_velocity: base_angular_vel,
            radial_velocity: 0.0,
            base_distance: distance,
            target_angular_vel: base_angular_vel,
            size: base_size,
            base_size,
            alpha: 0.15 + hash_float2(i, 4) * 0.1,
            hue_offset: hash_float2(i, 5),
            layer: ParticleLayer::Far,
            frequency_band: (index % 3) as u8,
            trail: VecDeque::with_capacity(TRAIL_LENGTH),
        }
    }

    fn new_mid(index: usize, total: usize, max_radius: f32) -> Self {
        let i = index as u32;
        let golden_angle = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
        let angle = index as f32 * golden_angle;
        let ring = (index as f32 / total as f32).sqrt();
        let distance = ring * max_radius * 0.8 + 30.0;
        let base_angular_vel = 0.1 + (1.0 - ring) * 0.15;
        let base_size = 6.0 + ring * 8.0;

        Self {
            angle,
            distance,
            angular_velocity: base_angular_vel * (0.8 + hash_float2(i, 10) * 0.4),
            radial_velocity: 0.0,
            base_distance: distance,
            target_angular_vel: base_angular_vel,
            size: base_size,
            base_size,
            alpha: 0.7 + hash_float2(i, 11) * 0.3,
            hue_offset: hash_float2(i, 12),
            layer: ParticleLayer::Mid,
            frequency_band: if ring < 0.33 {
                0
            } else if ring < 0.66 {
                1
            } else {
                2
            },
            trail: VecDeque::with_capacity(TRAIL_LENGTH),
        }
    }

    fn new_near(index: usize, _total: usize, max_radius: f32) -> Self {
        let i = index as u32;
        let angle = hash_float2(i, 20) * std::f32::consts::TAU;
        let distance = max_radius * (0.5 + hash_float2(i, 21) * 0.45);
        let base_angular_vel = 0.3 + hash_float2(i, 22) * 0.2;
        let base_size = 3.0 + hash_float2(i, 23) * 4.0;

        Self {
            angle,
            distance,
            angular_velocity: 0.3 + hash_float2(i, 24) * 0.4,
            radial_velocity: 0.0,
            base_distance: distance,
            target_angular_vel: base_angular_vel,
            size: base_size,
            base_size,
            alpha: 0.9,
            hue_offset: hash_float2(i, 25),
            layer: ParticleLayer::Near,
            frequency_band: (index % 3) as u8,
            trail: VecDeque::with_capacity(TRAIL_LENGTH),
        }
    }

    fn update(&mut self, dt: f32, audio: &AudioSimulator, enable_trails: bool) {
        if enable_trails {
            self.trail.push_front((self.angle, self.distance));
            while self.trail.len() > TRAIL_LENGTH {
                self.trail.pop_back();
            }
        }

        let audio_level = match self.frequency_band {
            0 => audio.bass(),
            1 => audio.mids(),
            _ => audio.highs(),
        };

        match self.layer {
            ParticleLayer::Far => {
                self.angular_velocity = self.target_angular_vel * (1.0 + audio.energy() * 0.3);
                self.angle += self.angular_velocity * dt;
                let breath = (audio.energy() * 0.2).sin() * 20.0;
                self.distance = self.base_distance + breath;
                self.size = self.base_size * (1.0 + audio.energy() * 0.15);
            }
            ParticleLayer::Mid => {
                let speed_mult = 1.0 + audio_level * 0.8;
                self.angular_velocity = self.target_angular_vel * speed_mult;
                self.angle += self.angular_velocity * dt;
                let expansion = audio_level * 40.0;
                let target_dist = self.base_distance + expansion;
                (self.distance, self.radial_velocity) = spring_step(
                    self.distance,
                    self.radial_velocity,
                    target_dist,
                    Transition::spring(Duration::from_millis(630), 0.15),
                    dt,
                );
                self.size = self.base_size * (1.0 + audio_level * 0.4);
            }
            ParticleLayer::Near => {
                let speed_mult = 1.0 + audio_level * 1.5;
                self.angular_velocity = self.target_angular_vel * speed_mult;
                self.angle += self.angular_velocity * dt;
                let expansion = audio_level * 60.0;
                let target_dist = self.base_distance + expansion;
                (self.distance, self.radial_velocity) = spring_step(
                    self.distance,
                    self.radial_velocity,
                    target_dist,
                    Transition::spring(Duration::from_millis(440), 0.3),
                    dt,
                );
                self.size = self.base_size * (1.0 + audio_level * 0.6);
                self.alpha = 0.6 + audio_level * 0.4;
            }
        }
    }

    fn position(&self, cx: f32, cy: f32) -> (f32, f32) {
        (
            cx + self.angle.cos() * self.distance,
            cy + self.angle.sin() * self.distance,
        )
    }
}

/// Shape variant for particles with different geometric shapes
#[derive(Clone, Copy)]
enum ParticleShape {
    Circle,
    Star,
    Diamond,
    Hexagon,
}

/// Burst particle - spawns on bass hits with star/diamond shapes
struct BurstParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    size: f32,
    alpha: f32,
    rotation: f32,
    rotation_speed: f32,
    hue_offset: f32,
    shape: ParticleShape,
    life: f32, // 0.0 to 1.0, fades over time
    max_life: f32,
}

impl BurstParticle {
    fn new(cx: f32, cy: f32, index: usize, bass_intensity: f32) -> Self {
        let i = index as u32;
        let angle = hash_float2(i, 200) * std::f32::consts::TAU;
        let speed = 100.0 + bass_intensity * 200.0 + hash_float2(i, 201) * 150.0;
        let shape = match index % 4 {
            0 => ParticleShape::Star,
            1 => ParticleShape::Diamond,
            2 => ParticleShape::Hexagon,
            _ => ParticleShape::Circle,
        };

        Self {
            x: cx,
            y: cy,
            vx: angle.cos() * speed,
            vy: angle.sin() * speed,
            size: 15.0 + hash_float2(i, 202) * 20.0,
            alpha: 0.9,
            rotation: hash_float2(i, 203) * 360.0,
            rotation_speed: (hash_float2(i, 204) - 0.5) * 180.0,
            hue_offset: hash_float2(i, 205),
            shape,
            life: 1.0,
            max_life: 1.5 + hash_float2(i, 206) * 0.5, // 1.5-2 seconds
        }
    }

    fn update(&mut self, dt: f32) {
        // Move
        self.x += self.vx * dt;
        self.y += self.vy * dt;

        // Slow down
        self.vx *= 0.98;
        self.vy *= 0.98;

        // Rotate
        self.rotation += self.rotation_speed * dt;

        // Fade out
        self.life -= dt / self.max_life;
        self.alpha = self.life.max(0.0);
    }

    fn is_alive(&self) -> bool {
        self.life > 0.0
    }
}

impl WanderingParticle {
    fn new(index: usize, width: f32, height: f32) -> Self {
        let i = index as u32;
        let x = hash_float2(i, 100) * width;
        let y = hash_float2(i, 101) * height;
        let speed = 30.0 + hash_float2(i, 102) * 50.0;
        let angle = hash_float2(i, 103) * std::f32::consts::TAU;

        Self {
            x,
            y,
            vx: angle.cos() * speed,
            vy: angle.sin() * speed,
            target_vx: angle.cos() * speed,
            target_vy: angle.sin() * speed,
            size: 15.0 + hash_float2(i, 104) * 25.0,
            base_size: 15.0 + hash_float2(i, 104) * 25.0,
            alpha: 0.3 + hash_float2(i, 105) * 0.3,
            hue_offset: hash_float2(i, 106),
            frequency_band: (index % 3) as u8,
            trail: VecDeque::with_capacity(TRAIL_LENGTH * 2),
            noise_offset: hash_float2(i, 107) * 1000.0,
        }
    }

    fn update(
        &mut self,
        dt: f32,
        time: f64,
        width: f32,
        height: f32,
        audio: &AudioSimulator,
        enable_trails: bool,
    ) {
        if enable_trails {
            self.trail.push_front((self.x, self.y));
            while self.trail.len() > TRAIL_LENGTH * 2 {
                self.trail.pop_back();
            }
        }

        let audio_level = match self.frequency_band {
            0 => audio.bass(),
            1 => audio.mids(),
            _ => audio.highs(),
        };

        // Flowing noise-based direction changes
        let noise_time = time * 0.3 + f64::from(self.noise_offset);
        let noise_angle =
            (noise_time.sin() + (noise_time * 1.7).cos() * 0.5) as f32 * std::f32::consts::PI;
        let speed = 40.0 + audio_level * 80.0;

        self.target_vx = noise_angle.cos() * speed;
        self.target_vy = noise_angle.sin() * speed;

        // Smooth velocity with springs
        let drift = Transition::spring(Duration::from_millis(1150), 0.1);
        (self.vx, _) = spring_step(self.vx, 0.0, self.target_vx, drift, dt);
        (self.vy, _) = spring_step(self.vy, 0.0, self.target_vy, drift, dt);

        self.x += self.vx * dt;
        self.y += self.vy * dt;

        // Wrap around screen edges with margin
        let margin = self.size * 2.0;
        if self.x < -margin {
            self.x = width + margin;
            self.trail.clear();
        }
        if self.x > width + margin {
            self.x = -margin;
            self.trail.clear();
        }
        if self.y < -margin {
            self.y = height + margin;
            self.trail.clear();
        }
        if self.y > height + margin {
            self.y = -margin;
            self.trail.clear();
        }

        self.size = self.base_size * (1.0 + audio_level * 0.5);
        self.alpha = 0.2 + audio_level * 0.4;
    }
}

// ============================================================================
// Color Themes
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq)]
enum ColorTheme {
    Nebula,
    Aurora,
    Sunset,
    Ocean,
    Monochrome,
}

impl ColorTheme {
    fn next(self) -> Self {
        match self {
            Self::Nebula => Self::Aurora,
            Self::Aurora => Self::Sunset,
            Self::Sunset => Self::Ocean,
            Self::Ocean => Self::Monochrome,
            Self::Monochrome => Self::Nebula,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Nebula => Self::Monochrome,
            Self::Aurora => Self::Nebula,
            Self::Sunset => Self::Aurora,
            Self::Ocean => Self::Sunset,
            Self::Monochrome => Self::Ocean,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Nebula => "Nebula",
            Self::Aurora => "Aurora",
            Self::Sunset => "Sunset",
            Self::Ocean => "Ocean",
            Self::Monochrome => "Monochrome",
        }
    }

    fn background_color(self, energy: f32) -> Color {
        let pulse = energy * 0.02;
        match self {
            Self::Nebula => Color::srgba(0.02 + pulse, 0.01, 0.05 + pulse, 1.0),
            Self::Aurora => Color::srgba(0.01, 0.03 + pulse, 0.04 + pulse, 1.0),
            Self::Sunset => Color::srgba(0.05 + pulse, 0.02, 0.04 + pulse, 1.0),
            Self::Ocean => Color::srgba(0.01, 0.02 + pulse, 0.06 + pulse, 1.0),
            Self::Monochrome => Color::srgba(0.02 + pulse, 0.02 + pulse, 0.03 + pulse, 1.0),
        }
    }

    fn particle_color(
        self,
        time: f64,
        energy: f32,
        hue_offset: f32,
        band: u8,
        layer: ParticleLayer,
    ) -> Color {
        let t = time * 0.1 + f64::from(hue_offset);
        let swing = |rate: f64| (t * rate).sin() as f32;
        let band_shift = band as f32 * 0.15;

        let (h, s, l) = match self {
            Self::Nebula => {
                let h = 270.0 + swing(30.0) * 40.0 + band_shift * 60.0;
                (h, 0.8, 0.5 + energy * 0.2)
            }
            Self::Aurora => {
                let h = 150.0 + swing(25.0) * 50.0 + band_shift * 40.0;
                (h, 0.7, 0.45 + energy * 0.25)
            }
            Self::Sunset => {
                let h = 20.0 + swing(20.0) * 30.0 + band_shift * 50.0;
                (h, 0.85, 0.5 + energy * 0.2)
            }
            Self::Ocean => {
                let h = 200.0 + swing(15.0) * 30.0 + band_shift * 30.0;
                (h, 0.6, 0.4 + energy * 0.3)
            }
            Self::Monochrome => (220.0, 0.05, 0.6 + energy * 0.3),
        };

        let sat_mult: f32 = match layer {
            ParticleLayer::Far => 0.5,
            ParticleLayer::Mid => 1.0,
            ParticleLayer::Near => 1.2,
        };

        let sat = (s * sat_mult).min(1.0);
        let (r, g, b) = hsl_to_rgb(h % 360.0, sat, l);
        Color::srgba(r, g, b, 1.0)
    }

    fn ring_color(self, energy: f32, ring_index: usize) -> Color {
        let alpha = 0.1 + energy * 0.15;
        let offset = ring_index as f32 * 0.1;
        match self {
            Self::Nebula => Color::srgba(0.6 + offset, 0.3, 0.8, alpha),
            Self::Aurora => Color::srgba(0.2, 0.7 + offset, 0.6, alpha),
            Self::Sunset => Color::srgba(0.9, 0.5 - offset * 0.3, 0.3, alpha),
            Self::Ocean => Color::srgba(0.3, 0.5 + offset, 0.9, alpha),
            Self::Monochrome => Color::srgba(0.8, 0.8, 0.85, alpha),
        }
    }

    fn blur_tint(self) -> Color {
        match self {
            Self::Nebula => Color::srgba(0.4, 0.2, 0.6, 0.15),
            Self::Aurora => Color::srgba(0.2, 0.5, 0.4, 0.15),
            Self::Sunset => Color::srgba(0.6, 0.3, 0.3, 0.15),
            Self::Ocean => Color::srgba(0.2, 0.4, 0.6, 0.15),
            Self::Monochrome => Color::srgba(0.5, 0.5, 0.55, 0.1),
        }
    }
}

// ============================================================================
// GPU State
// ============================================================================

struct GpuState {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
}

impl GpuState {
    async fn new(window: Arc<Window>, width: u32, height: u32) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        let surface = instance.create_surface(window)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| RenderError::AdapterRequest)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Lumina Device"),
                required_features: wgpu::Features::IMMEDIATES,
                required_limits: wgpu::Limits {
                    max_immediate_size: 128,
                    ..wgpu::Limits::default()
                },
                memory_hints: wgpu::MemoryHints::Performance,
                ..Default::default()
            })
            .await?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(caps.formats[0]);

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: PresentationMode::Mailbox.select_best(&caps),
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &surface_config);

        Ok(Self {
            device: Arc::new(device),
            queue: Arc::new(queue),
            surface,
            surface_config,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
        }
    }
}

// ============================================================================
// Application
// ============================================================================

struct VisualizerApp {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    compositor: Option<Compositor>,
    pacer: Option<FramePacer>,
    engine: Engine,

    audio: AudioSimulator,

    // Particles
    far_particles: Vec<OrbitalParticle>,
    mid_particles: Vec<OrbitalParticle>,
    near_particles: Vec<OrbitalParticle>,
    wanderers: Vec<WanderingParticle>,
    burst_particles: Vec<BurstParticle>,
    burst_index: usize,
    last_bass_peak: f32, // Track bass for burst spawning

    // Settings
    color_theme: ColorTheme,
    complexity_level: usize, // 0-4
    enable_trails: bool,
    enable_geometry: bool,
    enable_blur: bool,
    feedback_mode: FeedbackMode,
    paused: bool,
    pause_time: f64,
    /// Accumulated seconds the user has spent paused, subtracted from the
    /// pacer's visible clock to yield the playing timeline. The pacer
    /// freezes while the window is hidden; this offset freezes while the
    /// user has hit Space.
    time_offset: f64,

    // FPS tracking
    frame_count: u64,
    fps_frame_count: u32,
    fps_timer: f32,
    current_fps: f32,
    last_frame_time: Instant,
}

impl VisualizerApp {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            compositor: None,
            pacer: None,
            engine: Engine::new(240),
            audio: AudioSimulator::new(),
            far_particles: Vec::new(),
            mid_particles: Vec::new(),
            near_particles: Vec::new(),
            wanderers: Vec::new(),
            burst_particles: Vec::new(),
            burst_index: 0,
            last_bass_peak: 0.0,
            color_theme: ColorTheme::Nebula,
            complexity_level: 2, // Medium
            enable_trails: true,
            enable_geometry: true,
            enable_blur: true,
            feedback_mode: FeedbackMode::Off,
            paused: false,
            pause_time: 0.0,
            time_offset: 0.0,
            frame_count: 0,
            fps_frame_count: 0,
            fps_timer: 0.0,
            current_fps: 0.0,
            last_frame_time: Instant::now(),
        }
    }

    fn init_particles(&mut self, width: f32, height: f32) {
        let max_radius = (width.min(height) / 2.0) * 0.85;
        let (far_count, mid_count, near_count, wanderer_count) =
            COMPLEXITY_LEVELS[self.complexity_level];

        self.far_particles.clear();
        self.mid_particles.clear();
        self.near_particles.clear();
        self.wanderers.clear();

        for i in 0..far_count {
            self.far_particles
                .push(OrbitalParticle::new_far(i, far_count, max_radius));
        }
        for i in 0..mid_count {
            self.mid_particles
                .push(OrbitalParticle::new_mid(i, mid_count, max_radius));
        }
        for i in 0..near_count {
            self.near_particles
                .push(OrbitalParticle::new_near(i, near_count, max_radius));
        }
        for i in 0..wanderer_count {
            self.wanderers
                .push(WanderingParticle::new(i, width, height));
        }
    }

    fn particle_count(&self) -> usize {
        self.far_particles.len()
            + self.mid_particles.len()
            + self.near_particles.len()
            + self.wanderers.len()
    }

    fn run_physics_tick(&mut self, dt: f32, time: f64, width: f32, height: f32) {
        self.audio.update(dt);

        for p in &mut self.far_particles {
            p.update(dt, &self.audio, false);
        }
        for p in &mut self.mid_particles {
            p.update(dt, &self.audio, self.enable_trails);
        }
        for p in &mut self.near_particles {
            p.update(dt, &self.audio, self.enable_trails);
        }
        for w in &mut self.wanderers {
            w.update(dt, time, width, height, &self.audio, self.enable_trails);
        }

        // Update burst particles
        for b in &mut self.burst_particles {
            b.update(dt);
        }
        self.burst_particles.retain(|b| b.is_alive());

        // Spawn burst particles on bass peaks
        let bass = self.audio.bass();
        let bass_threshold = 0.7;
        if bass > bass_threshold && self.last_bass_peak < bass_threshold {
            // Bass just crossed the threshold - spawn burst!
            let cx = width / 2.0;
            let cy = height / 2.0;
            let burst_count = (3 + (bass * 5.0) as usize).min(8);
            for _ in 0..burst_count {
                self.burst_particles
                    .push(BurstParticle::new(cx, cy, self.burst_index, bass));
                self.burst_index = self.burst_index.wrapping_add(1);
            }
        }
        self.last_bass_peak = bass;
    }

    fn generate_instances(
        &self,
        width: f32,
        height: f32,
        time: f64,
    ) -> (Vec<Quad>, Vec<BackdropRegion>, Vec<Quad>) {
        let cx = width / 2.0;
        let cy = height / 2.0;
        let energy = self.audio.energy();

        let mut background_quads = Vec::new();
        let mut blur_regions: Vec<BackdropRegion> = Vec::new();
        let mut foreground_quads = Vec::new();

        // === Background fill ===
        // Only render opaque background when feedback is OFF.
        // When feedback is enabled, the decayed previous frame provides the background.
        if self.feedback_mode == FeedbackMode::Off {
            let bg_color = self.color_theme.background_color(energy);
            background_quads.push(Quad::new().at(0.0, 0.0).size(width, height).color(bg_color));
        }

        // === Wandering particles (behind blur panels) ===
        for w in &self.wanderers {
            // Draw trails
            if self.enable_trails {
                for (trail_idx, &(tx, ty)) in w.trail.iter().enumerate() {
                    let fade = 1.0 - (trail_idx as f32 / (TRAIL_LENGTH * 2) as f32);
                    let trail_size = w.size * fade * 0.6;
                    let trail_alpha = w.alpha * fade * 0.25;
                    let color = self.color_theme.particle_color(
                        time,
                        energy,
                        w.hue_offset,
                        w.frequency_band,
                        ParticleLayer::Mid,
                    );

                    background_quads.push(
                        Quad::new()
                            .at(tx - trail_size / 2.0, ty - trail_size / 2.0)
                            .size(trail_size, trail_size)
                            .color(color.with_alpha(trail_alpha))
                            .corner_radius(trail_size / 2.0),
                    );
                }
            }

            let color = self.color_theme.particle_color(
                time,
                energy,
                w.hue_offset,
                w.frequency_band,
                ParticleLayer::Mid,
            );
            background_quads.push(
                Quad::new()
                    .at(w.x - w.size / 2.0, w.y - w.size / 2.0)
                    .size(w.size, w.size)
                    .color(color.with_alpha(w.alpha))
                    .corner_radius(w.size / 2.0)
                    .shadow(w.size * 0.6, color.with_alpha(w.alpha * 0.4), [0.0, 0.0]),
            );
        }

        // === Far particles ===
        for p in &self.far_particles {
            let (x, y) = p.position(cx, cy);
            let color = self.color_theme.particle_color(
                time,
                energy,
                p.hue_offset,
                p.frequency_band,
                p.layer,
            );

            background_quads.push(
                Quad::new()
                    .at(x - p.size / 2.0, y - p.size / 2.0)
                    .size(p.size, p.size)
                    .color(color.with_alpha(p.alpha))
                    .corner_radius(p.size / 2.0)
                    .shadow(p.size * 0.4, color.with_alpha(p.alpha * 0.3), [0.0, 0.0]),
            );
        }

        // === Blur panels (frosted glass effect) ===
        // Feedback rendering supersedes the backdrop blur pass, so skip both the
        // blur regions and their tint overlays while feedback is active.
        if self.enable_blur && self.feedback_mode == FeedbackMode::Off {
            // Three floating blur panels that drift across the screen
            let panel_positions = [
                (
                    100.0 + (time * 0.15).sin() as f32 * 80.0,
                    100.0 + (time * 0.2).cos() as f32 * 60.0,
                    200.0 + energy * 40.0,
                    150.0 + energy * 30.0,
                ),
                (
                    width - 350.0 + (time * 0.12).cos() as f32 * 70.0,
                    height - 300.0 + (time * 0.18).sin() as f32 * 50.0,
                    220.0 + energy * 50.0,
                    180.0 + energy * 35.0,
                ),
                (
                    cx - 120.0 + (time * 0.1).sin() as f32 * 100.0,
                    cy + 80.0 + (time * 0.14).cos() as f32 * 80.0,
                    240.0 + energy * 60.0,
                    120.0 + energy * 25.0,
                ),
            ];

            let blur_config = BackdropConfig {
                blur_radius: 20.0,
                ..Default::default()
            };

            for (px, py, pw, ph) in panel_positions {
                blur_regions.push(
                    BackdropRegion::new(px, py, pw, ph, blur_config).with_corner_radius(20.0),
                );

                let tint = self.color_theme.blur_tint();
                foreground_quads.push(
                    Quad::new()
                        .at(px, py)
                        .size(pw, ph)
                        .color(tint)
                        .corner_radius(20.0)
                        .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.1)),
                );
            }
        }

        // === Geometric overlay (center) ===
        if self.enable_geometry {
            // Outer rings (circles)
            for i in 0..RING_COUNT {
                let ring_progress = i as f32 / RING_COUNT as f32;
                let base_radius = 60.0 + ring_progress * (cx.min(cy) - 80.0);
                let pulse = self.audio.bass() * 20.0 * (1.0 - ring_progress * 0.5);
                let radius = base_radius + pulse;
                let ring_color = self.color_theme.ring_color(energy, i);
                let thickness = 1.5 + energy * 2.0;

                foreground_quads.push(
                    Quad::new()
                        .at(cx - radius, cy - radius)
                        .size(radius * 2.0, radius * 2.0)
                        .color(Color::TRANSPARENT)
                        .corner_radius(radius)
                        .border(thickness, ring_color),
                );
            }

            // Rotating hexagons at different radii
            let hex_count = 3;
            for i in 0..hex_count {
                let hex_radius = 80.0 + i as f32 * 60.0 + self.audio.mids() * 30.0;
                let hex_size = 25.0 + i as f32 * 10.0;
                // Degrees, reduced to one turn in f64.
                let hex_rotation = (time * f64::from(20.0 - i as f32 * 5.0)).rem_euclid(360.0)
                    as f32
                    * if i % 2 == 0 { 1.0 } else { -1.0 };
                let hex_color = self.color_theme.ring_color(energy, i);

                foreground_quads.push(
                    Quad::new()
                        .at(cx - hex_size / 2.0, cy - hex_radius - hex_size / 2.0)
                        .size(hex_size, hex_size)
                        .with_style(
                            Style::new()
                                .shape(Shape::hexagon())
                                .background(hex_color.with_alpha(0.3 + energy * 0.3))
                                .border(1.5, hex_color.with_alpha(0.6))
                                .rotate_degrees(hex_rotation)
                                .transform_origin(0.5, (hex_radius + hex_size / 2.0) / hex_size),
                        ),
                );
            }

            // Diamond accents at cardinal directions
            let diamond_radius = 100.0 + self.audio.highs() * 50.0;
            let diamond_size = 20.0 + energy * 10.0;
            let diamond_offsets = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]; // N, E, S, W
            for (i, (dx, dy)) in diamond_offsets.iter().enumerate() {
                let diamond_x = cx + dx * diamond_radius - diamond_size / 2.0;
                let diamond_y = cy + dy * diamond_radius - diamond_size / 2.0;
                let diamond_color = self.color_theme.ring_color(energy, i);

                foreground_quads.push(
                    Quad::new()
                        .at(diamond_x, diamond_y)
                        .size(diamond_size, diamond_size)
                        .with_style(
                            Style::new()
                                .shape(Shape::diamond())
                                .background(
                                    diamond_color.with_alpha(0.4 + self.audio.highs() * 0.4),
                                )
                                .shadow(6.0, diamond_color.with_alpha(0.3), [0.0, 0.0]),
                        ),
                );
            }

            // Triangle indicators pointing inward (audio flow visualization)
            let tri_count = 8;
            let tri_radius = 140.0 + self.audio.bass() * 40.0;
            let tri_size = 12.0 + self.audio.mids() * 8.0;
            let tri_rotation = (time * 0.2).rem_euclid(std::f64::consts::TAU) as f32;
            for i in 0..tri_count {
                let angle = (i as f32 / tri_count as f32) * std::f32::consts::TAU + tri_rotation;
                let tri_x = cx + angle.cos() * tri_radius;
                let tri_y = cy + angle.sin() * tri_radius;
                let tri_color = self.color_theme.particle_color(
                    time,
                    energy,
                    i as f32 * 0.1,
                    (i % 3) as u8,
                    ParticleLayer::Mid,
                );

                // Determine triangle direction (pointing toward center)
                let dir = match ((angle + std::f32::consts::FRAC_PI_4)
                    .rem_euclid(std::f32::consts::TAU)
                    / std::f32::consts::FRAC_PI_2) as u32
                {
                    0 => TriangleDirection::Left,  // Right side, point left
                    1 => TriangleDirection::Up,    // Bottom side, point up
                    2 => TriangleDirection::Right, // Left side, point right
                    _ => TriangleDirection::Down,  // Top side, point down
                };

                foreground_quads.push(
                    Quad::new()
                        .at(tri_x - tri_size / 2.0, tri_y - tri_size / 2.0)
                        .size(tri_size, tri_size)
                        .with_style(
                            Style::new()
                                .shape(Shape::triangle(dir))
                                .background(tri_color.with_alpha(0.5 + energy * 0.4))
                                .shadow(4.0, tri_color.with_alpha(0.3), [0.0, 0.0]),
                        ),
                );
            }

            let line_rotation = (time * 0.1).rem_euclid(std::f64::consts::TAU) as f32;
            for i in 0..RADIAL_LINE_COUNT {
                let angle =
                    (i as f32 / RADIAL_LINE_COUNT as f32) * std::f32::consts::TAU + line_rotation;
                let inner_radius = 40.0;
                let outer_radius = 80.0 + self.audio.mids() * 60.0;
                let length = outer_radius - inner_radius;
                let line_cx = cx + angle.cos() * (inner_radius + length / 2.0);
                let line_cy = cy + angle.sin() * (inner_radius + length / 2.0);
                let alpha = 0.15 + energy * 0.2;

                foreground_quads.push(
                    Quad::new()
                        .at(line_cx - length / 2.0, line_cy - 1.0)
                        .size(length, 2.0)
                        .color(self.color_theme.ring_color(energy, i % 3).with_alpha(alpha))
                        .rotation_3d(Rotation3D::rotate_z(angle.to_degrees()))
                        .transform_origin(0.5, 0.5),
                );
            }
        }

        // === Central glow ===
        let glow_size = 120.0 + self.audio.bass() * 80.0;
        let glow_color = self
            .color_theme
            .particle_color(time, energy, 0.5, 0, ParticleLayer::Mid);
        foreground_quads.push(
            Quad::new()
                .at(cx - glow_size, cy - glow_size)
                .size(glow_size * 2.0, glow_size * 2.0)
                .color(glow_color.with_alpha(0.08 + energy * 0.06))
                .corner_radius(glow_size)
                .shadow(glow_size * 0.5, glow_color.with_alpha(0.05), [0.0, 0.0]),
        );

        // === Central animated star (pulses with bass) ===
        let star_size = 40.0 + self.audio.bass() * 60.0;
        let star_rotation = (time * 30.0).rem_euclid(360.0) as f32; // Slow rotation, degrees
        let star_color = self
            .color_theme
            .particle_color(time, energy, 0.0, 0, ParticleLayer::Near);
        foreground_quads.push(
            Quad::new()
                .at(cx - star_size / 2.0, cy - star_size / 2.0)
                .size(star_size, star_size)
                .with_style(
                    Style::new()
                        .shape(Shape::star(5, CLASSIC_STAR_RATIO))
                        .background(star_color.with_alpha(0.7 + energy * 0.3))
                        .shadow(star_size * 0.4, star_color.with_alpha(0.4), [0.0, 0.0])
                        .rotate_degrees(star_rotation)
                        .transform_origin(0.5, 0.5),
                ),
        );

        // === Burst particles (stars, diamonds, hexagons) ===
        for b in &self.burst_particles {
            let color =
                self.color_theme
                    .particle_color(time, energy, b.hue_offset, 0, ParticleLayer::Near);

            let style = match b.shape {
                ParticleShape::Star => Style::new()
                    .shape(Shape::star(5, 0.4))
                    .background(color.with_alpha(b.alpha))
                    .shadow(b.size * 0.3, color.with_alpha(b.alpha * 0.4), [0.0, 0.0])
                    .rotate_degrees(b.rotation)
                    .transform_origin(0.5, 0.5),
                ParticleShape::Diamond => Style::new()
                    .shape(Shape::diamond())
                    .background(color.with_alpha(b.alpha))
                    .shadow(b.size * 0.3, color.with_alpha(b.alpha * 0.4), [0.0, 0.0])
                    .rotate_degrees(b.rotation)
                    .transform_origin(0.5, 0.5),
                ParticleShape::Hexagon => Style::new()
                    .shape(Shape::hexagon())
                    .background(color.with_alpha(b.alpha))
                    .shadow(b.size * 0.3, color.with_alpha(b.alpha * 0.4), [0.0, 0.0])
                    .rotate_degrees(b.rotation)
                    .transform_origin(0.5, 0.5),
                ParticleShape::Circle => Style::new()
                    .shape(Shape::Ellipse)
                    .background(color.with_alpha(b.alpha))
                    .shadow(b.size * 0.3, color.with_alpha(b.alpha * 0.4), [0.0, 0.0]),
            };

            foreground_quads.push(
                Quad::new()
                    .at(b.x - b.size / 2.0, b.y - b.size / 2.0)
                    .size(b.size, b.size)
                    .with_style(style),
            );
        }

        // === Mid particles with trails ===
        for p in &self.mid_particles {
            if self.enable_trails {
                for (trail_idx, &(trail_angle, trail_dist)) in p.trail.iter().enumerate() {
                    let fade = 1.0 - (trail_idx as f32 / TRAIL_LENGTH as f32);
                    let trail_x = cx + trail_angle.cos() * trail_dist;
                    let trail_y = cy + trail_angle.sin() * trail_dist;
                    let trail_size = p.size * fade * 0.7;
                    let trail_alpha = p.alpha * fade * 0.3;
                    let color = self.color_theme.particle_color(
                        time,
                        energy,
                        p.hue_offset,
                        p.frequency_band,
                        p.layer,
                    );

                    foreground_quads.push(
                        Quad::new()
                            .at(trail_x - trail_size / 2.0, trail_y - trail_size / 2.0)
                            .size(trail_size, trail_size)
                            .color(color.with_alpha(trail_alpha))
                            .corner_radius(trail_size / 2.0),
                    );
                }
            }

            let (x, y) = p.position(cx, cy);
            let color = self.color_theme.particle_color(
                time,
                energy,
                p.hue_offset,
                p.frequency_band,
                p.layer,
            );

            foreground_quads.push(
                Quad::new()
                    .at(x - p.size / 2.0, y - p.size / 2.0)
                    .size(p.size, p.size)
                    .color(color.with_alpha(p.alpha))
                    .corner_radius(p.size / 2.0)
                    .shadow(p.size * 0.3, color.with_alpha(0.2), [0.0, 0.0]),
            );
        }

        // === Near particles with trails ===
        for p in &self.near_particles {
            if self.enable_trails {
                for (trail_idx, &(trail_angle, trail_dist)) in p.trail.iter().enumerate() {
                    let fade = 1.0 - (trail_idx as f32 / TRAIL_LENGTH as f32);
                    let trail_x = cx + trail_angle.cos() * trail_dist;
                    let trail_y = cy + trail_angle.sin() * trail_dist;
                    let trail_size = p.size * fade * 0.8;
                    let trail_alpha = p.alpha * fade * 0.4;
                    let color = self.color_theme.particle_color(
                        time,
                        energy,
                        p.hue_offset,
                        p.frequency_band,
                        p.layer,
                    );

                    foreground_quads.push(
                        Quad::new()
                            .at(trail_x - trail_size / 2.0, trail_y - trail_size / 2.0)
                            .size(trail_size, trail_size)
                            .color(color.with_alpha(trail_alpha))
                            .corner_radius(trail_size / 2.0),
                    );
                }
            }

            let (x, y) = p.position(cx, cy);
            let color = self.color_theme.particle_color(
                time,
                energy,
                p.hue_offset,
                p.frequency_band,
                p.layer,
            );

            foreground_quads.push(
                Quad::new()
                    .at(x - p.size / 2.0, y - p.size / 2.0)
                    .size(p.size, p.size)
                    .color(color.with_alpha(p.alpha))
                    .corner_radius(p.size / 2.0)
                    .shadow(p.size * 0.5, color.with_alpha(0.3), [0.0, 0.0]),
            );
        }

        #[cfg(feature = "text")]
        {
            let hud_h = 54.0;
            let hud_y = (height - hud_h - 14.0).max(14.0);
            let hud_w = (width - 28.0).max(200.0);
            foreground_quads.push(
                Quad::new()
                    .at(14.0, hud_y)
                    .size(hud_w, hud_h)
                    .color(Color::srgba(0.04, 0.05, 0.09, 0.78))
                    .corner_radius(10.0)
                    .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.14))
                    .layer(RenderLayer::Overlay),
            );
        }

        (background_quads, blur_regions, foreground_quads)
    }

    fn blur_status_label(&self) -> &'static str {
        if !self.enable_blur {
            "OFF"
        } else if self.feedback_mode != FeedbackMode::Off {
            "OFF (Feedback active)"
        } else {
            "ON"
        }
    }

    fn update_fps(&mut self, dt: f32) {
        self.fps_frame_count += 1;
        self.fps_timer += dt;

        if self.fps_timer >= FPS_UPDATE_INTERVAL {
            self.current_fps = self.fps_frame_count as f32 / self.fps_timer;
            print!(
                "\rFPS: {:6.1} | Particles: {:5} | Theme: {:10} | Complexity: {}/5",
                self.current_fps,
                self.particle_count(),
                self.color_theme.name(),
                self.complexity_level + 1
            );
            use std::io::Write;
            let _ = std::io::stdout().flush();
            self.fps_frame_count = 0;
            self.fps_timer = 0.0;
        }
    }

    /// The pacer's raw visible-seconds clock, frozen while the window is
    /// hidden. Zero until the pacer exists.
    fn pacer_seconds(&self, now: Instant) -> f64 {
        self.pacer.as_ref().map_or(0.0, |p| p.time(now))
    }

    /// The playing timeline: pacer visible-time minus the paused offset,
    /// or the frozen snapshot while the user has paused.
    fn visible_time(&self, now: Instant) -> f64 {
        if self.paused {
            self.pause_time
        } else {
            self.pacer_seconds(now) - self.time_offset
        }
    }

    fn render(&mut self, now: Instant) -> Result<(), RenderError> {
        if self.gpu.is_none() || self.compositor.is_none() {
            return Ok(());
        }

        let frame_dt = now.duration_since(self.last_frame_time).as_secs_f32();
        self.last_frame_time = now;

        if !self.paused {
            self.update_fps(frame_dt);
        }

        let time = self.visible_time(now);

        // A reveal after the window was hidden must not step the whole
        // hidden interval as one giant physics dt.
        if self
            .pacer
            .as_mut()
            .is_some_and(FramePacer::take_resume_pending)
        {
            self.engine.reset_after_idle();
        }

        let (width, height) = self.compositor.as_ref().unwrap().logical_size();

        // Run physics
        if !self.paused {
            let (ticks, _) = self.engine.update();
            let dt = 1.0 / self.engine.tick_rate_hz() as f32;
            for _ in 0..ticks {
                self.run_physics_tick(dt, time, width, height);
            }
        }

        let (background_quads, blur_regions, foreground_quads) =
            self.generate_instances(width, height, time);

        #[cfg(feature = "text")]
        let blur_label = self.blur_status_label();

        let gpu = self.gpu.as_ref().unwrap();
        let compositor = self.compositor.as_mut().unwrap();

        // Update feedback config for animated modes (Ripple has time-varying phase)
        if self.feedback_mode == FeedbackMode::Ripple {
            compositor.update_feedback(FeedbackConfig::ripple(ripple_phase(time)));
        }

        let output = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Timeout));
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Outdated));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Lost));
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(RenderError::SurfaceOccluded);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(RenderError::SurfaceAcquire(SurfaceFailure::Validation));
            }
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });

        let bg = self.color_theme.background_color(self.audio.energy());
        let clear_color = wgpu::Color {
            r: bg.r as f64,
            g: bg.g as f64,
            b: bg.b as f64,
            a: 1.0,
        };

        #[cfg(feature = "text")]
        {
            let hud_y = (height - 54.0 - 14.0).max(14.0);
            let paused_tag = if self.paused { " | PAUSED" } else { "" };
            let status_line = format!(
                "Audio: {} | Theme: {} | Complexity: {}/5 | Blur: {} | Feedback: {} | Geo: {} | Trails: {}{}",
                self.audio.pattern.name(),
                self.color_theme.name(),
                self.complexity_level + 1,
                blur_label,
                self.feedback_mode.name(),
                if self.enable_geometry { "ON" } else { "OFF" },
                if self.enable_trails { "ON" } else { "OFF" },
                paused_tag,
            );
            compositor
                .text(&status_line)
                .at(26.0, hud_y + 9.0)
                .size(13.0)
                .color(Color::srgba(0.95, 0.96, 1.0, 0.96))
                .layer(RenderLayer::Overlay)
                .queue();
            compositor
                .text("1-3: Audio | Left/Right: Theme | Up/Down: Complexity | B: Blur | F: Feedback | G: Geo | T: Trails | Space: Pause | Q/Esc: Quit")
                .at(26.0, hud_y + 30.0)
                .size(12.0)
                .color(Color::srgba(0.72, 0.78, 0.88, 0.92))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        if self.enable_blur && self.feedback_mode == FeedbackMode::Off && !blur_regions.is_empty() {
            // Pass background_quads behind the blur panels and foreground_quads sharp on top.
            compositor
                .render(
                    &gpu.device,
                    &gpu.queue,
                    RenderRequest {
                        backdrop: Some(BackdropRequest {
                            regions: &blur_regions,
                            foreground: &foreground_quads,
                        }),
                        ..RenderRequest::new(
                            &mut encoder,
                            &view,
                            &background_quads,
                            clear_color,
                            time,
                        )
                    },
                )
                .expect("render failed");
        } else {
            let mut all_quads = background_quads;
            all_quads.extend(foreground_quads);
            compositor
                .render(
                    &gpu.device,
                    &gpu.queue,
                    RenderRequest::new(&mut encoder, &view, &all_quads, clear_color, time),
                )
                .expect("render failed");
        }

        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(output);

        self.frame_count += 1;
        Ok(())
    }

    fn print_status(&self) {
        println!();
        println!(
            "Audio: {} | Theme: {} | Complexity: {}/5 | Particles: {} | Trails: {} | Geometry: {} | Blur: {} | Feedback: {}",
            self.audio.pattern.name(),
            self.color_theme.name(),
            self.complexity_level + 1,
            self.particle_count(),
            if self.enable_trails { "ON" } else { "OFF" },
            if self.enable_geometry { "ON" } else { "OFF" },
            self.blur_status_label(),
            self.feedback_mode.name(),
        );
    }
}

impl ApplicationHandler for VisualizerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("Lumina Music Visualizer")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720));

        let window = Arc::new(event_loop.create_window(window_attrs).unwrap());
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;

        let gpu = pollster::block_on(GpuState::new(window.clone(), size.width, size.height))
            .expect("Failed to create GPU state");

        let builder = Compositor::builder()
            .size(size.width, size.height)
            .scale(scale_factor)
            .buffer_capacity(10000) // More capacity for complex scenes
            .with_feedback(); // Enable feedback effects for tunnel/trails/warp
        #[cfg(feature = "text")]
        let builder = builder.with_text();
        let compositor = builder
            .build(
                gpu.device.clone(),
                gpu.queue.clone(),
                gpu.surface_config.format,
            )
            .expect("Failed to create compositor");

        let (lw, lh) = compositor.logical_size();
        self.init_particles(lw, lh);

        self.window = Some(window);
        self.gpu = Some(gpu);
        self.compositor = Some(compositor);
        self.pacer = Some(FramePacer::new(Instant::now()));
        self.time_offset = 0.0;
        self.last_frame_time = Instant::now();
        self.engine.reset();

        println!();
        println!("╔══════════════════════════════════════════════════════════════╗");
        println!("║              Lumina Music Visualizer                         ║");
        println!("╚══════════════════════════════════════════════════════════════╝");
        println!();
        println!("Controls:");
        println!("  ↑/↓      Complexity (particle count)");
        println!("  ←/→      Color theme");
        println!("  1/2/3    Audio: Ambient/Pulse/Chaos");
        println!("  T        Toggle trails");
        println!("  G        Toggle geometry");
        println!("  B        Toggle blur panels");
        println!("  F        Cycle feedback (Off/Tunnel/Trails/Psychedelic/Ripple)");
        println!("  Space    Pause");
        println!("  Q/Esc    Quit");
        self.print_status();
        println!();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = Instant::now();
        if let Some(pacer) = self.pacer.as_mut() {
            pacer.observe_window_event(&event, now);
        }

        match event {
            WindowEvent::CloseRequested => {
                println!(); // Clear FPS line
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed() {
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                            println!();
                            event_loop.exit();
                        }
                        PhysicalKey::Code(KeyCode::Space) => {
                            self.paused = !self.paused;
                            let raw = self.pacer_seconds(now);
                            if self.paused {
                                // Snapshot the playing timeline so it freezes.
                                self.pause_time = raw - self.time_offset;
                                println!("\n⏸ Paused");
                            } else {
                                // Fold the paused interval into the offset and reset the
                                // physics clock so resuming doesn't replay a burst of ticks.
                                self.time_offset = raw - self.pause_time;
                                self.engine.reset_after_idle();
                                println!("\n▶ Playing");
                            }
                            if let Some(window) = &self.window {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp) => {
                            if self.complexity_level < COMPLEXITY_LEVELS.len() - 1 {
                                self.complexity_level += 1;
                                if let Some(compositor) = &self.compositor {
                                    let (w, h) = compositor.logical_size();
                                    self.init_particles(w, h);
                                }
                                self.print_status();
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown) => {
                            if self.complexity_level > 0 {
                                self.complexity_level -= 1;
                                if let Some(compositor) = &self.compositor {
                                    let (w, h) = compositor.logical_size();
                                    self.init_particles(w, h);
                                }
                                self.print_status();
                            }
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight) => {
                            self.color_theme = self.color_theme.next();
                            self.print_status();
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft) => {
                            self.color_theme = self.color_theme.prev();
                            self.print_status();
                        }
                        PhysicalKey::Code(KeyCode::Digit1) => {
                            self.audio.pattern = AudioPattern::Ambient;
                            println!("\nAudio: Ambient (slow waves)");
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::Digit2) => {
                            self.audio.pattern = AudioPattern::Pulse;
                            println!("\nAudio: Pulse (steady beat)");
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::Digit3) => {
                            self.audio.pattern = AudioPattern::Chaos;
                            println!("\nAudio: Chaos (complex)");
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyT) => {
                            self.enable_trails = !self.enable_trails;
                            self.print_status();
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyG) => {
                            self.enable_geometry = !self.enable_geometry;
                            self.print_status();
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyB) => {
                            self.enable_blur = !self.enable_blur;
                            self.print_status();
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyF) => {
                            self.feedback_mode = self.feedback_mode.next();
                            // Update feedback on compositor
                            let time = self.visible_time(now);
                            if let Some(compositor) = &mut self.compositor {
                                if let Some(config) = self.feedback_mode.to_config(time) {
                                    let _ = compositor.enable_feedback(config);
                                } else {
                                    compositor.disable_feedback();
                                }
                            }
                            self.print_status();
                            if self.paused
                                && let Some(window) = &self.window
                            {
                                window.request_redraw();
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if let (Some(gpu), Some(compositor)) = (&mut self.gpu, &mut self.compositor) {
                    gpu.resize(size.width, size.height);
                    compositor
                        .resize(&gpu.device, size.width, size.height)
                        .expect("the window fits the device's textures");
                    let (lw, lh) = compositor.logical_size();
                    self.init_particles(lw, lh);
                }
            }
            WindowEvent::RedrawRequested => {
                let result = self.render(now);
                if let Some(pacer) = self.pacer.as_mut() {
                    pacer.observe_frame_result(&result, now);
                }
                if let Err(e) = result {
                    match e {
                        RenderError::SurfaceAcquire(SurfaceFailure::Lost) => {
                            if let Some(gpu) = &mut self.gpu {
                                let (w, h) = (gpu.surface_config.width, gpu.surface_config.height);
                                gpu.resize(w, h);
                            }
                        }
                        // Occlusion/timeout is how a hidden window is inferred;
                        // the pacer has already recorded it. Not an error.
                        RenderError::SurfaceOccluded
                        | RenderError::SurfaceAcquire(SurfaceFailure::Timeout) => {}
                        _ => eprintln!("\nRender error: {e}"),
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // The visualizer animates continuously while playing; a paused clock
        // has nothing to redraw and lets the loop idle until the next event.
        let has_continuous = !self.paused;
        let (Some(pacer), Some(window)) = (self.pacer.as_mut(), self.window.as_ref()) else {
            return;
        };
        let pace = pacer.decide(
            Instant::now(),
            DecideInputs {
                animations_active: false,
                has_continuous,
                external_deadline: None,
            },
        );
        match pace {
            Pace::Render => window.request_redraw(),
            Pace::WakeAt(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
            Pace::Sleep => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

// ============================================================================
// Utilities
// ============================================================================

fn hash_float(seed: u32) -> f32 {
    let h = seed.wrapping_mul(2654435761);
    let h = h ^ (h >> 16);
    let h = h.wrapping_mul(2246822519);
    let h = h ^ (h >> 13);
    (h as f32) / (u32::MAX as f32)
}

fn hash_float2(seed1: u32, seed2: u32) -> f32 {
    hash_float(seed1.wrapping_mul(31).wrapping_add(seed2))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

fn main() {
    tracing_subscriber::fmt::init();
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = VisualizerApp::new();
    event_loop.run_app(&mut app).unwrap();
}
