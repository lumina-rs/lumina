# On-Demand Font Fallback Plan

> **Status:** IN PROGRESS — Phases 1–5 implemented on branch `font-fallback`
> (2026-07-17): runtime `load_font` with full invalidation, `.notdef`
> detection, builder locale, `FallbackResolver`, and the `WebFontFallback`
> loader wired into `Frame::present()`. Opt-in is
> `Renderer::enable_font_fallback_with(manifest)`.
>
> Phase 6 was **redesigned** the same day, before implementation: the
> original subsetting-tool + self-hosted-TTF-repo design existed only
> because we could not parse WOFF2. Verification (see §6.1) showed a
> pinned pure-Rust decoder handles real Google Fonts slices, both Google
> endpoints are CORS-open, and the wasm cost is ~240 KiB — so Phase 6 is
> now WOFF2 ingestion + sourcing slices from Google Fonts' own CDN at
> runtime. No hosting repo, no subsetting tool.
>
> **COMPLETE** (2026-07-18). §6.2–6.4 landed with the golden/doc halves of
> §6.5: WOFF2-transparent `load_font_data` (gstatic fixture in
> `tests/fixtures/fonts/`), css2 parser + script→family table +
> `FallbackEngine` (`src/text/fallback/`), engine-driven `WebFontFallback`,
> `Renderer::enable_font_fallback()`, before/after swap goldens
> (`tests/golden/font_fallback/`), and `docs/reference/FONT_FALLBACK.md`.
>
> §6.5 live validation ran against lumina-ui's `form_demo_web` (the
> originally failing demo, now fallback-enabled with its bundled 16 MB OTF
> deleted) served via trunk + a cloudflared tunnel. It caught two real bugs,
> fixed in `12acca0`: the registry woff2-patched crate mis-sizes the
> transformed-glyf `overlapSimpleBitmap` (4-byte-padded instead of the
> spec's plain `(numGlyphs + 7) >> 3`), rejecting 92 of 101 slices of the
> font build Google serves to *desktop* browser UAs — the crate is now
> vendored at `vendor/woff2-patched/` with the fix (see its VENDORED.md);
> and `enable_font_fallback()` before `set_window()` skipped the
> wake-on-arrival redraw hook, so `set_window` now (re)installs it.
> User-confirmed: typed CJK resolves from tofu to glyphs, including while
> idle.
>
> **Addendum (2026-07-19):** a fork-network survey found `wuff` — an
> independent, actively maintained pure-Rust WOFF/WOFF2 decoder by the
> taffy maintainer, used by blitz-dom and MDN's rari — which passes the
> full real-slice corpus including the overlap-flagged files. The vendored
> woff2-patched copy was replaced by a normal `wuff` dependency (also
> gaining WOFF1 support), removing the vendor directory and the
> crates.io-publication blocker a path dependency would have been.
>
> **Problem:** A lumina-ui form demo on WASM (Chrome, Android) rendered CJK input as
> tofu. On WASM the fontdb contains only what we put in it (Inter via
> `default-fonts`), and the browser gives WASM no access to Android's system
> fonts. Today the only fixes are bundling a ~16 MB CJK font into the binary or
> requiring the app developer to hand-load fonts for every script their users
> *might* type — impossible to predict for a form field.
>
> **Solution shape:** When shaping produces `.notdef` glyphs, fetch a small
> script-appropriate font slice over the network, load it into the font
> database, and reshape the affected text. This is what Flutter Web does with
> its Noto fallback download, and what browsers themselves do with
> `unicode-range` webfonts. The binary stays small; a user who never types CJK
> never downloads CJK; one who does pays ~60–120 KB per subset once, absorbed
> by the HTTP cache afterwards.
>
> **Relationship to `INTERNATIONAL_FONTS_PLAN.md`:** That plan (also PROPOSED,
> unimplemented) covers manual loading. Its Phases 1–3 (`load_font` ergonomics,
> locale, WASM fetch helper) are prerequisites of this plan and are absorbed
> here. Its explicit exclusion of "runtime Unicode block detection" is
> deliberately reversed: the exclusion assumed app developers know which
> scripts they need, which the form-demo failure disproves for any app that
> accepts user text input. The unpredictable-network-request concern that
> motivated the exclusion is answered by making fallback opt-in per app.
> That plan's Phase 4 (opt-in compile-time bundles) and Phase 5 (atlas sizing
> docs) remain valid, independent work.

