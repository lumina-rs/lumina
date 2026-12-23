# Test Harness & Hardening Plan

**Status:** COMPLETE (all three phases landed on `main` across `lumina`, `lumina-ui`, `lumina-devtools`, and `lumina-builder`: `lumina_ui::testing` CPU + GPU harness, CI `motion_continuity` + `alloc_budgets` + `complexity_budgets`, stateful `proptest` suites, `cargo-fuzz` targets + stable corpus replay, and `miri` in `extended.yml`).

**Scope:** Cross-repo plan spanning `lumina` (`lumina-engine`), `lumina-ui`, `lumina-devtools`, and `lumina-builder`.

**Target:** SemVer-additive `0.2.x` across all three phases. No public breaking changes are required; any item that would break `0.2.x` is called out explicitly.

---

## Goal

Lumina already leads the Rust GUI field on static safety (`unsafe_code = "forbid"`, panic-free clippy lints), non-silent degradation (`FidelityReport`, `LIMITS.md` / `limits_register`, `TrackedBuffer`), zero-stored-golden GPU visual tests, browser Tint WGSL validation, and live MCP inspection/profiling.

Three structural gaps keep Lumina from being unambiguously best-in-class on both **verification harness** and **runtime hardening**:

1. **No public, CPU-fast, AccessKit-first test harness for downstream app authors.** `TreeTestHarness` and `WidgetTestHarness` live inside `lumina-ui/tests/common/mod.rs` and `HeadlessSession` is private in `lumina-ui/src/app/headless/runner.rs`; external apps only get batch `AppBuilder::run_headless` / `render_to_png` (GPU-backed) or manual `ViewTree` wiring.
2. **Motion continuity and allocation/work-count regressions are manual, not CI-gated.** `lumina::tools::ContinuityRecorder` runs via MCP (`check_continuity`) and an opt-in live test, not in `cargo test`, and no deterministic CI gate catches accidental hot-path allocations or `O(N²)` tree-walk/dirty-propagation regressions.
3. **Zero fuzzing and zero stateful property tests above the engine math layer.** `lumina` has 11 `proptest!` suites in math/atlas/reactive/keyed-reuse, while `lumina-ui`, `lumina-devtools`, and `lumina-builder` have 0 `proptest!` suites and none of the repos have `cargo-fuzz` targets.

This plan closes all three in order. Every phase must honor the org-wide lint standard (`unsafe_code = "forbid"`, `unwrap_used`/`expect_used`/`panic = "deny"` in non-test code, `missing_docs = "warn"` on libraries, clean `cargo doc --no-deps`, and zero C deps in core).

---

## Phase 1: Public Ergonomic Test Harness (`lumina_ui::testing`)

### Architectural Decision

Expose the harness as a feature-gated module `lumina_ui::testing` rather than a separate `lumina-test` crate.

- **Why inside `lumina-ui`:** `app_root`, `run_post_build`, `sync_focus_visibility`, `scroll_registry::drive_fades`, `set_text_hit_cache`, `StandardResolver`, and `HeadlessSession`'s lifecycle hooks (`after_build`, `after_layout`, `after_tick`, `VirtualInterval`, `drain_async_tasks`, `process_partial_updates`, `sync_components`) are crate-internal or tightly coupled to `src/app.rs`. Putting `TestHarness` in `lumina_ui::testing` lets the live runner, `--snap` headless runner, and unit-test harness share one lifecycle implementation so they cannot drift.
- **Lean feature split in `lumina-ui/Cargo.toml`:**
  - `test-harness = ["default-fonts"]` — pure-CPU, zero `wgpu`/`winit`/`example-scenes`/`inspector`/`profiler`/`markdown` dependencies. Downstream apps add `lumina-ui = { version = "0.2", features = ["test-harness"] }` under `[dev-dependencies]` and run `cargo test` in milliseconds without a GPU or display server.
  - `test-harness-gpu = ["test-harness", "lumina/testing", "headless"]` — adds offscreen GPU rendering (`HeadlessContext`), `compare_renders`, `FidelityReport` checks, and `capture` review output without pulling the 12k-line `example-scenes` module.
  - Existing `testing` feature becomes a superset of `test-harness-gpu` (`testing = ["test-harness-gpu", "inspector", "profiler", "example-scenes", "markdown"]`), preserving full `0.2.x` compatibility for internal suites.

