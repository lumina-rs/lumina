//! Music Visualizer Demo — Harmonic Observatory
//!
//! A cohesive, audio-reactive visualizer built on Lumina's SDF shapes, gradients,
//! optical glass materials, and temporal feedback pipeline:
//!
//! - **48-bin simulated spectrum + 48-vertex spectral corona** — Kick punch,
//!   harmonic swells, hi-hat sparkle, and multi-bar musical phrasing driving a
//!   360° radial frequency crown with peak caps and an arbitrary-vertex filled
//!   spectral silhouette (`Shape::polygon`)
//! - **Luminous harmonic core & 64-point waveform ring** — Layered volumetric
//!   halos, counter-rotating `Shape::Arc` orbital filigree, and a continuous
//!   GPU-evaluated radial harmonic waveform (`Shape::polyline`)
//! - **Spatial 2D curl-flow ribbons** — Particles advected along a coherent vortex +
//!   curl field, rendered as seamless GPU `Shape::polyline` streamlines
//! - **Bass shockwaves & light sparks** — Expanding harmonic rings and velocity-aligned
//!   sparks with frame-rate-independent exponential drag
//! - **36-vertex audio-reactive optical glass lens (`B`)** — Refracting organic
//!   liquid-glass polygon aperture framing the core
//! - **Audio-reactive, dt-normalized feedback (`F`)** — Additive Tunnel, Trails,
//!   Psychedelic swirl, and liquid Ripple modes with crisp `RenderLayer::Overlay`
//!   HUD and live 64-point energy sparkline
//!
//! Controls:
//!   1/2/3      - Audio mood: Ambient / Pulse / Chaos
//!   Left/Right - Cycle color palette (Nebula / Aurora / Solar / Abyss / Obsidian)
//!   Up/Down    - Adjust complexity (particle & ribbon count, 1–5)
//!   F          - Cycle feedback mode (Off / Tunnel / Trails / Psychedelic / Ripple)
//!   B          - Toggle optical glass lens (refracts live scene & feedback trails)
//!   G          - Toggle harmonic core & radial spectrum geometry
//!   W          - Toggle harmonic waveform ring & spectral corona
//!   T          - Toggle flow ribbons
//!   H          - Toggle HUD visibility
//!   F9         - Toggle live profiler overlay (`--features profiler`)
//!   Space      - Pause / resume
//!   Q/Escape   - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::time::Duration;

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::backend::gradients::Gradient;
use lumina::compositor::{BackdropConfig, FeedbackConfig, WarpMode};
use lumina::math::spring_step;
use lumina::{
    Color, DisplacementShape, JoinStyle, Material, Quad, Radius, RenderLayer, Shape, Style,
    Transition,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

// ============================================================================
// Configuration
// ============================================================================

const SPECTRUM_BINS: usize = 48;
const GLASS_LENS_VERTICES: usize = 36;
const CORONA_VERTICES: usize = SPECTRUM_BINS;
const WAVEFORM_POINTS: usize = 64;
const ENERGY_HISTORY_LEN: usize = 64;
const ENERGY_SAMPLE_INTERVAL: f32 = 1.0 / 40.0;
const RIBBON_POINTS: usize = 12;
/// Minimum travel distance in logical pixels before recording a new ribbon vertex.
const RIBBON_MIN_STEP_PX: f32 = 9.0;
const FPS_WINDOW_SECS: f32 = 0.5;

/// Complexity levels: (nebula_clouds, bg_flow_particles, fg_flow_particles).
const COMPLEXITY_LEVELS: [(usize, usize, usize); 5] = [
    (3, 32, 16),  // 1: Minimal
    (3, 56, 28),  // 2: Light
    (4, 84, 42),  // 3: Medium (default)
    (4, 120, 60), // 4: Heavy
    (4, 160, 80), // 5: Intense
];

// ============================================================================
// Color Palettes
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorPalette {
    Nebula,
    Aurora,
    Solar,
    Abyss,
    Obsidian,
}

impl ColorPalette {
    fn next(self) -> Self {
        match self {
            Self::Nebula => Self::Aurora,
            Self::Aurora => Self::Solar,
            Self::Solar => Self::Abyss,
            Self::Abyss => Self::Obsidian,
            Self::Obsidian => Self::Nebula,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Nebula => Self::Obsidian,
            Self::Aurora => Self::Nebula,
            Self::Solar => Self::Aurora,
            Self::Abyss => Self::Solar,
            Self::Obsidian => Self::Abyss,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Nebula => "Nebula",
            Self::Aurora => "Aurora",
            Self::Solar => "Solar",
            Self::Abyss => "Abyss",
            Self::Obsidian => "Obsidian",
        }
    }

    /// Deep obsidian backdrop in linear RGB (sRGB surfaces gamma-encode
    /// `wgpu::Color`, so small linear values ~0.002–0.006 yield rich `#0A0816`
    /// night contrast instead of washed-out gray).
    fn clear_color(self, energy: f32, additive_feedback: bool) -> wgpu::Color {
        let scale = if additive_feedback { 0.25 } else { 1.0 };
        let lift = energy * 0.0025;
        let (r, g, b) = match self {
            Self::Nebula => (0.0030 + lift * 0.7, 0.0018, 0.0075 + lift),
            Self::Aurora => (0.0014, 0.0040 + lift, 0.0060 + lift * 0.8),
            Self::Solar => (0.0065 + lift, 0.0018 + lift * 0.3, 0.0024),
            Self::Abyss => (0.0012, 0.0032 + lift * 0.6, 0.0080 + lift),
            Self::Obsidian => (
                0.0025 + lift * 0.4,
                0.0027 + lift * 0.4,
                0.0038 + lift * 0.5,
            ),
        };
        wgpu::Color {
            r: f64::from(r * scale),
            g: f64::from(g * scale),
            b: f64::from(b * scale),
            a: 1.0,
        }
    }

    /// Evaluates a smooth three-stop harmonic color across `t` in `0.0..=1.0`,
    /// warming toward an incandescent core highlight as `intensity` approaches 1.
    fn sample(self, t: f32, intensity: f32, time: f64) -> Color {
        let t = t.clamp(0.0, 1.0);
        let drift = (time * 0.08).sin() as f32 * 14.0;
        let (h_low, h_mid, h_high, sat_base) = match self {
            Self::Nebula => (258.0, 312.0, 192.0, 0.88),
            Self::Aurora => (176.0, 146.0, 268.0, 0.82),
            Self::Solar => (348.0, 22.0, 48.0, 0.92),
            Self::Abyss => (224.0, 194.0, 166.0, 0.84),
            Self::Obsidian => (218.0, 212.0, 200.0, 0.14),
        };

        let hue = if t < 0.5 {
            lerp_hue(h_low, h_mid, t * 2.0)
        } else {
            lerp_hue(h_mid, h_high, (t - 0.5) * 2.0)
        } + drift;

        // Keep saturated midtones deep and punchy; only hot peaks approach white-hot.
        let hot = ((intensity - 0.55) / 0.45).clamp(0.0, 1.0).powf(1.6);
        let sat = (sat_base * (1.0 - hot * 0.55)).clamp(0.0, 1.0);
        let light = (0.36 + intensity * 0.24 + hot * 0.28).clamp(0.18, 0.94);

        let (r, g, b) = hsl_to_rgb(hue, sat, light);
        Color::srgba(r, g, b, 1.0)
    }

    fn glass_tint(self) -> Color {
        match self {
            Self::Nebula => Color::srgba(0.16, 0.10, 0.28, 0.12),
            Self::Aurora => Color::srgba(0.08, 0.22, 0.20, 0.12),
            Self::Solar => Color::srgba(0.28, 0.12, 0.08, 0.12),
            Self::Abyss => Color::srgba(0.08, 0.16, 0.28, 0.12),
            Self::Obsidian => Color::srgba(0.16, 0.18, 0.22, 0.12),
        }
    }
}

/// Shortest-arc hue interpolation in degrees (handles wraparound cleanly).
fn lerp_hue(a: f32, b: f32, t: f32) -> f32 {
    let mut delta = (b - a).rem_euclid(360.0);
    if delta > 180.0 {
        delta -= 360.0;
    }
    (a + delta * t).rem_euclid(360.0)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let h = h.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let sector = h / 60.0;
    let x = c * (1.0 - (sector % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match sector as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        (r + m).clamp(0.0, 1.0),
        (g + m).clamp(0.0, 1.0),
        (b + m).clamp(0.0, 1.0),
    )
}

// ============================================================================
// Multi-Band Musical Spectrum Simulator
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioMood {
    Ambient,
    Pulse,
    Chaos,
}

impl AudioMood {
    fn name(self) -> &'static str {
        match self {
            Self::Ambient => "Ambient",
            Self::Pulse => "Pulse",
            Self::Chaos => "Chaos",
        }
    }
}

struct AudioSpectrum {
    time: f64,
    mood: AudioMood,
    bins: [f32; SPECTRUM_BINS],
    bin_vel: [f32; SPECTRUM_BINS],
    peak_caps: [f32; SPECTRUM_BINS],
    bass: f32,
    mids: f32,
    highs: f32,
    energy: f32,
    beat_pulse: f32,
    prev_kick: f32,
    kick_triggered: bool,
}

impl AudioSpectrum {
    fn new() -> Self {
        Self {
            time: 0.0,
            mood: AudioMood::Pulse,
            bins: [0.0; SPECTRUM_BINS],
            bin_vel: [0.0; SPECTRUM_BINS],
            peak_caps: [0.0; SPECTRUM_BINS],
            bass: 0.0,
            mids: 0.0,
            highs: 0.0,
            energy: 0.0,
            beat_pulse: 0.0,
            prev_kick: 0.0,
            kick_triggered: false,
        }
    }

    fn update(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        self.time += f64::from(dt);
        let t = self.time;

        // Multi-bar musical phrasing (slow build and release over ~16 seconds)
        let phrase = ((t * 0.38).sin() as f32 * 0.5 + 0.5).powf(0.8);
        let (kick_env, chord_center, arp_pos, hat_env) = match self.mood {
            AudioMood::Ambient => {
                let swell = (t * 0.45).sin() as f32 * 0.5 + 0.5;
                let sub = ((t * 0.72).sin() as f32 * 0.5 + 0.5).powf(2.5) * 0.75;
                let chord = 0.35 + (t * 0.22).sin() as f32 * 0.20;
                let chime = ((t * 1.9).sin() as f32 * 0.5 + 0.5).powf(5.0) * 0.55;
                (
                    sub * (0.6 + 0.4 * swell),
                    chord,
                    (t * 0.14).rem_euclid(1.0) as f32,
                    chime,
                )
            }
            AudioMood::Pulse => {
                // 124 BPM driving kick (2.067 Hz) + syncopated offbeat hats + sweeping synth arp
                let beat_phase = (t * 2.067).rem_euclid(1.0) as f32;
                let kick = (-beat_phase * 7.5).exp() * (0.72 + 0.28 * phrase);
                let off_phase = (t * 4.134 + 0.5).rem_euclid(1.0) as f32;
                let hat = (-off_phase * 14.0).exp() * (0.45 + 0.45 * phrase);
                let chord = 0.42 + (t * 0.52).sin() as f32 * 0.18;
                let arp = 0.28 + 0.52 * ((t * 1.033).sin() as f32 * 0.5 + 0.5);
                (kick, chord, arp, hat)
            }
            AudioMood::Chaos => {
                // Breakbeat syncopation + fast frequency cascades
                let p1 = (t * 2.65).rem_euclid(1.0) as f32;
                let p2 = (t * 3.97 + 0.33).rem_euclid(1.0) as f32;
                let kick = ((-p1 * 8.0).exp() * 0.85 + (-p2 * 10.0).exp() * 0.55).min(1.0);
                let hat = (((t * 11.3).sin() * (t * 7.1).cos()) as f32 * 0.5 + 0.5).powf(3.0);
                let chord = 0.5 + (t * 1.7).sin() as f32 * 0.3;
                let arp = (t * 0.85).rem_euclid(1.0) as f32;
                (kick, chord, arp, hat)
            }
        };

        // Detect kick transients for shockwaves and sparks
        let kick_thresh = match self.mood {
            AudioMood::Ambient => 0.56,
            AudioMood::Pulse => 0.62,
            AudioMood::Chaos => 0.64,
        };
        self.kick_triggered = kick_env > kick_thresh && self.prev_kick <= kick_thresh;
        self.prev_kick = kick_env;

        if self.kick_triggered {
            self.beat_pulse = 1.0;
        } else {
            self.beat_pulse *= (-dt * 5.5).exp();
        }

        // Synthesize per-bin spectral targets across low, mid, and high bands
        for i in 0..SPECTRUM_BINS {
            let f = i as f32 / (SPECTRUM_BINS - 1) as f32;

            // Sub-bass / kick Gaussian centered near bin 2..8
            let bass_shape = (-(f - 0.10).powi(2) / 0.016).exp() * kick_env * 1.15;

            // Warm harmonic chord swell in mids
            let chord_shape = (-(f - chord_center).powi(2) / 0.022).exp()
                * (0.32 + 0.42 * phrase)
                * (0.75 + 0.25 * (t * 2.1 + f64::from(f) * 8.0).sin() as f32);

            // Moving synth arpeggio peak
            let arp_shape = (-(f - arp_pos).powi(2) / 0.005).exp() * (0.45 + 0.45 * phrase);

            // High-frequency shimmer & hi-hat transients
            let high_band = ((f - 0.52) / 0.48).clamp(0.0, 1.0);
            let sparkle = ((t * (5.0 + (i % 7) as f64 * 1.3) + i as f64 * 1.9).sin() as f32 * 0.5
                + 0.5)
                .powf(1.5);
            let high_shape = high_band * (hat_env * 0.78 + sparkle * 0.44);

            // Subtle traveling harmonic wave so every bin has organic individuality
            let ripple = ((f * 14.0 - t as f32 * 3.2).sin() * 0.5 + 0.5) * (0.12 + 0.10 * phrase);

            let target =
                (bass_shape + chord_shape + arp_shape + high_shape + ripple).clamp(0.0, 1.0);

            // Fast response on rises, smooth decay on falls
            let (ms, bounce) = if target > self.bins[i] {
                (140, 0.12)
            } else {
                (340, 0.0)
            };
            (self.bins[i], self.bin_vel[i]) = spring_step(
                self.bins[i],
                self.bin_vel[i],
                target,
                Transition::spring(Duration::from_millis(ms), bounce),
                dt,
            );
            self.bins[i] = self.bins[i].clamp(0.0, 1.0);

            // Peak-hold caps rise immediately and settle gently
            if self.bins[i] >= self.peak_caps[i] {
                self.peak_caps[i] = self.bins[i];
            } else {
                self.peak_caps[i] = (self.peak_caps[i] - dt * 0.42).max(self.bins[i]);
            }
        }

        // Band summaries
        self.bass = self.bins[0..14].iter().sum::<f32>() / 14.0;
        self.mids = self.bins[14..32].iter().sum::<f32>() / 18.0;
        self.highs = self.bins[32..48].iter().sum::<f32>() / 16.0;
        self.energy = (self.bass * 0.48 + self.mids * 0.34 + self.highs * 0.18).clamp(0.0, 1.0);
    }
}

// ============================================================================
// Feedback Modes (Audio-Reactive & dt-Normalized)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    fn from_env() -> Self {
        match std::env::var("LUMINA_VIZ_FEEDBACK")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "tunnel" => Self::Tunnel,
            "trails" => Self::Trails,
            "psychedelic" => Self::Psychedelic,
            "ripple" => Self::Ripple,
            _ => Self::Off,
        }
    }

    fn is_additive(self) -> bool {
        matches!(self, Self::Tunnel | Self::Trails | Self::Psychedelic)
    }

    /// Builds an audio-reactive, frame-rate-normalized FeedbackConfig so 60 Hz
    /// and 120 Hz displays produce matching trail persistence and motion speed.
    fn to_config(self, time: f64, dt: f32, audio: &AudioSpectrum) -> Option<FeedbackConfig> {
        let dt_scale = if dt > 0.0 {
            (dt * 60.0).clamp(0.25, 2.0)
        } else {
            1.0
        };
        let phase = time.rem_euclid(f64::from(TAU)) as f32;

        match self {
            Self::Off => None,
            Self::Tunnel => Some(FeedbackConfig {
                decay: 0.83_f32.powf(dt_scale),
                zoom: 1.0 + (0.016 + audio.bass * 0.028 + audio.beat_pulse * 0.014) * dt_scale,
                rotation: (0.004 + audio.mids * 0.010) * dt_scale,
                translation: [0.0, 0.0],
                warp: WarpMode::Radial {
                    strength: 0.008 + audio.bass * 0.016,
                },
                additive_blend: true,
            }),
            Self::Trails => Some(FeedbackConfig {
                decay: 0.85_f32.powf(dt_scale),
                zoom: 1.0 + (0.003 + audio.energy * 0.005) * dt_scale,
                rotation: 0.0,
                translation: [0.0, 0.0],
                warp: WarpMode::None,
                additive_blend: true,
            }),
            Self::Psychedelic => Some(FeedbackConfig {
                decay: 0.84_f32.powf(dt_scale),
                zoom: 1.0 + (0.007 + audio.energy * 0.012) * dt_scale,
                rotation: (0.006 + audio.mids * 0.014) * dt_scale,
                translation: [0.0, 0.0],
                warp: WarpMode::Swirl {
                    strength: 0.055 + audio.energy * 0.085,
                    center: [0.5, 0.5],
                },
                additive_blend: true,
            }),
            Self::Ripple => Some(FeedbackConfig {
                decay: 0.89_f32.powf(dt_scale),
                zoom: 1.0 + 0.002 * dt_scale,
                rotation: 0.0,
                translation: [0.0, 0.0],
                warp: WarpMode::Wave {
                    amplitude: 0.004 + audio.bass * 0.009,
                    frequency: 5.5,
                    phase,
                },
                additive_blend: false,
            }),
        }
    }
}