---

## Design Principles

1. **Zero default cost.** No binary growth, no network requests, no per-frame
   overhead beyond one branch unless the app opts in and text actually lacks
   coverage.
2. **One text pipeline.** Fetched fonts enter the same fontdb that bundled and
   system fonts use. Shaping, rasterization, the SDF path, and the atlas are
   untouched. (The rejected alternative — rasterizing missing glyphs through
   Canvas 2D `fillText` — forks layout and rendering into a second model and
   loses the outline pipeline; see *Rejected Alternatives*.)
3. **Core reports, providers decide.** The text stack's only new job is
   reporting which codepoints have no coverage. Slicing policy (which font,
   what granularity, what URL) lives in a manifest the platform layer owns.
   This keeps the primitive reusable for a future desktop
   `queryLocalFonts` provider or an embedded flash-storage provider.
4. **Opt-in, predictable network.** Nothing fetches unless the app enables
   fallback and supplies (or accepts) a manifest. With an explicit manifest,
   every fetchable URL is visible up front; with the zero-config default,
   the reachable *hosts* are fixed and known (`fonts.googleapis.com`,
   `fonts.gstatic.com`) while slice URLs materialize from Google's CSS at
   runtime (§6.3).
5. **Honest first paint.** Until a slice arrives, missing glyphs render as
   `.notdef` tofu — the same progressive behavior every browser exhibits with
   webfonts. No layout placeholders, no invisible text.

---

## Current State (verified 2026-07-17)

- `TextRenderer::new()` (`src/text/renderer.rs:303`) builds the WASM fontdb
  from `default-fonts` Inter only; locale hardcoded `"en-US"`.
- All shaping funnels through `Buffer::set_text(..., Shaping::Advanced, ...)`
  in the cached-buffer path (`renderer.rs:513`), `set_buffer_text`
  (`renderer.rs:889`), and the rich/preedit builders.
- Shaped-buffer reuse: `buffer_cache` keyed by `BufferCacheKey`
  (`renderer.rs:19`), plus a text instance cache
  (`src/text/instance_cache.rs`) validated against an atlas generation.
- `known_families` (`renderer.rs:289`) is built once at init — fonts loaded
  later are invisible to `font_family()` lookups until it is rebuilt.
- None of `Compositor::load_font`, `rebuild_known_families`, or a web fetch
  helper exist yet.
- The Renderer-owned driver pattern for web platform services (queue + drain +
  `set_redraw_hook`) already exists in `src/web/ime/mod.rs` and is the model
  for the loader here.

---

## Phase 1 — Ergonomic Loading + Full Invalidation

Absorbs INTERNATIONAL_FONTS_PLAN Phase 1, extended with the invalidation this
plan needs. Loading a font after startup must leave no stale shaped state.

### 1.1 `TextRenderer::load_font_data`

One method that does everything a post-startup font load requires:

```rust
// src/text/renderer.rs
impl TextRenderer {
    /// Load a font and invalidate all shaped state so existing text can
    /// pick up the new coverage on its next prepare.
    ///
    /// Returns `true` if the database actually gained at least one face
    /// (malformed data is rejected by fontdb and returns `false`).
    pub fn load_font_data(&mut self, data: Vec<u8>) -> bool {
        let before = self.font_system.db().len();
        self.font_system.db_mut().load_font_data(data);
        let loaded = self.font_system.db().len() > before;
        if loaded {
            self.rebuild_known_families();
            self.clear_buffer_cache();
            self.font_generation += 1;
        }
        loaded
    }

    /// Monotonic counter bumped on every successful font load.
    /// Consumers holding shaped artifacts (instance cache, damage tracking)
    /// compare generations to detect staleness.
    pub fn font_generation(&self) -> u64 { self.font_generation }
}
```

