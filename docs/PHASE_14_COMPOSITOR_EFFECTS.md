# Phase 14: Compositor Effects (Compiz-Style Visual Effects)

**Goal:** Bring back the fun of classic compositor effects (wobbly windows, magic lamp, burn/dissolve) with modern GPU performance.

**Philosophy:** Effects should be delightful without being distracting. Users get the nostalgic joy of desktop eye candy, framework authors get a flexible effect system, and everyone gets 120fps+.

---

## Architecture Overview

### Crate Structure (Hybrid Approach)

```
lumina/                          # Core crate
├── src/effects/
│   ├── mod.rs                   # Effect trait + registry
│   ├── config.rs                # EffectConfig, global/per-window settings
│   └── trigger.rs               # EffectTrigger enum
│
lumina-effects/                  # Separate implementation crate
├── src/
│   ├── lib.rs
│   ├── mesh/                    # Mesh deformation system
│   │   ├── mod.rs
│   │   ├── grid.rs              # MeshGrid with NxN vertices
│   │   ├── spring.rs            # Spring connections
│   │   └── gpu.rs               # GPU vertex buffer management
│   │
│   ├── wobbly/                  # Wobbly windows
│   │   ├── mod.rs
│   │   └── physics.rs           # Verlet integration
│   │
│   ├── magic_lamp/              # Magic lamp minimize
│   │   ├── mod.rs
│   │   └── curve.rs             # Bézier path following
│   │
│   ├── dissolve/                # Dissolution effects
│   │   ├── mod.rs
│   │   ├── burn.rs              # Fire dissolve
│   │   ├── explode.rs           # Shatter/explode
│   │   └── shader_masks.rs      # Noise-based mask generation
│   │
│   └── particles/               # Optional particle system
│       ├── mod.rs
│       ├── emitter.rs
│       ├── physics.rs
│       └── gpu.rs
```

### Core Effect Trait (in `lumina`)

```rust
// src/effects/mod.rs

/// Trigger events that can activate effects
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectTrigger {
    /// Window drag started (for wobbly)
    DragStart,
    /// Window drag in progress
    DragMove { velocity: [f32; 2] },
    /// Window drag released
    DragEnd,
    /// Window minimize requested
    Minimize { target: [f32; 2] },
    /// Window unminimize requested
    Unminimize { from: [f32; 2] },
    /// Window close requested
    Close,
    /// Window opened
    Open,
    /// Window focused
    Focus,
    /// Window unfocused
    Unfocus,
    /// Window resized
    Resize { delta: [f32; 2] },
}

/// Output from an effect's render phase
pub struct EffectOutput<'a> {
    /// Modified quad instances (mesh-deformed or transformed)
    pub instances: &'a [QuadInstance],
    /// Optional: additional instances (particles, glow, etc.)
    pub extras: Option<&'a [QuadInstance]>,
    /// Whether effect is still animating
    pub active: bool,
}

/// Core effect trait - implemented by all effects
pub trait WindowEffect: Send + Sync {
    /// Human-readable name for debugging/config
    fn name(&self) -> &'static str;

    /// Which triggers this effect responds to
    fn triggers(&self) -> &[EffectTrigger];

    /// Called when a trigger event occurs
    fn on_trigger(&mut self, trigger: EffectTrigger, window_bounds: [f32; 4]);

    /// Update physics/animation state. Returns false when effect is complete.
    fn update(&mut self, dt: f32) -> bool;

    /// Apply effect to instances for rendering
    fn render<'a>(
        &'a self,
        base_instances: &[QuadInstance],
        output_buffer: &'a mut Vec<QuadInstance>,
    ) -> EffectOutput<'a>;

    /// Reset effect to initial state
    fn reset(&mut self);
}
```

### Configuration System

