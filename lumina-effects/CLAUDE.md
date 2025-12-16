# Claude Code Context for lumina-effects

This file provides context for AI assistants working on the lumina-effects crate.

## What This Crate Does

`lumina-effects` implements Compiz-style compositor effects for Lumina: wobbly windows, magic lamp minimize, dissolution effects (burn/dissolve/explode), and a minimal particle system. These are purely optional visual enhancements.

**This is a satellite crate.** The core `WindowEffect` trait and `EffectRegistry` live in `lumina` (behind the `effects` feature flag). This crate provides implementations.

## Design Philosophy

### From the Main Lumina Project

1. **Excellence Over Expedience**: Effects should feel delightful, not cheap. Smooth 120fps+, proper physics, no jank.

2. **Linux First**: Primary target is Linux/Vulkan. Test on real hardware, not just CI.

3. **No Unsafe in Public API**: `#![deny(unsafe_code)]` - use safe Rust abstractions.

4. **Minimal Dependencies**: This crate should only depend on `lumina`, `glam`, `bytemuck`, and `log`.

### Effect-Specific Principles

1. **Opt-in Everything**: Effects are off by default. Users explicitly enable what they want via feature flags and runtime config.

2. **Graceful Degradation**: If an effect can't maintain framerate, it should simplify or disable itself.

3. **Configurable, Not Hardcoded**: Every magic number should be a config parameter with a sensible default.

4. **Separate Physics from Rendering**: The `update(dt)` step handles simulation; `render()` generates GPU data. Never mix them.

## Architecture

### Module Structure

| Module | Purpose |
|--------|---------|
| `mesh/` | Shared mesh deformation system (grid, springs, Verlet integration) |
| `wobbly/` | Wobbly windows effect |
| `magic_lamp/` | Magic lamp minimize/restore effect |
| `dissolve/` | Dissolution effects (burn, dissolve, explode) |
| `particles/` | Minimal particle system for enhanced effects |

### Key Types

- **`MeshGrid`**: NxN vertex grid with spring connections. Used by wobbly and magic lamp.
- **`WobblyEffect`**: Implements `WindowEffect` for drag-based mesh deformation.
- **`MagicLampEffect`**: Implements `WindowEffect` for Bezier-curve minimize animation.
- **`DissolveEffect`**: Implements `WindowEffect` for close animations.
- **`ParticleSystem`**: Object-pooled particle emitter for fire/debris effects.

### Integration with Lumina

Effects implement the `WindowEffect` trait from `lumina::effects`:

```rust
pub trait WindowEffect: Send + Sync {
    fn name(&self) -> &'static str;
    fn trigger_kinds(&self) -> &'static [EffectTriggerKind];
    fn on_trigger(&mut self, trigger: EffectTrigger, window_bounds: Rect);
    fn update(&mut self, dt: f32) -> bool;
    fn render<'a>(&'a self, base: &[QuadInstance], output: &'a mut Vec<QuadInstance>) -> EffectOutput<'a>;
    fn reset(&mut self);
    fn is_active(&self) -> bool;
}
```

The compositor in lumina calls effects through the `EffectRegistry`.

## Development Guidelines

### Code Standards

1. **Use Lumina Types**: `glam::Vec2`, `lumina::Rect`, `lumina::QuadInstance` - not raw arrays.

2. **Config Structs with Defaults**: Every effect has a `XxxConfig` struct implementing `Default`.

3. **Pure Physics in `update()`**: No GPU operations, no allocations in the hot path.

4. **Testable Math**: Spring forces, Bezier curves, particle physics should be unit-testable.

### Performance Targets

- **Per-effect budget**: < 0.5ms per frame
- **Particle limit**: 1000 particles max at 120fps
- **Mesh resolution**: 8x8 default, up to 16x16
- **No allocations** in `update()` or `render()` hot paths

### Testing Strategy

- **Unit tests**: Physics math, spring forces, Bezier interpolation
- **Integration tests**: Effect lifecycle (trigger -> update -> render -> settle)
- **Visual tests**: Demo examples for manual verification

## Feature Flags

```toml
[features]
default = ["wobbly", "magic-lamp", "dissolve"]
wobbly = []
magic-lamp = []
dissolve = []
particles = []
all = ["wobbly", "magic-lamp", "dissolve", "particles"]
```

## Common Tasks

### Adding a New Effect

1. Create module in `src/new_effect/mod.rs`
2. Implement `WindowEffect` trait
3. Add feature flag to `Cargo.toml`
4. Export from `src/lib.rs` (feature-gated)
5. Add example in `examples/new_effect_demo.rs`
6. Add tests

### Modifying Physics Parameters

1. Update the relevant `XxxConfig` struct
2. Ensure `Default` impl has sensible values
3. Document parameter ranges in the phase plan
4. Update tests if behavior changes significantly

### Adding Particle Presets

1. Add preset constructor in `particles/mod.rs`
2. Configure emitter parameters for the visual effect
3. Test with the particles demo

## Documentation

- **Phase Plan**: `docs/PHASE_14_COMPOSITOR_EFFECTS.md` - detailed implementation plan
- **API Docs**: `cargo doc --open` - generated from doc comments

## Pre-Release Status

**This crate is pre-1.0. Breaking API changes are expected and encouraged.**

- If an API is wrong, fix it.
- The only migration cost is updating examples.
- No backward-compatibility hacks.
