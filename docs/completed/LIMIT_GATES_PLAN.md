# Limit gates: dropped content fails tests, and every limit is registered

**Status:** COMPLETE (2026-10-09). Built as designed, with the additions and findings in *Outcome*.

The first tier of `docs/analyses/LIMITS_AUDIT_2026-10-08.md`'s suggested order: its preventions
1 and 4, with 5 (the CLAUDE.md rule) landing beside them. Every later fix in that audit (L1–L35)
lands under these gates, so each fix is proved by a gate turning green, not by a reviewer reading
a warning. Line numbers are as of `a6204c82`; search by name when they drift.

## Why

Two failures repeat through the audit. Overflow is invisible to tests: it logs a warning that no
harness reads, so a golden records the broken frame as correct. That is how lumina-ui's
`aqua_buttons` baseline spent weeks missing five of its eighteen filter layers. And nothing stops
a new limit from landing without a reason: a constant looks harmless in review, and an agent
writing code borrows the nearest plausible one.

Each gate answers one of these mechanically:

- **Gate A, the fidelity report.** Every place the engine draws less than the scene asked for
  counts it in one per-frame report. A headless frame that dropped content is an error unless the
  test said to expect it.
- **Gate B, the limits register.** `docs/reference/LIMITS.md` names every limit, its unit, its
  derivation, what happens past it, and the test that drives it there. A test parses `src/` and
  fails on any limit-shaped constant without an entry, any entry whose value has drifted from the
  code, and any new limit with no derivation or no test.

Gate A also settles a question `aqua_buttons` left open: should a warning in a golden run fail
it? lumina-ui's harness has installed a tracing subscriber since `09ca686`. It reads
`EnvFilter::from_default_env()`, so without `RUST_LOG` nothing below `error` prints. The answer
is **no**: logs are prose for people, and tests should not parse them. The report is the
structured channel, and the gate reads that instead.

## Decisions

1. **Dropped includes missing effects.** A frame *drops* when something the scene asked for is
   absent: an element, a glyph, a morph fragment, or an effect on drawn content (a backdrop blur,
   a filter). It *degrades* when everything is present but approximated: a blur clamped to the
   largest σ the chain reaches. Unblurred glass is as visible as a missing highlight. So the
   backdrop budget's over-budget regions, documented until now as graceful degradation, count as
   dropped blur. Everything else in the frame still draws.
2. **The report accumulates until taken; it does not reset when a frame starts.** Some drops
   happen before the compositor's render call: transformed trees in `FrameScene::draw`, the
   scene walk, image decodes. And `Compositor` has eight public render entry points (`render`,
   `render_instances`, `render_with_auto_backdrop`, `render_to_view`, `render_clipped_quads`,
   `render_to_view_immediate`, `render_text`, `render_extra_text`). Whoever owns the frame (the
   `Renderer`'s `Frame::present`, `HeadlessContext`, `CompositorTestHarness`, or a game engine
   driving the compositor) takes the report when its frame is done. Counts saturate, so a
   compositor nobody drains holds 60-odd bytes and nothing more.
