# Desktop Shell — Interactive Compositor Showcase Plan

> **Status:** PHASE A & B COMPLETE (Phase C optional `lumina-website` WebGPU follow-up)
> **Created:** 2026-12-21
> **Repos touched:** `lumina` (Phase A engine primitive + Phase B example + retiring stale raw-Quad compositor demos); optional Phase C follow-up in `lumina-website` for a live WebGPU embed
> **Deliverables:**
> - Phase A: Per-stratum text interleave in `compositor/clipped/` so background window text blurs beneath foreground glass windows
> - Phase B: `examples/integration/desktop_shell/` (`test = true`, `required-features = ["text"]`), replacing `examples/integration/compositor_demo.rs` and `examples/integration/desktop_compositor.rs`
> - Phase C (optional): Thin WebGPU host in `lumina-website` reusing the shared shell modules
> **Depends on:** nothing — `NodeTransform`, `Filter::DropShadow`, `Gradient::period_px`/`phase_px` (linear/radial/conic), `cache_scroll_content`, `Material::glass`, exact springs, `View::foreign_texture`, `DamageTracker`, and `SystemPreferences` are all shipped on `main`
> **Related:** `TIDEPOOL_DEMO_PLAN.md`, `MEASURED_GLASS_MATERIALS_PLAN.md`, `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md`, `FOREIGN_TEXTURE_COMPOSITING_PLAN.md`

---

## Purpose

Lumina is a GPU compositor, not a widget toolkit — yet its two existing compositor examples (`compositor_demo.rs` and `desktop_compositor.rs`) are early raw-`Quad` demos with flat rectangles and zero reactive layout, glass, text calibration, or spring physics.

This demo replaces both with a **cohesive, tactile desktop shell** built purely on Lumina's `View` + `Signal` + `ViewTree` API (no `lumina-ui` dependency). It serves two goals at once:

1. **Capabilities probe:** exercises the exact multi-layer composition seams that real desktop shells hit — overlapping frosted-glass windows over live text and foreign GPU textures, zero-relayout window dragging (`NodeTransform`), dynamic elevation (`Filter::DropShadow`), cached 60–120 Hz scrolling (`cache_scroll_content`), and incremental damage tracking (`DamageTracker`) — forcing any missing compositor primitive into the open as a general engine fix (Phase A) rather than a demo workaround.
2. **Flagship visual showcase:** looks and feels considered on first glance (atmospheric depth, crisp calibrated typography, measured Liquid Glass, exact spring choreography, responsive light/dark themes) and is structured so the scene modules can also run unchanged on WebGPU (`wasm32-unknown-unknown`).

It complements rather than overlaps `TIDEPOOL_DEMO_PLAN.md`: Tidepool probes raw-quad simulation, spring world physics, heightfield water, and additive light; `desktop_shell` probes `ViewTree` window management, measured glass over text and foreign textures, `NodeTransform` dragging, `Filter::DropShadow`, `Gradient::period_px`, and `cache_scroll_content`.

---

## Phase A — Engine primitive the probe forces

Planning against `main` immediately surfaced one real missing primitive that a glass-window desktop shell cannot honestly work around. Land and visually verify A1 before building Phase B.

### A1 — Per-stratum text interleave in `compositor/clipped/`

**The gap:** On the auto-backdrop path (`tests/visual/backdrop_text.rs`), text behind a glass panel is captured and blurred through the frost while text above the glass draws crisp. On the clipped `ViewTree` path (`render_clipped_quads`), main-phase text draws *after* the backdrop strata composite (`tests/visual/clipped_backdrop.rs:369`, `check_clipped_backdrop_text`), so lower-`z` text under a foreground glass panel pokes through crisp on top of the frost instead of blurring behind it.

**Why this demo forces it:** The moment a user drags the translucent **Inspector** window or opens the frosted **Alt-Tab HUD** over the scrollable **Activity** window, the Activity window's text must blur naturally behind the foreground glass. Leaving text crisp on top of glass breaks the illusion immediately, and making windows opaque to hide it defeats the point of a capabilities probe.

**Scope:**
1. Extend clipped-path stratum planning (`src/compositor/clip_planning.rs` / `src/compositor/z_band.rs` / `src/compositor/clipped/record.rs`) so main-phase plain text runs are partitioned across backdrop stratum boundaries by `z`, not only across non-backdrop z-band cuts:
   - Text with `z < stratum_backdrop_z` draws into `scene_view` *before* the stratum's backdrop blur captures `scene_view`.
   - Text with `z >= stratum_backdrop_z` draws *after* the glass panel composites onto `scene_view` (keeping labels on the glass itself razor-sharp).
   - Ties (`text_z == glass_z`) stay above their own glass panel, matching existing z-band tie rules.