```rust
// src/effects/config.rs

/// Global effect configuration
#[derive(Debug, Clone)]
pub struct EffectConfig {
    /// Master enable/disable for all effects
    pub enabled: bool,

    /// Which effects are enabled globally
    pub enabled_effects: HashSet<String>,

    /// Global parameters
    pub global_params: EffectParams,
}

/// Per-effect parameters
#[derive(Debug, Clone)]
pub struct EffectParams {
    /// Animation speed multiplier (1.0 = normal)
    pub speed: f32,

    /// Effect intensity (0.0-1.0)
    pub intensity: f32,

    /// Effect-specific settings
    pub custom: HashMap<String, f32>,
}

/// Per-window effect override
#[derive(Debug, Clone, Default)]
pub struct WindowEffectOverride {
    /// Disable all effects for this window
    pub disable_all: bool,

    /// Specific effects to disable
    pub disabled_effects: HashSet<String>,

    /// Parameter overrides
    pub param_overrides: HashMap<String, f32>,
}
```

---

## Implementation Phases

### Phase 14.1: Core Effect Infrastructure

**Goal:** Establish the effect trait, registry, and configuration system in lumina core.

**Deliverables:**
- [ ] `EffectTrigger` enum with all window lifecycle events
- [ ] `WindowEffect` trait definition
- [ ] `EffectConfig` and `WindowEffectOverride` types
- [ ] `EffectRegistry` for managing active effects
- [ ] Integration point in `Compositor::render()` for effect application
- [ ] Feature flag: `effects` (default off in core)

**Files:**
```
src/effects/mod.rs       # Trait + registry
src/effects/config.rs    # Configuration types
src/effects/trigger.rs   # Trigger enum
```

**Tests:** 15+ (registry operations, config merging, trigger dispatch)

---

### Phase 14.2: Mesh Deformation System

**Goal:** Build the shared mesh grid infrastructure used by wobbly windows, magic lamp, and future deformation effects.

**Shared Infrastructure:**

```rust
// lumina-effects/src/mesh/grid.rs

/// A deformable mesh grid for window effects
pub struct MeshGrid {
    /// Grid dimensions (e.g., 8x8 = 64 vertices)
    pub width: usize,
    pub height: usize,

    /// Vertex positions (current state)
    pub vertices: Vec<Vec2>,

    /// Rest positions (where vertices want to return to)
    pub rest_positions: Vec<Vec2>,

    /// Vertex velocities for physics
    pub velocities: Vec<Vec2>,

    /// Spring connections between vertices
    springs: Vec<Spring>,
}

impl MeshGrid {
    /// Create grid for window bounds
    pub fn new(bounds: [f32; 4], resolution: usize) -> Self;

    /// Get vertex at grid position
    pub fn vertex(&self, x: usize, y: usize) -> Vec2;

    /// Set vertex position (for external forces like drag)
    pub fn set_vertex(&mut self, x: usize, y: usize, pos: Vec2);

    /// Apply spring forces between connected vertices
    pub fn apply_spring_forces(&mut self, spring_k: f32);

    /// Apply friction/damping
    pub fn apply_damping(&mut self, damping: f32);

    /// Integrate velocities (Verlet integration)
    pub fn integrate(&mut self, dt: f32);

    /// Check if grid has settled (all velocities below threshold)
    pub fn is_settled(&self, threshold: f32) -> bool;

    /// Generate deformed quad instances from mesh
    pub fn to_instances(
        &self,
        base: &QuadInstance,
        output: &mut Vec<QuadInstance>,
    );
}

/// Spring connection between two vertices
struct Spring {
    a: usize,          // Vertex index A
    b: usize,          // Vertex index B
    rest_length: f32,  // Distance at rest
}
```

**GPU Considerations:**
- Mesh generates multiple `QuadInstance` per cell (grid_size - 1)²
- Each cell is a deformed quad with interpolated UVs
- Batched as single draw call (instance buffer)

**Deliverables:**
- [ ] `MeshGrid` struct with configurable resolution
- [ ] Spring connection system (axis-aligned, as in Compiz)
- [ ] Verlet integration for numerical stability
- [ ] `to_instances()` for GPU-ready output
- [ ] Unit tests for physics stability

**Tests:** 20+ (grid creation, spring forces, integration, settling)

---

### Phase 14.3: Wobbly Windows

**Goal:** Implement the classic wobbly windows effect using the mesh system.

**Algorithm (from Compiz):**

1. **Grid Initialization:** Window divided into NxN grid (default 8x8)
2. **Drag Handling:** Grabbed vertex follows cursor directly
3. **Spring Forces:** Non-grabbed vertices pulled by springs to neighbors
4. **Damping:** Friction reduces oscillation over time
5. **Settling:** Effect ends when all velocities below threshold