3. **`HeadlessContext` is strict by default.** A headless frame that dropped content returns
   `HeadlessError::ContentDropped` unless that kind was allowed. There are 161
   `HeadlessContext::new` sites across lumina's tests. Making strictness opt-in would rebuild the
   failure this plan exists to remove: the gate would be off wherever someone forgot it. The one
   production consumer is in-tree: the DRM kiosk (`examples/platform/kiosk_demo/kiosk.rs`, and
   the pattern in `src/platform/drm/presenter.rs`'s docs) renders display frames through
   `HeadlessContext`. A display must present what it drew, so it opts out in one line:
   `HeadlessConfig::report_dropped()`. Offscreen images are where a silent loss lasts longest,
   because nobody watches them. That is why strict is the right default there.
4. **An allowance names its kind and gives a reason.** Tests call
   `allow_dropped(Dropped::BackdropBlur, "drives the region budget past its limit")`. The reason
   is required, like `#[allow(lint, reason = "…")]`. A kind-level allowance can't hide a
   different kind's regression. While a known defect is still open, a test that hits it carries
   an allowance whose reason describes the defect in words, so the fix can grep for it and delete
   it.
5. **The register lives in a reference doc, not in doc comments.** It is the single place that
   answers a framework author's "how many backdrop regions can a frame have?", the way WebGPU's
   limits table does. Each entry records the value as written, and the test checks it against the
   code. Changing a number therefore forces an edit to the entry that holds its derivation. A doc
   comment two lines above the number is too easy to leave stale.
6. **The scanner parses with `syn`, not regexes.** `syn` 2 with `full`, `visit` and `printing`
   is already compiled in lumina's dependency graph, so a dev-dependency adds no crate. It gives
   exact `const` items (function-local ones included) and their values, `#[cfg(test)]` scoping,
   impl paths that tell apart two `MAX_UNIFORM_SLOTS` in one file, and literal arguments in
   method calls. Line regexes get every one of these wrong somewhere.

## Gate A: the fidelity report

### The type

New module `src/compositor/fidelity.rs`. It is pure, with no GPU types:

```rust
/// What a frame could not draw as its scene asked: content or effects
/// dropped, and effects drawn approximately.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FidelityReport {
    dropped: [u32; Dropped::COUNT],
    degraded: [u32; Degraded::COUNT],
}

impl FidelityReport {
    pub fn dropped(&self, kind: Dropped) -> u32;
    pub fn degraded(&self, kind: Degraded) -> u32;
    /// Nothing the scene asked for is missing (degradations allowed).
    pub fn is_complete(&self) -> bool;
    pub(crate) fn note_dropped(&mut self, kind: Dropped, count: u32); // saturating
    pub(crate) fn note_degraded(&mut self, kind: Degraded, count: u32);
    pub(crate) fn merge(&mut self, other: &Self);
}
// Display: "3 morph fragments (isolation pool full); 1 transformed tree (target pool full)"
```

`Dropped` and `Degraded` are `#[non_exhaustive]` enums. Each variant's doc says what it counts,
what the user sees, and which limit or gap causes it. The variants are the sites below. The name
`FidelityReport` keeps it apart from `FrameCapture` and `RenderStats`, which measure cost, not
correctness.

A small `DropPolicy` (allowed kinds with their reasons, or "tolerate all") turns a report into
`Result<(), FidelityReport>`. `HeadlessContext` and `CompositorTestHarness` both hold one.

### The sites

Every place found by the audit and by reading the layer, filter and frame-scene paths
(2026-10-09). "Today" is what a user or test can observe now.

| Kind | Where | Today | Counts |
|---|---|---|---|
| `Dropped::TransformedTree` | `FrameScene::draw` (`backend/frame_scene.rs:389`) | warn `transformed view tree not drawn` (L8) | trees |
| `Dropped::TransformedTreeOverlays` | `FrameScene::add_tree` returns once it captures a `TransformedTree`, before the tree's screen transition, morphs and overlays (`frame_scene.rs:153`) | silent | trees with any |
| `Dropped::MorphFragment` | isolation pool exhausted, `compositor.rs:7033`, `:7150` | warn (L5) | fragments |
| `Dropped::TextInstance` | text buffer truncation: main path `state.rs:1448` (warns at max, debug below it, then grows next frame); RTT path `compositor.rs:10657` | warn / debug (L10) | instances |
| `Dropped::Glyph` | atlas full: five `Err(_) => continue` in `text/renderer.rs` (`:1496`, `:1596`, `:1751`, `:2775`, `:2887`) | atlas warns per failed insert (L11) | glyphs |
| `Dropped::BackdropBlur` | regions past the budget (`state.rs:1484`); uniforms past pipeline capacity, whole frame (`render/mod.rs:1998`, `compositor.rs:4974`); no blur pipeline (`render/backdrop_subpass.rs:846`) | warn (L29) | regions |
| `Dropped::NestedFilter` | a filtered element inside a filtered ancestor (`layout/view_tree_scene.rs:1069`) | warn | elements |
| `Dropped::LayerTargetFilter` | `render_groups_to_layer_target` (`compositor.rs:11091`) has no filter arm: a filtered group in a cached scroll container or a transition screen draws unfiltered, and its text never draws | silent | groups |
| `Dropped::VibrantTextFilter` | vibrant text inside a filter layer renders unfiltered (`compositor.rs:5942`) | warn | runs |
| `Dropped::Image` | raster decode or SVG rasterization failed (`raster_decode.rs:308`, `textures.rs:986`, `image_resolve.rs:65`) | warn | images, once when surfaced |
| `Dropped::TextFeature` | text reached rendering in a build without `text` (`frame_scene.rs:521`, `compositor.rs:10341`) | debug once | runs |
| `Degraded::BlurReach` | backdrop σ past DualFilter's deepest chain (`pipelines/blur_plan.rs:183`) | warn once per process | regions |

Deliberately **not** kinds:

- **A failed frame** (the alpha-mask pool, L9) is already `Err(CompositorError)`. The gate's
  job there is to stop swallowing it (step A4).
- **The uniform ring wrap** (L7) already `debug_assert!`s, so debug test runs panic on it. L7's
  fix removes the wrap, and a kind added now would be deleted with it.

Candidates to confirm while instrumenting, then route or strike:

- the progressive-blur level clamp (`mip_pyramid.rs:46`; the audit's L30 says σ stops growing
  past ~48 logical px at 2×, agent-only);
- Gaussian backdrop regions running as Kawase until something creates the blur pipeline;
- the overlay ancestor walk's depth of 16 (L13, agent-only).

### Who drains what

- The compositor's own sites note into an accumulator in `CompositorState`.
  `Compositor::take_fidelity_report()` returns it and resets it. The text renderer counts its
  glyph skips, and `take` drains them; it already lives in the compositor's resources.
- The scene walk's output carries a nested-filter count. `FrameScene` notes it into the
  compositor when it adds the tree. Callers that walk scenes themselves read it from the output.
- `TextureManager` counts image failures as it surfaces them. Its owner (`Renderer` or
  `HeadlessContext`) merges them into the frame's report.

### Logging

Sites drop to `debug!` and keep their specifics (capacities, sums, sizes). The owner logs one
`warn!` when a kind *starts*: the first frame it appears after a frame without it. That warning
carries the report's Display. Today the atlas warns on every failed insert of every frame. After
this change, a window that starts dropping glyphs logs once, and so do silent sites like the
transformed tree's overlays.

### Where the report goes

- **Window.** `Frame::present` takes the report after the frame is submitted, keeps it as
  `Renderer::last_fidelity_report()`, and logs the start of each kind as above. Nothing fails:
  a window always presents.
- **Headless.** Every path that renders takes the report and checks the policy. The default
  policy fails any drop:
  - `HeadlessFrame::render`, which every view-tree verb goes through
  - `HeadlessContext::render`
  - `HeadlessContext::render_at_time`
  - `HeadlessContext::render_clipped_groups`

  The report is kept as `HeadlessContext::last_fidelity_report()` whether the frame passed or
  failed. `allow_dropped(kind, reason)` and `HeadlessConfig::report_dropped()` relax the policy.
- **`CompositorTestHarness`** owns its own compositor. It takes and checks the report after
  `render_simple` and `render_with_backdrop`, and fails with
  `CompositorHarnessError::ContentDropped`.

lumina-ui needs no harness change. Every frame its tests draw goes through
`HeadlessContext::render_clipped_view_tree`: `WidgetTestHarness` (`tests/golden/mod.rs:208`,
`:225`, `:244`), `MotionHarness` (`tests/golden_tests.rs:3090`), and the warm-up renders through
`context_mut()`. Allowances there are `harness.context_mut().allow_dropped(..)`.

### Reach

What the gate can see, and what it can't:

- **Headless walks clipped trees in full**, so scroll content never renders through a content
  layer there (`HeadlessFrame`'s docs). That means `Dropped::LayerTargetFilter` inside a scroll
  container can't be driven headless at all. Step A5 checks whether a screen transition reaches
  `render_groups_to_layer_target` headless. If not, the kind is reported on windows only, and the
  plan's outcome says so.
- **Misdraws the engine cannot observe** stay outside every report: L6's clip-sentinel hole,
  L14's z-band collision, L33's fixed tap counts. Their fixes come with goldens.
- **lumina's CI runs no GPU tests**, and lumina-ui's golden workflow is blocked. Gate A bites
  whenever the suites run locally, which is when goldens are judged anyway.

## Gate B: the limits register

### The register

The file is `docs/reference/LIMITS.md`: evergreen, present tense, amended as limits change. It is
grouped by area, with one section per limit:

````markdown
### `ViewTreeTargetPool::DEFAULT_MAX_ACTIVE_TARGETS`

`src/compositor/resources.rs`

- **Value:** `4`
- **Unit:** count (targets alive at once)
- **Bounds:** transformed-tree images held to frame end
- **Derived from:** none. "4 targets × ~2MB each = ~8MB max for typical modals" (audit L8)
- **Past it:** the fifth transformed tree in a frame is not drawn (`Dropped::TransformedTree`)
- **Tested by:** untested
````

- The heading is the item's path within its file: `CONST`, `Type::CONST` or `fn_name::CONST`.
  Together with the path line, that is the key.
- **Value** is the right-hand side as written (`MAX_POLYGON_VERTICES / 2 + 1`), compared with
  whitespace stripped.
- **Unit** puts a count of items next to a resource measured in texels, and frame counts that
  stand in for time, in plain sight.
- **Derived from** is either a derivation or `none`. A harmless limit's derivation says why any
  value works ("overflow grows the buffer in the same frame").
- **Tested by** names a test function, or says `untested`.

It is seeded from the audit's 108 limits:

- the 33 reasoned ones, with their reasons;
- the 40 harmless ones, with why overflow is invisible;
- the 35 suspects, with `Derived from: none` and their audit ID;
- anything else the scanner finds.

### The test

`tests/limits_register.rs`, a plain `cargo test`: no GPU and no features, so it runs without CI.
It walks every `.rs` under `src/`, skipping `#[cfg(test)]` items, and fails when any of the
following holds:

1. **A limit-shaped constant has no entry.** Limit-shaped means a `const` or `static` at any
   depth whose name contains `MAX`, `CAPACITY`, `LIMIT`, `BUDGET`, `POOL`, `SLOTS`, `ATTEMPTS`,
   `RETRIES`, `HISTORY`, `BUCKET` or `ENTRIES`. At `a6204c82` that list matches 58 constants in
   40 files. The list lives in the test, and widening it is cheap.
2. **An entry has drifted.** Its item no longer exists at its path, or its value no longer
   matches the code. This also covers registered limits whose names the pattern misses, such as
   `MORPH_SPAN`, `OVERLAY_Z_STEP` and `RASTER_DECODE_LADDER`.
3. **An entry is malformed.** **Tested by** names a function that no `#[test]` in `src/` or
   `tests/` defines, or **Derived from** leans on "typical", "sufficient", "most use cases",
   "realistic" or "should be enough". The audit found these phrases standing in for a derivation
   five times, two of them false.
4. **A ratchet moved the wrong way.** The count of `Derived from: none` entries may not exceed
   `UNDERIVED_CEILING` (35 when seeded), and `untested` may not exceed `UNTESTED_CEILING`. When a
   count falls *below* its ceiling, the test fails with "lower the ceiling to N". The debt can
   only shrink, and new limits can't join it.
5. **An inline literal cap is unnamed.** The shapes checked are `for _ in 0..N`, `.min(N)`,
   `.max(N)`, `.clamp(_, N)` and `.take(N)` with a literal `N`, and struct-literal fields named
   `max_*`, `*_capacity` or `*_limit` with literal values. Each must become a named, registered
   constant or appear in the test's own `NOT_LIMITS` table with a reason (`.min(255.0)`: the u8
   range). A stale `NOT_LIMITS` row fails too. At `a6204c82` about 40 such literals sit outside
   test code, roughly half of them limits: `view_tree.rs`'s overlay walk `0..16`, the atlases'
   `0..2` eviction rounds, `ViewPool`'s `.min(64)`, and the builder's 4096 and 256 atlas bounds.

Failure messages say what to do ("add an entry to `docs/reference/LIMITS.md`: …") and cite the
CLAUDE.md rule.

## Steps

**A1. The type.** `fidelity.rs` with `FidelityReport`, `Dropped`, `Degraded` and `DropPolicy`.
Unit tests cover:

- saturation
- merging
- Display, one line per kind
- the policy: a drop that isn't allowed fails; an allowed drop passes; a degradation never
  fails; tolerate-all passes everything

**A2. The sites.** Route every row of the table, and change site logs to `debug!`. Add the
`TextureManager` and scene-walk counts.

**A3. The window.** `Frame::present` takes the report, keeps it on the `Renderer`, and logs the
start of each kind.

**A4. Headless.** Add the policy, `allow_dropped`, `report_dropped` and
`last_fidelity_report`, and check the policy in every render path. Three signatures stop
swallowing errors:

- `HeadlessContext::render` and `render_at_time` return `Result<(), HeadlessError>` (today they
  log and continue)
- `render_clipped_groups` returns `Result<Vec<u8>, HeadlessError>` (today it returns an empty
  `Vec` on failure)

That is about 150 call sites in lumina's tests and none in sibling repos. The kiosk example and
the DRM presenter docs opt in to `report_dropped()`. `CompositorTestHarness` gets the same
check.

**A5. A fixture per kind.** Each fixture drives its drop through the runtime path, never by
calling `note_*` directly:

| Kind | Fixture |
|---|---|
| `TransformedTree` | five scaled trees in one frame |
| `TransformedTreeOverlays` | a scaled tree with an overlay |
| `MorphFragment` | thirteen morph sums |
| `TextInstance` | `max_text_buffer_capacity` set small, then more glyphs than fit |
| `Glyph` | `glyph_atlas_max_size(256)` and a large distinct-glyph set |
| `BackdropBlur` | the existing `over_budget_backdrop_regions_still_render_a_frame` (`tests/features/blur.rs:226`), converted |
| `NestedFilter` | a filtered element inside a filtered element |
| `LayerTargetFilter` | a filtered element in a transition screen, if headless reaches it |
| `VibrantTextFilter` | vibrant text inside a filter (`with_vibrant_text`) |
| `Image` | corrupt PNG bytes |
| `TextFeature` | a `cfg(not(feature = "text"))` test |
| `Degraded::BlurReach` | a backdrop σ past the chain at a small capture scale |

Each asserts three things:

- the default policy errors and names the kind;
- the allowance passes;
- the report counts exactly what was dropped.

These are the audit's "one past it" tests for these limits. When a fix lands (L5, L8, L10,
L11), its fixture flips to asserting that everything draws.