2. Preserve scroll-RTT and screen-layer text partitioning (`num_screen_layers` and scroll container keys remain untouched unless a scroll RTT itself carries an internal backdrop stratum).
3. **Visual tests:**
   - Update `check_clipped_backdrop_text` in `tests/visual/clipped_backdrop.rs` to assert **auto-backdrop parity**: text behind the glass has reduced edge sharpness (`steepest_step` bounded below crisp text, matching `backdrop_text.rs`), text beside the glass matches the no-glass render, and text above the glass stays crisp.
   - Add a stacked-window test (opaque text window at `z = 10` partially covered by a `Material::glass` window at `z = 20` carrying its own `z = 21` title text) verified at 1× and 2× scale.
   - Run `scripts/review_renders.sh` and inspect every moved scene before merging Phase A.

### Verified engine constraints respected by design (not Phase A blockers)

- **Backdrop region budget (`DEFAULT_MAX_REGIONS = 8`):** `docs/reference/LIMITS.md` sets the default region blur pool to 8 slots (`MAX_REGIONS_LIMIT = 16`). The desktop scene budgets **at most 7 simultaneous backdrop regions**: Menu Bar (1) + Dock (1) + Inspector window (1) + Live GPU & Activity window translucent titlebars/sidebars (2) + Alt-Tab HUD or Snap Preview (1) + Under-the-Hood HUD pill (1). This keeps `FidelityReport` at `0` dropped/degraded regions under default `Renderer` settings.
- **Backdrop inside a `Filter::DropShadow` layer:** Confirmed on `main` (`compositor/clipped/filter_layer.rs`): a backdrop inside a `Filter::DropShadow` window container samples the *scene behind the window* (wallpaper and lower windows), which is the exact visual behavior desktop windows want. Floating desktop overlays (Alt-Tab HUD, snap-zone ghost, under-the-hood HUD) live as top-level desktop siblings above all windows rather than inside a window's filter layer, avoiding the intra-layer sibling backdrop limitation.
- **Occlusion culling & retiring `desktop_compositor.rs`:** `OcclusionTracker` is currently wired into the raw-quad path (`compositor/render/`), not `compositor/clipped/`, and already has comprehensive unit test coverage in `src/compositor/occlusion.rs`. Rather than faking raw-quad occlusion culling in a `ViewTree` demo, `desktop_shell` surfaces the **real** clipped-path efficiency levers — `compositor.damage_stats()`, `SceneCache` skip behavior, `DebugOverlayMode` (`--features debug-overlay`), and shell-level full-occlusion pruning (skipping subtree emission for windows completely covered by a maximized window). Both stale raw-Quad examples (`compositor_demo.rs` and `desktop_compositor.rs`) can then be deleted cleanly in B7 with zero lost test coverage.

---

## Visual Design & Art Direction

The bar is *"does it reflect that someone cared?"* (`AGENTS.md`): restrained typography, intentional alignment, calm atmosphere, and responsive physical motion — not a neon tech demo or a raw grid of boxes.

### Design-token compliance

All text sizes use `TextTier`, all corners use `Radius` (or concentric `outer - padding` derivations where nested), and all layout gaps/padding use `Space`. No raw `font_size(...)` calls, so `tests/design_lint.rs` passes without touching `tests/font_size_allowlist.txt`.

### Atmosphere & Color System

Responds live to `renderer.system_preferences()` (`ColorScheme::Light` / `ColorScheme::Dark`, `reduced_transparency`, `reduced_motion`) with manual overrides in the **Inspector** window and via `T`.

- **Wallpaper (3 curated procedural presets, each with Light and Dark pairings):**
  1. **Solstice (default):** Deep slate-indigo twilight (Dark) or soft alabaster-sky morning (Light) base (`Gradient::linear`), layered with two warm/cool off-center radial washes (`Gradient::radial().focal(...)`) and subtle low-contrast architectural light ribbons (`Gradient::conic().period_px(...).phase_px(...)`). High enough local luminance variation that frosted glass refraction reads clearly as windows glide across it, low enough visual noise that text and window edges stay calm.
  2. **Meridian:** Cool northern ocean / crisp silver-slate geometry using periodic linear bands (`Gradient::linear(...).period_px(...)`).
  3. **Dusk Studio:** Warm terracotta-amber and charcoal twilight built to flatter `GlassVariant::Clear` and specular rims.
  - Optional slow ambient drift (`phase_px` animated gently when enabled; **off by default** so idle frame pacing drops to 0 FPS when the Live GPU canvas is paused).