### Error & No-Panic Discipline

Because `lumina_ui::testing` is library code under `clippy::panic = "deny"`, `unwrap_used = "deny"`, and `expect_used = "deny"`, every fallible operation returns `Result<T, TestError>` (or `Option<T>`). Tests use `?` cleanly inside `fn my_test() -> Result<(), TestError>` or `.expect(...)` in test code where clippy permits it. `TestError` is `#[non_exhaustive]` and implements `Display` + `std::error::Error`.

### Public API Surface (`lumina-ui/src/testing/`)

```
lumina-ui/src/testing/
  mod.rs          // TestHarness, TestConfig, TestError, QueryTarget, NodeSnapshot
  query.rs        // AccessKit role/label/key/text queries & tree assertions
  input.rs        // Pointer, keyboard, IME, scroll, resize dispatch
  clock.rs        // Virtual clock, 240 Hz physics, async task & interval draining
  gpu.rs          // #[cfg(feature = "test-harness-gpu")] render, reftest, FidelityReport
```

1. **Construction & RAII isolation (`TestHarness`):**
   - `TestHarness::new(width: u32, height: u32, build: impl FnMut() -> View + 'static) -> Result<Self, TestError>`
   - `TestHarness::from_view(width: u32, height: u32, view: View) -> Result<Self, TestError>` (static view convenience)
   - `TestHarness::from_app(builder: AppBuilder) -> Result<Self, TestError>` (under `app-runner` — exercises `setup`, shortcuts, actions, intervals, `after_layout`, `MainThreadSender`, and `on_close`)
   - Builder options via `TestConfig` (or chaining before first step): `.theme(...)`, `.preferences(SystemPreferences)`, `.scale(f32)`, `.scroll(bool)`.
   - **Thread-local hygiene on `Drop`:** saves and restores `ThemeContext`, `viewport()`, `SystemPreferences`, and the async task spawner (`lumina::set_task_spawner`) so parallel `cargo test` threads never leak state across tests. Uses `lumina::TextRenderer::new_bundled()` so tests never scan system fonts.

2. **AccessKit-first semantic queries (`query.rs`):**
   - `QueryTarget` enum (no `Any` / downcasting): `ById(ViewId)`, `ByKey(String)`, `ByRole(Role)`, `ByLabel(String)`, `ByRoleAndLabel(Role, String)`, `ByText(String)`.
   - `find(&self, target: &QueryTarget) -> Result<NodeSnapshot, TestError>` — fails with `TestError::NotFound` or `TestError::Ambiguous { count, matches }` (listing matched labels/roles/bounds for fast failure triage).
   - `find_all(&self, target: &QueryTarget) -> Vec<NodeSnapshot>`
   - Shorthand constructors (`by_label("Save")`, `by_role(Role::Button)`, `by_role_and_label(Role::CheckBox, "Remember me")`, `by_key("sidebar")`, `by_text("Hello")`).
   - `NodeSnapshot` exposes: `id: ViewId`, `key: Option<String>`, `role: Option<Role>`, `label: Option<String>`, `value: Option<String>`, `bounds: Rect`, `focused: bool`, `disabled: bool`, `checked: Option<bool>`, `expanded: Option<bool>`, `center() -> (f32, f32)`.
   - `focused(&self) -> Option<NodeSnapshot>` and `a11y_tree(&self) -> ...` (exposing AccessKit node metadata so screen-reader semantics can be asserted alongside visual/behavioral checks).