// ============================================================================
// Spatial 2D Curl Flow Field & Particles
// ============================================================================

/// Evaluates a smooth spatial 2D velocity field combining a gentle swirl around
/// `(cx, cy)` with multi-octave trigonometric curl waves so nearby particles
/// travel along coherent ribbons rather than independent random sine wobbles.
fn flow_velocity(x: f32, y: f32, cx: f32, cy: f32, time: f64, energy: f32) -> (f32, f32) {
    let scale = 0.0032;
    let nx = (x - cx) * scale;
    let ny = (y - cy) * scale;
    let t = time as f32 * 0.35;

    // Approximate curl of a smooth scalar potential psi(nx, ny, t)
    let dpsi_dy = (nx * 1.4 + t).cos() * (ny * 1.7 - t * 0.7).cos() * 1.7
        + (nx * 2.6 - ny * 2.1 + t * 1.2).sin() * (-1.1);
    let dpsi_dx = -(nx * 1.4 + t).sin() * (ny * 1.7 - t * 0.7).sin() * 1.4
        + (nx * 2.6 - ny * 2.1 + t * 1.2).sin() * 1.3;

    // Gentle orbital cohesion so ribbons sweep gracefully around the core
    let dx = x - cx;
    let dy = y - cy;
    let dist = dx.hypot(dy).max(40.0);
    let tx = -dy / dist;
    let ty = dx / dist;
    let swirl_weight = (260.0 / dist).clamp(0.25, 1.15);

    let speed = 58.0 + energy * 125.0;
    let vx = (dpsi_dy * 0.75 + tx * swirl_weight * 0.9) * speed;
    let vy = (-dpsi_dx * 0.75 + ty * swirl_weight * 0.9) * speed;
    (vx, vy)
}