**A6. Triage.**

1. Check VRAM headroom before the runs.
2. Run every GPU test binary: lumina with `--features testing -- --include-ignored
   --no-fail-fast`, and lumina-ui's full suite against this branch through a sibling worktree.
3. Run the same suites on `main` and compare, so a failure caused by the gate isn't confused
   with a stale baseline.
4. Fix or allow each new failure:
   - a test that means to exercise a limit gets an allowance and a count assertion;
   - a test hit by a defect gets that defect's fix in this branch when the fix is small and
     the gate exposes it widely; otherwise it gets an allowance whose reason describes the
     defect.
5. Record the counts in *Outcome*.

Expected, to be confirmed: lumina-ui's card-grid goldens cross the backdrop region budget,
since its `glass_blur: 12.0` default spends a region per card. No golden pixel changes: Gate A
alters no rendering.

**A7. lumina-ui's harness filter.** Default it to `warn` when `RUST_LOG` is unset
(`EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"))`). The test writer
shows output only for failing tests, so warnings appear next to the failure they explain and cost
passing tests nothing.

**B1. The scanner.** Add `syn` as a dev-dependency and write `tests/limits_register.rs`, with
unit tests over inline source fixtures. They check:

- function-local and impl constants are found;
- `#[cfg(test)]` items are skipped;
- values are extracted;
- each literal shape is flagged;
- a register entry round-trips.

