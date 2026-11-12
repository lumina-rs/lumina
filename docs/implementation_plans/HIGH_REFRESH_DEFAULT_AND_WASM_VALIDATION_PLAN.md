# High-Refresh Default & WASM Validation Plan

## Context

Two load-bearing claims in Lumina's pitch are currently thinner than the docs imply. This plan closes both gaps.

### What already exists (do not re-build)

- `Engine` (`src/engine/mod.rs`, 540 LOC) — fixed-timestep accumulator loop with spiral protection, HiDPI scale tracking, late-latching cursor, and `tick_animations()` which drives `InteractionContext::update_animations`.
- `spring_step` (`src/math/spring.rs`) — the spring's closed form, so a spring stepped once per frame is where one stepped at 240 Hz is; tested frame by frame at 20–240 fps in every damping regime.
- `InteractionContext::update_animations(dt)` — spring-based per-view animation driver.
- `ViewTree::generate_animated_quads(&state)` — renders from animation state.
- `examples/performance/high_refresh_demo.rs` — proves the full Engine path works end-to-end.
- WebGPU backend (`src/backend/web.rs`) — `BROWSER_WEBGPU | GL` adapter, canvas binding, WASM-gated cfg everywhere it matters.
- WASM-compatible dependencies: `web-time`, `cosmic-text` with bundled default fonts, `wasm-bindgen-futures`.

### What is actually missing

**Gap 1: High-refresh is opt-in, not the default.**
- `Renderer::new()` does not construct or drive an `Engine`.
- `platform/winit.rs` contains no `Engine` or `update_animations` call.
- The canonical "use Lumina" path (`renderer.frame(...).animated_view_tree(&tree).present()`) relies on the caller having already ticked animations. If they haven't, animations either don't run or are stepped once per displayed frame.
- Springs land in the same place either way, since they are solved in closed form. What users who skip the `high_refresh_demo` pattern silently lose is the rest of the `Engine`: interpolation between ticks and the late-latched cursor.

**Gap 2: WebGPU path has zero runtime validation.**
- Zero WASM-targeted golden tests.
- No browser CI. No headless browser harness.
- The WebGPU-specific WGSL rules in CLAUDE.md (uniform control flow, `@interpolate(flat)` on integer varyings, `vec3<bool>` paren wrapping) are enforced only by code review.
- We rely on the Vulkan backend's goldens to catch shader bugs. Vulkan's WGSL validator is strictly more permissive than WebGPU's; the two can disagree silently.

## Goals

1. `Renderer::new_with_window(...)` produces a compositor where `animated_view_tree` is driven by a 240Hz fixed-timestep Engine by default. No opt-in required.
2. A continuous signal — `naga` WebGPU validation + a browser-driven golden test — that catches WebGPU regressions before merge.

## Non-goals

- Not changing the low-level `Compositor` API. That stays opt-in; game-engine consumers who own their own tick loop keep full control.
- Not landing cross-browser test matrix. One browser (Chromium with WebGPU enabled) is the MVP. Firefox/Safari tracking comes later.
- Not adding a JS UI framework. The WASM harness is a test harness only.

---

## Part 1: Engine-Driven Frame Loop As Default

### Current code shape

```rust
// Today — what users do:
let renderer = Renderer::new_with_window(window.clone(), config).await?;
let tree = ViewTree::new(root)?;
let mut state = InteractionContext::new();
state.init_animations_from_tree(&tree, Transition::SMOOTH);

// In the frame handler:
let dt = last_frame.elapsed(); // caller's responsibility
last_frame = Instant::now();
state.update_animations(dt.as_secs_f32()); // stepped once per displayed frame
renderer.frame(clear, time)?
    .animated_view_tree(&tree, &state)
    .present()?;
```

The `high_refresh_demo` path builds an `Engine` manually and runs `while engine.consume_tick() { state.update_animations(...) }` — but `Renderer` itself neither owns one nor documents it as required.

### Proposed shape

```rust
// After this plan — what users do:
let mut renderer = Renderer::new_with_window(window.clone(), config).await?;
let mut tree = ViewTree::new(root)?;
renderer.attach_view_tree(&tree); // initializes InteractionContext + Engine internally

// In the frame handler:
renderer.frame(clear, time)?
    .animated_view_tree(&tree) // internally ticks engine, steps springs
    .present()?;
```