/// Atmospheric background cloud slowly drifting behind the glass lens.
struct NebulaCloud {
    angle: f32,
    orbit_radius: f32,
    angular_speed: f32,
    base_size: f32,
    palette_t: f32,
    phase: f32,
}

impl NebulaCloud {
    fn new(index: usize, total: usize, min_dim: f32) -> Self {
        let i = index as u32;
        Self {
            angle: (index as f32 / total.max(1) as f32) * TAU + hash2(i, 1) * 0.4,
            orbit_radius: min_dim * (0.14 + hash2(i, 2) * 0.34),
            angular_speed: (0.04 + hash2(i, 3) * 0.05)
                * if index.is_multiple_of(2) { 1.0 } else { -1.0 },
            base_size: min_dim * (0.20 + hash2(i, 4) * 0.16),
            palette_t: index as f32 / total.max(1) as f32,
            phase: hash2(i, 5) * TAU,
        }
    }
}

/// Particle advected by the spatial curl flow field, leaving tapered ribbons.
struct FlowParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    base_size: f32,
    palette_t: f32,
    bin_index: usize,
    foreground: bool,
    trail: VecDeque<(f32, f32)>,
}

impl FlowParticle {
    fn new(index: usize, width: f32, height: f32, foreground: bool) -> Self {
        let seed = index as u32 + if foreground { 5000 } else { 1000 };
        let x = hash2(seed, 10) * width;
        let y = hash2(seed, 11) * height;
        let base_size = if foreground {
            2.6 + hash2(seed, 12) * 2.4
        } else {
            3.5 + hash2(seed, 12) * 3.5
        };
        let mut trail = VecDeque::with_capacity(RIBBON_POINTS);
        trail.push_front((x, y));

        Self {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            base_size,
            palette_t: hash2(seed, 13),
            bin_index: index % SPECTRUM_BINS,
            foreground,
            trail,
        }
    }

    fn update(
        &mut self,
        dt: f32,
        time: f64,
        width: f32,
        height: f32,
        audio: &AudioSpectrum,
        enable_trails: bool,
    ) {
        let cx = width * 0.5;
        let cy = height * 0.5;
        let band = audio.bins[self.bin_index];
        let speed_mult = if self.foreground { 1.25 } else { 0.82 } * (0.85 + band * 0.75);
        let (tvx, tvy) = flow_velocity(self.x, self.y, cx, cy, time, audio.energy);

        // Smoothly steer into the flow field
        let blend = 1.0 - (-dt * 4.5).exp();
        self.vx += (tvx * speed_mult - self.vx) * blend;
        self.vy += (tvy * speed_mult - self.vy) * blend;

        self.x += self.vx * dt;
        self.y += self.vy * dt;

        // Wrap around viewport with generous margin and reset trail to avoid screen-spanning lines
        let margin = 48.0;
        let mut wrapped = false;
        if self.x < -margin {
            self.x = width + margin;
            wrapped = true;
        } else if self.x > width + margin {
            self.x = -margin;
            wrapped = true;
        }
        if self.y < -margin {
            self.y = height + margin;
            wrapped = true;
        } else if self.y > height + margin {
            self.y = -margin;
            wrapped = true;
        }

        if wrapped {
            self.trail.clear();
            self.trail.push_front((self.x, self.y));
            return;
        }

        if enable_trails {
            let should_push = self
                .trail
                .front()
                .is_none_or(|&(lx, ly)| (self.x - lx).hypot(self.y - ly) >= RIBBON_MIN_STEP_PX);
            if should_push {
                self.trail.push_front((self.x, self.y));
                while self.trail.len() > RIBBON_POINTS {
                    self.trail.pop_back();
                }
            }
        } else if !self.trail.is_empty() {
            self.trail.clear();
        }
    }
}

/// Expanding harmonic shockwave ring emitted on bass kick transients.
struct Shockwave {
    start_radius: f32,
    radius: f32,
    max_radius: f32,
    age: f32,
    duration: f32,
    life: f32,
    palette_t: f32,
}

impl Shockwave {
    fn new(start_radius: f32, max_radius: f32, intensity: f32, palette_t: f32) -> Self {
        Self {
            start_radius,
            radius: start_radius,
            max_radius,
            age: 0.0,
            duration: (1.25 - intensity * 0.25).clamp(0.85, 1.30),
            life: 1.0,
            palette_t,
        }
    }

    fn update(&mut self, dt: f32) {
        self.age += dt;
        let t = (self.age / self.duration.max(0.01)).clamp(0.0, 1.0);
        // Analytic ease-out expansion so rings glide smoothly to max_radius and expire cleanly
        let eased = 1.0 - (1.0 - t).powf(2.4);
        self.radius = self.start_radius + (self.max_radius - self.start_radius) * eased;
        self.life = 1.0 - t;
    }

    fn is_alive(&self) -> bool {
        self.age < self.duration
    }
}

/// Velocity-aligned light spark emitted radially on kick hits.
struct LightSpark {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
    max_life: f32,
    palette_t: f32,
}