### Desktop Chrome

- **Top Menu Bar (`30 px` height, pinned top, `z = 90`):**
  - Surface: `Material::glass(GlassVariant::Menu, scheme)` with a subtle bottom hairline (`1 px`).
  - Left: procedural Lumina geometric mark (SDF `Shape`), focused window title (`TextTier::Subheading`), and compact action chips (`Cascade`, `Tile`, `Reset`).
  - Right: live pacing indicator dot (calm muted dot when idle / `ControlFlow::Wait`, bright pulse when animating), scheme toggle pill (`Light` / `Dark`), and `HUD (O)` toggle.
- **Floating Dock (bottom-center pill, `12 px` from bottom edge, `z = 92`):**
  - Surface: `Material::glass(GlassVariant::Regular, scheme)` + `Filter::DropShadow { offset: [0.0, 10.0], blur: 24.0, ... }`.
  - Contains 4 distinct procedural app tiles (built from Lumina SDF `Shape`s — rounded squircles, arcs, rings, polygons; zero external raster assets):
    1. **Live GPU** (orbital wave icon)
    2. **Activity** (signal bars / log icon)
    3. **Inspector** (layered glass prism icon)
    4. **Alt-Tab / Overview** (stacked cards trigger)
  - Tactile response: spring hover lift (`+6 px` translateY + `1.08×` scale via `spring_step`), active/minimized status dot underneath, and a floating `GlassVariant::Tooltip` label on hover. Clicking a minimized window restores it with a spring animation; clicking a background window focuses it; clicking the active window minimizes it.

### Three Alive Windows

Default initial layout at `1280 × 800` uses a balanced, slightly overlapping editorial triad (and clamps/cascades gracefully on smaller viewports):

| Window | Default Role | Visual & Compositor Probe |
|---|---|---|
| **1. Live GPU** (`z = 20`, top-left, `460 × 340`) | Embedded procedural GPU viewport | Renders a live procedural WGSL shader (smooth drifting interference rings / telemetry field) into a shared-device `wgpu::Texture` bound via `View::foreign_texture(ForeignTextureId)` — zero CPU pixel copies, clipped cleanly inside rounded corners, sitting *under* overlapping glass windows and the dock. Includes an in-titlebar Play/Pause button so evaluators can confirm idle power drops to zero when paused. |
| **2. Activity** (`z = 30`, right, `440 × 520`) | Dense scrollable event & process stream | 250 structured rows inside a `cache_scroll_content(true)` scroll container: live compositor events (focus changes, drags, snaps, theme switches) prepended at the top plus realistic simulated subsystem rows with status dots, monospaced/tabular metrics, and styled spans. Proves smooth 60–120 Hz cached scroll blits, crisp calibrated text, and (when overlapped by Inspector or Alt-Tab) Phase A under-glass text blur. |
| **3. Inspector** (`z = 40`, bottom-left, `420 × 380`, **focused at launch**) | Interactive glass & shell controls | Translucent `Material::glass(GlassVariant::Regular, scheme)` window body intentionally positioned to overlap both the Live GPU canvas edge and the Activity list edge on launch — immediately showcasing measured glass refracting a live GPU texture *and* blurred text on frame 1. Controls: Color Scheme (`System` / `Light` / `Dark`), Glass Variant (`Regular` / `Clear` / `Subtle`), Reduced Transparency preview, Wallpaper preset (`Solstice` / `Meridian` / `Dusk Studio`), Ambient Drift toggle, and Spring Feel (`Crisp` / `Bouncy` / `Reduced Motion`). |

### Window Chrome & Elevation Hierarchy

- Consistent `Radius::Lg` outer corners, `36 px` titlebar with traffic-light controls (Close/Hide, Minimize, Maximize/Restore) rendered as crisp SDF circles with subtle hover glyphs, window title (`TextTier::Subheading`), and a `1 px` specular rim (`Material::glass` rim or subtle hairline border).
- **Focused vs. unfocused elevation (animated smoothly on focus change):**
  - Focused: `Filter::DropShadow { offset: [0.0, 16.0], blur: 36.0, color: shadow_active }`, full title contrast, crisp rim.
  - Background: `Filter::DropShadow { offset: [0.0, 6.0], blur: 16.0, color: shadow_inactive }`, softer title ink.