**Implementation:**

```rust
// lumina-effects/src/wobbly/mod.rs

pub struct WobblyEffect {
    mesh: MeshGrid,

    /// Which grid vertex is grabbed (-1 = none)
    grabbed_vertex: Option<usize>,

    /// Physics parameters
    spring_k: f32,      // Spring stiffness (default: 8.0)
    damping: f32,       // Friction (default: 4.0)
    mass: f32,          // Vertex mass (default: 1.0)

    /// State
    active: bool,
    window_bounds: [f32; 4],
}

impl WobblyEffect {
    pub fn new(config: WobblyConfig) -> Self;

    /// Find nearest grid vertex to position
    fn nearest_vertex(&self, pos: Vec2) -> usize;
}

impl WindowEffect for WobblyEffect {
    fn name(&self) -> &'static str { "wobbly" }

    fn triggers(&self) -> &[EffectTrigger] {
        &[
            EffectTrigger::DragStart,
            EffectTrigger::DragMove { velocity: [0.0, 0.0] },
            EffectTrigger::DragEnd,
            EffectTrigger::Resize { delta: [0.0, 0.0] },
        ]
    }

    fn on_trigger(&mut self, trigger: EffectTrigger, bounds: [f32; 4]) {
        match trigger {
            EffectTrigger::DragStart => {
                self.active = true;
                self.grabbed_vertex = Some(self.nearest_vertex(cursor_pos));
            }
            EffectTrigger::DragMove { velocity } => {
                if let Some(idx) = self.grabbed_vertex {
                    // Move grabbed vertex, others follow via springs
                    self.mesh.set_vertex_velocity(idx, velocity.into());
                }
            }
            EffectTrigger::DragEnd => {
                self.grabbed_vertex = None;
                // Let springs settle
            }
            _ => {}
        }
    }

    fn update(&mut self, dt: f32) -> bool {
        if !self.active { return false; }

        self.mesh.apply_spring_forces(self.spring_k);
        self.mesh.apply_damping(self.damping);
        self.mesh.integrate(dt);

        if self.grabbed_vertex.is_none() && self.mesh.is_settled(0.1) {
            self.active = false;
        }

        self.active
    }

    fn render<'a>(
        &'a self,
        base: &[QuadInstance],
        output: &'a mut Vec<QuadInstance>,
    ) -> EffectOutput<'a> {
        output.clear();

        if self.active {
            // Generate deformed mesh quads
            for base_quad in base {
                self.mesh.to_instances(base_quad, output);
            }
            EffectOutput { instances: output, extras: None, active: true }
        } else {
            // Pass through unmodified
            EffectOutput { instances: base, extras: None, active: false }
        }
    }
}
```

**Configurable Parameters:**

| Parameter | Default | Range | Description |
|-----------|---------|-------|-------------|
| `grid_resolution` | 8 | 4-16 | Mesh grid size (NxN) |
| `spring_k` | 8.0 | 2.0-20.0 | Spring stiffness |
| `damping` | 4.0 | 1.0-10.0 | Friction factor |
| `mass` | 1.0 | 0.5-2.0 | Vertex mass |
| `max_deformation` | 50.0 | 20.0-100.0 | Max vertex displacement |

**Deliverables:**
- [ ] `WobblyEffect` implementing `WindowEffect`
- [ ] `WobblyConfig` for parameters
- [ ] Grid vertex grab detection
- [ ] Integration with drag events
- [ ] Example: `examples/wobbly_demo.rs`

**Tests:** 15+ (trigger handling, physics, settling, config)

---

### Phase 14.4: Magic Lamp Minimize

**Goal:** Window "pours" into dock/taskbar like genie into lamp.

**Algorithm:**

1. **Path Setup:** Bézier curve from window center to dock icon
2. **Wave Propagation:** Bottom of window moves first, wave travels upward
3. **Squeeze:** Window narrows as it approaches target
4. **Mesh Deformation:** Each row follows path with time offset

**Implementation:**

