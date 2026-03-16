# Security Audit — TWiR Practices Review

**Date:** 2026-03-16
**Sources:** 23 issues of This Week in Rust (#620–#642, Oct 2025 – Mar 2026) and 6 linked security articles.
**Scope:** Supply chain, unsafe code hygiene, fuzzing, tooling, resource safety, WASM security.
**Out of scope:** Panic/unwrap discipline — covered separately in `docs/PANIC_AUDIT.md`.

---

## How to Use This File

Work through items top-to-bottom (critical first). For each fix:
1. Read the referenced files and understand context
2. Implement the fix described
3. Mark the item `[x]` when done

---

## Sources Consulted

| TWiR # | Article | Key Practices |
|--------|---------|---------------|
| #636 | Rust at Scale: Security for WhatsApp | Differential fuzzing, external audits, hardened allocators, CVE reporting |
| #641 | Formal Methods for Unsafe Rust | `// SAFETY:` comments, minimize unsafe surface, formal invariant reasoning |
| #630 | crates.io Security Tab (RFC #3872) | RustSec advisory integration, supply chain transparency |
| #630 | Dev Containers for Rust Security | Build isolation, credential protection, supply chain defense |
| #626 | Rust in Android (Google Security) | Unsafe scrutiny, Miri, function pointer lints, hardened allocators |
| #626 | Wasefire Secure-by-Design | Capability-based security, least privilege, sandboxing |
| #622 | Diesel Security Audit Report | Third-party penetration testing for OSS libraries |

---

## Critical — Supply chain has no automated scanning

### S1. Add `cargo-deny` with `deny.toml`

- [x] **Fix:** Create `deny.toml` at project root with advisory, license, and duplicate crate checks.

The crates.io Security Tab RFC (#3872, merged Dec 2025) exists because supply chain visibility matters. Lumina has 20+ dependencies with zero automated vulnerability checking — no `cargo-audit`, no `cargo-deny`, no CI at all.

**What to do:**

1. Install: `cargo install cargo-deny`
2. Initialize: `cargo deny init`
3. Configure `deny.toml`:

```toml
[advisories]
db-path = "~/.cargo/advisory-db"
db-urls = ["https://github.com/rustsec/advisory-db"]
vulnerability = "deny"
unmaintained = "warn"
yanked = "warn"
notice = "warn"

[licenses]
unlicensed = "deny"
allow = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "Unicode-DFS-2016",
]

[bans]
multiple-versions = "warn"
wildcards = "deny"

[sources]
unknown-registry = "deny"
unknown-git = "deny"
allow-registry = ["https://github.com/rust-lang/crates.io-index"]
allow-git = []
```

4. Run: `cargo deny check`

### S2. Install and run `cargo-audit`

- [x] **Fix:** `cargo install cargo-audit && cargo audit`

This checks `Cargo.lock` against the RustSec advisory database. Should be run before every release at minimum.

---

## High — Unsafe code hygiene

### U1. Add `// SAFETY:` comment to the DRM unsafe block

- [x] **Fix:** `src/platform/drm/buffer.rs:273–283`

Both the Google Android Rust post and the formal methods article mandate safety comments on every unsafe block. The current block has implementation comments but no `// SAFETY:` documentation of invariants.

```rust
// SAFETY: `libc::dup` returns a new file descriptor that we take
// exclusive ownership of via `File::from_raw_fd`. The original fd
// remains valid and owned by `device`. If `dup` fails (returns < 0),
// we return an error before reaching `from_raw_fd`. The `File` is
// immediately consumed by `gbm::Device::new`, transferring ownership.
let gbm_device = unsafe {
    ...
};
```

### U2. Use `OwnedFd` instead of `File::from_raw_fd`

- [x] **Fix:** `src/platform/drm/buffer.rs:280`

The current pattern uses `File::from_raw_fd(dup_fd)` as an intermediate to transfer ownership to GBM. `std::os::unix::io::OwnedFd` is the idiomatic RAII wrapper for file descriptors since Rust 1.63, and makes the ownership transfer explicit without the `File` indirection.

```rust
use std::os::unix::io::OwnedFd;

let dup_fd = libc::dup(raw_fd);
if dup_fd < 0 {
    return Err(DrmError::Buffer("failed to duplicate DRM fd".to_string()));
}
let owned = OwnedFd::from_raw_fd(dup_fd);
gbm::Device::new(owned)
    .map_err(|e| DrmError::Buffer(format!("failed to create GBM device: {:?}", e)))?
```

This also eliminates the theoretical FD leak if anything between `from_raw_fd` and `Device::new` were to panic — `OwnedFd` closes on drop.

---

## High — Missing CI and automation

### CI1. Create a basic CI workflow

- [x] **Fix:** Create `.github/workflows/ci.yml`

There is currently no `.github/` directory at all. A minimal security-relevant CI should include:

```yaml
name: CI
on: [push, pull_request]

jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo check --all-features
      - run: cargo test --features testing --lib
      - run: cargo clippy --all-features -- -D warnings

  security:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo install cargo-deny
      - run: cargo deny check
      - run: cargo install cargo-audit
      - run: cargo audit
```

### CI2. Enable security-relevant Clippy lints

- [x] **Fix:** Add to `Cargo.toml` or `.cargo/config.toml`:

```toml
[lints.clippy]
# Catch unwraps that could panic — complements PANIC_AUDIT.md
unwrap_used = "warn"
expect_used = "warn"
# Catch potential integer overflow
cast_possible_truncation = "warn"
cast_sign_loss = "warn"
cast_possible_wrap = "warn"
```

These lints were highlighted in multiple TWiR issues as low-effort, high-value safeguards.

---

## Medium — Fuzzing and dynamic analysis

### F1. Add fuzz targets for external input parsers

- [ ] **Fix:** Create `fuzz/` directory with `cargo-fuzz` targets.

WhatsApp uses differential fuzzing. Google runs Miri and fuzzers on all Rust code. Lumina parses external data in several places that would benefit from fuzzing:

| Input | Parser | Why fuzz |
|-------|--------|----------|
| TOML style files | `toml::from_str()` in `tools/style_format.rs` | User-provided style definitions |
| Font files | `cosmic-text` (indirect) | Untrusted font data on desktop |
| PNG images | `image` crate in `backend/textures.rs` | Texture loading from disk |

```bash
cargo install cargo-fuzz
cargo fuzz init
# Create targets in fuzz/fuzz_targets/
```

Example target for style parsing:

```rust
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = lumina::tools::parse_style(s);
    }
});
```

### F2. Add Miri to CI for undefined behavior detection

- [ ] **Fix:** Add a Miri job to CI.

TWiR #630 and #633 both featured articles on Miri (ETH Zurich paper, "Even Safer Rust with Miri"). It catches UB that tests miss, especially around aliasing and uninitialized memory.

```yaml
  miri:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@nightly
        with:
          components: miri
      - run: cargo miri test --lib -p lumina -- --skip gpu --skip wgpu
```

Note: Miri cannot run GPU code, so filter to CPU-only tests (math, layout, API).

### F3. Add property-based testing for math module

- [x] **Fix:** Add `proptest` as a dev-dependency and write property tests for `src/math/`.

The formal methods article emphasizes invariant-based reasoning. Property-based tests are the practical version: verify that spring physics never produces NaN, that interpolation stays in [0,1], that keyframe evaluation is monotonic.

```rust
#[cfg(test)]
mod proptests {
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn spring_never_nan(stiffness in 0.1f32..1000.0, damping in 0.0f32..100.0) {
            let spring = Spring::new(stiffness, damping);
            let value = spring.position_at(1.0);
            prop_assert!(!value.is_nan());
        }
    }
}
```

---

## Medium — WASM-specific hardening

### W1. Replace bare `.unwrap()` with `.expect("reason")` in `a11y/web.rs`

- [x] **Fix:** `src/a11y/web.rs` — All `.unwrap()` calls are in test code or doc comments; no production unwraps exist. No changes needed (tests may panic per project policy).

Google's Android team mandates that every unwrap has a documented reason. The web-sys API returns `JsValue` wrappers that can fail in unusual browser environments. While most are effectively infallible in practice, `.expect("document should exist")` is strictly better than `.unwrap()` for debuggability.

This is distinct from the PANIC_AUDIT items — those are about removing panics entirely. This item is about improving the 64 web-sys unwraps that are hard to eliminate (no `Result` alternative exists) but should at least have explanatory messages.

---

## Low — Future hardening

### L1. Add SBOM generation to release process

- [ ] **Fix:** Add `cargo install cargo-sbom && cargo sbom > sbom.json` to the release workflow.

WhatsApp and the crates.io Security Tab RFC both emphasize supply chain transparency. An SBOM (Software Bill of Materials) lets downstream consumers audit Lumina's dependency tree.

### L2. Document DRM privilege requirements

- [x] **Fix:** Add a note to `src/platform/drm/mod.rs` module docs.

The DRM/GBM code requires membership in the `video` group or `CAP_SYS_ADMIN`. This is a deployment security concern — users running Lumina on bare-metal Linux need to know what permissions are required. A one-line doc comment suffices.

### L3. Document hot-reload file watcher safety scope

- [x] **Fix:** Add a doc comment to `tools/hot_reload.rs` `HotReloadWatcher::new()`.

The file watcher accepts arbitrary `PathBuf` from the caller. Document that it should only watch user-controlled directories, not system paths. This matches the Wasefire article's least-privilege principle.

---

## Verification

After completing S1 and S2, verify with:

```bash
cargo deny check       # Advisory + license + ban checks
cargo audit            # RustSec CVE database check
cargo clippy --all-features -- -D warnings  # Lint check
```

After completing F1:

```bash
cargo fuzz run style_parser -- -max_total_time=300  # 5-minute fuzz run
```

---

## Current Strengths (No Action Needed)

These areas were audited and found to be in good shape:

| Area | Status | Notes |
|------|--------|-------|
| `#![deny(unsafe_code)]` | Enforced globally at `src/lib.rs:21` | Only 1 justified unsafe block |
| Dependency pinning | All deps use pinned minor versions | `Cargo.lock` committed |
| No git/registry dependencies | Only local `path = "../fontdf"` | Clean supply chain |
| Resource exhaustion bounds | Compile-time sized buffers, max constants | `MAX_POLYGON_VERTICES`, `MAX_SPRINGS`, `MAX_FRAMES` |
| Serialization safety | Type-safe serde/toml, no custom deserializers | No injection vectors |
| Memory safety | Zero raw pointers in public API, `bytemuck::Pod` for GPU | Excellent |
| WASM shader compliance | Uniform control flow, `@interpolate(flat)`, branchless patterns | Correct |
| No crypto | No hashing, RNG, or crypto in core | Appropriate for a compositor |
| Error handling | `Result`-based throughout core API | Custom error types per module |