`rebuild_known_families` is the method sketched in the old plan (rebuild the
`HashSet` from `db().faces()`).

**Invalidation inventory** — trace every holder of shaped state:

| State | Invalidation |
|-------|-------------|
| `buffer_cache` (shaped Buffers) | `clear_buffer_cache()` |
| Text instance cache | Include `font_generation` in its validity check, alongside the existing atlas-generation check. Do **not** bump the atlas generation for this — atlas UVs are still valid; that counter means what it says. |
| Glyph atlas | No action. `.notdef` bitmaps stay cached under the old font's `CacheKey`; new glyphs get new keys. |
| SDF cache (`SdfCacheKey` = font_id + glyph_id) | No action — new fonts get new `font_id`s. |
| Damage tracking | Compositor marks full damage when it observes a generation change (fonts affect any text anywhere). |
| lumina-ui editor buffers (`Buffer` held by fields) | Reshape on next `set_buffer_text`/prepare; full damage forces a redraw, and field prepare paths must re-shape when `font_generation` changed since their buffer was shaped. Verify during implementation whether fields cache shaped buffers across frames; if they do, they compare generations. |

### 1.2 `Compositor::load_font` / `Renderer::load_font`

Thin wrappers as in the old plan, now delegating to `load_font_data` so
ergonomic loading and correct invalidation are the same call:

```rust
// src/compositor/compositor.rs
pub fn load_font(&mut self, data: &[u8]) -> Result<bool, TextError> {
    let tr = self.text_renderer_mut().ok_or(TextError::TextNotEnabled)?;
    Ok(tr.load_font_data(data.to_vec()))
}
pub fn load_fonts(&mut self, fonts: &[&[u8]]) -> Result<usize, TextError> { /* loop, count successes */ }
```

`Renderer` mirrors both. This is the public API for *manual* loading too —
users who know their scripts up front call this and never touch fallback.

### Phase 1 tests

- Load a small fixture font (subset TTF, a few KB, checked into
  `tests/fixtures/fonts/`) at runtime; assert `known_families` contains it,
  buffer cache is empty, generation bumped.
- Shape text the fixture doesn't cover → tofu; load fixture → reshape →
  assert layout glyphs now have nonzero `glyph_id`.
- Malformed bytes → `false`, no generation bump, no cache clear.
- Instance-cache staleness: entry created at generation N is a miss at N+1.

---

## Phase 2 — Missing-Coverage Detection

The core primitive: after shaping, know which codepoints no loaded font
covers.

### 2.1 Detection

Glyph id 0 is `.notdef` by OpenType spec. After `Shaping::Advanced` with
cosmic-text's fallback exhausted, uncovered codepoints shape to glyph 0.
Add one private helper and call it at each shaping choke point (cached-buffer
creation at `renderer.rs:513`, `set_buffer_text`, rich/preedit builders):

```rust
fn record_missing_coverage(&mut self, buffer: &Buffer) {
    for run in buffer.layout_runs() {
        for glyph in run.glyphs.iter().filter(|g| g.glyph_id == 0) {
            for ch in run.text[glyph.start..glyph.end].chars() {
                if !is_coverage_exempt(ch) {
                    self.missing_coverage.insert(ch);
                }
            }
        }
    }
}
```

`is_coverage_exempt` filters codepoints that legitimately shape to glyph 0 or
that no font should be fetched for: whitespace, C0/C1 controls, and
default-ignorables (ZWJ/ZWNJ U+200C–200D, variation selectors U+FE00–FE0F and
U+E0100–E01EF, BOM). A small explicit list — no Unicode-tables dependency.