impl LightSpark {
    fn new(cx: f32, cy: f32, start_r: f32, seed: u32, intensity: f32) -> Self {
        let angle = hash2(seed, 301) * TAU;
        let speed = 220.0 + intensity * 260.0 + hash2(seed, 302) * 180.0;
        Self {
            x: cx + angle.cos() * start_r,
            y: cy + angle.sin() * start_r,
            vx: angle.cos() * speed,
            vy: angle.sin() * speed,
            life: 1.0,
            max_life: 0.75 + hash2(seed, 303) * 0.55,
            palette_t: hash2(seed, 304),
        }
    }

    fn update(&mut self, dt: f32) {
        self.x += self.vx * dt;
        self.y += self.vy * dt;
        // Frame-rate-independent drag (retains ~37% speed per second, never halts abruptly)
        let drag = (-dt * 1.15).exp();
        self.vx *= drag;
        self.vy *= drag;
        self.life -= dt / self.max_life;
    }

    fn is_alive(&self) -> bool {
        self.life > 0.0
    }
}

// ============================================================================
// Application
// ============================================================================

struct VisualizerApp {
    audio: AudioSpectrum,
    clouds: Vec<NebulaCloud>,
    particles: Vec<FlowParticle>,
    shockwaves: Vec<Shockwave>,
    sparks: Vec<LightSpark>,
    spark_seed: u32,

    palette: ColorPalette,
    complexity_level: usize,
    enable_trails: bool,
    enable_geometry: bool,
    enable_waveform: bool,
    enable_glass_lens: bool,
    show_hud: bool,
    #[cfg(all(feature = "profiler", feature = "text"))]
    log_profiler: bool,
    feedback_mode: FeedbackMode,
    paused: bool,
    anim_time: f64,

    // Rolling energy history for the 64-point HUD sparkline
    energy_history: VecDeque<f32>,
    energy_sample_accum: f32,

    // FPS tracking
    fps_frames: u32,
    fps_accum: f32,
    current_fps: f32,
}