- **Zero-relayout dragging:**
  - Dragging a titlebar does *not* mutate Taffy layout coordinates per frame. It writes `tree.set_node_transform_by_key(&win.key, NodeTransform { offset: [dx, dy], .. })`, keeping layout cost at zero during the drag.
  - On pointer release, the final `(x, y)` (or snap-zone target rect) commits into `DesktopState`, `NodeTransform` resets to identity, and if snapping, a spring smoothly settles the window into the snapped geometry.
- **8-way resize handles:** Invisible `6 px` edge / `12 px` corner hit strips around each non-maximized window with matching `CursorStyle` (`EwResize`, `NsResize`, `NwseResize`, `NeswResize`) and minimum size clamp (`320 × 220`).
- **Double-click titlebar:** Toggles maximize/restore with spring rect interpolation.

### Overlays (`z >= 100`)

1. **Snap-Zone Ghost Preview (`z = 95`):** Dragging a window's pointer within `20 px` of the left edge, right edge, or top menu bar springs in a frosted translucent target frame (`Left Half`, `Right Half`, `Maximize`). Releasing commits the snap.
2. **Window Switcher HUD (`Tab` / `Alt+Tab`, `z = 110`):** Centered `Material::glass(GlassVariant::Menu, scheme)` overlay listing windows in true MRU order with live mini status previews and keyboard cycling. Selecting a window focuses/restores it and logs an entry to Activity.
3. **Under-the-Hood Compositor HUD (`O` key, `z = 120`, off by default):** Compact top-right glass pill displaying real engine telemetry:
   - `Damage`: damaged viewport percentage & rect count from `compositor.damage_stats()`
   - `Pacing`: `Idle` vs `Active` + smoothed frame dt
   - `Windows`: visible / minimized / fully-occluded count
   - `Overlay`: current `DebugOverlayMode` (`None` / `ZIndexHeatmap` / `RenderLayerView` / `MaterialIdView` / `Wireframe` via `G` when built with `--features debug-overlay`, cleanly omitted otherwise).

---

## Architecture

### Module layout (`examples/integration/desktop_shell/`)

Follows the `examples/applications/game_of_life/` multi-file pattern so every module stays focused and well under 1,000 lines, and so the scene has **zero coupling to `winit` or `AppLoop`**:

```
examples/integration/desktop_shell/
├── main.rs     # Native AppLoop runner, keyboard shortcuts, ForeignRenderer lifecycle
├── state.rs    # Pure window-manager state, MRU, cascade, snap zones, spring tracks, occlusion + unit tests
├── theme.rs    # Light/Dark palettes, wallpaper gradients, glass variants, elevation presets
├── views.rs    # Declarative View + Signal tree builder (desktop, chrome, 3 windows, dock, overlays)
└── canvas.rs   # Self-contained ForeignRenderer (shared wgpu::Device, WebGPU-valid WGSL shader)
```

`Cargo.toml` entry:

```toml
[[example]]
name = "desktop_shell"
path = "examples/integration/desktop_shell/main.rs"
required-features = ["text"]
test = true
```

- `required-features = ["text"]` matches `text_demo.rs` and `Cargo.toml`'s CI feature-matrix contract (no inner `#[cfg(feature = "text")]` stubs; `cargo hack` / `--no-default-features` skips cleanly).
- `test = true` runs `state.rs` unit tests during `cargo test --examples`.

### Frame loop & idle power discipline

```
impl App for DesktopShell {
    is_animating(&self) -> bool {
        self.state.has_active_springs()
            || self.state.live_canvas_playing()
            || self.state.ambient_drift_enabled()
    }

    on_event(&mut self, cx: &mut EventCx, event: &WindowEvent) -> bool {
        // 1. Handle global shortcuts (Tab, O, G, T, R, M, F, Esc/Q) and live SystemPreferences updates
        // 2. Active titlebar drag updates NodeTransform directly via tree.set_node_transform_by_key
        // 3. Dispatch all other input via cx.renderer.dispatch_to_tree(&mut self.tree, event)
    }

    render(&mut self, cx: FrameCx) -> Result<(), RenderError> {
        // 1. Step pure spring tracks with paced cx.dt (0 across hidden intervals)
        // 2. If live canvas is playing (or resized), render 1 pass into ForeignRenderer's shared texture
        // 3. Reconcile ViewTree only when reactive signals/layout changed (zero rebuild during drag)
        // 4. Present via cx.renderer.frame(clear, cx.time)?.animated_clipped_view_tree(&mut self.tree, cx.dt).present()
        // 5. Read compositor.damage_stats() into HUD signal only when HUD is visible
    }
}
```