3. **Real event dispatch (`input.rs`):**
   - All actions route through `ViewTree::handle_pointer_event`, `ViewTree::handle_key_event`, `dispatch_text_input`, `StandardResolver::set_hovered`, `sync_focus_visibility`, and `AppBuilder` shortcut dispatch (when constructed via `from_app`):
     - `click(&mut self, target: &QueryTarget) -> Result<(), TestError>` (press + release at target center; fails with `TestError::NotHittable` if bounds are zero or occluded by an overlay!)
     - `double_click`, `right_click`, `click_at(x, y)`
     - `hover(&mut self, target: &QueryTarget)`, `move_to(x, y)`, `drag(from, to, steps)`
     - `scroll(&mut self, target: &QueryTarget, dx: f32, dy: f32)`
     - `press_key(&mut self, key: Key, mods: Modifiers)`, `press_tab()`, `press_shift_tab()`
     - `type_text(&mut self, text: &str)`
     - `ime_preedit(&mut self, text: &str, cursor: Option<(usize, usize)>)`, `ime_commit(&mut self, text: &str)`
     - `resize(&mut self, width: u32, height: u32)`

4. **Deterministic stepping & convergence (`clock.rs`):**
   - `step(&mut self, dt: Duration) -> Result<(), TestError>` — advances virtual clock, ticks 240 Hz fixed physics (`FIXED_TICK_DT`), `ViewTree` springs, overlay animations, `scroll_registry::drive_fades`, `VirtualInterval`s, drains reactive partial rebuilds (`process_partial_updates` + `sync_components`), drains async tasks (`drain_async_tasks` + virtual task spawner), and re-runs layout convergence (up to `MAX_CONVERGENCE_PASSES`).
   - `step_frames(&mut self, frames: usize, fps: u32) -> Result<(), TestError>`
   - `run_until_idle(&mut self, max_duration: Duration) -> Result<Duration, TestError>` — steps until no rebuilds, pending async tasks, or active animations remain; returns `Err(TestError::DidNotSettle)` if still active past `max_duration`.
   - `settle_animations(&mut self) -> Result<(), TestError>` — instant-settle helper for state-only tests.

5. **Inspection & optional GPU mode (`gpu.rs`, `#[cfg(feature = "test-harness-gpu")]`):**
   - CPU inspection (always available): `tree(&self) -> &ViewTree`, `bounds(id)`, `style(id)`, `effective_style(id)`, `text_runs()`, `quad_count()`.
   - GPU mode: `enable_gpu(&mut self)` (or `TestHarness::new_gpu(...)`) attaches a `HeadlessContext` (`Rgba8Unorm`, bundled fonts, `HeadlessAdapter::from_env()` / `LIBGL_ALWAYS_SOFTWARE`).
   - `render(&mut self) -> Result<RenderedFrame, TestError>` checks `FidelityReport` and returns `Err(TestError::DroppedContent(report))` on any unexpected drop unless explicitly allowed via `allow_dropped(kind, reason)`.
   - `compare_renders(&mut self, other, fuzz)` and `capture_for_review(name)` wrap `lumina::testing::{compare_renders, capture}`.

### Migration & Verification (Phase 1)

- Deduplicate shared lifecycle stepping between `lumina-ui/src/app/headless/runner.rs` and `lumina-ui/src/testing/` so `HeadlessSession` delegates to the same core stepping functions.
- Rebase `lumina-ui/tests/common/mod.rs` (`TreeTestHarness`, `WidgetTestHarness`), `tests/common/inspect.rs`, and `src/widgets/pointer_test_support.rs` onto `lumina_ui::testing` so internal suites dogfood the public API.
- Add external-consumer integration tests in `lumina-ui/tests/test_harness_public.rs` verifying:
  - `cargo check --no-default-features --features test-harness` compiles with `-D warnings` and `cargo tree --no-default-features --features test-harness -i wgpu` confirms `wgpu` is absent.
  - AccessKit queries, occlusion detection (`NotHittable`), IME preedit/commit, Tab focus order, `Store`/`Resource`/`component()` async convergence, and RAII thread-local cleanup under parallel tests.
- Dogfood `TestHarness` in `lumina-builder` by adding/porting 3 end-to-end CPU tests (inspector property edit via pointer/key, modal Escape/Cancel revert, and keyboard shortcut dispatch).
- Update docs per docs-parity policy: rustdoc on `lumina_ui::testing`, `lumina-ui/README.md`, `lumina-ui/CHANGELOG.md`, `lumina-ui/docs/reference/TESTING.md` (new), and `lumina-website/docs/getting-started.html` + `ui.html`.