```rust
// lumina-effects/src/magic_lamp/mod.rs

pub struct MagicLampEffect {
    mesh: MeshGrid,

    /// Animation progress (0.0 to 1.0)
    progress: f32,

    /// Target position (dock icon center)
    target: Vec2,

    /// Control points for Bézier curve
    control_a: Vec2,
    control_b: Vec2,

    /// Parameters
    duration: f32,          // Total animation time (default: 0.4s)
    wave_delay: f32,        // Delay between rows (default: 0.05s)
    squeeze_factor: f32,    // Final width ratio (default: 0.1)

    /// Direction
    minimizing: bool,
}

impl MagicLampEffect {
    /// Calculate position on Bézier curve at t
    fn bezier_point(&self, t: f32, row_offset: f32) -> Vec2 {
        let adjusted_t = (t - row_offset).clamp(0.0, 1.0);
        // Cubic Bézier: (1-t)³P0 + 3(1-t)²tP1 + 3(1-t)t²P2 + t³P3
        cubic_bezier(
            self.start_pos,
            self.control_a,
            self.control_b,
            self.target,
            adjusted_t,
        )
    }

    /// Calculate width multiplier at progress t
    fn width_at(&self, t: f32) -> f32 {
        // Smoothstep from 1.0 to squeeze_factor
        let squeeze_t = smoothstep(0.0, 1.0, t);
        lerp(1.0, self.squeeze_factor, squeeze_t)
    }
}

impl WindowEffect for MagicLampEffect {
    fn triggers(&self) -> &[EffectTrigger] {
        &[EffectTrigger::Minimize { target: [0.0, 0.0] },
          EffectTrigger::Unminimize { from: [0.0, 0.0] }]
    }

    fn on_trigger(&mut self, trigger: EffectTrigger, bounds: [f32; 4]) {
        match trigger {
            EffectTrigger::Minimize { target } => {
                self.target = target.into();
                self.progress = 0.0;
                self.minimizing = true;
                self.setup_curve(bounds);
            }
            EffectTrigger::Unminimize { from } => {
                self.target = from.into();
                self.progress = 1.0;
                self.minimizing = false;
                self.setup_curve(bounds);
            }
            _ => {}
        }
    }

    fn update(&mut self, dt: f32) -> bool {
        let delta = dt / self.duration;

        if self.minimizing {
            self.progress += delta;
            if self.progress >= 1.0 {
                self.progress = 1.0;
                return false;
            }
        } else {
            self.progress -= delta;
            if self.progress <= 0.0 {
                self.progress = 0.0;
                return false;
            }
        }

        // Update mesh vertices based on curve
        self.update_mesh_to_curve();
        true
    }
}
```

**Deliverables:**
- [ ] `MagicLampEffect` implementing `WindowEffect`
- [ ] Bézier curve path calculation
- [ ] Row-by-row wave delay
- [ ] Width squeeze animation
- [ ] Reverse animation for unminimize
- [ ] Example: `examples/magic_lamp_demo.rs`

**Tests:** 15+ (path calculation, wave timing, squeeze math, direction)

---

### Phase 14.5: Dissolution Effect System

**Goal:** Shader-based effects for window close (burn, explode, dissolve).

**Shared Shader Infrastructure:**

```wgsl
// New shader: shaders/dissolve.wgsl

struct DissolveUniforms {
    progress: f32,           // 0.0 to 1.0
    effect_type: u32,        // 0=dissolve, 1=burn, 2=explode
    edge_glow_width: f32,    // Width of glow at dissolve edge
    noise_scale: f32,        // Scale of noise pattern
    direction: vec2<f32>,    // For directional dissolve
    center: vec2<f32>,       // For radial effects
}

// Noise-based alpha mask
fn dissolve_mask(uv: vec2<f32>, progress: f32, noise_scale: f32) -> f32 {
    let noise = fbm_noise(uv * noise_scale, 4);
    return step(progress, noise);
}

// Burn effect: bottom-to-top with fire colors at edge
fn burn_effect(uv: vec2<f32>, progress: f32) -> vec4<f32> {
    let noise = fbm_noise(uv * 10.0, 3);
    let burn_line = progress * 1.3;
    let dist_to_edge = (uv.y + noise * 0.2) - burn_line;

    if (dist_to_edge < 0.0) {
        return vec4<f32>(0.0); // Dissolved
    }

    // Fire colors at edge
    let edge_intensity = 1.0 - smoothstep(0.0, 0.15, dist_to_edge);
    let fire_color = mix(
        vec4<f32>(1.0, 0.9, 0.0, 1.0),  // Yellow
        vec4<f32>(1.0, 0.2, 0.0, 1.0),  // Red/orange
        smoothstep(0.0, 0.1, dist_to_edge)
    );

    return mix(vec4<f32>(1.0), fire_color, edge_intensity);
}

// Explode: radial dissolve from center
fn explode_effect(uv: vec2<f32>, center: vec2<f32>, progress: f32) -> f32 {
    let dist = distance(uv, center);
    let noise = fbm_noise(uv * 8.0, 3) * 0.3;
    let radius = progress * 1.5;
    return step(dist + noise, radius);
}
```