The Engine lives inside the Renderer. The interpolation alpha is computed inside `animated_view_tree`. Users who want to drive their own tick loop drop one level to `Compositor` as today.

### Step-by-step

1. **Add `Renderer::engine: Engine` and `Renderer::interaction: InteractionContext`.**
   - Default tick rate: 240Hz.
   - Expose `renderer.engine()` / `renderer.engine_mut()` for advanced use.
   - Expose `renderer.interaction_mut()` for setting hover/focus/pressed from event handlers.
   - Document the tick rate override: `RendererConfig::tick_rate_hz(u32)`.
   - Expose `renderer.tick_animations() -> bool` as the canonical self-borrowing helper. Both `engine` and `interaction` live on the same struct, so callers inside a `while renderer.engine_mut().consume_tick()` loop cannot call `engine.tick_animations(&mut renderer.interaction)` without a double-borrow. The helper resolves this for every advanced consumer (lumina-ui is the motivating case — see Part 1c).

2. **Add `Renderer::attach_view_tree(&ViewTree)`.**
   - Calls `state.init_animations_from_tree(tree, config.default_transition)`.
   - Calls `engine.reset()` to start clean.
   - Stores the tree's root key hash so subsequent calls can detect re-attach.

3. **Rewrite `FrameBuilder::animated_view_tree(tree)` (currently takes `&state` explicitly).**
   - New single-argument form: ticks engine, steps animations, generates quads, batches.
   - Loop: `engine.update_timing(); while engine.consume_tick() { engine.tick_animations(&mut self.interaction); }`
   - Pass `engine.interpolation_alpha()` down into any path that uses it (cursor late-latching, future post-tick interpolation of view positions — currently unused in this code path but the wiring should exist).
   - Keep the old two-argument form as `animated_view_tree_with_state(tree, state)` for consumers that own their own state.

4. **Idle gating.**
   - `ActivityState` already exists (`src/engine/activity.rs`). Wire it: if `!self.interaction.is_animating() && self.damage.is_empty()`, skip `request_redraw`.
   - On `WindowEvent::CursorMoved` / `KeyboardInput` / anything that calls `interaction_mut()`, set `ActivityState::mark_active()`.
   - Net effect: static scenes cost zero GPU after the last animation settles, not 240 redraws/sec.

5. **Winit platform helper.**
   - Add `lumina::platform::winit::drive_renderer(event_loop, window, renderer, handler)` as a convenience entry point for apps that don't need custom event handling.
   - Internally: `event_loop.set_control_flow(ControlFlow::Poll)` when animating, `Wait` when idle.
   - Drives `renderer.engine().update_cursor_physical(...)` on cursor events.

6. **Deprecate the doc example that shows manual `state.update_animations(dt)`.**
   - `platform/mod.rs:17` currently shows the post-attach form. Update it to use the new one-arg `animated_view_tree(&tree)`.
   - Migrate `examples/state/*` and `examples/layout/*` to the new pattern.
   - `high_refresh_demo` stays as-is — it's the advanced-use tutorial.

### Tests

1. **Unit — `renderer_attaches_engine`**: build a renderer, attach a tree with a hover animation, assert `renderer.engine().tick_rate_hz() == 240` and `renderer.interaction().get_animation(key).is_some()`.

2. **Unit — `frame_drives_engine_ticks`**: mock `Instant::now` (via `web_time` indirection or a `Clock` trait — prefer the latter; add `Engine::new_with_clock`). Advance 16.67ms, call `renderer.frame(...).animated_view_tree(&tree)`, assert exactly 4 ticks were consumed.

3. **Unit — `idle_skips_redraw`**: after animations settle, `renderer.frame_requested()` returns `false` until `interaction_mut()` is touched.

4. **Proptest — `animation_final_state_framerate_invariant`**: for dt ∈ {1/20, 1/30, 1/60, 1/120, 1/240, 1/500} and a fixed animation trajectory (hover → unhover → hover), assert the quad output after 1 second is within 0.1px of the 240Hz reference across all framerates. This is the test that makes "240Hz" a promise, not a marketing claim.

5. **Golden — `examples/state/interactive_card`**: existing goldens should not change. This is the regression guard.

### Risks