**B2. The seed.** Write `LIMITS.md` from the audit and the scanner's findings, and set both
ceilings to the seeded counts.

**B3. Name the literal caps** the scanner flags as limits. This is a refactor: the values and
behaviour stay the same, and tests pass before and after.

**B4. Delete the tests that pin a number:** `max_active_targets_constant`
(`compositor/resources.rs:1754`) and `alpha_mask_pool_max_active_constant` (`:1900`). The
register now carries their stated purpose, "for documentation".

**B5. The rule.** Add it under *Code Standards* in CLAUDE.md, once the project lead approves the
wording:

> **Limits.** A limit names the resource it bounds, in that resource's unit, and how its value was
> derived; "typical", "sufficient for most", or another component's number is not a derivation.
> Content past a limit still draws: degrade and report it, never skip content, fail the frame or
> panic. Reusing a type re-derives its limits for the new use, along with any lifetime it implies.
> A limit that is hit is redesigned, not raised. Every limit is in `docs/reference/LIMITS.md`;
> `cargo test --test limits_register` holds the two together.

Gates A and B are independent. B can land first: it needs no GPU and changes no behaviour.

## Verification

- **Gate A** changes no pixels. Golden suites in both repos must fail nothing that `main` does
  not, apart from the tests A6 triages. Each of those is listed in *Outcome* with its
  resolution.
