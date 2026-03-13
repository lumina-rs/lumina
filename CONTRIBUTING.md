# Contributing to Lumina

We welcome contributions from humans, AI agents, and organizations alike. Lumina is rendering infrastructure — it needs to be rock-solid, well-gated, and maintainable by a broad community. These guidelines exist to keep it that way.

## Feature Gating: The Core Discipline

Lumina powers everything from full desktop applications to embedded kiosk UIs running on a Raspberry Pi with 1GB of RAM. A kiosk doesn't need SDF text rendering. A web app doesn't need DRM/KMS. A headless test doesn't need wgpu.

**If a user hasn't opted in, they don't pay for it. Not in binary size, not in compile time, not in dependency tree.**

### The Existing Feature Architecture

Lumina's features are organized into categories:

```toml
# Core optional components
a11y = ["accesskit", "accesskit_winit"]     # +200KB, screen reader integration
text = ["cosmic-text", "fontdb"]            # Text shaping
svg = ["dep:resvg"]                         # +2-3MB on WASM
blur = []                                   # Compute-heavy backdrop effects

# Graphics backends
vulkan = ["wgpu/vulkan"]
metal = ["wgpu/metal"]
dx12 = ["wgpu/dx12"]
webgpu = ["wgpu/webgpu"]

# Platform integration
platform-drm = ["drm", "drm-fourcc", "evdev", "nix"]  # Linux embedded
desktop = ["rfd", "tray-icon", "muda", "arboard"]       # Desktop integration

# Developer tooling (never in default)
dev-tools = ["dep:serde", "dep:serde_json", "dep:toml", "dep:notify"]
debug-overlay = []
testing = []

# Convenience profiles
embedded-minimal = ["platform-drm"]         # Absolute minimum
embedded = ["platform-drm", "text"]         # Kiosks, HMIs
desktop = [...]                             # Full desktop
full = [...]                                # Everything
```

### Rules for New Features

1. **New dependencies must be `optional = true`.** No exceptions. Document the size cost in a comment next to the dependency.

2. **New modules get a feature flag.** Gate with `#[cfg(feature = "your-feature")]`. Add to the appropriate convenience profile if generally useful.

3. **Platform-specific code uses `#[cfg]` gates.** Combine target gates with feature flags: `#[cfg(all(target_os = "linux", feature = "platform-drm"))]`.

4. **Developer tooling stays out of `default`.** Gate behind `dev-tools`, `debug-overlay`, `testing`, or a new dev-only flag.

5. **Verify minimal builds.** Before submitting:
   ```bash
   # These must all compile
   cargo check --no-default-features
   cargo check --no-default-features --features text
   cargo check --no-default-features --features "platform-drm,text"
   ```

### The Binary Size Test

If your change increases the `embedded-minimal` profile binary by more than a trivial amount and isn't behind a feature gate, it needs to be gated or justified. We track this because embedded targets have real constraints.

## AI Contributions

AI-generated code is welcome. The bar is the same as for any contribution: clear, correct, well-documented, and properly tested.

### Requirements

1. **You own what you submit.** If an AI wrote it, you still reviewed it, understood it, and are putting your name on it. You're responsible for its correctness.

2. **Clarity over cleverness.** AI tools sometimes produce code that works but is hard to follow — unnecessary abstractions, over-engineered error handling, patterns that don't match the codebase. Strip it back. Lumina's codebase favors straightforward code. If a reviewer can't understand a function in 30 seconds, simplify it.

3. **Document public APIs.** `#![warn(missing_docs)]` is enforced. Every public item needs a doc comment that explains what it does and when you'd use it. Not boilerplate — actual useful documentation.

4. **Golden image tests for visual changes.** Lumina's rendering pipeline has visual regression tests. If your change affects rendering output:
   - Add or update golden image tests
   - Run `GOLDEN_UPDATE=1 cargo test --features testing` to generate baselines
   - Visually inspect the output — pixel-perfect correctness matters for a rendering engine
   - Include baseline images in the PR

5. **`#![deny(unsafe_code)]` in public API.** The few places where `unsafe` is necessary (GPU buffer mapping, platform FFI) are carefully isolated. Don't add new `unsafe` without a compelling reason and thorough review.

### Good AI-Assisted Contributions

- Focused on a single concern (one module, one feature, one fix)
- Include tests proportional to the complexity of the change
- Match existing code style and patterns
- Honest about AI involvement — a `Co-Authored-By` trailer or PR note is appreciated

## Organizational & Platform Vendor Contributions

Lumina is designed to accept contributions from platform vendors without requiring universal consensus on platform-specific decisions.

### The Problem This Solves

Rendering infrastructure touches platform-specific concerns constantly: frame pacing, color management, input methods, GPU driver quirks, accessibility APIs. If every platform-specific addition required buy-in from contributors who work on different platforms, nothing would ship.

### How Feature Gates Enable Independent Stewardship

The feature gate system serves as a governance boundary. A platform vendor can contribute and maintain features for their platform without affecting anyone else:

```toml
# Hypothetical vendor contributions — each is independent
apple-promotion = []           # ProMotion adaptive frame pacing
google-material-color = []     # Material You dynamic color extraction
kde-decoration = []            # KDE server-side window decoration protocol
redox-orbital = []             # Redox OS Orbital display server backend
```

Each of these:
- Compiles out completely when disabled
- Has zero cost for users on other platforms
- Can be maintained by the contributing organization on their own timeline
- Doesn't require modifying shared interfaces

### Guidelines for Platform Vendors

1. **Everything behind a feature flag.** Your feature must have zero impact when disabled — no binary size, no compile time, no runtime cost.

2. **Extend, don't modify.** Add new trait methods with default implementations. Add new modules. Add new types. Don't change existing function signatures that other platforms depend on. If a shared interface needs to change, that's a separate discussion.

3. **Own your maintenance.** If you contribute `platform-foo`, you're expected to keep it working. If CI breaks on your feature, fix it promptly or it gets disabled until it's fixed.

4. **Document platform requirements.** Minimum OS version, required hardware, system library dependencies — document all of it in the feature flag's doc comment and module-level docs.

5. **Isolated test suites.** Your platform tests run only when your feature is enabled. Don't entangle them with core tests.

### The Feature Flag Contract

A feature flag in Lumina is a promise:

- **Additive only.** Enabling a feature never removes or changes behavior that existed without it.
- **No default penalty.** The default feature set is identical whether your feature exists in the source tree or not.
- **Composable.** Features can be combined freely. `features = ["a11y", "platform-drm", "your-new-feature"]` must work if each feature works individually.

This contract is what makes it possible for the project to grow to support many platforms and use cases without fragmentation. Each stakeholder manages their own feature surface; shared infrastructure evolves through consensus.

## Code Standards

- `#![deny(unsafe_code)]` in public API
- `#![warn(missing_docs)]` for all public items
- Pure logic in `math/` for GPU-free testing
- All changes must maintain test coverage
- No unused code — delete it, don't comment it out

## Getting Started

```bash
# Run unit tests
cargo test --lib

# Run all tests including integration
cargo test

# Golden image tests
cargo test --features testing

# Update golden baselines
GOLDEN_UPDATE=1 cargo test --features testing

# Verify minimal builds
cargo check --no-default-features
cargo check --no-default-features --features "platform-drm,text"

# Run examples
cargo run --example hello
```

## Good First Issues

- Improve error messages in the compositor
- Add unit tests to the math module
- Documentation improvements
- Example applications
- Accessibility audit of existing features

## License

By contributing, you agree that your contributions will be dual-licensed under MIT and Apache 2.0, at the user's option.
