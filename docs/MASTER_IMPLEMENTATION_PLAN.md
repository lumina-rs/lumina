# Lumina Master Implementation Plan

This document outlines the path from current state (~75% user story coverage) to 100% fulfillment of all five user stories and universal ergonomics defined in `docs/user_stories.md`.

> **Note:** Lumina is a rendering compositor foundation. For ready-to-use widgets (text input, buttons, etc.),
> see the companion crate [lumina-widgets](https://github.com/example/lumina-widgets).

---

## Project Philosophy: Dependable UI Infrastructure

**Lumina's goal is to be fully secure, safe software that people can depend on.**

UI should not be a development concern—it should "just work." Developers using Lumina should be able to focus their attention on higher-level app development, confident that the UI layer is reliable, predictable, and correct.

### Core Principles

1. **Memory Safety by Default**: Pure Rust with `#![deny(unsafe_code)]` in the public API. No undefined behavior, no data races, no use-after-free.

2. **Predictable Behavior**: Every operation either succeeds or returns a clear, actionable error. No silent failures, no panics in library code, no hidden state corruption.

3. **Exhaustive Testing**: 100% test coverage target. Every code path tested, every error condition verified, every edge case handled. If it's not tested, it doesn't ship.

4. **API Stability**: Clear versioning, deprecation warnings before removal, migration guides for breaking changes. Users can upgrade with confidence.

5. **Platform Consistency**: Same behavior across Desktop, Web, Game Engine, and Embedded targets. Write once, trust everywhere.

### What This Means for Implementation

Every feature in Lumina must be:

- **Fully tested** with unit, integration, and where applicable, golden image tests
- **Error-handled** with `Result` types and descriptive error messages
- **Documented** with examples that compile and run
- **Reviewed** against Phase 7 API ergonomics checklist

When in doubt, choose the more conservative, more testable, more explicit approach. Lumina is infrastructure—reliability matters more than cleverness.

---

## Current State (Post-Phase 8)

| User Story | Current | Target | Gap |
|-----------|---------|--------|-----|
| 1. Web WASM Developer | 80% | 100% | IME support, text input widgets |
| 2. Indie Desktop Tool | 70% | 100% | Desktop integration (shortcuts, dialogs, tray, menus), IME |
| 3. OS Compositor | 10% | 100% | DRM/KMS, direct framebuffer, window composition |
| 4. Game UI Integrator | 60% | 100% | Integration guide, render target API |
| 5. Embedded Kiosk | 40% | 100% | DRM/KMS, evdev input, embedded profiles |

| Ergonomics Feature | Current | Target |
|--------------------|---------|--------|
| Fluent API | 95% | 100% |
| Desktop Integration | 0% | 100% |
| Hot-Reload Styles | 0% | 100% |
| Visual Inspector | 0% | 100% |
| Physics Recorder | 0% | 100% |
| IME Support | 0% | 100% |
| Figma Bridge | 0% | Separate crate (deferred) |
| Widget Library | 0% | Separate crate (lumina-widgets) |

## Implementation Phases

### Phase 7: API Ergonomics & Error Handling (ITERATIVE)
**Goal:** Fix breaking API issues while we're pre-1.0
**Sub-plan:** [PHASE_7_API_ERGONOMICS.md](./PHASE_7_API_ERGONOMICS.md)

> **IMPORTANT:** Phase 7 is not a one-time phase. It establishes API standards that must be
> applied to all new code introduced in subsequent phases. After completing each phase (8-13),
> run Phase 7 again as a review pass to ensure new APIs meet the same ergonomic standards.

**Initial Pass (7.x):**
- 7.1: Replace silent failures with `Result` types
- 7.2: Replace panics with `Result` in Layout
- 7.3: Re-export key types from crate root ✅ (done)
- 7.4: Add builder pattern to `QuadInstance` and `TextInstance`
- 7.5: Unify HiDPI scale factor API ✅ (DisplayConfig implemented)
- 7.6: Standardize naming conventions
- 7.7: ~~Implement `batch()` properly or remove~~ ✅ (already implemented in `src/api/state.rs`)

**Review Checklist (apply after each phase):**
- [ ] All new public types re-exported from crate root
- [ ] All fallible operations return `Result`, not panic
- [ ] All new structs have builder patterns where appropriate
- [ ] Naming follows established conventions
- [ ] No silent failures in new code paths
- [ ] Documentation complete for new public APIs

**Breaking Changes:** Yes (pre-1.0 acceptable)
**Affects Stories:** All (foundation quality)

---

### Phase 8: WASM/Web Target ✅ COMPLETE
**Goal:** Full browser support with TypeScript interop
**Sub-plan:** [PHASE_8_WASM_WEB.md](./PHASE_8_WASM_WEB.md)

- 8.1: ✅ Add wasm-bindgen and web-sys dependencies
- 8.2: ✅ Create WASM-specific backend (WebContext in `src/backend/web.rs`)
- 8.3: ✅ Implement JS↔Rust bridge (`LuminaApp`, signal wrappers in `src/web/bridge.rs`)
- 8.4: ✅ Browser accessibility tree integration (`WebAccessibilityBridge` in `src/a11y/web.rs`)
- 8.5: ✅ Create `examples/web_demo/` with trunk build
- 8.6: ✅ TypeScript type definitions (`examples/web_demo/lumina.d.ts`)
- 8.7: ✅ Documentation for React/Vue/Svelte integration (`docs/WEB_INTEGRATION.md`)

**New Dependencies:** `wasm-bindgen`, `web-sys`, `js-sys`, `console_error_panic_hook`
**Affects Stories:** 1 (Web WASM Developer)
**Tests:** 42 WASM tests (6 WebContext + 14 bridge + 22 accessibility)

---

### Phase 8.5: IME & International Text Input (NEW)
**Goal:** Full support for international text input methods (CJK, etc.)
**Motivation:** [2025 Survey of Rust GUI Libraries](https://www.boringcactus.com/2025/04/13/2025-survey-of-rust-gui-libraries.html) identifies IME support as a critical differentiator. Most Rust GUI libraries fail Japanese IME testing.

> **Success Criterion:** User can type `東京` (Tokyo) using Windows Japanese IME, macOS Japanese input, or IBus/Fcitx on Linux.

- 8.5.1: IME composition state tracking (`ImeState` struct)
- 8.5.2: Pre-edit text rendering (underlined composition text)
- 8.5.3: Candidate window positioning hints
- 8.5.4: winit IME event handling (`Ime::Preedit`, `Ime::Commit`)
- 8.5.5: Platform-specific integration
  - Windows: IMM32/TSF
  - macOS: NSTextInputClient
  - Linux: IBus/Fcitx via winit
  - Web: CompositionEvent API
- 8.5.6: Integration with lumina-widgets `TextInput`

**New Dependencies:** None (winit handles platform IME)
**Affects Stories:** 1 (Web), 2 (Desktop), 5 (Embedded with touch keyboards)

**Key Types:**
```rust
pub struct ImeState {
    pub preedit: Option<String>,
    pub cursor_position: Option<usize>,
    pub composing: bool,
}

pub enum ImeEvent {
    Preedit { text: String, cursor: Option<usize> },
    Commit(String),
    Enabled,
    Disabled,
}
```

---

### Phase 9: Platform Integration (DRM/KMS)
**Goal:** Direct framebuffer rendering for OS compositor and embedded
**Sub-plan:** [PHASE_9_PLATFORM_INTEGRATION.md](./PHASE_9_PLATFORM_INTEGRATION.md)

- 9.1: Add `drm` crate dependency (feature-gated)
- 9.2: Create `src/platform/` module structure
- 9.3: Implement DRM device enumeration and modesetting
- 9.4: Create direct framebuffer rendering path
- 9.5: Implement evdev input handling
- 9.6: Zero-copy buffer sharing for window composition
- 9.7: Create `examples/kiosk_demo.rs`
- 9.8: Create `examples/compositor_demo.rs`

**New Dependencies:** `drm` (0.14), `input` (evdev), `nix` (for ioctl helpers)
**Affects Stories:** 3 (OS Compositor), 5 (Embedded Kiosk)

---

### Phase 10: Desktop Integration
**Goal:** OS-level desktop features for standalone applications
**Sub-plan:** [PHASE_10_DESKTOP_INTEGRATION.md](./PHASE_10_DESKTOP_INTEGRATION.md)

> **Motivation:** Identified from [Slint's "Making Desktop Ready" article](https://slint.dev/blog/making-slint-desktop-ready)
> as "table stakes" features for desktop applications. Without these, User Story 2 cannot reach full viability.

- 10.1: Keyboard shortcut system (platform-aware Ctrl→Cmd mapping)
- 10.2: Native file dialogs via `rfd` crate
- 10.3: System tray support via `tray-icon` crate
- 10.4: Native menu bar via `muda` crate
- 10.5: Clipboard support via `arboard` crate
- 10.6: Drag & drop file handling
- 10.7: Tooltip system

**New Dependencies:** `rfd` (0.15), `tray-icon` (0.19), `muda` (0.15), `arboard` (3.4)
**Affects Stories:** 2 (Indie Desktop Tool)

---

### Phase 11: Developer Tooling
**Goal:** Hot-reload, visual inspector, physics recorder
**Sub-plan:** [PHASE_11_DEV_TOOLING.md](./PHASE_11_DEV_TOOLING.md)

- 11.1: Style serialization format (TOML-based)
- 11.2: File watcher integration with `notify` crate
- 11.3: Runtime style application without recompile
- 11.4: Visual inspector overlay (F12 toggle)
- 11.5: Element bounds visualization (padding/margin/content)
- 11.6: Click-to-inspect with NodeId logging
- 11.7: Physics timeline recorder (last 10 seconds)
- 11.8: Timeline scrubber UI for replay
- 11.9: Real-time physics parameter adjustment

**New Dependencies:** `notify` (file watcher), `toml` (style parsing)
**Affects Stories:** All (developer experience)

---

### Phase 12: Game Engine Integration
**Goal:** First-class Bevy/game engine support
**Sub-plan:** [PHASE_12_GAME_INTEGRATION.md](./PHASE_12_GAME_INTEGRATION.md)

- 12.1: Document shared wgpu context pattern
- 12.2: Create explicit render-to-texture API
- 12.3: Implement overlay compositor mode
- 12.4: Input event passthrough API
- 12.5: Create `lumina-bevy` integration crate
- 12.6: World-space UI projection helpers
- 12.7: Create `examples/bevy_overlay/`

**New Crates:** `lumina-bevy` (optional integration crate)
**Affects Stories:** 4 (Game UI Integrator)

---

### Phase 13: Embedded Optimization
**Goal:** Minimal footprint builds for constrained hardware
**Sub-plan:** [PHASE_13_EMBEDDED.md](./PHASE_13_EMBEDDED.md)

- 13.1: Feature flags for optional components
- 13.2: `no_std` compatibility investigation
- 13.3: Disable a11y for embedded builds
- 13.4: Asset optimization (compressed textures)
- 13.5: Memory pool allocators
- 13.6: ARM64 cross-compilation guide
- 13.7: Buildroot/Yocto integration docs

**Affects Stories:** 5 (Embedded Kiosk)

---

### Phase 14: Compositor Effects (Compiz-Style)
**Goal:** Bring back classic compositor effects with modern GPU performance
**Sub-plan:** [PHASE_14_COMPOSITOR_EFFECTS.md](./PHASE_14_COMPOSITOR_EFFECTS.md)

> **Architecture:** Hybrid approach with core `WindowEffect` trait in lumina,
> implementations in separate `lumina-effects` crate.

- 14.1: Core effect infrastructure (trait, registry, config)
- 14.2: Mesh deformation system (shared by wobbly + magic lamp)
- 14.3: Wobbly windows effect
- 14.4: Magic lamp minimize effect
- 14.5: Dissolution effects (burn, explode, dissolve)
- 14.6: Particle system (optional enhancement)
- 14.7: Effect shader integration
- 14.8: 3D desktop cube (faked perspective)

**New Crates:** `lumina-effects` (optional effects crate)
**Affects Stories:** 2 (Desktop), 4 (Game UI - effects for menus)

---

## Dependency Summary

### New Runtime Dependencies

| Crate | Version | Purpose | Feature-Gated |
|-------|---------|---------|---------------|
| `drm` | 0.14 | DRM/KMS access | `platform-drm` |
| `input` | 0.9 | evdev input | `platform-drm` |
| `rfd` | 0.15 | Native file dialogs | `desktop` |
| `tray-icon` | 0.19 | System tray | `desktop` |
| `muda` | 0.15 | Native menus | `desktop` |
| `arboard` | 3.4 | Clipboard | `desktop` |
| `notify` | 7.0 | File watching | `dev-tools` |
| `toml` | 0.8 | Style parsing | `dev-tools` |
| `wasm-bindgen` | 0.2 | WASM interop | `wasm` |
| `web-sys` | 0.3 | Web APIs | `wasm` |
| `js-sys` | 0.3 | JS primitives | `wasm` |

### Dependency Cost Analysis

**drm crate (0.14.1):**
- `bitflags` 2.0 - Common, likely already in tree
- `bytemuck` 1.12 - Already used by Lumina
- `drm-ffi` 0.9 - Minimal FFI layer
- `drm-fourcc` 2.2 - Pixel format definitions
- `rustix` 0.38 - Pure Rust syscalls (no libc dependency)

**Total added weight:** ~150KB compiled (estimate), no C library linking required

---

## Feature Flag Structure

```toml
[features]
default = ["desktop"]

# Platform targets
desktop = ["winit", "rfd", "tray-icon", "muda", "arboard"]  # Full desktop integration
desktop-minimal = ["winit"]     # Desktop without OS integration
wasm = ["wasm-bindgen", "web-sys", "js-sys"]
platform-drm = ["drm", "input"]  # DRM/KMS + evdev

# Optional components
dev-tools = ["notify", "toml"]   # Hot-reload, inspector
a11y = ["accesskit"]             # Accessibility (default on)

# Graphics backends (existing)
vulkan = ["wgpu/vulkan"]
metal = ["wgpu/metal"]
dx12 = ["wgpu/dx12"]
webgpu = ["wgpu/webgpu"]

# Build profiles
embedded = ["platform-drm"]      # Minimal embedded build
full = ["desktop", "dev-tools", "a11y"]  # Full desktop experience
```

---

## Phase Dependencies

```
                    ┌─────────────────────────────────────────────────────────┐
                    │           Phase 7 (API Ergonomics) - ITERATIVE          │
                    │  Initial pass, then review after each subsequent phase  │
                    └─────────────────────────────────────────────────────────┘
                                              │
        ┌───────────────┬───────────────┬─────┴─────┬───────────────┬───────────────┐
        ▼               ▼               ▼           ▼               ▼
   Phase 8         Phase 9        Phase 10     Phase 11        Phase 12
    (WASM)        (DRM/KMS)      (Desktop)   (Dev Tools)   (Game Integration)
        │               │               │           │               │
        ▼               ▼               ▼           ▼               ▼
   Phase 7         Phase 7        Phase 7      Phase 7         Phase 7
   Review          Review         Review       Review          Review
                        │
                        ▼
                   Phase 13
                  (Embedded)
                        │
                        ▼
                   Phase 7
                   Review
```

**Execution Flow:**
1. **Phase 7 Initial:** Establish API patterns on existing codebase
2. **Phases 8-12:** Can proceed in parallel after Phase 7 initial pass
3. **Phase 7 Review:** After each phase completes, apply Phase 7 checklist to new APIs
4. **Phase 13:** Depends on Phase 9 (DRM/KMS infrastructure)
5. **Final Phase 7 Review:** Ensure all APIs are consistent before 1.0

---

## Success Criteria

### User Story 1: Web WASM Developer
- [ ] `cargo build --target wasm32-unknown-unknown` succeeds
- [ ] Example runs in browser with WebGL2
- [ ] TypeScript types published to npm
- [ ] Browser accessibility tree syncs correctly

### User Story 2: Indie Desktop Tool
- [ ] All existing functionality maintained
- [ ] API ergonomics improved per Phase 7
- [ ] Keyboard shortcuts with platform-aware mapping (Ctrl→Cmd)
- [ ] Native file open/save dialogs working
- [ ] System tray icon with context menu
- [ ] Native menu bar integration
- [ ] Clipboard read/write support
- [ ] Drag & drop file handling
- [ ] Dev tools available for rapid iteration

### User Story 3: OS Compositor
- [ ] Can run without window manager (DRM/KMS direct)
- [ ] Can composite external window buffers
- [ ] SDF decorations on window borders
- [ ] Example compositor demo works

### User Story 4: Game UI Integrator
- [ ] `lumina-bevy` crate published
- [ ] Render-to-texture API documented
- [ ] Shared wgpu context works with Bevy
- [ ] Overlay example with transparent background

### User Story 5: Embedded Kiosk
- [ ] `--features embedded` builds minimal binary
- [ ] evdev touch input works
- [ ] ARM64 cross-compilation documented
- [ ] 60fps on Raspberry Pi 4

### Universal Ergonomics
- [ ] Fluent API complete (QuadInstance builder)
- [ ] Hot-reload styles working
- [ ] Visual inspector with F12 toggle
- [ ] Physics recorder with timeline scrubber

---

## Milestone Schedule

| Milestone | Scope | Dependencies | Phase 7 Review |
|-----------|-------|--------------|----------------|
| M1: Phase 7 Initial | API cleanup on existing code | None | N/A |
| M2: Phase 8 + Review | WASM target | M1 | WebContext, LuminaApp, bridge APIs |
| M3: Phase 9 + Review | DRM/KMS platform | M1 | DrmDevice, DisplayConfig, InputProcessor |
| M4: Phase 10 + Review | Desktop integration | M1 | Shortcut, FileDialog, SystemTray, Clipboard |
| M5: Phase 11 + Review | Dev tooling | M1 | HotReloader, Inspector, PhysicsRecorder |
| M6: Phase 12 + Review | Game integration | M1 | OverlayCompositor, lumina-bevy APIs |
| M7: Phase 13 + Review | Embedded opt | M3 | Feature flags, StaticQuadBuffer |
| M8: Final Review | API consistency audit | M2-M7 | All public APIs |

**Phase 7 Review Scope per Milestone:**

| Milestone | New Types to Review |
|-----------|---------------------|
| M2 (WASM) | `WebContext`, `WebError`, `LuminaApp`, `NumberSignal`, `WebAccessibilityBridge` |
| M3 (DRM) | `DrmDevice`, `DrmError`, `DisplayConfig`, `DumbBuffer`, `InputProcessor`, `InputEvent`, `InputError` |
| M4 (Desktop) | `Shortcut`, `ShortcutRegistry`, `FileDialogConfig`, `FileDialog`, `SystemTray`, `TrayError`, `AppMenuBar`, `Clipboard`, `ClipboardError`, `DragDropHandler`, `TooltipManager` |
| M5 (Dev Tools) | `ThemeFile`, `StyleDef`, `HotReloader`, `HotReloadError`, `StyleCache`, `Inspector`, `PhysicsRecorder`, `PhysicsFrame` |
| M6 (Game) | `OverlayConfig`, `OverlayCompositor`, `OverlayInputEvent`, `OverlayInputState`, `InputResult`, `QuadBuilder` |
| M7 (Embedded) | `StaticQuadBuffer`, `FrameAllocator`, `ObjectPool`, `PoolHandle` |

---

## Testing Philosophy & Requirements

Lumina targets **100% test coverage** for safe UI development. Every new feature must include comprehensive tests before being considered complete.

### Test Categories

| Category | Location | Purpose | CI Requirement |
|----------|----------|---------|----------------|
| **Unit Tests** | `src/**/mod.rs` (inline) | Test pure logic, data structures | `cargo test` |
| **Integration Tests** | `tests/*.rs` | Test module interactions | `cargo test` |
| **GPU/Headless Tests** | `tests/*.rs` (`#[ignore]`) | Test rendering output | `cargo test --ignored` |
| **Golden Image Tests** | `tests/golden_*.rs` | Visual regression testing | `cargo test --ignored` |
| **Doc Tests** | `src/**/*.rs` (in docs) | Ensure examples compile | `cargo test --doc` |
| **Fuzzing** | `fuzz/` | Edge case discovery | Separate CI job |

### Coverage Requirements

Each phase must achieve:
- **100% line coverage** for new code (measured by `cargo-llvm-cov`)
- **100% public API coverage** (every public function has at least one test)
- **Error path coverage** (every `Result::Err` variant is tested)
- **Edge case coverage** (boundary conditions, empty inputs, max values)

### Test Infrastructure

```bash
# Run all non-GPU tests
cargo test

# Run GPU tests (requires backend)
cargo test --ignored

# Generate coverage report
cargo llvm-cov --html

# Run specific phase tests
cargo test phase7::
cargo test phase8::
```

### Test Naming Convention

```rust
#[cfg(test)]
mod tests {
    use super::*;

    // Unit tests: test_<function>_<scenario>
    #[test]
    fn test_new_returns_default_values() { ... }

    #[test]
    fn test_new_with_zero_size_returns_error() { ... }

    // Integration tests: <module>_<operation>_<expected>
    #[test]
    fn compositor_render_simple_produces_output() { ... }

    // Error tests: <function>_<error_condition>_returns_<error_type>
    #[test]
    fn open_nonexistent_device_returns_not_found_error() { ... }
}
```

### Golden Image Testing

For visual components, use the existing golden test infrastructure:

```rust
use lumina::testing::{GoldenTest, HeadlessTestHarness};

#[test]
#[ignore = "requires GPU backend"]
fn golden_backdrop_panel() {
    let harness = HeadlessTestHarness::new(400, 300);
    let quads = create_backdrop_panel();

    harness.render(&quads);

    GoldenTest::new("backdrop_panel")
        .compare(harness.read_pixels())
        .expect("Golden image mismatch");
}
```

### Mocking Guidelines

- Use trait objects for external dependencies (file system, network, GPU)
- Provide mock implementations in `src/testing/mocks.rs`
- Never mock internal Lumina types—test them directly

### Phase-Specific Test Requirements

| Phase | Minimum Tests | Special Requirements |
|-------|---------------|---------------------|
| 7 | 20+ | Error type coverage, migration tests |
| 8 | 30+ | WASM compilation tests, browser integration tests |
| 9 | 40+ | Hardware abstraction mocks, permission tests |
| 10 | 30+ | Platform-specific shortcut tests, dialog mocks |
| 11 | 35+ | File system mocks, UI state tests |
| 12 | 25+ | Shared context tests, Bevy integration tests |
| 13 | 20+ | Memory pool exhaustion tests, cross-compile tests |

### CI Pipeline Integration

```yaml
# .github/workflows/test.yml
test:
  steps:
    - name: Unit & Integration Tests
      run: cargo test --all-features

    - name: Doc Tests
      run: cargo test --doc

    - name: GPU Tests (Software Backend)
      run: cargo test --ignored --features software-rendering

    - name: Coverage Check
      run: |
        cargo llvm-cov --all-features --fail-under 95
        cargo llvm-cov report --html

    - name: Upload Coverage
      uses: codecov/codecov-action@v3
```

---

## Risk Assessment

### High Risk
- **DRM/KMS complexity:** Modesetting is hardware-specific; may need device-specific workarounds
- **WASM accessibility:** Browser a11y APIs are evolving; may need polyfills

### Medium Risk
- **Bevy compatibility:** Bevy's wgpu version must align with Lumina's
- **evdev permissions:** Direct input requires elevated privileges or udev rules

### Low Risk
- **API breaking changes:** Pre-1.0, users expect some churn
- **Dev tools performance:** Debug overlays may impact frame rate

---

## References

- [User Stories](./user_stories.md)
- [Implementation Plan (Phases 1-6)](./IMPLEMENTATION_PLAN.md)
- [Developer Ergonomics Audit](./DEVELOPER_ERGONOMICS_AUDIT.md)
- [RISC-V Support Plan](./RISC_V_SUPPORT.md)
- [drm-rs documentation](https://docs.rs/drm)
- [Smithay/drm-rs GitHub](https://github.com/Smithay/drm-rs)