Cost: O(glyphs) on shaping only (cache misses), zero on cache hits. The set is
a `BTreeSet<char>` for deterministic drain order.

### 2.2 Reporting API

```rust
impl TextRenderer {
    /// Codepoints that shaped to `.notdef` since the last take.
    /// Empty-set fast path is a single branch.
    pub fn take_missing_coverage(&mut self) -> Vec<char>;
}
```

The renderer only *reports*; it re-reports the same chars every reshape until
coverage arrives. Dedup against in-flight and failed fetches is the resolver's
job (Phase 4) — putting the state machine there keeps the core free of
request-lifecycle concepts.

### Phase 2 tests

- Shape `"你好"` with Inter only → `take_missing_coverage()` returns both
  chars; second take without reshaping returns empty.
- Shape `"a b\u{200D}c"` → empty (exempt chars filtered).
- Shape, load covering font (Phase 1), reshape → empty.
- Mixed run (`"price: 価格"`) reports only the CJK chars.

---

## Phase 3 — Locale Configuration

Absorbs INTERNATIONAL_FONTS_PLAN Phase 2 with one correction: cosmic-text
0.18 has no post-construction locale change (`FontSystem::set_locale` does
not exist), so the old plan's runtime `Compositor::set_locale` is dropped —
locale is a construction-time choice via `CompositorBuilder::locale`,
propagated to `FontSystem` (native keeps auto-detect; WASM default becomes
`navigator.language` instead of hardcoded `"en-US"`, falling back to
`"en-US"`). Construction-time is all the resolver needs.

It is a prerequisite here because Han unification makes CJK slice choice
locale-dependent: U+4E0A is one codepoint but Noto Sans SC / TC / JP / KR draw
it differently. The resolver (Phase 4) uses the locale to pick which CJK
family's slices to fetch. `navigator.language` on the user's device is the
right default for exactly the form-input case — the user types in their own
language.

### Phase 3 tests

- Builder plumbing test (locale reaches `FontSystem`).
- `set_locale` clears the buffer cache.

---

## Phase 4 — Slice Manifest + Resolver (platform-neutral, pure)

Maps missing codepoints to fetchable font slices. Pure data + logic, fully
unit-testable natively, no I/O, no new dependencies.

### 4.1 Types

```rust
// src/text/fallback.rs (new)

/// One fetchable font subset, mirroring a CSS `@font-face` with
/// `unicode-range`.
pub struct FontSlice {
    /// Family the slice belongs to (e.g. "Noto Sans JP").
    pub family: String,
    /// BCP-47 language prefixes this slice is preferred for (e.g. ["ja"]).
    /// Empty = any locale. Resolves Han-unification family choice.
    pub locales: Vec<String>,
    /// Covered codepoint ranges, inclusive.
    pub ranges: Vec<RangeInclusive<u32>>,
    /// URL to a TTF/OTF slice (not WOFF2 — see Hosting).
    pub url: String,
}

pub struct FontSliceManifest { slices: Vec<FontSlice> }

/// Per-slice request lifecycle, owned by the resolver so callers can't
/// re-request a slice that is in flight or has failed repeatedly.
enum SliceState { Idle, InFlight, Loaded, Failed { attempts: u8 } }

pub struct FallbackResolver {
    manifest: FontSliceManifest,
    states: Vec<SliceState>,   // parallel to manifest.slices
    locale: String,
}

impl FallbackResolver {
    /// Slices that should be fetched now to cover `missing`.
    /// Marks them InFlight. Skips InFlight/Loaded slices and Failed slices
    /// past the retry cap (3 attempts). Locale-matching slices win over
    /// locale-neutral ones covering the same codepoint; ties broken by
    /// manifest order.
    pub fn resolve(&mut self, missing: &[char]) -> Vec<&FontSlice>;
    /// Record fetch completion so state advances (and Failed can retry).
    pub fn complete(&mut self, url: &str, success: bool);
}
```

