# Example Gallery Plan

> **Status:** PROPOSED
>
> **Problem:** Lumina ships 54 examples across 14 categories with no discovery surface. Running one means reading `Cargo.toml`, guessing a name, and typing `cargo run --release --example <name>`. New contributors and evaluators can't browse what's available, and the examples — the primary artifact a newcomer sees — are effectively hidden.
>
> **Solution:** A Lumina-native gallery at `examples/applications/gallery/` that presents every example as a browseable, launchable card with a real rendered thumbnail. The gallery is itself a Lumina showcase: if we can't build something tasteful with the compositor alone, the compositor isn't ready. Real thumbnails require a small renderer addition — a one-shot capture mode — which is part of this plan, not a follow-up.

---

## Problem Analysis

### What we have today

| Surface | State |
|---|---|
| Example discovery | `ls examples/*/` then read each `.rs` file |
| Metadata | None — no titles, descriptions, tags |
| Launch | `cargo run --release --example <name>` (54 names to memorize) |
| Visual index | None. `tests/golden/` covers engine features, not examples |
| Screenshot pipeline for examples | macOS-only `scripts/capture_example.sh` via `screencapture` |
| Curated entry point | None |

### Why the gallery is pure Lumina (no lumina-ui)

`lumina-ui` depends on `lumina`. A gallery that depends on `lumina-ui` would either force the dependency inversion or live in the wrong repo. More importantly: **a compositor that needs a widget toolkit to render a card grid isn't a compositor worth shipping.** The gallery is a deliberate stress test of Lumina's raw ergonomics.

The visual *language* is borrowed from `lumina-ui/docs/DESIGN_GUIDE.md` and `UX_PATTERNS.md` — tokens, rhythm, motion — but the implementation uses only `lumina::api` (View, Style, Signal, events, transitions).

---

## Goals

1. **Discoverability:** every example visible, searchable, categorized, with a real thumbnail.
2. **One-click launch:** click a card, example opens in its own window within ~2s on a warm `target/`.
3. **Cross-platform thumbnails:** Linux, macOS, Windows — the gallery looks identical everywhere.
4. **Honest dogfood:** the gallery looks and feels like something you'd want to build *with* Lumina.
5. **Craft on the invisible:** keyboard navigation, focus states, empty states, launch errors, and thumbnail-capture failures are all first-class.

### Non-goals

- In-process example hosting (would require refactoring all 54 examples to expose `fn run()`; shell-out is fine).
- Live example preview / video thumbnails.
- Editing or authoring examples from the gallery.
- Runtime theme switching. Gallery picks one tasteful dark palette.
- WASM build. Gallery shells out to `cargo run` — native-only.

---

## Design

### Layout

```
┌────────────────────────────────────────────────────────────────┐
│  ◇ Lumina Gallery              [  Search examples…     ⌘K  ]   │  ← Header (64px, backdrop-blurred)
├──────────────┬─────────────────────────────────────────────────┤
│ All      54  │  ┌──────────┐ ┌──────────┐ ┌──────────┐         │
│ Basics    2  │  │ thumbnail│ │ thumbnail│ │ thumbnail│         │
│ Shapes    3  │  ├──────────┤ ├──────────┤ ├──────────┤         │  ← Main scroll region
│ Effects  12  │  │  Title   │ │  Title   │ │  Title   │         │    Card grid, min-width 260px
│ Materials 6  │  │  one-line│ │  one-line│ │  one-line│         │
│ …            │  └──────────┘ └──────────┘ └──────────┘         │
├──────────────┴─────────────────────────────────────────────────┤
│  Launching effects_showcase…                     ● 2 running   │  ← Status bar (28px)
└────────────────────────────────────────────────────────────────┘
```

Regions: header (fixed), sidebar (fixed 220px, vertical scroll if long), main (flex-grow, scrollable card grid), status bar (fixed).

### Design tokens (inline `mod theme`)