impl VisualizerApp {
    fn new() -> Self {
        let complexity_level = std::env::var("LUMINA_VIZ_COMPLEXITY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .map(|n| n.saturating_sub(1).min(COMPLEXITY_LEVELS.len() - 1))
            .unwrap_or(2);
        Self {
            audio: AudioSpectrum::new(),
            clouds: Vec::new(),
            particles: Vec::new(),
            shockwaves: Vec::new(),
            sparks: Vec::new(),
            spark_seed: 0,
            palette: ColorPalette::Nebula,
            complexity_level,
            enable_trails: true,
            enable_geometry: true,
            enable_waveform: true,
            enable_glass_lens: true,
            show_hud: true,
            #[cfg(all(feature = "profiler", feature = "text"))]
            log_profiler: std::env::var("LUMINA_VIZ_PROFILER").is_ok_and(|v| v == "1"),
            feedback_mode: FeedbackMode::from_env(),
            paused: false,
            anim_time: 0.0,
            energy_history: VecDeque::from(vec![0.18; ENERGY_HISTORY_LEN]),
            energy_sample_accum: 0.0,
            fps_frames: 0,
            fps_accum: 0.0,
            current_fps: 60.0,
        }
    }

    fn init_scene(&mut self, width: f32, height: f32) {
        let min_dim = width.min(height).max(320.0);
        let (cloud_n, bg_n, fg_n) = COMPLEXITY_LEVELS[self.complexity_level];

        self.clouds.clear();
        for i in 0..cloud_n {
            self.clouds.push(NebulaCloud::new(i, cloud_n, min_dim));
        }

        self.particles.clear();
        for i in 0..bg_n {
            self.particles
                .push(FlowParticle::new(i, width, height, false));
        }
        for i in 0..fg_n {
            self.particles
                .push(FlowParticle::new(i, width, height, true));
        }
    }

    fn step_simulation(&mut self, dt: f32, width: f32, height: f32) {
        let dt = dt.clamp(0.0, 0.05);
        self.anim_time += f64::from(dt);
        self.audio.update(dt);

        self.energy_sample_accum += dt;
        while self.energy_sample_accum >= ENERGY_SAMPLE_INTERVAL {
            self.energy_sample_accum -= ENERGY_SAMPLE_INTERVAL;
            let sample = (self.audio.energy * 0.78 + self.audio.beat_pulse * 0.28).clamp(0.0, 1.0);
            self.energy_history.push_back(sample);
            while self.energy_history.len() > ENERGY_HISTORY_LEN {
                self.energy_history.pop_front();
            }
        }

        let t = self.anim_time;
        for c in &mut self.clouds {
            c.angle =
                (c.angle + c.angular_speed * (1.0 + self.audio.energy * 0.4) * dt).rem_euclid(TAU);
        }

        for p in &mut self.particles {
            p.update(dt, t, width, height, &self.audio, self.enable_trails);
        }

        for sw in &mut self.shockwaves {
            sw.update(dt);
        }
        self.shockwaves.retain(Shockwave::is_alive);

        for sp in &mut self.sparks {
            sp.update(dt);
        }
        self.sparks.retain(LightSpark::is_alive);

        if self.audio.kick_triggered {
            let cx = width * 0.5;
            let cy = height * 0.5;
            let min_dim = width.min(height);
            let start_r = min_dim * 0.14;
            let max_r = width.hypot(height) * 0.48;
            if self.shockwaves.len() >= 4 {
                self.shockwaves.remove(0);
            }
            self.shockwaves.push(Shockwave::new(
                start_r,
                max_r,
                self.audio.bass,
                (t * 0.15).rem_euclid(1.0) as f32,
            ));

            let spark_count = 6 + self.complexity_level * 3;
            for _ in 0..spark_count {
                if self.sparks.len() >= 96 {
                    self.sparks.remove(0);
                }
                self.spark_seed = self.spark_seed.wrapping_add(1);
                self.sparks.push(LightSpark::new(
                    cx,
                    cy,
                    start_r * 0.85,
                    self.spark_seed,
                    self.audio.bass,
                ));
            }
        }
    }

    fn build_quads(&self, width: f32, height: f32) -> Vec<Quad> {
        let cx = width * 0.5;
        let cy = height * 0.5;
        let min_dim = width.min(height).max(320.0);
        let t = self.anim_time;
        let energy = self.audio.energy;
        let glass_active = self.enable_glass_lens;

        let mut quads = Vec::with_capacity(2048);

        // ====================================================================
        // Layer 0 (Background): Scene geometry behind the optical glass lens
        // ====================================================================
        // Everything on `RenderLayer::Background` both feeds into temporal
        // feedback trails (when Feedback is active) AND is captured, blurred,
        // and optically refracted through the 36-vertex liquid-glass lens.
        let bg_layer = RenderLayer::Background;
        let fg_layer = RenderLayer::Foreground;

        // Volumetric radial-gradient nebula clouds
        for c in &self.clouds {
            let x = cx + c.angle.cos() * c.orbit_radius;
            let y = cy + c.angle.sin() * c.orbit_radius * 0.68;
            let breath = 1.0 + ((t * 0.7 + f64::from(c.phase)).sin() as f32) * 0.12 + energy * 0.16;
            let r = c.base_size * 1.32 * breath;
            let col = self.palette.sample(c.palette_t, 0.30 + energy * 0.38, t);
            let peak_alpha = if self.feedback_mode.is_additive() {
                0.045 + energy * 0.030
            } else {
                0.15 + energy * 0.08
            };
            let grad = Gradient::radial()
                .stop(col.with_alpha(peak_alpha), 0.0)
                .stop(col.with_alpha(peak_alpha * 0.42), 0.48)
                .stop(col.with_alpha(0.0), 1.0)
                .build();
            quads.push(
                Quad::new()
                    .at(x - r, y - r)
                    .size(r * 2.0, r * 2.0)
                    .z(0.0)
                    .layer(bg_layer)
                    .with_style(Style::new().shape(Shape::Ellipse).inline_gradient(grad)),
            );
        }

        // Background flow particles + seamless polyline ribbons (refracted through glass)
        self.push_flow_particles(&mut quads, false, 1.0);

        // Expanding harmonic shockwave rings
        for sw in &self.shockwaves {
            let col = self.palette.sample(sw.palette_t, 0.75 + sw.life * 0.25, t);
            let alpha = sw.life.powf(1.8) * 0.55;
            let thickness = 1.2 + sw.life * 2.8;
            quads.push(
                Quad::new()
                    .at(cx - sw.radius, cy - sw.radius)
                    .size(sw.radius * 2.0, sw.radius * 2.0)
                    .z(2.0)
                    .layer(bg_layer)
                    .with_style(
                        Style::new()
                            .shape(Shape::Ellipse)
                            .background(Color::TRANSPARENT)
                            .border(thickness, col.with_alpha(alpha)),
                    ),
            );
        }

        if self.enable_geometry {
            let core_r = min_dim * (0.145 + self.audio.bass * 0.028);
            // Attenuate volumetric fill alpha under additive feedback so trails glow
            // richly instead of saturating the center to a flat white disc.
            let add_atten = if self.feedback_mode.is_additive() {
                0.48
            } else {
                1.0
            };

            // Seamless volumetric radial-gradient core glow (replaces 6 stacked shadowed quads)
            let halo_r = core_r * 2.45;
            let core_white = self
                .palette
                .sample(0.5, 0.94 + self.audio.beat_pulse * 0.06, t);
            let mid_col = self
                .palette
                .sample(0.55, 0.80 + self.audio.beat_pulse * 0.20, t);
            let halo_col = self
                .palette
                .sample(0.35, 0.62 + self.audio.beat_pulse * 0.32, t);
            let pulse_boost = 0.82 + energy * 0.35 + self.audio.beat_pulse * 0.30;
            let core_grad = Gradient::radial()
                .stop(
                    core_white.with_alpha((0.82 * pulse_boost * add_atten).min(0.95)),
                    0.0,
                )
                .stop(
                    mid_col.with_alpha((0.46 * pulse_boost * add_atten).min(0.85)),
                    0.16,
                )
                .stop(
                    halo_col.with_alpha((0.18 * pulse_boost * add_atten).min(0.45)),
                    0.44,
                )
                .stop(halo_col.with_alpha(0.0), 1.0)
                .build();
            quads.push(
                Quad::new()
                    .at(cx - halo_r, cy - halo_r)
                    .size(halo_r * 2.0, halo_r * 2.0)
                    .z(3.0)
                    .layer(bg_layer)
                    .with_style(
                        Style::new()
                            .shape(Shape::Ellipse)
                            .inline_gradient(core_grad),
                    ),
            );

            // Counter-rotating Shape::Arc orbital filigree rings (refracted behind lens)
            let arc_specs: [(f32, f32, f32, f32, f32, f32); 4] = [
                // (radius_mult, speed, sweep_frac, thickness_ratio, palette_t, band_val)
                (1.16, 0.35, 0.32, 0.024, 0.15, self.audio.bass),
                (1.16, 0.35, 0.24, 0.024, 0.85, self.audio.highs),
                (1.30, -0.24, 0.42, 0.016, 0.50, self.audio.mids),
                (0.76, -0.52, 0.36, 0.028, 0.68, self.audio.energy),
            ];
            for (idx, (r_mult, speed, sweep_frac, thick, pal_t, band)) in
                arc_specs.iter().enumerate()
            {
                let r = core_r * (*r_mult + *band * 0.08);
                let start = ((t as f32) * *speed + idx as f32 * 2.1).rem_euclid(TAU);
                let sweep = (*sweep_frac + *band * 0.18).min(0.85) * TAU;
                let inner = (1.0 - *thick - *band * 0.012).clamp(0.75, 0.99);
                let col = self.palette.sample(*pal_t, 0.58 + *band * 0.42, t);
                let alpha = 0.45 + *band * 0.50;
                quads.push(
                    Quad::new()
                        .at(cx - r, cy - r)
                        .size(r * 2.0, r * 2.0)
                        .z(4.0)
                        .layer(bg_layer)
                        .with_style(
                            Style::new()
                                .shape(Shape::arc(start, sweep, inner, 1.0))
                                .background(col.with_alpha(alpha)),
                        ),
                );
            }

            // 48-bin Radial Spectrum Crown (360°, mirrored symmetry for balanced elegance)
            let ring_base_r = core_r * 1.42;
            let max_bar_len = min_dim * 0.24;
            let crown_rot = (t * 0.06).rem_euclid(f64::from(TAU)) as f32;
            let bar_thickness = (min_dim * 0.0055).clamp(2.4, 4.4);

            // 48-vertex translucent spectral corona silhouette + 64-point harmonic waveform ring
            if self.enable_waveform {
                // 48-vertex closed polygon (1:1 with the mirrored spectrum bins) fitted
                // to the current frame's actual peak radius to keep fragment area tight.
                let mut bin_radii = [0.0_f32; CORONA_VERTICES];
                let mut frame_max_r = ring_base_r + 12.0;
                for (i, slot) in bin_radii.iter_mut().enumerate() {
                    let sym = Self::mirrored_bin(i);
                    let val = self.audio.bins[sym];
                    let r_px = ring_base_r + 6.0 + val.powf(1.25) * max_bar_len * 0.94;
                    *slot = r_px;
                    frame_max_r = frame_max_r.max(r_px);
                }
                let corona_side = (frame_max_r + 6.0) / 0.48;
                let mut corona_verts = Vec::with_capacity(CORONA_VERTICES);
                for (i, &r_px) in bin_radii.iter().enumerate() {
                    let r_norm = (r_px / corona_side).clamp(0.05, 0.485);
                    let angle = (i as f32 / CORONA_VERTICES as f32) * TAU + crown_rot;
                    corona_verts.push((0.5 + angle.cos() * r_norm, 0.5 + angle.sin() * r_norm));
                }
                if let Ok(corona_shape) = Shape::polygon(&corona_verts) {
                    let ring_stop = (ring_base_r / (corona_side * 0.5)).clamp(0.15, 0.80);
                    let inner_col = self.palette.sample(0.28, 0.52 + energy * 0.30, t);
                    let outer_col = self.palette.sample(0.72, 0.68 + energy * 0.28, t);
                    let rim_col = self.palette.sample(0.84, 0.78 + energy * 0.22, t);
                    let corona_grad = Gradient::radial()
                        .stop(inner_col.with_alpha(0.0), 0.0)
                        .stop(inner_col.with_alpha(0.0), (ring_stop * 0.92).max(0.05))
                        .stop(inner_col.with_alpha(0.19 * add_atten), ring_stop)
                        .stop(
                            outer_col.with_alpha(0.12 * add_atten),
                            (ring_stop + 0.22).min(0.92),
                        )
                        .stop(outer_col.with_alpha(0.04 * add_atten), 1.0)
                        .build();
                    quads.push(
                        Quad::new()
                            .at(cx - corona_side * 0.5, cy - corona_side * 0.5)
                            .size(corona_side, corona_side)
                            .z(4.5)
                            .layer(bg_layer)
                            .with_style(
                                Style::new()
                                    .shape(corona_shape)
                                    .inline_gradient(corona_grad)
                                    .border(
                                        1.1,
                                        rim_col.with_alpha((0.30 + energy * 0.22) * add_atten),
                                    ),
                            ),
                    );
                }

                // 64-point closed GPU-evaluated radial harmonic oscilloscope waveform
                let wave_base_r = core_r * 0.94;
                let wave_max_amp = core_r * 0.22;
                let wave_side = (wave_base_r + wave_max_amp + 10.0) / 0.46;
                let t_f32 = t as f32;
                let wave_rot = (t * 0.22).rem_euclid(f64::from(TAU)) as f32;
                let mut wave_pts = Vec::with_capacity(WAVEFORM_POINTS + 1);
                for i in 0..=WAVEFORM_POINTS {
                    let frac = (i % WAVEFORM_POINTS) as f32 / WAVEFORM_POINTS as f32;
                    let angle = frac * TAU + crown_rot;
                    let bin_idx = ((frac * SPECTRUM_BINS as f32) as usize) % SPECTRUM_BINS;
                    let local_bin = self.audio.bins[Self::mirrored_bin(bin_idx)];
                    let disp = (0.40 * self.audio.bass * (angle * 3.0 + t_f32 * 4.2).sin()
                        + 0.34 * self.audio.mids * (angle * 7.0 - t_f32 * 6.5).cos()
                        + 0.26 * self.audio.highs * (angle * 13.0 + t_f32 * 11.0).sin()
                        + 0.22 * self.audio.beat_pulse * (angle * 5.0 - t_f32 * 8.0).sin())
                        * (0.45 + local_bin * 0.65);
                    let r_px = wave_base_r + disp * wave_max_amp;
                    let r_norm = (r_px / wave_side).clamp(0.14, 0.465);
                    wave_pts.push((0.5 + angle.cos() * r_norm, 0.5 + angle.sin() * r_norm));
                }
                let stroke_w = 1.9 + self.audio.beat_pulse * 1.1;
                if let Ok(wave_shape) = Shape::polyline(&wave_pts, stroke_w, JoinStyle::Round) {
                    let c0 = self.palette.sample(0.10, 0.80 + energy * 0.20, t);
                    let c1 = self.palette.sample(0.45, 0.85 + energy * 0.15, t);
                    let c2 = self.palette.sample(0.82, 0.82 + energy * 0.18, t);
                    let alpha = (0.72 + energy * 0.24) * add_atten.max(0.65);
                    let wave_grad = Gradient::conic()
                        .start_angle(wave_rot.to_degrees())
                        .stop(c0.with_alpha(alpha), 0.0)
                        .stop(c1.with_alpha(alpha), 0.33)
                        .stop(c2.with_alpha(alpha), 0.66)
                        .stop(c0.with_alpha(alpha), 1.0)
                        .build();
                    quads.push(
                        Quad::new()
                            .at(cx - wave_side * 0.5, cy - wave_side * 0.5)
                            .size(wave_side, wave_side)
                            .z(5.0)
                            .layer(bg_layer)
                            .with_style(Style::new().shape(wave_shape).inline_gradient(wave_grad)),
                    );
                }
            }

            for i in 0..SPECTRUM_BINS {
                let sym = Self::mirrored_bin(i);
                let val = self.audio.bins[sym];
                let peak = self.audio.peak_caps[sym];
                let pal_t = sym as f32 / (SPECTRUM_BINS - 1) as f32;

                let angle = (i as f32 / SPECTRUM_BINS as f32) * TAU + crown_rot;
                let dir_x = angle.cos();
                let dir_y = angle.sin();
                let angle_deg = angle.to_degrees();

                let bar_len = (6.0 + val.powf(1.25) * max_bar_len).max(6.0);
                let mid_r = ring_base_r + bar_len * 0.5;
                let bx = cx + dir_x * mid_r - bar_len * 0.5;
                let by = cy + dir_y * mid_r - bar_thickness * 0.5;

                let base_col = self.palette.sample(pal_t, 0.35 + val * 0.40, t);
                let tip_col = self.palette.sample(pal_t, 0.55 + val * 0.45, t);
                let alpha = 0.45 + val * 0.52;

                quads.push(
                    Quad::new()
                        .at(bx, by)
                        .size(bar_len, bar_thickness)
                        .z(6.0)
                        .layer(bg_layer)
                        .with_style(
                            Style::new()
                                .gradient(
                                    base_col.with_alpha(alpha * 0.7),
                                    tip_col.with_alpha(alpha),
                                )
                                .gradient_angle_degrees(0.0)
                                .corner_radius(Radius::Px(bar_thickness * 0.5))
                                .rotate_degrees(angle_deg)
                                .transform_origin(0.5, 0.5),
                        ),
                );

                // Floating incandescent peak-hold cap stays crisp on Foreground above the lens
                if peak > 0.14 {
                    let cap_r = ring_base_r + 6.0 + peak.powf(1.25) * max_bar_len + 5.0;
                    let cap_size = bar_thickness * 1.15;
                    let cap_col = self.palette.sample(pal_t, 0.80 + peak * 0.20, t);
                    quads.push(
                        Quad::new()
                            .at(
                                cx + dir_x * cap_r - cap_size * 0.5,
                                cy + dir_y * cap_r - cap_size * 0.5,
                            )
                            .size(cap_size, cap_size)
                            .z(19.0)
                            .layer(fg_layer)
                            .with_style(
                                Style::new()
                                    .shape(Shape::Ellipse)
                                    .background(cap_col.with_alpha(0.55 + peak * 0.45)),
                            ),
                    );
                }
            }

            // Crisp thin harmonic inner reticle ring floating above the optical glass lens
            let orb_r = core_r * (0.62 + self.audio.bass * 0.16 + self.audio.beat_pulse * 0.08);
            let ring_col = self.palette.sample(0.84, 0.65 + energy * 0.30, t);
            quads.push(
                Quad::new()
                    .at(cx - orb_r, cy - orb_r)
                    .size(orb_r * 2.0, orb_r * 2.0)
                    .z(20.0)
                    .layer(fg_layer)
                    .with_style(
                        Style::new()
                            .shape(Shape::Ellipse)
                            .background(Color::TRANSPARENT)
                            .border(
                                1.4,
                                ring_col.with_alpha(0.52 + self.audio.beat_pulse * 0.38),
                            ),
                    ),
            );
        }

        // Velocity-aligned radial light sparks (behind the glass lens, magnified as they exit)
        for sp in &self.sparks {
            let speed = sp.vx.hypot(sp.vy);
            let angle_deg = sp.vy.atan2(sp.vx).to_degrees();
            let life_curve = sp.life.clamp(0.0, 1.0);
            let length = (6.0 + speed * 0.045) * (0.4 + 0.6 * life_curve);
            let thickness = (1.6 + life_curve * 2.0).max(1.2);
            let col = self
                .palette
                .sample(sp.palette_t, 0.72 + life_curve * 0.28, t);
            quads.push(
                Quad::new()
                    .at(sp.x - length * 0.5, sp.y - thickness * 0.5)
                    .size(length, thickness)
                    .z(7.0)
                    .layer(bg_layer)
                    .with_style(
                        Style::new()
                            .background(col.with_alpha(life_curve.powf(1.2) * 0.95))
                            .corner_radius(Radius::Px(thickness * 0.5))
                            .rotate_degrees(angle_deg)
                            .transform_origin(0.5, 0.5),
                    ),
            );
        }

        // ====================================================================
        // Layer 1 (Optical Glass Lens): Refracts & frosts Background + Feedback
        // ====================================================================
        if glass_active {
            // 36-vertex audio-reactive organic liquid-glass lens straddling the
            // core, orbital arcs, waveform, inner spectrum bars, and feedback trails.
            let lens_r = min_dim * (0.240 + self.audio.bass * 0.020);
            let base_norm = 0.405_f32;
            let quad_side = lens_r / base_norm;
            let t_f32 = t as f32;
            let mut lens_verts = Vec::with_capacity(GLASS_LENS_VERTICES);
            for i in 0..GLASS_LENS_VERTICES {
                let angle = (i as f32 / GLASS_LENS_VERTICES as f32) * TAU;
                let wave = (0.016 + 0.028 * self.audio.bass) * (angle * 3.0 + t_f32 * 1.1).cos()
                    + (0.010 + 0.020 * self.audio.mids) * (angle * 5.0 - t_f32 * 1.7).sin()
                    + 0.012 * self.audio.highs * (angle * 7.0 + t_f32 * 2.6).cos()
                    + 0.016 * self.audio.beat_pulse * (angle * 2.0 - t_f32 * 0.8).cos();
                let r = (base_norm + wave).clamp(0.32, 0.485);
                lens_verts.push((0.5 + angle.cos() * r, 0.5 + angle.sin() * r));
            }
            let lens_shape = Shape::polygon(&lens_verts).unwrap_or(Shape::Ellipse);
            let lens_cfg = BackdropConfig::default()
                .blur_radius(2.2)
                .vibrancy(1.30)
                .brightness(0.03)
                .noise_intensity(0.008)
                .tint(self.palette.glass_tint().with_alpha(0.07));
            let rim_col = self.palette.sample(0.75, 0.80 + energy * 0.20, t);
            quads.push(
                Quad::new()
                    .at(cx - quad_side * 0.5, cy - quad_side * 0.5)
                    .size(quad_side, quad_side)
                    .z(10.0)
                    .layer(fg_layer)
                    .with_style(
                        Style::new()
                            .shape(lens_shape)
                            .background(Color::TRANSPARENT)
                            .with_material(
                                Material::new()
                                    .backdrop_blur(lens_cfg)
                                    .corner_smoothing(0.6)
                                    .displacement(
                                        DisplacementShape::ConvexLens,
                                        0.48 + self.audio.bass * 0.22,
                                        0.22,
                                        1.55,
                                    )
                                    .border(1.8, rim_col.with_alpha(0.54 + energy * 0.28)),
                            ),
                    ),
            );
        }

        // Foreground flow particles & ribbons
        self.push_flow_particles(&mut quads, true, 24.0);

        // ====================================================================
        // Layer 3 (Overlay): Crisp HUD pill (never enters feedback buffer)
        // ====================================================================
        #[cfg(feature = "text")]
        if self.show_hud {
            let hud_w = (width - 32.0).clamp(240.0, 1100.0);
            let show_sparkline = hud_w >= 540.0 && self.energy_history.len() >= 2;
            let text_max_w = if show_sparkline {
                (hud_w - 180.0).max(120.0)
            } else {
                (hud_w - 32.0).max(120.0)
            };
            let hud_h = if text_max_w < 740.0 { 68.0 } else { 52.0 };
            let hud_y = (height - hud_h - 16.0).max(16.0);
            let hud_x = (width - hud_w) * 0.5;
            quads.push(
                Quad::new()
                    .at(hud_x, hud_y)
                    .size(hud_w, hud_h)
                    .z(0.0)
                    .layer(RenderLayer::Overlay)
                    .color(Color::srgba(0.04, 0.05, 0.09, 0.76))
                    .corner_radius(12.0)
                    .border(1.0, Color::srgba(1.0, 1.0, 1.0, 0.14)),
            );

            // 64-point live energy sparkline embedded on the right side of the HUD pill
            if show_sparkline {
                let box_w = 140.0;
                let box_h = 32.0;
                let box_x = hud_x + hud_w - box_w - 12.0;
                let box_y = hud_y + (hud_h - box_h) * 0.5;
                quads.push(
                    Quad::new()
                        .at(box_x, box_y)
                        .size(box_w, box_h)
                        .z(0.5)
                        .layer(RenderLayer::Overlay)
                        .color(Color::srgba(0.02, 0.03, 0.06, 0.62))
                        .corner_radius(7.0)
                        .border(0.75, Color::srgba(1.0, 1.0, 1.0, 0.10)),
                );

                let pad_x = 5.0;
                let pad_y = 4.0;
                let plot_w = box_w - pad_x * 2.0;
                let plot_h = box_h - pad_y * 2.0;
                let count = self.energy_history.len();
                let denom = (count - 1).max(1) as f32;
                let pts: Vec<(f32, f32)> = self
                    .energy_history
                    .iter()
                    .enumerate()
                    .map(|(i, &val)| {
                        let x = 0.02 + 0.96 * (i as f32 / denom);
                        let y = 0.88 - val.clamp(0.0, 1.0) * 0.74;
                        (x, y)
                    })
                    .collect();
                if let Ok(spark_shape) = Shape::polyline(&pts, 1.7, JoinStyle::Round) {
                    let left_col = self.palette.sample(0.20, 0.55, t);
                    let mid_col = self.palette.sample(0.55, 0.78, t);
                    let head_col =
                        self.palette
                            .sample(0.85, 0.86 + self.audio.beat_pulse * 0.14, t);
                    let spark_grad = Gradient::linear(0.0)
                        .stop(left_col.with_alpha(0.32), 0.0)
                        .stop(mid_col.with_alpha(0.82), 0.62)
                        .stop(head_col.with_alpha(0.98), 1.0)
                        .build();
                    quads.push(
                        Quad::new()
                            .at(box_x + pad_x, box_y + pad_y)
                            .size(plot_w, plot_h)
                            .z(1.0)
                            .layer(RenderLayer::Overlay)
                            .with_style(
                                Style::new().shape(spark_shape).inline_gradient(spark_grad),
                            ),
                    );

                    // Glowing live sample dot at the rightmost sparkline vertex
                    if let Some(&(hx, hy)) = pts.last() {
                        let dot_r = 2.4 + self.audio.beat_pulse * 0.9;
                        quads.push(
                            Quad::new()
                                .at(
                                    box_x + pad_x + hx * plot_w - dot_r,
                                    box_y + pad_y + hy * plot_h - dot_r,
                                )
                                .size(dot_r * 2.0, dot_r * 2.0)
                                .z(1.5)
                                .layer(RenderLayer::Overlay)
                                .with_style(
                                    Style::new()
                                        .shape(Shape::Ellipse)
                                        .background(head_col.with_alpha(0.98)),
                                ),
                        );
                    }
                }
            }
        }

        quads
    }

    #[inline]
    fn mirrored_bin(i: usize) -> usize {
        if i < SPECTRUM_BINS / 2 {
            i * 2
        } else {
            (SPECTRUM_BINS - 1 - i) * 2 + 1
        }
        .min(SPECTRUM_BINS - 1)
    }

    fn push_flow_particles(&self, quads: &mut Vec<Quad>, foreground: bool, z: f32) {
        let layer = if foreground {
            RenderLayer::Foreground
        } else {
            RenderLayer::Background
        };
        let t = self.anim_time;
        let energy = self.audio.energy;

        // Quantize particle colors into a 16-entry palette LUT per frame so
        // StyleBuffer deduplicates ribbon segments across particles instead of
        // allocating thousands of unique InstanceStyle rows every frame.
        let lut_intensity = if foreground {
            0.55 + energy * 0.40
        } else {
            0.40 + energy * 0.35
        };
        let palette_lut: [Color; 16] =
            std::array::from_fn(|i| self.palette.sample(i as f32 / 15.0, lut_intensity, t));
        let base_alpha = if foreground {
            0.65 + energy * 0.30
        } else {
            0.38 + energy * 0.28
        };

        for p in &self.particles {
            if p.foreground != foreground {
                continue;
            }
            let band = self.audio.bins[p.bin_index];
            let head_size = p.base_size * (0.85 + band * 0.70);
            let lut_idx = ((p.palette_t * 15.0).round() as usize).min(15);
            let col = palette_lut[lut_idx];

            // Single analytical GPU polyline fitted to the ribbon's tight AABB:
            // seamless round bends with zero translucent overlap knots.
            if self.enable_trails && p.trail.len() >= 2 {
                let mut raw_pts = Vec::with_capacity(p.trail.len() + 1);
                let mut prev = (p.x, p.y);
                raw_pts.push(prev);
                for &pt in &p.trail {
                    let dist = (pt.0 - prev.0).hypot(pt.1 - prev.1);
                    if dist > 0.5 && dist < 140.0 {
                        raw_pts.push(pt);
                        prev = pt;
                    } else if dist >= 140.0 {
                        break;
                    }
                }
                if raw_pts.len() >= 2 {
                    let ribbon_w = (head_size * 0.56).clamp(1.2, 3.4);
                    let pad = ribbon_w + 2.0;
                    let mut min_x = f32::INFINITY;
                    let mut min_y = f32::INFINITY;
                    let mut max_x = f32::NEG_INFINITY;
                    let mut max_y = f32::NEG_INFINITY;
                    for &(px, py) in &raw_pts {
                        min_x = min_x.min(px);
                        min_y = min_y.min(py);
                        max_x = max_x.max(px);
                        max_y = max_y.max(py);
                    }
                    let bx = min_x - pad;
                    let by = min_y - pad;
                    let bw = (max_x - min_x + pad * 2.0).max(pad * 2.0);
                    let bh = (max_y - min_y + pad * 2.0).max(pad * 2.0);
                    let inv_w = 1.0 / bw;
                    let inv_h = 1.0 / bh;
                    let norm_pts: Vec<(f32, f32)> = raw_pts
                        .iter()
                        .map(|&(px, py)| ((px - bx) * inv_w, (py - by) * inv_h))
                        .collect();
                    if let Ok(ribbon_shape) = Shape::polyline(&norm_pts, ribbon_w, JoinStyle::Round)
                    {
                        let head = raw_pts[0];
                        let tail = raw_pts[raw_pts.len() - 1];
                        let angle_deg = (tail.1 - head.1).atan2(tail.0 - head.0).to_degrees();
                        let ribbon_grad = Gradient::linear(angle_deg)
                            .stop(col.with_alpha(base_alpha * 0.72), 0.0)
                            .stop(col.with_alpha(base_alpha * 0.34), 0.45)
                            .stop(col.with_alpha(0.0), 1.0)
                            .build();
                        quads.push(
                            Quad::new()
                                .at(bx, by)
                                .size(bw, bh)
                                .z(z)
                                .layer(layer)
                                .with_style(
                                    Style::new()
                                        .shape(ribbon_shape)
                                        .inline_gradient(ribbon_grad),
                                ),
                        );
                    }
                }
            }

            // Luminous head dot
            quads.push(
                Quad::new()
                    .at(p.x - head_size * 0.5, p.y - head_size * 0.5)
                    .size(head_size, head_size)
                    .z(z + 0.5)
                    .layer(layer)
                    .with_style(
                        Style::new()
                            .shape(Shape::Ellipse)
                            .background(col.with_alpha(base_alpha)),
                    ),
            );
        }
    }

    fn glass_status_label(&self) -> &'static str {
        if self.enable_glass_lens { "ON" } else { "OFF" }
    }

