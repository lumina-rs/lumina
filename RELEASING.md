# Releasing Lumina Crates

This document defines the versioning policy and release procedure for the `lumina-rs` organization.

## Versioning Policy

All crates follow **Cargo SemVer**. While a crate is `0.x.y`, Cargo treats the **leftmost non-zero digit** as the breaking boundary:

- A dependent declaring `lumina-engine = "0.1"` resolves to `>=0.1.0, <0.2.0`.
- `cargo update` pulls `0.1.1`, `0.1.2`, etc. automatically, and **never** pulls `0.2.0`.

Because of that, never bump `0.x` minor for bug fixes, and never ship a breaking change in a `0.x.y` patch.

### Decision Rubric (`0.x`)

| Bump | Example | Allowed changes |
|---|---|---|
| **Patch** | `0.1.0` → `0.1.1` | Bug fixes, rendering/performance improvements, internal refactors, doc fixes, and **strictly additive** public API (new methods, widgets, or opt-in features that cannot break any compiling caller). **No** MSRV (`rust-version`) bump. **No** breaking upgrade of a publicly exposed dependency. |
| **Minor** | `0.1.x` → `0.2.0` | Any breaking public API change (renames, removals, signature changes, tightened trait bounds, changed default features), bumping `rust-version`, or upgrading a dependency whose types appear in the public API (e.g., `wgpu`, `winit`, `taffy`, `glam`). |
| **Major** | `0.x` → `1.0.0` | Reserved for when the public API is stable enough for a multi-year compatibility guarantee. Once at `1.0.0`, the rules shift one digit left (`1.0.x` = fixes, `1.x.0` = additive features, `2.0.0` = breaking). |

### Common Rust SemVer Traps

- Adding a field to a `pub struct` or a variant to a `pub enum` **without `#[non_exhaustive]`** is breaking.
- Adding a required method to a `pub trait` (without a default impl) is breaking.
- Changing the major/breaking version of any dependency whose types appear in a `pub` signature or re-export is breaking.

Do not rely on eyeballing these: run `cargo semver-checks` before every `0.x.y` patch release.

## Ecosystem Version Coupling

The `lumina-rs` crates fall into two groups:

1. **Core stack — lockstep `0.X` minor, independent `0.X.y` patches:**
   - `lumina-engine` (repo: `lumina`, lib name: `lumina`)
   - `lumina-devtools`
   - `lumina-ui`
   - `lumina-builder`

   Keeping `0.X` aligned means `lumina-ui 0.2.*` always pairs with `lumina-engine 0.2.*` and `lumina-devtools 0.2.*`. Keeping patches independent means a widget fix ships `lumina-ui 0.1.1` without forcing empty releases of the other crates. If `lumina-ui 0.1.2` relies on a helper added in `lumina-engine 0.1.1`, bump the dependency floor in `lumina-ui/Cargo.toml` from `"0.1"` to `"0.1.1"` (still `0.1`-compatible).

2. **Standalone / toolkit-agnostic crates — fully independent SemVer:**
   - `fontdf`
   - `cargo-ship-cli` (repo: `cargo-ship`, binary: `cargo-ship`)
   - `android-text-input`
   - `seatd-client`

   These have no Lumina dependency and version on their own cadence. Small focused crates may reach `1.0.0` well before the core UI stack.

## Publish Order (Dependency DAG)

crates.io requires every dependency version to exist in the registry before a dependent crate can publish. Publish bottom-up:

1. **Leaf crates** (only those being released): `fontdf`, `cargo-ship-cli`, `android-text-input`, `seatd-client`
2. **`lumina-engine`** (depends on `fontdf`)
3. **`lumina-devtools`** (depends on `lumina-engine`)
4. **`lumina-ui`** (depends on `lumina-engine`, `lumina-devtools`)
5. **`lumina-builder`** (depends on `lumina-engine`, `lumina-ui`, `cargo-ship-cli`)

Pause briefly between dependent publishes so the crates.io sparse index reflects the new version before the next `cargo publish` resolves it.

## Changelog Format

Each published repo maintains a `CHANGELOG.md` following [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) with sections `Breaking`, `Added`, `Changed`, and `Fixed`:

```markdown
# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - YYYY-MM-DD

### Added
- Initial release.
```

## Release Checklist

Run this per crate in publish order. For a large breaking minor (e.g. `0.2.0`), consider publishing a pre-release (`0.2.0-rc.1`) across the stack first to test the full publish chain.

### 1. Pre-flight verification
- Confirm `main` is clean, up to date, and CI is green.
- Run `cargo fmt --check`, `cargo clippy` (or `cargo lint`), `cargo test`, and `cargo deny check`.
- **For every `0.x.y` patch release (after `0.1.0`):** run `cargo semver-checks`. If it flags a breaking change, either fix the accidental break or promote the release to `0.(X+1).0`.