Pulled from `lumina-ui/docs/DESIGN_GUIDE.md` so the gallery stays in visual sync with the toolkit. Flat `const`s — no abstraction:

```rust
pub mod theme {
    // Spacing (DESIGN_GUIDE.md:72-82)
    pub const SPACE_XS: f32 = 2.0;
    pub const SPACE_SM: f32 = 4.0;
    pub const SPACE_MD: f32 = 8.0;
    pub const SPACE_LG: f32 = 16.0;
    pub const SPACE_XL: f32 = 24.0;
    pub const SPACE_XXL: f32 = 32.0;

    // Type scale (DESIGN_GUIDE.md:55-70)
    pub const TEXT_SMALL: f32 = 12.0;
    pub const TEXT_BODY: f32 = 14.0;
    pub const TEXT_SUBHEADING: f32 = 20.0;
    pub const TEXT_HEADING: f32 = 28.0;
    pub const LINE_HEIGHT: f32 = 1.4;

    // Radii
    pub const RADIUS_SM: f32 = 4.0;
    pub const RADIUS_MD: f32 = 6.0;
    pub const RADIUS_LG: f32 = 8.0;   // cards
    pub const RADIUS_XL: f32 = 12.0;

    // Motion (DESIGN_GUIDE.md:129-135)
    pub const FAST: f32 = 0.10;       // hover / press
    pub const NORMAL: f32 = 0.20;     // panel transitions
    pub const SLOW: f32 = 0.30;

    // Colors — one tasteful dark palette, no runtime switching
    pub const BG: Color          = Color::rgb(0.07, 0.07, 0.08);
    pub const SURFACE: Color     = Color::rgb(0.11, 0.11, 0.13);
    pub const ELEVATED: Color    = Color::rgb(0.15, 0.15, 0.18);
    pub const TEXT: Color            = Color::rgb(0.96, 0.96, 0.98);
    pub const TEXT_SECONDARY: Color  = Color::rgba(0.96, 0.96, 0.98, 0.65);
    pub const TEXT_TERTIARY: Color   = Color::rgba(0.96, 0.96, 0.98, 0.40);
    pub const ACCENT: Color      = Color::rgb(0.45, 0.62, 1.00);
    pub const HOVER_TINT: Color  = Color::rgba(1.0, 1.0, 1.0, 0.04);
    pub const PRESS_TINT: Color  = Color::rgba(1.0, 1.0, 1.0, 0.08);
}
```

Rule: **every numeric dimension in the gallery resolves to one of these constants.** No `13.0`, no `19.0`, no drift.

### Card anatomy

```
┌──────────────────────────┐   ← 260×200 min, corner_radius LG, surface ELEVATED
│                          │     shadow: 0 4 12 rgba(0,0,0,0.25) at rest
│       thumbnail          │     shadow: 0 12 32 rgba(0,0,0,0.45) on hover
│      (4:3 aspect)        │     transform: translateY(-2px) on hover, FAST
│                          │     scale(0.98) on press
├──────────────────────────┤
│  Title                   │   ← TEXT_BODY, TEXT, weight 500, padding MD top
│  one-line description    │   ← TEXT_SMALL, TEXT_SECONDARY, LG horizontal padding
│                          │     LG bottom padding
└──────────────────────────┘
```

Focus ring: 3px stroke ACCENT, 1px offset, corners match card. Hover tint overlays `HOVER_TINT` — composes over the thumbnail, doesn't swap the background.

### Materials flex

Header and sidebar backgrounds use a **clipped backdrop blur** over the main scroll region. Scrolling cards visibly frost the chrome — Lumina's signature feature, and the gallery should be the first thing that shows it off. Blur radius 24, saturation 1.15, tint `SURFACE` at 0.75 alpha. On backends without backdrop blur, fall back to flat `SURFACE` (same token, graceful degradation).

---

## Thumbnail pipeline

This is the load-bearing piece and the primary deviation from a naive "just list the examples" design.