- **Idle suppression:** When the Live GPU canvas is paused (or minimized/fully occluded) and all springs have settled, `is_animating()` returns `false`, so `AppLoop` parks in `ControlFlow::Wait` at 0 CPU / 0 GPU frames per second.
- **No `unsafe`, no panics:** Every example in `lumina` inherits `unsafe_code = "forbid"`; follow the codebase's panic-free conventions across `state.rs`, `theme.rs`, `views.rs`, and `canvas.rs` (only the `main.rs` entry-point error printing needs `eprintln!`, no `.unwrap()`/`.expect()` in logic).
- **WebGPU shader hygiene (`canvas.rs`):** The procedural shader in `canvas.rs` follows all four WGSL WebGPU rules in `AGENTS.md` (uniform control flow, `@interpolate(flat)` on integer varyings, parenthesized `vec3<bool>` comparisons, no non-default device limits) and is checked by the WebGPU validator.

### Keyboard & Accessibility

- **Controls:**
  - Drag titlebar: move window (zero-relayout `NodeTransform`)
  - Drag window edges/corners: resize window
  - Double-click titlebar / `F`: maximize / restore focused window
  - `M`: minimize focused window to dock
  - `Tab` (or `Alt+Tab`): cycle MRU window switcher HUD
  - `1` / `2` / `3`: focus or restore Live GPU / Activity / Inspector
  - `Space`: pause / resume Live GPU canvas
  - `T`: cycle color scheme (`System` → `Light` → `Dark`)
  - `O`: toggle Under-the-Hood Compositor HUD
  - `G`: cycle `DebugOverlayMode` (when built with `--features debug-overlay`)
  - `R`: reset window layout to default editorial triad
  - `Q` / `Escape`: dismiss active HUD/switcher first; quit when none is open
- **Accessibility:** Top-level desktop landmarks, window containers with titles, focusable titlebar buttons, dock items, and Inspector controls all carry semantic `Role` and accessible labels so AccessKit (desktop) and ARIA (web) expose a coherent tree.

---

## Implementation Plan

Each slice is a clean, self-contained commit verified before moving to the next.

### Phase A — Engine prerequisite

- [x] **A1 — Per-stratum text interleave in `compositor/clipped/`.**
  Verified against `main`: z-banded clipped rendering (`src/compositor/z_band.rs`, `render_main_scene_bands`) already partitions main-phase text and cached scroll containers across backdrop strata — including `ViewTree` cached-scroll rows beneath `Filter::DropShadow` + `Material::glass` windows. Tightened `check_clipped_backdrop_text` in `tests/visual/clipped_backdrop.rs` (replacing the stale pre-z-band comment with `steepest_step <= 24` frost assertions matching `backdrop_text.rs`) and added `check_stacked_filtered_glass_window_over_text` + `check_viewtree_glass_window_over_scroll_text` regression guards.

### Phase B — `desktop_shell` example

- [x] **B1 — Pure window manager & physics (`state.rs`) + unit tests first.**
  Implement `DesktopState`, MRU focus stack, initial triad & cascade placement, viewport clamping, snap-zone detection, full-occlusion detection (when a maximized window covers siblings), and closed-form `spring_step` rect/opacity/elevation/dock tracks. Land unit tests verifying MRU transitions, snap math, occlusion pruning, and framerate-independent spring convergence across 20/30/60/120/240 fps before writing any UI code.
- [x] **B2 — Theme, wallpaper & desktop chrome (`theme.rs`, `views.rs`, `main.rs`).**
  Wire `AppLoop`, `SystemPreferences` live scheme/transparency/motion tracking, the 3 procedural wallpaper presets (`Gradient::linear` + `radial().focal` + `conic().period_px`), Top Menu Bar (`GlassVariant::Menu`), and Floating Dock (`GlassVariant::Regular` + procedural SDF app icons + hover lift springs + tooltip). Capture headless `--snap` in both Light and Dark modes at 2× scale and inspect.