**Effect Types:**

| Effect | Behavior | Parameters |
|--------|----------|------------|
| `Dissolve` | Random noise-based fade | noise_scale, direction |
| `Burn` | Bottom-to-top with fire edge | burn_speed, ember_color |
| `Explode` | Radial from click/center | explosion_center, shatter_size |
| `Wipe` | Directional reveal/hide | direction, edge_softness |

**Implementation:**

```rust
// lumina-effects/src/dissolve/mod.rs

pub struct DissolveEffect {
    effect_type: DissolveType,
    progress: f32,
    duration: f32,
    uniforms: DissolveUniforms,
    active: bool,
}

pub enum DissolveType {
    Dissolve { noise_scale: f32 },
    Burn { ember_color: [f32; 4] },
    Explode { center: [f32; 2] },
    Wipe { direction: [f32; 2] },
}

impl WindowEffect for DissolveEffect {
    fn triggers(&self) -> &[EffectTrigger] {
        &[EffectTrigger::Close, EffectTrigger::Open]
    }

    fn update(&mut self, dt: f32) -> bool {
        self.progress += dt / self.duration;
        if self.progress >= 1.0 {
            self.active = false;
        }
        self.active
    }

    // This effect modifies shader uniforms rather than geometry
    fn render<'a>(...) -> EffectOutput<'a> {
        // Pass uniforms to shader via bind group
        // Shader does all the work
    }
}
```

**Deliverables:**
- [ ] `dissolve.wgsl` shader with effect variants
- [ ] `DissolveEffect` with configurable type
- [ ] `DissolvePipeline` for effect-specific rendering
- [ ] Bind group management for uniforms
- [ ] Burn, explode, dissolve, wipe variants
- [ ] Example: `examples/dissolve_demo.rs`

**Tests:** 20+ (shader compilation, uniform updates, timing, types)

---

### Phase 14.6: Particle System (Optional Enhancement)

**Goal:** GPU-accelerated particles for fire, debris, ambient effects.

**Note:** This phase is optional but enhances burn (fire sparks) and explode (debris) effects.

**Architecture:**

```rust
// lumina-effects/src/particles/mod.rs

pub struct ParticleSystem {
    /// Maximum particles (GPU buffer size)
    max_particles: usize,

    /// Active particle data
    particles: Vec<Particle>,

    /// GPU instance buffer
    instance_buffer: wgpu::Buffer,

    /// Emitters spawning particles
    emitters: Vec<Emitter>,
}

pub struct Particle {
    position: Vec2,
    velocity: Vec2,
    acceleration: Vec2,
    color: [f32; 4],
    size: f32,
    lifetime: f32,
    age: f32,
}

pub struct Emitter {
    position: Vec2,
    rate: f32,              // Particles per second
    velocity_range: (Vec2, Vec2),
    size_range: (f32, f32),
    lifetime_range: (f32, f32),
    color_over_life: ColorGradient,
}
```

**Particle Types:**

| Type | Use Case | Behavior |
|------|----------|----------|
| Fire | Burn effect edge | Rise upward, fade orange→transparent |
| Ember | Burn effect | Float upward slowly, glow |
| Debris | Explode effect | Radial velocity, gravity, tumble |
| Spark | Various | Quick burst, bright, short life |