### Thumbnails are generated, not golden-harvested

`tests/golden/` holds engine-feature baselines (backdrop_blur, gradients, text_decoration) — internal render-path regression tests captured via `HeadlessContext`. **They are not example screenshots** and must not be treated as such. Every example thumbnail in the gallery is a real frame rendered from the actual example binary.

### Renderer-level one-shot capture mode (new, in `src/api/`)

Add a small hook to `Renderer` (and by extension `lumina_ui::app`) that reads two env vars at startup:

| Env var | Meaning |
|---|---|
| `LUMINA_CAPTURE_PATH` | Absolute path to write a PNG. Presence activates capture mode. |
| `LUMINA_CAPTURE_FRAME` | Frame index to capture after (default 60 ≈ 1s at 60Hz). |

When active:
1. The Renderer runs normally through frame `N`.
2. On frame `N`, after the main pass, it issues a texture readback from the swapchain's backing (reuse the machinery already in `HeadlessContext`).
3. Writes the decoded RGBA to the configured path as PNG.
4. Cleanly exits the event loop with code 0.

This is ~100 lines in `src/api/capture.rs`, glued into the existing renderer's frame loop by a single `if capture_mode { … }` branch. No new pipeline, no shader work — reuses the readback path that headless tests already exercise. The hook also has standalone utility beyond the gallery (docs screenshots, debugging, reproducible visual issue reports).

Cross-platform by construction — it's GPU readback, not OS-level window capture.

### Capture script (new, `scripts/generate_thumbnails.sh`)

Iterates the manifest (parsing `entries.rs` via a small `--list` flag on the gallery binary, or a generated `manifest.txt` alongside the source):

```bash
for name in $(cargo run --example gallery -- --list-names); do
    target="examples/applications/gallery/thumbnails/${name}.png"
    LUMINA_CAPTURE_PATH="$PWD/$target" \
    LUMINA_CAPTURE_FRAME=90 \
    cargo run --release --example "$name" &
    pid=$!
    # safety net: kill if the example doesn't self-exit within 30s
    ( sleep 30 && kill -9 $pid 2>/dev/null ) &
    wait $pid
done
```

Capture dimensions: fixed at 1280×800 per example (window created at that size for capture runs). Thumbnails commit at full resolution; the gallery downsamples at render time. Full-res thumbs also serve as docs assets and PR-preview material.

Thumbnails live at `examples/applications/gallery/thumbnails/{name}.png`, committed to git. Regenerated manually via the script after visual changes. A `cargo test thumbnails_exist` verifies every manifest entry has a thumbnail file present, so the script can't silently fall out of sync.

### Examples that can't auto-thumbnail

A manifest entry can declare `thumbnail: ThumbnailSource::Manual` for examples that:
- Require user input to show anything interesting (e.g. `rich_text_editor`).
- Depend on external state the capture run can't provide.
- Crash or hang in capture mode (tracked as a bug, not tolerated long-term).

Manual thumbnails are hand-captured (via `scripts/capture_example.sh` or any screenshot tool) and committed to the same directory. Procedural gradient tiles are the last-resort fallback — but every example starts on the path toward a real capture, and the count of manual/procedural ones is a tracked metric we drive to zero.

---

## Data model

### Manifest

Examples are curated, not auto-scraped. A manifest enables honest one-line descriptions and tuned ordering (flashy examples first per category).

`examples/applications/gallery/manifest.rs`:

```rust
pub struct GalleryEntry {
    pub name: &'static str,           // matches `cargo run --example <name>`
    pub title: &'static str,
    pub category: Category,
    pub description: &'static str,    // one line, ~80 chars
    pub thumbnail: ThumbnailSource,
    pub tags: &'static [&'static str],
}

pub enum ThumbnailSource {
    Auto,              // captured by scripts/generate_thumbnails.sh
    Manual,            // hand-captured, committed verbatim
    Procedural,        // gradient placeholder, temporary
}

pub enum Category { Basics, Shapes, Effects, Materials, Layout, Text,
                    State, Performance, Accessibility, Integration,
                    Platform, RichTextWeb, WebDemo, Applications }

pub const ENTRIES: &[GalleryEntry] = &[ /* 54 entries */ ];
```