    fn apply_feedback(&self, renderer: &mut lumina::Renderer, dt: f32) {
        if let Some(cfg) = self
            .feedback_mode
            .to_config(self.anim_time, dt, &self.audio)
        {
            let _ = renderer.enable_feedback(cfg);
        } else {
            renderer.disable_feedback();
        }
    }

    fn print_status(&self) {
        println!(
            "Mood: {} | Palette: {} | Complexity: {}/5 | Feedback: {} | Glass: {} | Geo: {} | Wave: {} | Ribbons: {}",
            self.audio.mood.name(),
            self.palette.name(),
            self.complexity_level + 1,
            self.feedback_mode.name(),
            self.glass_status_label(),
            if self.enable_geometry { "ON" } else { "OFF" },
            if self.enable_waveform { "ON" } else { "OFF" },
            if self.enable_trails { "ON" } else { "OFF" },
        );
    }
}

impl App for VisualizerApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let (lw, lh) = renderer.size();
        self.init_scene(lw, lh);
        if self.feedback_mode != FeedbackMode::Off {
            self.apply_feedback(renderer, 1.0 / 60.0);
        }

        println!("Lumina Music Visualizer — Harmonic Observatory");
        println!("==============================================");
        println!("  1/2/3      Audio mood: Ambient / Pulse / Chaos");
        println!("  Left/Right Color palette");
        println!("  Up/Down    Complexity (1–5)");
        println!("  F          Feedback: Off / Tunnel / Trails / Psychedelic / Ripple");
        println!("  B          Toggle optical glass lens");
        println!("  G          Toggle core & radial spectrum");
        println!("  W          Toggle harmonic waveform & spectral corona");
        println!("  T          Toggle flow ribbons");
        println!("  H          Toggle HUD");
        #[cfg(feature = "profiler")]
        println!("  F9         Toggle profiler overlay");
        println!("  Space      Pause / resume");
        println!("  Q/Esc      Quit");
        self.print_status();
        Ok(())
    }

    fn is_animating(&self) -> bool {
        !self.paused
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => {
                        cx.exit();
                    }
                    PhysicalKey::Code(KeyCode::Space) => {
                        self.paused = !self.paused;
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::Digit1) => {
                        self.audio.mood = AudioMood::Ambient;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::Digit2) => {
                        self.audio.mood = AudioMood::Pulse;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::Digit3) => {
                        self.audio.mood = AudioMood::Chaos;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::ArrowRight) => {
                        self.palette = self.palette.next();
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::ArrowLeft) => {
                        self.palette = self.palette.prev();
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        if self.complexity_level + 1 < COMPLEXITY_LEVELS.len() {
                            self.complexity_level += 1;
                            let (lw, lh) = cx.renderer.size();
                            self.init_scene(lw, lh);
                            self.print_status();
                            cx.request_frame();
                        }
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        if self.complexity_level > 0 {
                            self.complexity_level -= 1;
                            let (lw, lh) = cx.renderer.size();
                            self.init_scene(lw, lh);
                            self.print_status();
                            cx.request_frame();
                        }
                    }
                    PhysicalKey::Code(KeyCode::KeyT) => {
                        self.enable_trails = !self.enable_trails;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyG) => {
                        self.enable_geometry = !self.enable_geometry;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyW) => {
                        self.enable_waveform = !self.enable_waveform;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyB) => {
                        self.enable_glass_lens = !self.enable_glass_lens;
                        self.print_status();
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyH) => {
                        self.show_hud = !self.show_hud;
                        cx.request_frame();
                    }
                    PhysicalKey::Code(KeyCode::KeyF) => {
                        self.feedback_mode = self.feedback_mode.next();
                        self.apply_feedback(cx.renderer, 1.0 / 60.0);
                        self.print_status();
                        cx.request_frame();
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(_) => {
                let (lw, lh) = cx.renderer.size();
                if lw > 0.0 && lh > 0.0 {
                    self.init_scene(lw, lh);
                }
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if !self.paused {
            self.step_simulation(frame.dt, frame.width, frame.height);
            self.fps_frames += 1;
            self.fps_accum += frame.dt;
            if self.fps_accum >= FPS_WINDOW_SECS {
                self.current_fps = self.fps_frames as f32 / self.fps_accum;
                self.fps_frames = 0;
                self.fps_accum = 0.0;
                #[cfg(all(feature = "profiler", feature = "text"))]
                if self.log_profiler {
                    let profiler = frame.renderer.compositor().profiler();
                    if let Some((fps_line, detail_line)) =
                        lumina::compositor::profiler::overlay::text_lines(profiler)
                    {
                        println!(
                            "[profiler] hud={:.0}fps | {fps_line} | {detail_line}",
                            self.current_fps
                        );
                    }
                }
            }
        }

        // Keep feedback audio-reactive and dt-normalized each frame
        if let Some(cfg) = self
            .feedback_mode
            .to_config(self.anim_time, frame.dt, &self.audio)
        {
            frame.renderer.update_feedback(cfg);
        }

        let quads = self.build_quads(frame.width, frame.height);

        #[cfg(feature = "text")]
        if self.show_hud {
            let hud_w = (frame.width - 32.0).clamp(240.0, 1100.0);
            let show_sparkline = hud_w >= 540.0 && self.energy_history.len() >= 2;
            let text_max_w = if show_sparkline {
                (hud_w - 180.0).max(120.0)
            } else {
                (hud_w - 32.0).max(120.0)
            };
            let hud_h = if text_max_w < 740.0 { 68.0 } else { 52.0 };
            let hud_y = (frame.height - hud_h - 16.0).max(16.0);
            let hud_x = (frame.width - hud_w) * 0.5;
            let paused_tag = if self.paused { "  ·  PAUSED" } else { "" };
            let status_line = format!(
                "{}  ·  {}  ·  Complexity {}/5  ·  Feedback: {}  ·  Glass: {}{}",
                self.audio.mood.name(),
                self.palette.name(),
                self.complexity_level + 1,
                self.feedback_mode.name(),
                self.glass_status_label(),
                paused_tag,
            );
            frame
                .renderer
                .text(&status_line)
                .at(hud_x + 16.0, hud_y + 9.0)
                .size(13.0)
                .max_width(text_max_w)
                .color(Color::srgba(0.95, 0.96, 1.0, 0.96))
                .layer(RenderLayer::Overlay)
                .queue();
            #[cfg(feature = "profiler")]
            let hint_line = "1-3: Mood  |  Left/Right: Palette  |  Up/Down: Density  |  F: Feedback  |  B: Glass  |  G: Core  |  W: Wave  |  T: Ribbons  |  H: HUD  |  F9: Profiler  |  Space: Pause";
            #[cfg(not(feature = "profiler"))]
            let hint_line = "1-3: Mood  |  Left/Right: Palette  |  Up/Down: Density  |  F: Feedback  |  B: Glass  |  G: Core  |  W: Wave  |  T: Ribbons  |  H: HUD  |  Space: Pause  |  Q/Esc: Quit";
            frame
                .renderer
                .text(hint_line)
                .at(hud_x + 16.0, hud_y + 29.0)
                .size(11.5)
                .line_height(15.0)
                .max_width(text_max_w)
                .color(Color::srgba(0.70, 0.76, 0.86, 0.90))
                .layer(RenderLayer::Overlay)
                .queue();
        }

        let clear = self
            .palette
            .clear_color(self.audio.energy, self.feedback_mode.is_additive());

        frame
            .renderer
            .frame(clear, self.anim_time)?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

// ============================================================================
// Utilities
// ============================================================================

fn hash(seed: u32) -> f32 {
    let h = seed.wrapping_mul(2_654_435_761);
    let h = h ^ (h >> 16);
    let h = h.wrapping_mul(2_246_822_519);
    let h = h ^ (h >> 13);
    h as f32 / u32::MAX as f32
}

fn hash2(seed1: u32, seed2: u32) -> f32 {
    hash(seed1.wrapping_mul(31).wrapping_add(seed2))
}

fn main() {
    tracing_subscriber::fmt::init();
    AppLoop::new("Lumina Music Visualizer")
        .size(1280, 720)
        .run(VisualizerApp::new())
        .expect("event loop failed");
}