- **Spring init order**: `init_animations_from_tree` walks the tree. If the user mutates the tree between `attach_view_tree` and the first `animated_view_tree`, new views have no animation state and snap. Fix: re-walk on every `animated_view_tree` call, gated by tree generation counter (cheap — it's a `u64` comparison).
- **Double-init**: if the user calls both `attach_view_tree` and passes external state, last-writer wins silently. Fix: `attach_view_tree` is a one-shot; calling it twice panics in debug, logs in release.
- **Dt snapshot at frame start vs. tick**: `engine.update_timing()` reads `Instant::now()`. If there's long work between `frame()` and `animated_view_tree()`, the tick count spikes. `Engine::MAX_FRAME_TIME` (100 ms) bounds a frame's simulated time (already implemented — verify it's not bypassed).

### Completion criteria

- `renderer.frame(...).animated_view_tree(&tree)` works without any manual state management and ticks at 240Hz.
- All non-advanced examples use the new pattern.
- `animation_final_state_framerate_invariant` proptest passes.
- Idle scenes confirmed to stop requesting redraws (manual verification via GPU profiler on `examples/basics/hello_world`).

---

## Part 1c: Downstream consumer migration (lumina-ui)

lumina-ui is the primary real-world consumer and the one that motivated this plan. Its app runner (`<workspace>/lumina-ui/src/app.rs`) already constructs `Engine::new(240)` and drives its own tick loop — so it is both a validation case for the new API and the piece that most needs updating once Renderer owns the engine.

### Why lumina-ui keeps its own tick loop

The single-arg `animated_view_tree(&tree)` form covers the common case (spring animations only). lumina-ui's loop interleaves work per tick that cannot move into the Renderer:

- `tree.update_overlay_animations(dt)` — overlay fade/scale progress
- `for f in &mut self.tick_fns { f(dt) }` — user-registered per-tick callbacks (e.g., custom physics)
- `animations_active |=` accumulation — feeds the runner's own `ActivityState` which also tracks intervals, IME blink, profiler visibility

lumina-ui therefore stays on the `animated_*_view_tree_with_state` (or `_clipped_` variant) escape hatch. What changes is *who owns the engine and alpha* — not the loop structure.

### Concrete migration

| Site | Before | After |
|------|--------|-------|
| `app.rs:854` (ctor) | `engine: Engine::new(240),` | field removed — `renderer.engine_mut()` is the source |
| Renderer init | (manual `init_animations_from_tree` call) | single `renderer.attach_view_tree(&tree)` |
| `app.rs:1542` (idle reset) | `self.engine.reset_after_idle();` | `renderer.engine_mut().reset_after_idle();` |
| `app.rs:1552–1566` (tick loop) | `self.engine.update_timing(); while self.engine.consume_tick() { self.engine.tick_animations(renderer.interaction_state_mut()); … }` | `renderer.engine_mut().update_timing(); while renderer.engine_mut().consume_tick() { animations_active \|= renderer.tick_animations(); animations_active \|= tree.update_overlay_animations(dt); for f in &mut self.tick_fns { f(dt); } }` |
| `app.rs:1703–1707` (present) | `let alpha = self.engine.interpolation_alpha(); frame.animated_clipped_view_tree(tree, alpha).present()` | `frame.animated_clipped_view_tree(tree).present()` — alpha pulled from the owning engine internally |

### What does **not** change in lumina-ui

- The tick loop itself — overlay animations, `tick_fns`, `fire_due_intervals`, `after_tick_fns` have no home inside Renderer.
- `ActivityState` ownership — lumina-ui's `activity` is a superset (tracks intervals, IME, profiler visibility). The one added to Renderer in Part 1 step 4 is a disjoint, GPU-idle concern.
- `frame_fns`, `after_layout_fns`, scroll viewport tracking, IME blink, inspector/profiler/devtools integration — untouched.
- The winit `drive_renderer` helper from step 5 is irrelevant to lumina-ui; it has its own `ApplicationHandler` with shortcuts, file drop, focus, IME, and feature-gated tooling. The helper is for bare-Renderer consumers.

### Net effect

- lumina-ui's runner drops one field and swaps ~5 `self.engine.*` calls to `renderer.engine_mut().*` or `renderer.tick_animations()`.
- The interpolation alpha stops being caller-threaded — one fewer parameter on every `animated_*_view_tree` call site across the ecosystem.
- Tick rate becomes configurable via `RendererConfig` instead of hardcoded to `240` in each consumer.

The largest wins are for *other* Renderer consumers (examples, future framework authors, game engine adapters) who currently have no tick loop at all and silently lose the 240Hz tick.

### Tests

- Golden parity: run lumina-ui's full golden suite (`<workspace>/lumina-ui/tests/golden/`) pre- and post-migration. Output must be bit-identical — this is a refactor, not a behavior change.
- Manual: verify a known high-refresh interaction (drag, scroll flick, hover fade) still animates at 240Hz via GPU profiler.

### Risks

- **Cross-repo coordination.** lumina-ui depends on `lumina` via `path = "../lumina"`. The Part 1 Renderer changes must land in lumina first; lumina-ui migration is a follow-up PR against a pinned commit.
- **Hidden consumers.** Other sibling projects (`lumina-builder`, `lumina-devtools`) may also instantiate `Engine` directly. Audit with `grep -r "Engine::new" <workspace>/lumina-*` before declaring Part 1c done.

### Completion criteria

- lumina-ui's `app.rs` no longer constructs `Engine` directly.
- All `self.engine.*` call sites in `app.rs` route through `renderer`.
- `animated_clipped_view_tree` call site no longer threads `alpha`.
- lumina-ui golden suite passes unchanged.
- Sibling-project audit complete; any other direct `Engine::new` call sites either migrated or documented as advanced-use.

---

## Part 2: WASM Validation

Two-layer approach. Layer A is cheap and catches most shader issues at compile time; Layer B catches everything else.

### Layer A: Naga WebGPU validation in CI (cheap, deterministic)

1. **Add `tests/shader_validation.rs`**.
   - Enumerate every `.wgsl` file under `src/backend/shaders/`.
   - Parse with `naga::front::wgsl::parse_str`.
   - Validate twice: once with `Capabilities::all()` (proxies Vulkan), once with WebGPU-matching caps (`Capabilities::empty() | SUBGROUP_BARRIER` removed, etc.).
   - Fail if either errors.

2. **Add a custom lint pass.**
   - `textureSample` inside non-uniform control flow → reject. Use `naga`'s analyzer output (`ModuleInfo::get_entry_point(i).expression_uniformity`).
   - Integer varyings without `@interpolate(flat)` → reject via AST walk.
   - This catches the exact footguns listed in CLAUDE.md § WGSL Shader Rules.

3. **CI gate.** `cargo test --test shader_validation` runs on every PR, no GPU required.

### Layer B: Browser-driven golden tests (real, end-to-end)

The infrastructure that does not currently exist. Build minimal, usable version.

1. **New crate: `crates/lumina-web-test/`.**
   - Workspace member, `crate-type = ["cdylib"]`, wasm32 only.
   - Depends on `lumina` with `webgpu` feature, `wasm-bindgen`, `wasm-bindgen-test`, `js-sys`, `web-sys` (HtmlCanvasElement, ImageData).
   - Exports test scenes as `#[wasm_bindgen]` entry points. Each scene:
     1. Creates a `HtmlCanvasElement` (offscreen, fixed 512×512).
     2. Runs `Renderer::new_with_canvas(canvas).await`.
     3. Renders a known `ViewTree`.
     4. Uses `texture.copy_to_buffer` + `buffer.map_async` to read back pixels.
     5. Returns the pixel array to JS.

2. **Harness: `tests/web_golden/run.mjs`.**
   - Node.js script (not a test file — a runner).
   - Uses `playwright` with Chromium + `--enable-unsafe-webgpu --enable-features=Vulkan`.
   - Loads a static page, invokes each scene, reads back pixels.
   - Diffs against `tests/web_golden/baselines/*.png` using the same pixel-diff as `testing/` uses for native goldens (reuse the code, don't fork).
   - `UPDATE_WEB_GOLDEN=1` regenerates baselines.

3. **Initial scene set (10 scenes, not 100).**
   - `rounded_rect` — tests SDF pipeline on WebGPU.
   - `gradient_fill` — tests material storage buffer path.
   - `backdrop_blur` — tests the multi-pass compositor.
   - `text_simple` — tests the bundled-font WASM path.
   - `text_rtl` — tests cosmic-text on WASM.
   - `shadow` — tests the SDF shadow path.
   - `clipped_overlay` — tests scissor + render pass interaction.
   - `arc_progress` — tests the Arc shape (SDF enum branch).
   - `polygon_star` — tests the polygon storage buffer path.
   - `texture_image` — tests the atlas + texture bind group path.

   These 10 cover every bind group, every shape enum, and both text render paths. Adding more is cheap once infrastructure exists.

4. **GitHub Actions job: `web-goldens`.**
   ```yaml
   - uses: actions/setup-node@v4
   - run: npm i -g playwright && npx playwright install chromium
   - run: wasm-pack build crates/lumina-web-test --target web --release
   - run: node tests/web_golden/run.mjs
   ```
   - Cache `~/.cache/ms-playwright` and `target/wasm32-unknown-unknown/release`.
   - First run will be ~3min; cached runs ~45s.

5. **Documentation: `docs/web_goldens.md`.**
   - How to run locally (Chrome with `chrome://flags/#enable-unsafe-webgpu`).
   - How to add a new scene.
   - How to update baselines when a legitimate rendering change lands.

### Tests

Layer A tests are the implementation itself. Layer B tests are the scenes.

Add one meta-test: `tests/web_golden_baselines_exist.rs` — fails if any scene's baseline PNG is missing, so new scenes can't merge without an explicit baseline commit.

### Risks

- **WebGPU in CI flakiness.** Chromium's software WebGPU (SwiftShader/Dawn) is deterministic per-version but can shift on Chrome upgrades. Pin Playwright's Chromium version in `package.json`. Budget one baseline-update PR per Chrome major.
- **Pixel diffs between SwiftShader (CI) and real GPU (dev).** Expected. Keep tolerance at the same threshold as native goldens (`testing/` already tunes this — reuse it).
- **Text rendering on WASM bundled fonts differs from native system fonts.** Use bundled Inter in all text scenes; don't let system font fallback into the baselines.

### Completion criteria

- `cargo test --test shader_validation` runs locally in <1s, blocks PRs on regressions.
- The 10 baseline scenes render identically to their PNGs in CI.
- One deliberate WebGPU-incompatible change (e.g., `textureSample` in non-uniform flow) in a throwaway branch is caught by Layer A before reaching CI.
- One deliberate visual regression (e.g., shadow color shift) is caught by Layer B in CI.
- Both caught-regression runs are documented in `docs/web_goldens.md` as evidence.

---

## Sequencing

Parts 1 and 2 are independent. Suggested order:

1. Part 1 step 1–3 (Renderer owns Engine, single-arg `animated_view_tree`, `tick_animations()` helper). ~2 days.
2. Part 2 Layer A (naga validation). ~1 day. Low risk, high ROI, prevents regressions during Part 1.
3. Part 1 step 4–6 (idle gating, winit helper, example migration). ~2 days.
4. Part 1c (lumina-ui app runner migration + sibling-project audit). ~1 day. Must follow Part 1 steps 1–3; blocks on `tick_animations()` helper landing.
5. Part 2 Layer B (browser harness + 10 scenes + CI). ~3 days.
6. Cross-cutting: the framerate-invariance proptest. ~1 day.

Total: ~10 focused days.

## Open questions for project lead

1. **Tick rate configurability.** 240Hz default. Should `RendererConfig` expose it, or is it hardcoded? Recommendation: expose, default 240, a spring lands in the same place at any tick rate, so changing it costs springs nothing.
2. **`attach_view_tree` or implicit on first `animated_view_tree`?** Implicit is more ergonomic; explicit is more predictable. Recommendation: explicit, with a clear panic-in-debug message if missed.
3. **Web test crate location.** `crates/lumina-web-test` vs. `tests/web/`. Recommendation: `crates/` — it's a cdylib that can't live under `tests/` cleanly with the main crate's build config.
4. **Per-tick extension hook.** lumina-ui interleaves overlay animations and user `tick_fns(dt)` inside the engine tick loop. Options: (a) keep the escape hatch (`_with_state` variant + `renderer.engine_mut()`) — lumina-ui owns the loop, matches today; (b) add `Renderer::on_tick(|dt, interaction| …)` closures so the default single-arg `animated_view_tree` can accommodate per-tick callbacks. Recommendation: (a) for this plan — (b) couples Renderer to callback plumbing it doesn't otherwise need. Revisit if a second major consumer hits the same wall.