---

## Phase 2: Automated Motion Continuity & Work-Count / Allocation Gates

### Part 2A: Motion Continuity as a `cargo test` Gate

#### 1. Engine additions (`lumina/src/tools/continuity.rs`)

All existing structs (`ContinuityReport`, `Discontinuity`, `Change`) are already `#[non_exhaustive]`, so extending diagnostics is strictly SemVer-additive (`0.2.x`):

- **New finding categories on `ContinuityReport`:**
  - `stalls: Vec<MotionStall>` — a moving region's speed drops below `REST_PX` (or reverses abruptly without a new input) for 1+ frames mid-flight and then resumes at high speed. Catches dropped-velocity spring retargets and animation restarts.
  - `never_settled: Vec<UnsettledRegion>` — regions still moving above rest threshold on the final frame of a bounded recording window. Catches oscillating springs, infinite rebuild loops, and stuck transitions.
  - `cut_exits: Vec<Discontinuity>` — regions that leave the tree while visibly moving or above `INVISIBLE` opacity without a carrier/fade.
- **Explicit policy & reasoned allowlist (`ContinuityPolicy`):**
  - Mirrors `FidelityReport`'s `allow_dropped(kind, reason)` discipline:
    - `ContinuityPolicy::smooth()` (default): fails if `beside_motion`, `stalls`, `never_settled`, or `cut_exits` are non-empty, or if any `instant` jump is not explicitly allowed.
    - `ContinuityPolicy::allow_instant(key_pattern, reason: &'static str)` — explicitly documents intentional instant changes (e.g., caret blink, focus ring snap under reduced motion).
    - `ContinuityPolicy::allow_unsettled(key_pattern, reason: &'static str)` — for intentional looping indicators (spinners).
    - `report.check(&policy) -> Result<(), ContinuityViolation>` formats every unallowed finding with region name, key, frame index, before/after rects, and reason summary.

#### 2. `TestHarness` integration (`lumina-ui/src/testing/`)

Add a first-class helper on `TestHarness`:

```rust
pub fn record_continuity(
    &mut self,
    duration: Duration,
    fps: u32,
    action: impl FnOnce(&mut Self) -> Result<(), TestError>,
) -> Result<ContinuityReport, TestError>
```

- Captures baseline `tree.painted_regions()`, runs `action(self)`, then steps `duration` at `fps` pushing `tree.painted_regions()` into `ContinuityRecorder` on every frame (CPU-only—runs in milliseconds, zero GPU required!).
- Also supports mid-flight retarget scripts (`record_continuity_sequence`) where a second action fires at `t = 120 ms` while the first spring is in motion, verifying smooth velocity handoff with zero stalls.

#### 3. Blocking CI Suite (`lumina-ui/tests/motion_continuity.rs`)

Runs in `lumina-ui/.github/workflows/ci.yml` on every push and PR:

- Drawer open, close, and mid-flight retarget
- Modal open and dismiss (both backdrop click and Escape)
- Collapsible / DisclosureGroup expand, collapse, and mid-flight toggle
- Tabs active-indicator glide and rapid tab-switch retarget
- Toast enqueue, stack shift, and expiry exit
- SplitView drag resize (instant follow during drag, no neighbor snap)
- Reduced-motion preference (`MotionPreference::Reduce`): asserts `ContinuityPolicy` expectations switch cleanly with zero stuck animations

### Part 2B: Deterministic Allocation & Complexity Gates

Wall-clock timing is noisy on shared CI runners and must never gate PRs. Gate on **deterministic hardware-independent counts** instead:

1. **Allocation budgets (`lumina/tests/alloc_budgets.rs` & `lumina-ui/tests/alloc_budgets.rs`):**
   - **No-`unsafe` constraint:** Implementing `std::alloc::GlobalAlloc` directly requires `unsafe impl GlobalAlloc`, which is forbidden by `unsafe_code = "forbid"` in `Cargo.toml` (covering test binaries too).
   - **Safe route:** Use an audited MIT/Apache-2.0 dev-dependency crate that provides a safe counting global allocator API (verify `dhat` or `stats_alloc` against `cargo deny` before adding; `dhat` provides `#[global_allocator] static ALLOC: dhat::Alloc = dhat::Alloc;` + `dhat::Profiler::builder().testing().build()` + `dhat::HeapStats` with zero `unsafe` in our crate).
   - Separate integration-test binary (`[[test]] name = "alloc_budgets"`) so the counting allocator does not slow down or interfere with parallel unit tests, run with `--test-threads=1` in CI.
   - Locked-in steady-state ceilings (measured first, then pinned with explicit headroom + derivation comments):
     - `lumina`: `spring_step` = **0 allocations**; steady-state `ViewTree::node_at` hit-test = **0 allocations**; unchanged-frame `SceneCache` / damage pass = **0 (or strict O(1) constant) allocations**.
     - `lumina-ui`: unchanged idle `TestHarness::step` = **0 (or strict O(1)) allocations**; scroll-offset tick on a 10,000-row `virtual_list` = **O(1) bounded allocations** independent of total row count.

2. **Algorithmic work-count gates (`lumina/tests/complexity_budgets.rs` & `lumina-ui/tests/complexity_budgets.rs`, zero extra deps):**
   - `SceneCache` dirty-propagation scaling: mutate 1 leaf in a 100-node tree vs. a 2,000-node tree; assert visited/dirty node count stays `O(depth)` (locks out regressions like the 2026-12-13 `O(K·N·D)` `propagate_dirty_to_descendants` stall).
   - Unchanged-frame skip gate: assert `Profiler` / `WireFrameProfile` reports 0 dirty uploads and unchanged `ViewTree` layout count across consecutive idle frames.
   - Virtualization scaling gate: build `virtual_list`, `table`, and virtualized `tree_view` with 200 rows vs. 50,000 rows in a 600 px viewport; assert materialized view count and quad count remain invariant (`O(visible_rows)`).
   - Deferred follow-up (not blocking Phase 2): Linux-only `gungraun` (Cachegrind instruction-count benchmarks) in `extended.yml` once the allocation and work-count gates are established.

---

## Phase 3: Stateful Property Testing (`proptest`) & Continuous Fuzzing (`cargo-fuzz`)

### Part 3A: Stateful `proptest` Suites (Every PR via `cargo test`)

Add `proptest` to `[dev-dependencies]` in `lumina-ui`, `lumina-devtools`, and `lumina-builder` (already in `lumina`, `fontdf`, `cargo-ship`). Keep default case counts tuned so each suite finishes in < 3 s in debug mode on CI (configurable via `PROPTEST_CASES` for deep local/nightly runs).

1. **Text Editing, IME & Unicode (`lumina-ui/tests/proptest_text_edit.rs`):**
   - Targets: `text_edit_common`, `TextInput`, `TextArea`, `NumberInput`, `MaskedText`.
   - Operation alphabet (`prop_state_machine!` / command Vec):
     - Insert arbitrary Unicode strings (ASCII, multi-byte UTF-8, CJK, RTL Arabic/Hebrew, combining diacritics, ZWJ emoji sequences, `\r\n`, `\0`, control chars)
     - `ime_preedit` (including empty, overlapping cursor ranges, mid-word) + `ime_commit` + cancel
     - Caret motion (left/right/up/down, word-jump, line home/end, Shift+selection, Ctrl/Cmd+A)
     - Backspace, Delete, word-delete, paste, cut, copy
     - Undo / Redo sequences
     - Viewport width changes (forcing wrap recalculation in `TextArea`)
     - Password toggle (`.reveal(bool)`)
   - Invariants asserted after **every** step:
     - Zero panics, zero infinite loops.
     - Caret and selection anchor/focus are valid `is_char_boundary` offsets within `0..=text.len()` and never split a grapheme cluster.
     - `undo` followed by `redo` restores identical text and valid selection.
     - `MaskedText` / password mode never exposes plaintext in `published_value()` (AccessKit/devtools) and swallows copy/cut.
     - Undo stack memory stays strictly within its documented limit.