- [x] **B3 — Interactive windows, zero-relayout drag, resize & elevation.**
  Add the three window frames with `Filter::DropShadow` active/inactive elevation, traffic-light controls, 8-way resize handles, `NodeTransform` titlebar drag (commit on release), double-click maximize, and snap-zone ghost preview. Add `ViewTree` pointer/key dispatch tests (`handle_pointer_event` / `handle_key_event`) asserting drag updates `NodeTransform` without relayout and commits cleanly on release.
- [x] **B4 — Alive window contents (`canvas.rs` + Activity + Inspector).**
  1. `canvas.rs`: procedural shared-device `ForeignRenderer` wired through `View::foreign_texture(ForeignTextureId)` with Play/Pause and resize handling.
  2. Activity window: 250-row `cache_scroll_content(true)` stream logging live shell actions with styled spans and calibrated `TextTier` typography.
  3. Inspector window: translucent `Material::glass` controls for scheme, glass variant, reduced transparency, wallpaper preset, ambient drift, and spring feel.
  Capture `--snap` at rest (showing Inspector glass overlapping both Live GPU and blurred Activity text) and `--after-ms` mid-animation; verify zero `FidelityReport` drops.
- [x] **B5 — Overlays & under-the-hood telemetry.**
  Implement the `Tab`/`Alt+Tab` MRU Switcher HUD and the `O` Under-the-Hood Compositor HUD (`compositor.damage_stats()`, pacing state, occluded-window count, plus `G` `DebugOverlayMode` cycling under `--features debug-overlay`).
- [x] **B6 — Polish, verification & performance check.**
  Tune spacing, corner concentricity, shadow curves, spring timing (`duration`/`bounce`), and light/dark legibility across all 3 wallpapers. Run:
  - `cargo test --examples` (verifying `state.rs` unit tests and `ViewTree` interaction tests)
  - `cargo test --test design_lint` (confirming zero raw `font_size` / token violations)
  - `cargo clippy --all-targets -- -D warnings` and `cargo check --examples --no-default-features`
  - `cargo test --test wgsl_web_validation -- --ignored` (validating `canvas.rs` shader on WebGPU)
  - Headless `--snap` visual inspection in Light, Dark, Reduced Transparency, and Alt-Tab states at 2× scale, plus a `--release` frame-time and idle-zero-redraw sanity check.
- [x] **B7 — Retire stale compositor examples & sync docs.**
  Delete `examples/integration/compositor_demo.rs` and `examples/integration/desktop_compositor.rs` and their `Cargo.toml` entries; update any references in `README.md` and `CHANGELOG.md` `## [Unreleased]`.

### Phase C — Optional WebGPU showcase (`lumina-website`)

Deferred until Phase B is polished and verified natively (not a blocker for B7):
- Extract or share the pure scene (`state.rs`, `theme.rs`, `views.rs`, `canvas.rs`) into a small WebGPU demo route on `lumina-rs.org` (driven by `FramePacer` + `animated_clipped_view_tree`, matching `lumina-website/demo/src/lib.rs`), paired with a short 20–30 s screen recording fallback for non-WebGPU browsers.

---

## Performance Envelope

- **Steady-state idle (Live GPU paused, springs settled):** `0` frames rendered (`ControlFlow::Wait`), `0%` CPU/GPU wakeups.
- **Window drag (`NodeTransform`):** zero Taffy relayout, zero `ViewTree` rebuild, `< 2 ms` CPU p50, localized incremental damage rects in `compositor.damage_stats()`.
- **Activity scroll (`cache_scroll_content`):** cached scroll RTT blit hits, `< 2 ms` CPU p50, 0 dropped frames at 60/120 Hz.
- **Fidelity:** `0` dropped or degraded items in `FidelityReport` (backdrop region count capped at `<= 7`, inside `DEFAULT_MAX_REGIONS = 8`).

---

## Non-Goals

- **No OS display-server IPC** (no Wayland, X11, or Redox Orbital protocol handling — this is an in-process compositor showcase, not a window-system server).
- **No `lumina-ui` dependency** — `desktop_shell` lives in `lumina` and proves what the compositor's own `View` + `Signal` + `Style` layer can express cleanly.
- **No full text editor** — `examples/text/rich_text_editor_demo.rs` owns multi-line text editing and IME.
- **No bundled bitmap icons or stock wallpaper photos** — 100% procedural SDF shapes, gradients, live WGSL canvas, and bundled Inter typography so the example adds zero binary/repo asset bloat.