- **Every kind has a fixture** that errors by default and passes with its allowance, or is
  recorded as reachable on windows only.
- **Gate B passes on the seeded register, then fails on purpose:**
  - an unregistered `const MAX_PROBE: usize = 3;`
  - a registered value changed in code
  - a "typical" derivation
  - an extra `untested` entry

  Each gives the message the step names. Revert them afterwards.
- **`cargo fmt --check`, the lint alias, and the no-text build** all pass. Gate B's test is
  host-only. `syn` is a dev-dependency and never reaches `wasm32`.

## Not in scope

- **Fixing any drop.** That is the audit's tiers 2–7, landing under these gates.
- **The audit's preventions 2 and 3:** scale fixtures for every pool and cache, and
  caller-chosen limits typed in their resource's unit. A5's fixtures are a start on 2 for the
  limits they reach.
- **Showing the report in the F12 inspector, through the MCP server, or in
  `scripts/capture_example.sh`.** Each is small once `Renderer::last_fidelity_report()` exists.
- **Web font fetch failures (L12).** They aren't tied to a frame (a slice fails once and stays
  missing), and no headless harness runs on the web. L12's fix replaces the cause.
- **A register for lumina-ui's limits.** It is the same test pointed at another tree, once this
  one has proved itself.

## Outcome