2. **Reactive + `ViewTree` + Overlay Churn (`lumina/tests/proptest_view_tree.rs` & `lumina-ui/tests/proptest_reactive_seams.rs`):**
   - Targets: `Store`, `LinkedSignal`, `Computed`, `Effect`, `Owner`, `Resource`, `component()`, `ViewTree` patching, focus/Tab traversal, `StandardResolver` overlays.
   - Operation alphabet:
     - Mutate `Store` fields, insert/remove/reorder keyed list items, toggle conditional branches
     - Trigger `Resource` reloads, resolve/reject futures out-of-order, abandon in-flight futures by dropping `Owner`
     - Inject controlled panics inside `Computed` / `Effect` caught by `catch_unwind`
     - Dispatch pointer move/down/up, Tab/Shift+Tab, Escape, and modal/popover/tooltip open/close
   - Invariants asserted after **every** step and at teardown:
     - Zero panics (outside injected `catch_unwind`), zero wedged `NodeState::Computing`.
     - After disposing all child `Owner`s and draining async tasks: active effect count, cleanup count, `Resource` applier count, and open overlay count drop to **0** (zero leaks under churn).
     - Every `ViewTree` node's parent link, bounds finiteness, and declared-key uniqueness hold after every patch.

3. **Protocol & Builder Schema (`lumina-devtools/tests/proptest_protocol.rs`, `lumina-builder/tests/proptest_project.rs`):**
   - `lumina-devtools`: round-trip generated `InspectorCommand` and `ServerMessage` variants through JSON; feed arbitrary mutated/truncated JSON and out-of-range coordinates (`NaN`, `Inf`, `f32::MAX`, `u64::MAX`) through decode + `input_replay` → zero panics, clean `Err`.
   - `lumina-builder`: generate arbitrary valid/semi-valid `Project` mutations (widget trees, tokens, themes, undo/redo) → `validate()`, `.lumina` JSON serialize/deserialize round-trip, and Rust codegen (`export/`) → zero panics, deterministic output, invalid projects always rejected with structured `ProjectFileError::Invalid`.

### Part 3B: `cargo-fuzz` (`libFuzzer`) Targets & Corpus

Each target repo gets an isolated `fuzz/` directory (excluded from published crates.io tarballs via `exclude = [..., "fuzz/"]` in `Cargo.toml` and kept out of the main Cargo workspace so stable builds never see `libfuzzer-sys`):

| Repo | Fuzz Target | Surface Exercised | Key Invariants |
|---|---|---|---|
| `lumina` | `fuzz_layout_tree` | Arbitrary `View`/`Style` trees (flex/grid, clips, extreme/NaN/Inf/huge sizes, deep nesting) → `ViewTree::new` → `compute_layout` → `generate_quads` + `generate_clipped_scene` | No panic, no hang, finite output rects, bounded `FidelityReport` |
| `lumina` | `fuzz_media_decode` | Raw bytes → `View::svg_image` (`resvg`), `View::raster_image` (`image`), `downsample_rgba8_half` | No panic, bounded memory / dimension rejection |
| `lumina` | `fuzz_text_shaping` | Arbitrary UTF-8 + extreme font sizes/line-heights/wrap widths → `TextRenderer` + `ShelfPacker` + `GlyphAtlas` | No panic, no OOB pack, drops reported in `FidelityReport` |
| `lumina-ui` | `fuzz_markdown_and_theme` | Raw bytes → `markdown(...)` CommonMark/GFM widget build; raw bytes → `ThemeConfig` TOML/JSON deserialize | No panic, valid `View` tree or clean `ThemeError` |
| `lumina-devtools` | `fuzz_protocol_decode` | Raw WebSocket text frames → `protocol::ClientMessage` / `InspectorCommand` deserialize + validation | No panic, bounded memory, malformed frames rejected cleanly |
| `lumina-builder` | `fuzz_project_file` | Raw bytes → `Project` JSON deserialize + `validation::validate` | No panic, clean `ProjectFileError` |