### 2. Version bump & changelog
- Update `version` in `Cargo.toml` (and tighten sibling dependency version floors if the release depends on a newly added patch API).
- On **every** release (minor and patch), keep all standalone `[workspace]` example manifests (`examples/*/Cargo.toml`, e.g. `lumina-ui/examples/{form_demo_web,navigation_demo_web,form_demo_android,form_demo_ios}/Cargo.toml`) pinned to the latest published sibling crate versions (and never leave a stale tracked `Cargo.lock` inside library repo example subdirectories).
- In `CHANGELOG.md`, move `## [Unreleased]` entries under `## [X.Y.Z] - YYYY-MM-DD` and leave a fresh `## [Unreleased]` heading at the top.

### 3. Inspect the package before publishing
```bash
cargo package --list
cargo publish --dry-run
```
Verify:
- No internal files (`.github/`, agent instructions, planning docs, helper scripts) appear in the file list.
- Compressed tarball size stays well under crates.io's 10 MiB limit.
- `cargo publish --dry-run` builds cleanly from the packaged tarball.

### 4. Commit, push, and wait for CI before publishing
```bash
git add Cargo.toml CHANGELOG.md
git commit -m "release: vX.Y.Z"
git push origin main
```
Wait for **all CI workflows on that exact commit to pass** (including cross-platform, feature-matrix, GPU/GLES, and WASM checks) before tagging or publishing:
```bash
gh run watch   # or inspect Actions for the pushed commit
```
If CI fails, fix the issue on `main` and re-verify CI green before burning a version number on crates.io. Do this **for each repo in dependency order** — wait for the upstream repo's CI to pass and `cargo publish` to land in the crates.io index before pushing and verifying the next dependent repo.

### 5. Tag and publish
Only after CI is green on the pushed release commit:
```bash
git tag -s vX.Y.Z -m "vX.Y.Z"
git push origin vX.Y.Z
cargo publish
```

### 6. First-publish ownership (one-time per crate)
Immediately after `0.1.0` publishes, grant the org team ownership on crates.io:
```bash
cargo owner --add github:lumina-rs:publishers <crate-name>
```

### 7. GitHub Release
Create a GitHub Release for tag `vX.Y.Z` with that release's `CHANGELOG.md` section as the body. For binary tools (`lumina-builder`, `cargo-ship-cli`), attach the packaged release artifacts.

### 8. Refresh website WASM demos & all downstream examples
Run this **strictly after** every crate in the release is confirmed live in the crates.io sparse index (pushing `lumina-website` early causes GitHub Pages to resolve the previous crate versions; the `pre-push` hook also blocks pushing `lumina-website` while any upstream repo has unpushed commits or any demo manifest/lockfile lags behind a sibling `Cargo.toml` version):
```bash
# On every release (minor and patch), update the version requirements in
# demo/Cargo.toml, widgets-app/Cargo.toml, builder-app/Cargo.toml, and
# trace-app/Cargo.toml to the latest published crate versions, then refresh lockfiles:
cargo update --manifest-path ../lumina-website/demo/Cargo.toml -p lumina-engine -p lumina-ui
cargo update --manifest-path ../lumina-website/widgets-app/Cargo.toml -p lumina-engine -p lumina-ui
cargo update --manifest-path ../lumina-website/builder-app/Cargo.toml -p lumina-engine -p lumina-devtools -p lumina-ui -p lumina-builder
cargo update --manifest-path ../lumina-website/trace-app/Cargo.toml -p lumina-engine -p lumina-devtools -p lumina-ui

cargo check --manifest-path ../lumina-website/demo/Cargo.toml --target wasm32-unknown-unknown
cargo check --manifest-path ../lumina-website/widgets-app/Cargo.toml --target wasm32-unknown-unknown
cargo check --manifest-path ../lumina-website/builder-app/Cargo.toml --target wasm32-unknown-unknown
cargo check --manifest-path ../lumina-website/trace-app/Cargo.toml --target wasm32-unknown-unknown
```
Commit the updated `Cargo.toml` and `Cargo.lock` files across `demo/`, `widgets-app/`, `builder-app/`, and `trace-app/` and push `lumina-website` last so `Deploy Pages` rebuilds every browser example against the newly published crates. Update any local untracked sibling `Cargo.lock` files (such as `lumina-builder/Cargo.lock` and standalone example directories) as well.

## Cross-Repo Development After `0.1.0`

Committed `Cargo.toml` manifests must **not** carry relative `path = "../..."` sibling dependencies once `0.1.0` is live on crates.io — a `path` dependency causes standalone checkouts to fail resolution even when `version` is also set.

When making coordinated changes across sibling repos locally, override the published crates with a local, untracked `.cargo/config.toml` in the parent workspace directory:

```toml
[patch.crates-io]
fontdf = { path = "/path/to/fontdf" }
lumina-engine = { path = "/path/to/lumina" }
lumina-devtools = { path = "/path/to/lumina-devtools" }
lumina-ui = { path = "/path/to/lumina-ui" }
cargo-ship-cli = { path = "/path/to/cargo-ship" }
```

## Recovering From a Bad Release

crates.io versions are immutable and cannot be deleted or overwritten. If a broken release is published:

1. Yank the bad version so new lockfiles skip it while existing lockfiles keep building:
   ```bash
   cargo yank --version X.Y.Z <crate-name>
   ```
2. Fix the issue and publish `X.Y.(Z+1)` following the normal checklist.