Built on `limit-gates` (lumina and lumina-ui), 2026-10-09.

### Gate A, as built

- **Two kinds beyond the table.**
  - `Dropped::FlatPathFilter`: the flat walk applies no filters, by contract, so every filter in
    a tree drawn with the flat verbs (`Frame::view_tree`, `render_view_tree`) vanished without a
    word. Clips and masks are dropped the same way but not counted: an `overflow` clip around
    content that fits is a no-op, and counting it would refuse frames that draw correctly.
  - `Dropped::OverlayText`: clipped-path text whose z lands in the band of an overlay the frame
    does not have is never drawn (`remaining_overlay_text` in `render_clipped_quad_groups` had
    no reader). Found by the register's backend pass.
- **Glyph and text drops fire below their maxima too.** A full atlas below its maximum flags
  growth and skips the glyph, and the text buffer grows only between frames, so the first frame
  of a text-heavy scene drops content until the next one. The fixtures assert both.
- **The scene walk's and the glyph cache's drops are counted when they are generated.** A
  subtree replayed from the scene cache, or a run whose instances replay from the text instance
  cache, is not counted again (L11's stale-gap case).
- **Candidates.**
  - L30, the progressive-blur level clamp: confirmed silent, not routed. The reach depends on
    the source pyramid's depth, which the blur dispatch does not carry; L30's fix routes it.
  - The Gaussian-to-Kawase fallback: not a fidelity loss (Kawase is planned to the same σ).
    Its frame-order dependence stays open.
  - L13: registered, not routed.
- **Headless reach.** `LayerTargetFilter` is driven headless through a transition screen; a
  filtered group in a cached scroll container stays window-only, since headless never renders
  content layers. Every other kind has a headless fixture. A headless frame walks uncached, so a
  shared-element morph mid-flight shows only its origin unless a cached walk ran after the route
  change: the morph fixture runs one, as a window frame would.
- **Signatures.** `HeadlessContext::render` and `render_at_time` return `Result<(), _>`;
  `render_clipped_groups` returns `Result<Vec<u8>, _>`. That was 51 call sites, not about 150:
  the estimate counted other `.render(` methods.
- **Logs.** The DualFilter clamp's once-per-process warning is gone, as are the per-insert atlas
  warnings and the morph, transformed-tree and text-truncation warnings. All are now `debug!`,
  with the owner's one warning when a kind starts. The backdrop budget keeps its own warning,
  because it carries the remedy.

### Fixtures

The fixtures are in `tests/features/fidelity.rs`, one per kind: `TransformedTree`,
`TransformedTreeOverlays`, `MorphFragment` (exactly 8 fragments for sixteen two-layer morphs),
`TextInstance`, `Glyph`, `NestedFilter`, `FlatPathFilter`, `LayerTargetFilter`,
`VibrantTextFilter`, `OverlayText` and `Degraded::BlurReach`. Two kinds have fixtures elsewhere:

- `Image` is `raster_image_decode_failure_renders_background_only` in `tests/headless.rs`;
- `TextFeature` is a no-text lib test in `backend/headless.rs`.

### Triage (A6)

- **lumina.** Every binary ran, goldens included. All 369 visual goldens pass unchanged. The
  gate refused exactly three tests, and all three drive the backdrop budget on purpose:
  `over_budget_backdrop_regions_still_render_a_frame`,
  `runtime_setter_raises_the_blur_budget_for_real` and
  `clipped_path_over_budget_trims_regions_not_the_frame`. Each now allows `BackdropBlur` and
  asserts 5. The corrupt-image test now asserts its drop. The other failures are environmental
  and fail on `main` too: the clipboard roundtrip has no clipboard, and `glass_fit` has no
  reference set.
- **lumina-ui**, against this branch through a sibling worktree:
  - All 170 goldens pass under the gate, as do the transition goldens, `image_viewer_bar`,
    `toolbar_overflow` and the 1284 unit tests. The predicted card-grid overflow of the backdrop
    budget did not happen.
  - The gate refused one thing: `bench_transition`'s warm-up render, 831 text instances past the
    first frame's buffer (L10). That timing harness now allows `TextInstance`, with a reason
    that names the defect.
  - lumina-devtools and lumina-builder (`--all-targets`) build against both branches.

### Gate B, as built

- **The register.** 91 entries. The ceilings are 37 underived and 33 untested.
- **The scanner.**
  - Name words added: `SCREENS`, `FRAMES`, `AGE`, `SPAN`, `WORKERS`, `INTERVAL`, `TIMEOUT`.
  - A limit must be numeric-typed, which excludes constants like `BUDGET_LINE_COLOR`.
  - Values are compared token by token.
  - `cfg` predicates are evaluated, so `any(test, feature = "testing")` is not test-only.
  - It parses Rust only, so limits written in WGSL (L33's taps) are outside it.
- **Inline caps.** 36 were flagged:
  - 12 are now named and registered: `PORTABLE_TEXTURE_LIMIT`, `MAX_FRAME_LATENCY`,
    `MIN_ATLAS_SIZE`, `MIN_POOLED_TARGET_SIZE`, `MAX_PENDING_FRAMES`, `MAX_STYLISTIC_SET`,
    bloom's `DEFAULT_MAX_MIP_LEVELS`, `MAX_OVERLAY_NESTING`, and the atlases'
    `MAX_EVICTION_ROUNDS`. Naming the pools' minimum folded their two copies of the rounding
    function into one.
  - 18 are allowlisted.
  - The physics recorder's `max_duration_secs`, which nothing read (L15), is deleted.
- **Tests that pinned a limit's value.** Eight were deleted.

### Found on the way, for the fix tiers

Most of these were read by the register's drafting passes and not reproduced. The first was
re-read in code by the session lead.

- **Alpha-mask exhaustion is sticky (L9, worse).** `alpha_mask_pool.reset()` runs only at the
  end of `render_clipped_quads`. An error before it leaves every target checked out, so after one
  exhausted frame every later frame with a mask fails.
- **Buffers that grow without bound.**
  - `PolygonBuffer` rows are neither deduplicated nor cleared, so every polygon, line or arc
    quad adds a 288-byte row each frame.
  - `GradientBuffer` does the same for a gradient that animates.
  - So do materials on the direct render entry points.
- **The shaped-buffer cache's LRU never runs (L22, worse).** `TextRenderer::advance_frame` and
  `trim_buffer_cache` have no caller outside tests. Past 512 runs over the session, arbitrary
  on-screen runs are evicted.
- **The text uniform rings fill per draw, not per pass (L7).** Sixty-five vibrant labels in a
  frame hit the cap.
- **Physics recorder.**
  - `RecorderConfig { sample_rate: 0 }` divides by zero in `record`.
  - Its `MAX_FRAMES` ring overwrites silently. The audit's "truncation reported" was wrong.
- **Scroll release velocity reads high by n/(n−1).**
- **Blue-noise dither.** In `material.wgsl` it samples one texel for the whole region, because
  a 0–1 position is divided by 64.
- **False or stale doc comments.**
  - `TextInstance` is 112 bytes, not 80.
  - `INITIAL_INSTANCE_CAPACITY` is a starting size, not a maximum.
  - The progressive pyramid reaches about 97 physical px, not 90, and covers σ 64 logical only
    up to 1.5×.
  - The pan sample window is 62.5 ms, not about 67.
  - `OVERLAY_Z_STEP` and `OVERLAY_Z_OFFSET` must agree, and nothing ties them.