**Deliverables:**
- [ ] `ParticleSystem` with GPU instancing
- [ ] `Emitter` with configurable parameters
- [ ] Particle update shader (compute or CPU)
- [ ] Integration with burn/explode effects
- [ ] Example: `examples/particles_demo.rs`

**Tests:** 15+ (emission, physics, lifetime, GPU buffer)

---

### Phase 14.7: Effect Shader Integration

**Goal:** Integrate effect shaders with Lumina's existing SDF pipeline.

**Approach:**

Two rendering modes:
1. **Geometry Effects** (wobbly, magic lamp): Generate modified `QuadInstance` list
2. **Shader Effects** (dissolve, burn): Use custom shader pass with effect uniforms

**Compositor Integration:**

```rust
// Modified compositor render flow

impl Compositor {
    pub fn render_with_effects(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        instances: &[QuadInstance],
        effects: &EffectRegistry,
        window_id: Option<WindowId>,
    ) {
        // 1. Apply geometry effects (wobbly, magic lamp)
        let processed = if let Some(effect) = effects.active_geometry_effect(window_id) {
            effect.render(instances, &mut self.effect_buffer)
        } else {
            EffectOutput { instances, extras: None, active: false }
        };

        // 2. Render to scene target
        self.render_simple(encoder, &self.scene_target, processed.instances);

        // 3. Apply shader effects (dissolve, burn) as post-process
        if let Some(effect) = effects.active_shader_effect(window_id) {
            self.render_dissolve(encoder, view, effect.uniforms());
        } else {
            // Normal blit to output
            self.blit(encoder, view, &self.scene_target);
        }

        // 4. Render extras (particles) on top
        if let Some(extras) = processed.extras {
            self.render_simple(encoder, view, extras);
        }
    }
}
```

**Deliverables:**
- [ ] Effect rendering integration in `Compositor`
- [ ] Geometry effect path (mesh deformation)
- [ ] Shader effect path (dissolve pipeline)
- [ ] Particle overlay rendering
- [ ] Effect stacking (multiple effects on same window)

**Tests:** 10+ (integration, effect switching, stacking)

---

### Phase 14.8: 3D Desktop Cube (Separate/Faked)

**Goal:** Workspace transition with cube-like rotation effect.

**Approach: Faked Perspective (No true 3D pipeline)**

Instead of adding a full 3D rendering system, we fake the cube using:
1. Horizontal skew for rotation appearance
2. Width scaling for depth
3. Darkening gradient for "side face"
4. Smooth animation between workspaces

**Implementation:**

```rust
// Could be in lumina-effects or separate lumina-cube crate

pub struct CubeTransition {
    /// Current rotation angle (0.0 = front, 90.0 = side)
    rotation: f32,

    /// Source workspace snapshot
    from_texture: wgpu::Texture,

    /// Target workspace snapshot
    to_texture: wgpu::Texture,

    /// Animation state
    progress: f32,
    duration: f32,
}

impl CubeTransition {
    pub fn render(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        // Fake cube face transforms:
        //
        // Front face (from_workspace):
        //   - Skew increases as rotation increases
        //   - Width decreases (perspective)
        //   - Darkens as it rotates away
        //
        // Side face (to_workspace):
        //   - Starts maximally skewed
        //   - Width increases as it rotates in
        //   - Brightens as it faces forward

        let angle = self.rotation * PI / 180.0;

        // Front face transform
        let front_skew = angle.sin() * 0.5;
        let front_width = angle.cos();
        let front_brightness = angle.cos();

        // Render front face with transforms...

        // Side face transform (90 degrees offset)
        let side_angle = angle - PI / 2.0;
        let side_skew = side_angle.sin() * 0.5;
        // ...
    }
}
```

**Alternative: External Crate**

For true 3D cube with proper perspective, create `lumina-cube` crate:
- Depends on lumina for textures
- Adds 3D MVP matrix support
- Renders actual cube geometry
- More complex but more accurate

**Deliverables:**
- [ ] `CubeTransition` with faked perspective
- [ ] Workspace snapshot capture
- [ ] Smooth rotation animation
- [ ] Example: `examples/cube_demo.rs`
- [ ] (Optional) True 3D `lumina-cube` crate spec

**Tests:** 10+ (rotation math, texture management, animation)

