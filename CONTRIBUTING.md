# Contributing to Lumina

We welcome contributions from humans, AI agents, and organizations alike. Lumina is rendering infrastructure — it needs to be rock-solid, well-gated, and maintainable by a broad community. These guidelines exist to keep it that way.

## Reporting Bugs and Requesting Features

You don't need a patch to contribute. Bug reports, rendering differences, platform quirks, and feature ideas all belong in the [issue tracker](https://github.com/lumina-rs/lumina/issues), and a clear report is as valuable as a fix. (Security vulnerabilities are the one exception — see [Reporting Vulnerabilities](#reporting-vulnerabilities).)

A rendering bug is only actionable if we can see it and run it. Include:

- **What you expected and what you saw.** A screenshot or short recording beats a description. Any `AppLoop` example captures its own frame with `LUMINA_CAPTURE_PNG=<path>` (or `./scripts/capture_example.sh <example>`), which is exact on every platform.
- **GPU and driver** — vendor, model, and driver version. Two GPUs never agree bit-for-bit, so this decides whether we can reproduce it.
- **OS and display server** — Wayland or X11 and which compositor, or the browser and version for web builds.
- **The smallest reproduction** — an example name and the steps that trigger it, or a snippet we can paste into one.

Feature requests should say what you're building and what Lumina stops you from doing today. The problem is more useful to us than a proposed API.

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

4. **Visual tests for visual changes.** If your change affects rendering output:
   - Test what the change promises: assert on the rendered pixels, or compare two renders of the same picture made in one run (`lumina::testing::compare_renders`). No test compares against stored images, so they run on any GPU.
   - Run `scripts/review_renders.sh` and look at every scene it reports as moved — pixel-perfect correctness matters for a rendering engine. Say in the PR which moves you intended.
   - Older tests are moving off stored reference images. Until a test has moved, its images compare only on the GPU that rendered them; a maintainer re-renders them.

5. **`unsafe_code = "forbid"` in `lumina-engine`.** Unavoidable OS FFI goes in a separate platform bridge crate (`unsafe_code = "deny"`, zero exported `unsafe fn`) after checking for a safe crate first — see [Unsafe Code](#unsafe-code).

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

- `unsafe_code = "forbid"` in `lumina-engine` (unavoidable OS FFI isolated in split bridge crates; see [Unsafe Code](#unsafe-code))
- `#![warn(missing_docs)]` for all public items
- Pure logic in `math/` for GPU-free testing
- All changes must maintain test coverage
- No unused code — delete it, don't comment it out

## Security Practices

Lumina is rendering infrastructure that other projects build on. Security defects here propagate to every downstream consumer. All contributors are expected to follow these practices.

### No Panics in Production Code

Panics are only acceptable in `#[test]`, `#[cfg(test)]`, test files, `tests/`, `examples/`, and `src/testing/`. Production code must use `Result` or `Option`.

- **Never** use `.unwrap()` or `.expect()` in code that runs outside of tests, unless the call is provably infallible *and* you add a comment explaining why.
- **Never** use `panic!()`, `todo!()`, `unimplemented!()`, or `unreachable!()` in production paths.
- Prefer `.unwrap_or()`, `.unwrap_or_default()`, `if let`, or `?` propagation.
- In web-sys FFI code where `Result` alternatives don't exist, use `.expect("reason")` with a descriptive message — never bare `.unwrap()`.

See `docs/PANIC_AUDIT.md` for the full inventory and current status.

### Unsafe Code

Lumina contains no `unsafe`. `unsafe_code = "forbid"` in `Cargo.toml` enforces it for every target, and no `#[allow]` inside the crate can lift it. When an operation seems to need `unsafe`, the answer is one of these, in order:

1. **A safe API in a dependency.** Dependencies may use `unsafe` internally; Lumina calls only their safe functions. Search before concluding none exists — `docs/analyses/UNSAFE_BOUNDARY.md` records what the ecosystem covers.
2. **A separate crate that owns the `unsafe`** behind a safe, typed public API. Its unsafe blocks carry `// SAFETY:` comments naming the invariants they rely on, and nothing it exports is an `unsafe fn` — a caller never inherits the obligation.
3. **Not doing it yet.** A capability whose only route is `unsafe` inside Lumina waits for one of the two above.

A macro from another crate can expand to an unsafe attribute such as `#[unsafe(no_mangle)]` without tripping the lint, so it counts as that crate's `unsafe`, under rule 2.

### Dependency Hygiene

All dependencies are scanned for known vulnerabilities and license compliance. Before adding a new dependency:

1. **Check it against the RustSec advisory database** — `cargo audit` must pass cleanly.
2. **Make it `optional = true`** and wire it through a feature flag.
3. **Justify the addition** — document the size cost in a comment next to the dependency in `Cargo.toml`. If the same functionality can be achieved with existing deps or a few lines of code, don't add the dependency.
4. **No wildcard versions** — always pin to a specific minor version (e.g., `"1.24"`, not `"*"` or `">=1"`).

To run the full supply chain check locally:

```bash
cargo deny check    # Advisories, licenses, bans, sources
cargo audit         # RustSec CVE database
```

### Bounded Resources

GPU compositors must be predictable under load. Never introduce unbounded allocations in render-hot paths:

- Use compile-time sized buffers (`[T; N]`, const generics) where possible.
- If a `Vec` is needed, document its growth bound or use `with_capacity`.
- Frame-scoped allocations must not grow frame-over-frame without a cap.

### WASM/WebGPU Security

Code running in the browser has additional constraints:

- **No `textureSample` in non-uniform control flow** — this is a correctness issue that WebGPU enforces but native backends silently accept.
- **No early returns before texture samples** — use branchless patterns.
- **Integer vertex outputs need `@interpolate(flat)`** — missing this causes undefined behavior on WebGPU.

See AGENTS.md's "WASM/WebGPU Compatibility" section for the full ruleset.

### Reporting Vulnerabilities

If you find a security issue, please report it privately via GitHub Security Advisories on the repository. Do not open a public issue for security vulnerabilities.

## Getting Started

```bash
# Run unit tests
cargo test --lib

# Run all tests including integration
cargo test

# Visual tests (GPU required)
cargo test --features testing,hdr,text-sdf,svg -- --ignored

# Every rendered scene your branch changed, side by side
scripts/review_renders.sh

# Verify minimal builds
cargo check --no-default-features
cargo check --no-default-features --features "platform-drm,text"

# Run examples
cargo run --example hello
```

You don't need to edit `CHANGELOG.md` in your PR (concurrent PRs conflict on it); summarize any user-visible change in your PR description and a maintainer will update `## [Unreleased]` on merge.

## Good First Issues

- Improve error messages in the compositor
- Add unit tests to the math module
- Documentation improvements
- Example applications
- Accessibility audit of existing features

## License

By contributing, you agree that your contributions will be dual-licensed under MIT and Apache 2.0, at the user's option.