Two tests guard the manifest:
1. `manifest_matches_cargo_examples` — every `[[example]]` in `Cargo.toml` (except `gallery` itself) appears in `ENTRIES`, and vice versa.
2. `thumbnails_exist` — every `Auto`/`Manual` entry has a PNG at the expected path.

Together they make "add an example but forget the gallery" a compile-time / CI failure.

### State

```rust
let query    = Signal::new(String::new());
let category = Signal::new(Category::All);
let focused  = Signal::new(0usize);
let running  = Signal::new(Vec::<RunningChild>::new());
let status   = Signal::new(StatusLine::Idle);
```

A `Computed<Vec<&GalleryEntry>>` derives the visible set from `(query, category)`, driving the grid.

---

## Launching examples

```rust
use std::process::{Command, Stdio};
let child = Command::new("cargo")
    .args(["run", "--release", "--example", entry.name])
    .current_dir(repo_root())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()?;
```

- `--release` — debug wgpu is painfully slow for demos.
- `repo_root()` walks up from `std::env::current_exe()` finding `Cargo.toml` with `name = "lumina"`. Don't trust CWD.
- `cargo run` handles the "not built yet" case. First launch of an example shows `Compiling…` in the status bar (poll stderr for cargo's progress line). Subsequent launches are near-instant.
- Gallery never kills children. Users close example windows themselves. A reaper thread updates `running` when children exit.

### Status-bar states

| State | Trigger | Display |
|---|---|---|
| Idle | Nothing in flight | `● N running` (blank if N=0) |
| Compiling | `Compiling <crate>` on stderr | `Compiling effects_showcase…` + spinner |
| Launching | Compile done, awaiting window | `Launching effects_showcase…` |
| Running | 2s elapsed or first stderr line past compile | Idle, N+=1 |
| Failed | Exit ≠ 0 within 3s | `effects_showcase failed — click to see stderr` |

Failed launches open a modal with captured stderr. An example that fails to build is a broken-looking gallery entry, and we owe the user a real error.

Re-launching a running example spawns another process. Count badge: `effects_showcase ×2`.

---

## Interaction

### Keyboard

| Key | Action |
|---|---|
| `/` or `⌘K` | Focus search |
| `Esc` | Clear search, then unfocus |
| `↑ ↓ ← →` | Move card focus through grid (visual row/column) |
| `Enter` | Launch focused card |
| `Tab` | Cycle: search → sidebar → grid → status |
| `⌘1..9` | Jump to Nth category |

Focus is always visible. Focused card gets the accent ring; focused sidebar item gets a left-edge accent bar.

### Pointer

- Hover: card elevates (shadow + 2px lift), FAST.
- Press: scale 0.98, FAST.
- Click: fires on release (dragging off cancels).

### Accessibility

Every card: `role(Button)`, `label("Launch {title}: {description}")`. Sidebar items: `role(Tab)`. Search: `role(TextInput)`, `label("Search examples")`. Gallery fully operable without a pointer — verified by running with mouse disconnected.

---

## File layout

```
examples/applications/gallery/
  main.rs           # entry point, window setup, root view, --list-names flag
  manifest.rs       # GalleryEntry + ENTRIES
  view.rs           # header, sidebar, card grid, status bar
  card.rs           # single card with hover/press/focus
  launcher.rs       # Command spawning, child tracking, status updates
  thumbnail.rs      # load PNG from disk, procedural fallback
  theme.rs          # design tokens
  search.rs         # fuzzy match over (title, description, tags)
  thumbnails/
    *.png           # 54 captured frames, committed

src/api/capture.rs  # new: LUMINA_CAPTURE_PATH/FRAME one-shot capture hook
scripts/generate_thumbnails.sh  # new: iterate manifest, run each example in capture mode
```

`Cargo.toml`:
```toml
[[example]]
name = "gallery"
path = "examples/applications/gallery/main.rs"
```

Multi-file example is new for this repo but justified (~1500 LoC estimated). `main.rs` stays small and delegates.

---

## Implementation phases

### Phase 1 — Capture mode
Add `src/api/capture.rs` with `LUMINA_CAPTURE_PATH` / `LUMINA_CAPTURE_FRAME` hooks on the Renderer. Unit-test on a trivial example: run with the env vars set, assert a PNG materializes at the path and the process exits 0.

**Exit criteria:** `LUMINA_CAPTURE_PATH=/tmp/x.png cargo run --release --example app_demo` writes a valid PNG and exits within a few seconds, on Linux and macOS.

### Phase 2 — Gallery skeleton
`gallery/main.rs` as a single file, hardcoded 5-entry manifest, flat list of text buttons, shell-out launch. End-to-end proof of the launching mechanism.

**Exit criteria:** clicking "Breakout" opens breakout_game in its own window.

### Phase 3 — Full manifest + thumbnail pipeline
Split into multi-file structure. Full 54-entry manifest. `scripts/generate_thumbnails.sh` runs to completion and produces 54 PNGs (some entries may be `Procedural` or `Manual` — track them). `thumbnails_exist` test passes.

**Exit criteria:** all 54 examples launchable from the gallery; every card shows a real thumbnail where `ThumbnailSource::Auto` was used.

### Phase 4 — Visual design
Apply tokens. Header + sidebar + card grid + status bar. Hover/press/focus states with transitions landing on token durations. Backdrop blur on header + sidebar. Card shadow elevation.

**Exit criteria:** gallery feels good on a 120Hz display — no jank, transitions hit FAST/NORMAL cleanly, layout holds at 800×600 through 1920×1200.

### Phase 5 — Search + keyboard
Fuzzy search over title/description/tags. `⌘K` shortcut. Empty-state view when zero matches. Full keyboard navigation per the table above. Failed-launch modal.

**Exit criteria:** gallery is fully operable without a pointer.

### Phase 6 — Manual-thumbnail reduction
Audit every `ThumbnailSource::Manual` and `Procedural` entry. For manuals, understand why — is it a gap in the capture hook (animation timing? input dependency?) that could be closed? Drive the auto-capture count toward 100%.

---

## Open questions

1. **Thumbnail refresh cadence.** Hand-run the script after example changes? Or a CI job that regenerates on main and opens a PR if diffs appear? Proposed: manual for v1, CI follow-up if drift becomes a problem.
2. **Window size memory.** Remember gallery size/position across runs? Convention in this repo: no persistent config for examples. Skip.
3. **Running-instances UI.** List of running children with focus / kill? V1: count only. Platform-specific window lookup is deferred.
4. **Category ordering.** Alphabetical puts `accessibility` first (niche). Proposed curated order: Basics → Shapes → Effects → Materials → Layout → Text → State → Performance → Applications → Integration → Accessibility → Platform → RichTextWeb → WebDemo.
5. **Capture frame default.** 60 frames (≈1s) covers text layout and most spring settling. Animation-heavy examples may want more; let the manifest override per-entry (`capture_frame: Option<u32>`) if defaults look bad.

---

## Success criteria

A newcomer running `cargo run --release --example gallery` within 30 seconds of cloning the repo can browse every example with a real thumbnail, read what it does, and launch any of them without opening the source. The gallery is what we screenshot in the README. The thumbnails are what we show in docs. The capture hook is a primitive that earns its keep beyond the gallery.

An outside developer who sees the gallery thinks: *"if their examples index looks like this, the compositor itself is probably worth my time."* That's the whole point.