---

## Performance Budget

Effects must maintain Lumina's 120fps+ target. Budget per effect:

| Effect | Target Frame Time | Technique |
|--------|-------------------|-----------|
| Wobbly | < 0.5ms | CPU physics + GPU instancing |
| Magic Lamp | < 0.5ms | CPU curve + GPU instancing |
| Dissolve/Burn | < 0.3ms | Pure shader (no CPU) |
| Particles | < 0.5ms | GPU instancing (up to 1000 particles) |
| Cube | < 1.0ms | Two texture samples + transforms |

**Optimization Strategies:**

1. **Lazy Activation:** Effects only run when triggered
2. **Early Exit:** Skip processing for inactive effects
3. **LOD:** Reduce mesh resolution at lower frame rates
4. **Batching:** All particles in single draw call
5. **Shader Branching:** Use `step()`/`mix()` not `if`

---

## Configuration Example

```rust
// User configuration
let effect_config = EffectConfig::default()
    .enable("wobbly")
    .enable("magic_lamp")
    .enable("burn")
    .with_param("wobbly", "spring_k", 10.0)
    .with_param("burn", "duration", 0.5);

// Per-window override
let dialog_override = WindowEffectOverride::default()
    .disable("wobbly");  // Dialogs don't wobble

// Apply to compositor
compositor.set_effect_config(effect_config);
compositor.set_window_effect_override(dialog_id, dialog_override);
```

---

## Deliverables Summary

| Phase | Deliverables | Tests | Est. LOC |
|-------|--------------|-------|----------|
| 14.1 | Core trait, registry, config | 15 | 400 |
| 14.2 | MeshGrid, springs, physics | 20 | 600 |
| 14.3 | WobblyEffect | 15 | 400 |
| 14.4 | MagicLampEffect | 15 | 500 |
| 14.5 | DissolveEffect + shader | 20 | 700 |
| 14.6 | ParticleSystem (optional) | 15 | 600 |
| 14.7 | Compositor integration | 10 | 300 |
| 14.8 | CubeTransition (faked) | 10 | 400 |
| **Total** | | **120** | **~3,900** |

---

## Dependencies

### New Crate: `lumina-effects`

```toml
[package]
name = "lumina-effects"
version = "0.1.0"

[dependencies]
lumina = { path = "../lumina", features = ["effects"] }
glam = "0.30"
bytemuck = "1.24"

[features]
default = ["wobbly", "magic-lamp", "dissolve"]
wobbly = []
magic-lamp = []
dissolve = []
particles = []
cube = []
all = ["wobbly", "magic-lamp", "dissolve", "particles", "cube"]
```

### Feature Flag in `lumina`

```toml
[features]
effects = []  # Enables effect trait and registry
```

---

## Phase Dependencies

```
Phase 14.1 (Core Infrastructure)
     │
     ├── Phase 14.2 (Mesh System) ──┬── Phase 14.3 (Wobbly)
     │                              └── Phase 14.4 (Magic Lamp)
     │
     ├── Phase 14.5 (Dissolve) ─────┬── Phase 14.6 (Particles) [optional]
     │                              │
     └── Phase 14.7 (Integration) ──┘
                  │
                  └── Phase 14.8 (Cube) [separate track]
```

---

## Success Criteria

- [ ] Wobbly windows feels smooth and responsive (no jitter)
- [ ] Magic lamp animation completes in < 500ms
- [ ] Burn effect renders fire colors at dissolve edge
- [ ] All effects maintain 120fps on mid-range hardware
- [ ] Effects can be disabled per-window
- [ ] Effects work on all platforms (desktop, WASM)
- [ ] Example demos showcase each effect
- [ ] Documentation covers configuration and customization

---

## Future Extensions (Post-14)

These effects are designed for future addition but not part of Phase 14:

- **Water Ripple:** Desktop-level effect (click creates ripples)
- **Rain/Snow:** Ambient particle effects
- **Scale/Zoom:** Window focus zoom effect
- **Genie:** Alternative minimize (curl into corner)
- **Fold:** Paper-folding close effect
- **True 3D Cube:** Full perspective rendering

The architecture supports adding these by implementing `WindowEffect` and registering with the effect system.