- **Regression corpus replay on stable:** Each repo keeps a tiny checked-in `fuzz/corpus/<target>/` seed set (plus any minimized crash repros discovered by fuzzing), replayed by a fast `#[test]` on stable CI so a fixed fuzz finding can never regress.
- **Nightly Fuzz CI (`.github/workflows/fuzz.yml`):** Runs on nightly schedule (`cron`) + `workflow_dispatch` with `nightly` toolchain and AddressSanitizer (`-max_total_time=120` per target), uploading minimized crashing inputs as workflow artifacts on failure.

### Part 3C: Miri Verification on Pure-CPU Crates (`extended.yml`)

Add a `miri` job to `extended.yml` (initially `lumina` pure-CPU math/reactive unit tests, `fontdf`, and `seatd-client`, plus isolated pure-Rust tests in `android-text-input` where host-runnable) running `cargo +nightly miri test` on non-FFI/non-GPU modules. This verifies zero UB across `bytemuck` casts, `Rc<RefCell<...>>` aliasing patterns, and third-party crates.

---

## Sequencing & Execution Order

Each phase lands cleanly on its own sibling worktree(s) and delivers immediate standalone value:

| Step | Worktree(s) | Deliverable | Gate to Declare Done |
|---|---|---|---|
| **1.1** | `lumina-ui-test-harness` | `lumina_ui::testing` (`test-harness` + `test-harness-gpu` features, `TestHarness`, AccessKit queries, real event dispatch, virtual clock, RAII hygiene) | External integration tests pass; `cargo tree --no-default-features --features test-harness -i wgpu` empty; `cargo lint` + `cargo doc` clean |
| **1.2** | `lumina-ui-test-harness`, `lumina-builder-test-harness` | Rebase `lumina-ui/tests/common` onto `lumina_ui::testing`; add 3 `lumina-builder` `TestHarness` tests; docs-parity updates (`README`, `CHANGELOG`, `docs/reference/TESTING.md`, `lumina-website`) | All `lumina-ui` unit + visual + widget_tree tests green; `lumina-builder` CI green; `./build.sh docs` clean |
| **2.1** | `lumina-continuity-gate`, `lumina-ui-continuity-gate` | `ContinuityRecorder` stalls/never-settled/cut-exits + `ContinuityPolicy`; `TestHarness::record_continuity`; `lumina-ui/tests/motion_continuity.rs` | `motion_continuity` passes in `ci.yml`; intentionally breaking a spring/transition makes it fail |
| **2.2** | `lumina-perf-gates`, `lumina-ui-perf-gates` | `alloc_budgets.rs` (safe counting allocator) + `complexity_budgets.rs` (`SceneCache`, idle skip, virtualization scaling) wired into `ci.yml` | Deterministic green runs across 5 consecutive invocations; `cargo deny check` clean; zero `unsafe` |
| **3.1** | `lumina-proptests`, `lumina-ui-proptests`, `lumina-devtools-proptests`, `lumina-builder-proptests` | Stateful `proptest` suites for text/IME, reactive+ViewTree+overlay churn, devtools protocol, and builder project/codegen | All suites pass in `ci.yml` (< 3 s each) and pass a 10,000-case local soak run (`PROPTEST_CASES=10000`) |
| **3.2** | Per-repo `fuzz` worktrees | `cargo-fuzz` targets + seed corpora + stable corpus-replay tests + nightly `fuzz.yml` + `miri` job in `extended.yml` | 5-minute local fuzz soak per target yields 0 crashes; `fuzz/` excluded from `cargo package --list`; Miri job green |

---

## Non-Goals

- **No wall-clock millisecond assertions in CI:** shared VM jitter creates flaky gates that train people to ignore failures. Wall-clock latency stays in Tier-1/Tier-2 MCP profiling and local ABBA benchmarks.
- **No stored-PNG golden regression:** GPU tests under `test-harness-gpu` keep Lumina's zero-stored-golden rule (same-run reftests, analytical assertions, `FidelityReport`, and merge-base HTML review).
- **No `unsafe` exceptions for test harnesses or allocators:** `unsafe_code = "forbid"` stays intact across every target, including tests.
- **No production binary bloat:** `test-harness`, `test-harness-gpu`, `proptest`, counting allocators, and `fuzz/` stay strictly opt-in or dev-only and excluded from default features and published tarballs where appropriate.