Codepoints no slice covers are remembered as unresolvable and never reported
again (prevents a fetch-nothing loop for genuinely uncovered chars like
private-use codepoints).

### 4.2 Default manifest

*(Redesigned with Phase 6 — the original design generated a static Rust
manifest from a self-hosted slice repo; see §6 for why that is gone.)*

The default manifest is assembled **at runtime from Google Fonts' css2 API**,
which serves exactly our schema: `@font-face` blocks with `unicode-range` and
a slice URL. The only static piece in the binary is a small script→family
table (§6.3) that says which css2 family to consult for a missing codepoint
(locale-picked for Han: Noto Sans SC / TC / JP / KR; Noto Sans Arabic;
Noto Sans per-script for Devanagari, Thai, Hebrew, ...). CJK families come
pre-sliced by Google (~100 slices, ~15–120 KB each); the resolver's manifest
grows lazily as family CSS is fetched and parsed
([`FallbackResolver::extend_manifest`](#63-runtime-manifest-from-the-css2-api)).

Custom manifests are still built in code and passed to
`enable_font_fallback_with` — an app pointing at its own CDN constructs its
own slices (TTF, OTF, or WOFF2 — ingestion is format-transparent after §6.2).
No JSON loading in v1.

### Phase 4 tests

- Range resolution: `'你'` under locale `"zh-CN"` → exactly one SC slice;
  under `"ja"` → the JP slice for the same codepoint.
- State machine: resolve marks InFlight; second resolve for the same char
  returns empty; `complete(false)` ×3 → permanently skipped;
  `complete(true)` → Loaded, never re-fetched.
- Unresolvable codepoint (PUA char) resolved once, then never re-reported.
- Property test: for every codepoint every default-manifest slice claims, the
  resolver returns at most one slice per (codepoint, locale).

---

## Phase 5 — Web Loader + Renderer Glue

The only WASM-specific phase. `src/web/font_loader.rs`, modeled directly on
the `WebImeDriver` pattern (Renderer-owned, queue + drain + redraw hook —
`src/web/ime/mod.rs:237`).

### 5.1 `WebFontLoader`

```rust
pub struct WebFontLoader {
    state: Rc<RefCell<LoaderState>>,  // arrived: Vec<(String, Option<Vec<u8>>)>, redraw hook
}

impl WebFontLoader {
    /// Start fetches for the given slices. Each completion (success or
    /// failure) queues its result and fires the redraw hook so the next
    /// frame drains it — fonts arriving while the app is idle still paint.
    pub fn fetch(&self, slices: &[&FontSlice]) {
        for slice in slices {
            let url = slice.url.clone();
            let state = Rc::clone(&self.state);
            wasm_bindgen_futures::spawn_local(async move {
                let bytes = fetch_bytes(&url).await.ok();  // Response.array_buffer via JsFuture
                let mut s = state.borrow_mut();
                s.arrived.push((url, bytes));
                if let Some(redraw) = &s.redraw { redraw(); }
            });
        }
    }
    pub fn set_redraw_hook<F: Fn() + 'static>(&self, hook: F);
    /// (url, bytes) per completed fetch; bytes None on network failure.
    pub fn drain(&self) -> Vec<(String, Option<Vec<u8>>)>;
}
```

`fetch_bytes` is the old plan's Phase 3 `fetch_font` (web_sys `fetch` +
`array_buffer`), kept private to the loader.

### 5.2 Renderer glue

Opt-in on the WASM `Renderer`:

```rust
#[cfg(target_arch = "wasm32")]
impl Renderer {
    /// Enable on-demand font fallback backed by Google Fonts' CDN.
    /// Ships with Phase 6 (css2 manifest source).
    pub fn enable_font_fallback(&mut self);
    /// Same, with a custom manifest. Ships with Phase 5.
    pub fn enable_font_fallback_with(&mut self, manifest: FontSliceManifest);
}
```

Per frame, in the existing prepare path, when enabled:

1. **Drain arrivals:** for each `(url, bytes)` from `loader.drain()` —
   `Some(bytes)` → `load_font(bytes)` (Phase 1 invalidation cascade runs) and
   `resolver.complete(url, loaded)`; `None` → `resolver.complete(url, false)`.
2. **Report + fetch:** `missing = text_renderer.take_missing_coverage()`;
   if non-empty, `loader.fetch(&resolver.resolve(&missing))`.

Both steps are branch-only when fallback is disabled or nothing is missing.
Ordering (drain before report) means a font that arrived this frame satisfies
coverage before we consider re-fetching.

First-paint sequence for the form demo: user types 「名前」 → frame N shapes
tofu and reports 2 chars → resolver picks the JP slice covering both → fetch
(~80 KB) → arrival fires redraw → frame N+1 loads font, full damage, text
pops in. One round-trip of tofu, exactly like a webfont swap.

### Phase 5 tests

Loader logic that can run natively (resolver interplay, drain ordering,
failure marking) is tested natively by construction — only `fetch_bytes` and
`spawn_local` are wasm-gated. The wasm-gated shim stays too thin to hide
logic. End-to-end verification is Phase 6's demo on real Chrome Android.

---

## Phase 6 — WOFF2 Ingestion + Google Fonts CDN Source

*(Redesigned 2026-07-17, superseding the subsetting-tool + self-hosted-TTF
design. The old design's entire justification was "ttf-parser/fontdb cannot
read WOFF2, and a decoder is a heavy dependency" — both halves fell to
verification. The original design is preserved under `git log` of this file
should the decoder dependency ever rot beyond repair.)*

### 6.1 Verification results (measured 2026-07-17)

1. **Decoding:** `woff2-patched` 0.4 — pure Rust (brotli-rs, no C),
   Apache-2.0 — decodes real `fonts.gstatic.com` slices for Noto Sans JP
   (incl. composite glyphs), SC, Arabic, and Roboto; output validates
   through both ttf-parser and fontdb. The upstream `woff2` 0.3 crate no
   longer compiles against current `bytes` (trait-method collisions) — the
   fork is mandatory and the dependency must be **version-pinned**. The
   documented `hmtx`-transform limitation did not bite on any real Google
   slice.
2. **CORS:** `fonts.googleapis.com/css2` (CSS) and `fonts.gstatic.com`
   (font bytes) both send `access-control-allow-origin: *`; slices are
   immutable-cached (`max-age=31536000`). A browser-UA request returns the
   `unicode-range` + WOFF2 variant — from `fetch()` in a real browser the
   UA is always a browser UA, so this is the only variant we can receive.
3. **Size:** the decoder adds ~240 KiB to a wasm cdylib at
   `opt-level = "s"` + LTO — ~6 % of the ~4 MB release baseline, and less
   over the wire after transport compression.

### 6.2 WOFF2 ingestion in `load_font_data`

`TextRenderer::load_font_data` learns to detect the `wOF2` magic and
decompress to OpenType before handing bytes to fontdb. Everything downstream
(invalidation, generations, detection) is untouched; `load_font` becomes
format-transparent for TTF/OTF/TTC/WOFF2 on every platform.

This is deliberately a **core capability, not a fallback detail**: WOFF2 is
the web's standard font format — Google Fonts, Fontsource, Adobe, and Bunny
serve it primarily or exclusively — and `load_font` silently rejecting the
bytes every webfont CDN serves is exactly the workaround-forcing gap the
CSS-parity bar exists to close. Native apps get it too (drop a `.woff2`
straight from google-webfonts-helper into `load_font`).

Dependency: `woff2-patched = "=0.4.0"` (exact pin — the crate is dormant;
an unpinned upgrade must be a deliberate, re-verified act), optional,
enabled by the `text` feature. 240 KiB is irrelevant natively and justified
on wasm; embedded/no-text profiles are unaffected. If the fork ever breaks
and cannot be fixed by a pin, vendoring it (Apache-2.0) is the escape
hatch before any return to self-hosted TTF.

Tests: a checked-in ~16 KB `.woff2` fixture (one gstatic Roboto slice, OFL,
license file alongside) → `load_font_data` returns `true`, family
addressable, glyphs shape; a truncated WOFF2 → `false`, caches intact;
TTF loading unaffected.

### 6.3 Runtime manifest from the css2 API

The "default manifest" becomes two small pieces:

1. **A static script→family table** (`src/text/fallback/families.rs`,
   ordinary reviewed Rust, ~30 entries): Unicode ranges → css2 family name,
   locale-aware for Han unification (`zh` → Noto Sans SC, `zh-Hant` → TC,
   `ja` → JP, `ko` → KR; manifest-order default for locale-less CJK), plus
   the single-family scripts (Arabic, Devanagari, Thai, Hebrew, Bengali,
   Tamil, ...).
2. **A css2 `@font-face` parser** (pure function in `src/text/fallback/`,
   no new dependencies — the format is line-oriented `src: url(...)` +
   `unicode-range: U+xxxx-yyyy, ...`): CSS text → `Vec<FontSlice>`.
   Unit-tested against a checked-in snapshot of a real css2 response.

Resolution becomes two-stage. When a missing codepoint maps to a family
whose CSS hasn't been fetched yet, the loader fetches
`fonts.googleapis.com/css2?family=<name>` (one small CSS request per family,
once), parses it, and appends the slices via a new
`FallbackResolver::extend_manifest(Vec<FontSlice>)`; the next
resolve pass matches the codepoint to a concrete slice and fetches it. The
family table entry then carries the same InFlight/Failed/retry state a slice
does, so CSS fetch failures are capped identically.

What this buys over the old design: no subsetting pipeline to run, no fonts
repo to create and maintain, no slice-staleness as Noto evolves, slicing
maintained by Google, and gstatic reliability instead of
jsDelivr-fronting-our-repo. What it costs: two runtime round-trips on first
miss (CSS then slice — both tiny, both HTTP-cached for repeat visits).

### 6.4 Opt-in API and the self-hosting story

`Renderer::enable_font_fallback()` (no argument) uses the family table +
css2 source. `enable_font_fallback_with(manifest)` stays exactly as shipped
in Phase 5 for apps that must not touch third-party CDNs — now easier to
satisfy, since a self-hoster can download the WOFF2 files google-webfonts-
helper emits and serve them unmodified from their own origin.

Document the privacy trade-off explicitly in the guide: the zero-config
default sends users' IPs to Google's CDN, which EU case law (LG München,
2022, on Google Fonts specifically) has treated as a GDPR problem absent
consent. That is a deployment decision Lumina cannot make for the app;
the guide's job is to make the self-host path a copy-paste recipe.

### 6.5 Validation

- New example `wasm_intl_form`: a lumina-ui form with text fields; typing
  CJK/Arabic/Thai must resolve from tofu to glyphs within two fetch
  round-trips (CSS + slice). Verified on Chrome Android (the original
  failing environment) and desktop Chrome.
- Golden tests (native, no network): the §6.2 WOFF2 fixture and a CJK
  subset fixture stand in for fetched slices. Goldens for (a) tofu state
  before load, (b) resolved state after `load_font` — pinning the swap
  behavior the web path relies on. Per golden-test scope, these live in
  `tests/golden/`, engine-level, not example screenshots.
- css2 parser tested against a checked-in real response snapshot
  (`tests/fixtures/css2_noto_sans_jp.css`), including multi-range
  `unicode-range` lines and single-codepoint entries.
- `docs/` guide: enabling fallback, the GDPR/self-host recipe, writing a
  custom manifest, and when to prefer compile-time bundles instead
  (INTERNATIONAL_FONTS_PLAN Phase 4).

---

## Size & Cost Budget

| Configuration | Binary delta | Network | Who pays |
|--------------|-------------|---------|----------|
| No text feature | 0 | 0 | nobody |
| Text enabled (WOFF2 ingestion, §6.2) | ~240 KiB wasm (decoder); negligible native | 0 | every text user — buys webfont-format parity |
| Fallback enabled, Latin-only session | +few KB (family table + parser + loader) | 0 | nobody |
| Fallback enabled, user types Japanese | same | one CSS (~30 KB) + ~15–120 KB per slice, once, HTTP-cached | that user, on first CJK input |
| Fallback enabled, dense CJK document | same | up to a few MB across many slices | proportional to scripts actually rendered |

Per-frame steady-state cost: one branch (`missing_coverage.is_empty()` +
loader-arrival check).

---

## Rejected Alternatives

- **Canvas 2D glyph rasterization** (browser draws missing glyphs via
  `fillText`, zero font bytes transit): forks text into a second rendering
  model — cosmic-text cannot shape runs it has no font for, so layout would
  need `measureText`-driven per-cluster metrics; the SDF path gets bitmaps
  instead of outlines; baseline/metrics diverge from native. Only correct if
  the requirement is literally "no font bytes over the network ever," which
  it is not.
- **Local Font Access API:** Chrome desktop only — unavailable on Android,
  the motivating platform. The Phase 2/4 split deliberately leaves room for
  it later as another provider feeding `load_font_data`.
- **Self-hosted TTF slice repo** *(the original Phase 6, rejected on
  2026-07-17 verification — note this reverses this plan's own earlier
  rejection of "fetching from Google Fonts directly," which rested on
  WOFF2 being unparseable)*: required a pyftsubset pipeline, a
  `lumina-rs/fallback-fonts` repo to create and maintain, re-slicing on
  every Noto release, and jsDelivr in the default path anyway. With WOFF2
  ingestion verified cheap and Google's endpoints CORS-open and
  immutable-cached, self-hosting bought only URL pinning and
  Google-avoidance — both already served by `enable_font_fallback_with`
  pointing at the app's own origin. Remains the documented escape hatch if
  the decoder dependency ever rots beyond a pin or vendor.

## Out of Scope (named, not stubbed)

- **Color emoji.** The mechanism would fetch Noto Color Emoji slices fine,
  but COLR/CBDT rendering support in the swash path is its own feature;
  emoji ranges are excluded from the default manifest until it exists.
- **Cache Storage persistence** beyond the HTTP cache.
- **`font-display`-style timing controls** (block/swap windows). Tofu-then-swap
  is the only v1 behavior.
- **JSON manifest loading.** Manifests are code in v1.
- **Native providers** (desktop system-font gaps are rare; `queryLocalFonts`
  or fontconfig-driven providers can implement the same resolver later).

---

## Phasing Summary

| Phase | Scope | Depends on | Complexity |
|-------|-------|-----------|-----------|
| 1 | `load_font` + full invalidation + generation | — | Small |
| 2 | `.notdef` detection + `take_missing_coverage` | — | Small |
| 3 | Locale (builder, WASM `navigator.language` default) | — | Small |
| 4 | Manifest types + `FallbackResolver` | — | Medium |
| 5 | `WebFontLoader` + Renderer glue + opt-in API | 1, 2, 3, 4 | Medium |
| 6 | WOFF2 ingestion, css2 manifest source, no-arg opt-in, demo + goldens + docs | 5 | Medium |

Phases 1–3 are independent and individually valuable (Phase 1 alone fixes
manual loading ergonomics; it is the old plan's most-wanted piece). Within
Phase 6, §6.2 (WOFF2 ingestion) stands alone — it is webfont-format parity
for every `load_font` caller and worth landing first. Phase 6 closes the
loop on the original bug: CJK in a lumina-ui form on Chrome Android.
