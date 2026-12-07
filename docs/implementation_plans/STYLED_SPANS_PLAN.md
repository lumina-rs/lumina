# Styled Spans in Text and Editable Fields

> **Status:** DESIGN — awaiting review before implementation (Milestone 2 of the public-launch roadmap)

## Problem

Lumina already defines `RichText`, `TextSpan`, and `SpanStyle` in `src/api/text_content.rs` and exposes `TextRenderer::create_buffer_rich`, but nothing in the view, layout, or compositor pipeline carries styled spans:

- `TextContent`, `PositionedText`, and `QueuedText` hold only a single `String` and one uniform style (`font_size`, `color`, `weight`, `style`, `font_family`, `font_features`).
- Editable text fields (`TextEditInfo`: caret, selection, `TextHitCache`, AccessKit `EditTextLayout`, `WebIme`) therefore cannot render syntax highlighting, mentions, search highlights, or inline rich formatting under the caret.
- `examples/text/rich_text_editor_demo.rs` builds `RichText` samples ("Rich Text" and "Code Sample") and then strips them with `RichText::plain_text()` before queuing in one uniform color.
- `lumina-ui::widgets::rich_label` works around the missing primitive by building a flex row of separate child `View`s — which cannot wrap inline across spans, breaks cross-span kerning, and currently drops bold/italic/underline/strikethrough.
- `SpanStyle::underline` and `SpanStyle::strikethrough` exist in the public API but have no compositor rendering path.

## Architecture & Data Flow

Keep `text: String` as the single canonical string on `TextContent`, `PositionedText`, and `QueuedText`, and carry styled spans beside it as byte ranges (`Vec<StyledSpan>`):

```
Widget / App layer:
  View::new().text(s).text_spans(spans).text_edit_info(edit)
  View::new().rich_text(rich)                     // flattens RichText -> (text, spans)
  compositor.text(s).spans(spans).queue()
  lumina-ui: text_input(&s).spans(...) / text_area(&s).spans(...) / rich_label(rt)
        |
        v
TextContent (src/api/text_content.rs):
  text: String
  spans: Vec<StyledSpan>                          // empty for plain text (zero alloc)
  edit_info: Option<TextEditInfo>
        |
        v
Layout & Measurement (src/layout/):
  TextMeasurer::measure_rich_text(...)            // shapes with span weight/style/family/size/features
  NodeContext::Text / CachedTextMeasurement       // carries spans when non-empty
  hash_view_visual (SceneCache)                   // hashes spans so style-only edits invalidate cache
  PositionedText { text, spans, edit_info, ... }
        |
        v
Compositor (src/compositor/):
  QueuedText { content, spans, edit_info, ... }
  create_text_buffer -> TextRenderer::get_or_create_rich_buffer (cached via BufferCacheKey)
    - resolves overlapping/out-of-bounds spans -> disjoint sorted runs + SpanPalette
    - attaches Attrs::metadata(style_idx) to each run (0 = base, 1.. = resolved span)
    - sets per-span weight, style, family, metrics (font_size), letter_spacing, font_features,
      and cosmic_text::TextDecoration (underline, strikethrough)
  Text preparation (all lanes):
    - Plain raster:  glyph.metadata -> linear [f32; 4] color, per-glyph dilation ink & assumed paper
    - Styled raster: glyph.metadata -> per-span GlyphStyle row (span fill + run outline/shadow/paper)
    - SDF scalable:  glyph.metadata -> per-span GlyphStyle row + per-glyph font_size scaling
    - Vibrant:       per-span shaping/weight/style/size/decorations (backdrop drives color)
  Decoration & Edit Quad Pass (flat, clipped, and RTT):
    - Under-text quads: span backgrounds (behind glyphs, z - 0.001)
    - Over-text quads:  underline & strikethrough from cosmic-text DecorationSpan font metrics,
                        selection highlights, and caret (clipped to text.clip_bounds)
    - TextHitCache:     per-row (top, height) bounds so mixed font sizes hit-test accurately
    - EditTextLayout:   unchanged — reads the exact same shaped buffer
```

## Public API Design

### 1. Core Types (`lumina::api::text_content`)

Add `StyledSpan` and extend `SpanStyle`:

```rust
/// A style override applied to a UTF-8 byte range of a text run.
///
/// Endpoints outside `0..text.len()` are clamped, non-UTF-8-boundary offsets
/// snap to the enclosing character boundary, and empty or reversed ranges are
/// ignored without panicking. When multiple spans overlap, later spans override
/// earlier ones field by field.
#[derive(Debug, Clone, PartialEq)]
pub struct StyledSpan {
    /// UTF-8 byte range into the parent text string (`start..end`).
    pub range: Range<usize>,
    /// Style overrides for this range (`None` fields inherit from parent text).
    pub style: SpanStyle,
}
```

On `SpanStyle`:
- Keep existing fields: `font_size`, `color`, `weight`, `style`, `font_family`, `letter_spacing`, `font_features`, `underline`, `strikethrough`.
- Add `pub background: Option<Color>` (builder `.background(Color)`) for mention pills, inline code spans, and search highlights inside editors.
- Add `pub underline_color: Option<Color>` (builder `.underline_color(Color)`) and `pub strikethrough_color: Option<Color>` (builder `.strikethrough_color(Color)`) so diagnostics / IME preedit underlines can carry a distinct color without changing text ink (`None` inherits the span's resolved text color).
- Update `SpanStyle::has_overrides()` and `RichText::to_html()` to include `background`.

On `RichText`:
- Add `pub fn into_text_and_spans(self) -> (String, Vec<StyledSpan>)` and `pub fn to_text_and_spans(&self) -> (String, Vec<StyledSpan>)` so `RichText` converts cleanly into the canonical `(String, Vec<StyledSpan>)` representation (skipping unstyled spans that have `!has_overrides()`).

On `TextContent`:
- Add `pub spans: Vec<StyledSpan>` (default `Vec::new()`).
- Add `TextContent::from_rich(rich: RichText) -> Self` and `.spans(impl IntoIterator<Item = StyledSpan>) -> Self`.

On `View` (`lumina::api::view`):
- `pub fn text_spans(mut self, spans: impl IntoIterator<Item = StyledSpan>) -> Self`
- `pub fn rich_text(mut self, rich: RichText) -> Self` (sets `text` and `spans`, preserving any metrics/alignment/overflow/edit_info already configured on the view).

On `TextBuilder` (`lumina::compositor::text_builder`):
- `pub fn spans(mut self, spans: impl IntoIterator<Item = StyledSpan>) -> Self`
- `Compositor::rich_text(&mut self, rich: &RichText) -> TextBuilder<'_>`

### 2. Span Resolution (`lumina::text::spans`)

Pure, panic-free normalization used identically by measurement, shaping, and caching:

```rust
pub(crate) struct ResolvedSpanStyle {
    pub font_size: Option<f32>,
    pub color: Option<Color>,
    pub background: Option<Color>,
    pub weight: Option<FontWeight>,
    pub style: Option<FontStyle>,
    pub font_family: Option<String>,
    pub letter_spacing: Option<f32>,
    pub font_features: Option<FontFeatures>,
    pub underline: bool,
    pub underline_color: Option<Color>,
    pub strikethrough: bool,
    pub strikethrough_color: Option<Color>,
}
```

Algorithm (`resolve_spans(text: &str, spans: &[StyledSpan]) -> ResolvedSpans`):
1. Fast path: if `spans.is_empty()` or `text.is_empty()`, return empty (no allocation, plain buffer path).
2. Clamp each span's `start` and `end` to `0..=text.len()`, snapping to UTF-8 char boundaries (`floor_char_boundary` for `start`, `ceil_char_boundary` for `end`); discard spans where `start >= end` or `!span.style.has_overrides()`.
3. Collect sorted, deduplicated split points `[0, ..., text.len()]`.
4. For each elementary segment `a..b`, fold all active spans covering `a..b` in input order (later `Some(_)` overrides earlier; `true` sets `underline`/`strikethrough`). Merge adjacent segments with equal resolved styles.
5. Deduplicate distinct non-default `ResolvedSpanStyle`s into a `palette: Vec<ResolvedSpanStyle>` where metadata index `0` means "inherit base" and `k >= 1` indexes `palette[k - 1]`.

Why metadata indexing instead of `cosmic_text::Color`:
- `cosmic_text::Color` is 8-bit sRGB RGBA (`u8`), whereas Lumina renders in linear `f32` (HDR-capable, alpha-blended with view `opacity_mult`, dilated by linear ink luminance).
- `cosmic_text::Attrs::metadata(usize)` is preserved verbatim on every `LayoutGlyph` through shaping, wrapping, BiDi reordering, and ellipsizing. Looking up `palette[glyph.metadata - 1]` gives exact linear `Color` values with zero precision loss and zero extra per-glyph allocations.

### 3. Shaping, Caching & Measurement (`lumina::text::renderer`, `lumina::layout`)

1. **`RunSpec` & `BufferCacheKey` (`src/text/renderer.rs`):**
   - Extend `RunSpec` with `spans: &'a [StyledSpan]` and `BufferCacheKey` with `spans_hash: u64` (0 when `spans.is_empty()`).
   - Note: `spans_hash` for `BufferCacheKey` only needs shaping-relevant fields (`range`, `font_size`, `weight`, `style`, `font_family`, `letter_spacing`, `font_features`, `underline`, `strikethrough`, and distinct-style boundary identity for `metadata` — or hash all `StyledSpan` fields for simplicity; verify whether color-only animation on rich text is common enough to exclude color from `BufferCacheKey`. Hashing shaping-relevant fields + metadata-equivalence lets color-only changes hit the shaped buffer cache while still missing `TextInstanceCache`).
   - Actually: `metadata` index IS part of `LayoutGlyph`, so two span lists with identical shaping ranges + identical style boundaries share the same `metadata` indices even if a span's color changes! Still, for clarity and zero hash-collision subtleties, hashing all shaping fields + span ranges + palette index is exact and cheap; if a span has only `color`/`background`, cosmic-text splits `AttrsList` on `metadata` anyway so the `BufferCacheKey` must include the range boundaries and `metadata` indices. Including `spans` in `BufferCacheKey` guarantees 100% cache soundness.
   - In `shape_buffer`: when `run.spans.is_empty()`, keep the existing `buffer.set_text(...)` call untouched. When non-empty, build the `default_attrs` (base family/weight/style/features), build per-segment `Attrs` with `metadata(style_idx)` and overrides:
     - `font_family`: resolved through `known_families` (falling back to `Family::SansSerif`, matching base family).
     - `weight`: `Weight(w.to_value())`.
     - `style`: `Style::Normal | Italic | Oblique`.
     - `font_size`: `Metrics::new(span_size * scale, span_line_height * scale)` where `span_line_height = run.line_height * (span_size / base_size)` (preserving the base leading ratio when a span grows larger).
     - `letter_spacing`: `attrs.letter_spacing(px / effective_span_font_size)` (EM units for cosmic-text).
     - `font_features`: resolved through `resolve_font_features`.
     - `underline`: `UnderlineStyle::Single` when `style.underline`.
     - `strikethrough`: `attrs.strikethrough()` when `style.strikethrough`.
     Call `buffer.set_rich_text(segments, &default_attrs, Shaping::Advanced, None)`.
2. **`TextMeasurer` (`src/layout/text_measurer.rs`):**
   - Add a default method `measure_rich_text(...)` on `TextMeasurer` that defaults to `self.measure_text(...)` (so external and mock measurers do not break).
   - Implement `measure_rich_text` on `TextRenderer` (using the exact same `RunSpec` + `BufferCacheKey` + `MeasureMemo` cache!) and forward it in `impl TextMeasurer for &mut M` and `Box<M>`.
   - Update `tree_helpers.rs` (`measure_text_runs`, `measure_min_content`, `measure_wrapped_runs`), `CachedTextMeasurement`, and `NodeContext::Text` to carry `spans` and call `measure_rich_text` when `!tc.spans.is_empty()`.
   - Update `hash_view_visual` (`src/layout/tree_helpers.rs`) to hash `tc.spans` so `SceneCache` invalidates when highlights change without the text changing.
3. **`TextInstanceCache` (`src/text/instance_cache.rs`):**
   - Extend `ContentHashParams` with `spans: &'a [StyledSpan]` and hash every span's range and style fields.
   - For `StyledTextInstance` runs with per-span colors, the cached `StyledTextInstance` stores a local span style index (`0` = base, `k` = palette index), and `append_styled_instances` maps each glyph's local index to the frame's interned `GlyphStyle` row! That keeps `TextInstanceCache` working cleanly across frames for shadowed/outlined rich text too.

### 4. Rendering All Four Text Lanes & Decorations (`lumina::text::renderer`, `lumina::compositor`)

1. **Per-glyph colors & dilation:**
   - **Plain raster (`prepare_buffer_spaced` / `prepare_buffer_rich_spaced`):**
     Look up `glyph_color` from `palette.color_for(glyph.metadata, default_color)` (with `opacity_mult` already applied to both `default_color` and span colors in `view_tree_scene.rs`, matching how `tc.color` is multiplied by `opacity_mult`). Pass `glyph_color` to both `self.raster_quad(atlas, queue, placement, glyph_color)` (so Mac font-smoothing dilation uses each glyph's actual ink!) and `TextInstance::new(..., glyph_color)`.
     For `paper`: when `text.paper` is `Some(p)`, every glyph uses `[p.r, p.g, p.b, 1.0]`. When `text.paper` is `None` (no known solid ancestor fill) and `!text.spans.is_empty()`, compute `assumed_paper([inst.color[0], inst.color[1], inst.color[2]])` per glyph in `append_plain_instances` so dark and light spans on transparent backgrounds each get their own assumed paper.
   - **Styled raster (shadow/outline):**
     For each distinct fill color in the palette (index `0` = base, `1..=N` = span colors), intern one `GlyphStyle` row with that span's `fill` (preserving the run's outline, shadow, and paper). Tag each `StyledTextInstance` with its palette slot, remapped to the interned GPU row index when appending.
   - **SDF scalable (`text-sdf`):**
     In `prepare_buffer_sdf` / `prepare_buffer_sdf_styled`:
     - Compute per-glyph rendered size `glyph_target_size = glyph.font_size * inv_scale * size_scale` (equals `target_size` for uniform text; honors per-span `font_size` for mixed-size rich text!).
     - Intern one `GlyphStyle` row per distinct palette fill color and assign `i.style` per glyph (preserving `screen_px_range`, outline, shadow, and dilation).
   - **Vibrant text:**
     Uses `create_text_buffer` (so per-span weight, italic, family, size, and decorations apply); backdrop luminance still drives fill color.

2. **Under-text & Over-text Decoration Quads (`text_helpers.rs`, `compositor.rs`, `clipped/record.rs`, `rtt.rs`):**
   Refactor `generate_edit_decoration_quads` into `generate_text_decoration_quads` returning:
   ```rust
   pub(crate) struct TextDecorationQuads {
       /// Span background highlights — rendered behind text glyphs.
       pub under_text: Vec<QuadInstance>,
       /// Underlines, strikethroughs, selection highlights, and carets — rendered
       /// at/above text glyphs.
       pub over_text: Vec<QuadInstance>,
   }
   ```
   For each `QueuedText` that has `edit_info.is_some()` OR `spans_have_decorations(&text.spans)`:
   - Shape once via `create_text_buffer(text_renderer, text)` (hits `BufferCache`).
   - **Span backgrounds** (`under_text`, `z = text.z_index - 0.001`): for each `LayoutRun`, group contiguous glyphs whose `palette.background(glyph.metadata)` is `Some(bg)` and emit a quad spanning `[x_min, line_top]..[x_max, line_top + line_height]` (using min/max x across glyphs so RTL is exact).
   - **Underlines & strikethroughs** (`over_text`, `z = text.z_index + 0.0002`): iterate `run.decorations` (`cosmic_text::DecorationSpan`), sub-chunking `span.glyph_range` whenever `glyph.metadata` changes so adjacent spans with different colors keep their own exact linear color! Use `deco.underline_metrics` (`offset`, `thickness` × `glyph_font_size`, min 1.0 logical px) and `deco.strikethrough_metrics` (falling back to sensible EM fractions if a font reports 0).
   - **Selection & caret** (`over_text`): unchanged geometry, EXCEPT set `clip_rect` from `text.clip_bounds` on all decoration quads (span backgrounds, underlines, strikethroughs, selections, and carets) so clipped/scrolled text fields never bleed decorations outside their clip rect!
   - **Render paths:**
     - **Flat path (`sort_frame_items`):** merge both `under_text` and `over_text` into `all_quads` (their z offsets place `under_text` behind text and `over_text` above text in `SortedRenderData`).
     - **Clipped path (`clipped/record.rs`):** draw `under_text` right before the text pass (and include in `damage_plan`!) and `over_text` right after the text pass (replacing `edit_quads`), with per-quad `clip_rect` active. Also respect scroll/filter/isolated/screen layers when applicable.
     - **RTT path (`rtt.rs`):** emit `under_text` and `over_text` into the transformed tree's `SortedRenderData` so scaled/faded trees keep their span backgrounds, underlines, strikethroughs, selections, and carets.

3. **`TextHitCache` with variable row heights (`compositor/state.rs`, `text_helpers.rs`):**
   - Add per-row vertical bounds `pub row_bounds: Vec<(f32, f32)>` (each `(top, height)` in logical px from `run.line_top * inv_scale`, `run.line_height * inv_scale`) alongside `line_height`.
   - In `TextHitCache::hit_test(window_x, window_y)`, select the row whose `[top, top + height)` contains `rel_y` (clamped to first/last), falling back to `line_height` if `row_bounds` is empty.

### 5. `lumina-ui` Integration (`text_input`, `text_area`, `rich_label`)

1. **`TextInput::spans(...)` and `TextArea::spans(...)`:**
   - Accept `impl IntoIterator<Item = lumina::StyledSpan>` on both builders.
   - Helper `map_spans_for_ime(spans: &[StyledSpan], preedit: Option<(usize, usize)>, preedit_underline_color: Option<Color>) -> Vec<StyledSpan>`:
     - When `preedit` is `Some((start, end))` with `len = end - start`:
       - Every span endpoint `> start` shifts by `+len`; a span straddling `start` (`s < start && e > start`) splits into `s..start` and `end..(e + len)` (or spans across `start..end` — wait: splitting keeps the provisional preedit text uncolored/distinct and underlined, matching macOS/GTK/VS Code!).
       - Appends a `StyledSpan { range: start..end, style: SpanStyle::new().underline() }` (taking color from `PreeditStyle` if set).
     - Note: even when a field has NO caller spans, active IME composition still produces the preedit underline span automatically!
   - When a `TextInput` is password-masked (`mask.is_some()`), caller spans are suppressed so token boundaries cannot leak through masked bullets.
   - Pass the resolved spans to the inner text `View::text_spans(...)`.

2. **`rich_label` (`lumina-ui/src/widgets/rich_label.rs`):**
   - Replace the flex-row-of-child-Views implementation with a single `View::new().rich_text(self.content)` carrying the resolved base font size, line height, color, font family, overflow, and pointer-events setting.
   - Preserves `RichLabel`'s entire public API while fixing inline wrapping, kerning, bold, italic, underline, strikethrough, and span backgrounds.

3. **Example update (`lumina/examples/text/rich_text_editor_demo.rs`):**
   - Update `EditorState` to preserve styled spans (or re-highlight the Code Sample live on edit and adjust Rich Text spans across edits!).
   - Queue the Rich Text and Code Sample with `.spans(...)` (or via a `View` with `.text_spans(...)` and `.text_edit_info(...)`) so the demo actually delivers what its doc header promises: bold, italic, and colored spans under the caret, with selection, hit-testing, and editing working across every span.

## Open Decisions (with Recommendations)

1. **Data representation — `spans: Vec<StyledSpan>` on `TextContent` (Recommended) vs replacing `text: String` with `TextBody`:**
   - **Recommendation:** Keep `text: String` canonical and add `pub spans: Vec<StyledSpan>`, with `View::rich_text(RichText)` flattening into `(text, spans)`.
   - **Reasoning:** Carets, selections, IME preedit, `TextHitCache`, AccessKit, and `WebIme` all index bytes of `text: String`. Keeping it canonical avoids diverging strings, avoids allocating on plain text, and naturally supports overlapping spans (e.g., syntax highlighting + IME preedit underline + search highlights).

2. **Extending `SpanStyle` with `background`, `underline_color`, `strikethrough_color` (Recommended) vs keeping `SpanStyle` frozen:**
   - **Recommendation:** Add `background: Option<Color>`, `underline_color: Option<Color>`, and `strikethrough_color: Option<Color>` to `SpanStyle`.
   - **Reasoning:** Mentions, inline code chips, search highlights, and diagnostic underlines inside editable fields are primary Milestone 2 use cases, and the under-text/over-text decoration quad pipeline handles them cleanly in the same pass (~40 LOC).

3. **Migrating `lumina-ui::rich_label` onto `View::rich_text` in the same effort (Recommended) vs leaving it separate:**
   - **Recommendation:** Migrate `rich_label` now.
   - **Reasoning:** `rich_label` currently splits spans into separate flex children, cannot wrap inline, and ignores bold/italic/underline/strikethrough. Replacing it removes a workaround and gives immediate real-world visual test coverage across `form_demo` and `lumina-builder`.

4. **Mixed-size spans in `TextHitCache`:**
   - **Recommendation:** Add `row_bounds: Vec<(f32, f32)>` to `TextHitCache` so `hit_test` handles lines with different heights accurately, keeping `line_height` for backward compatibility.

## Implementation Plan (Staged)

- **Stage 1 — Core types & span normalization (`lumina`):**
  `StyledSpan`, `SpanStyle` extensions (`background`, `underline_color`, `strikethrough_color`), `RichText::into_text_and_spans`, `TextContent::spans`, `View::text_spans`/`View::rich_text`, `TextBuilder::spans`/`Compositor::rich_text`, `resolve_spans` with full unit tests (clamping, UTF-8 boundaries, overlaps, merging, empty/reversed ranges).
- **Stage 2 — Shaping, caching & measurement (`lumina`):**
  `RunSpec`/`BufferCacheKey` rich path in `TextRenderer`, `TextMeasurer::measure_rich_text`, `tree_helpers.rs` (`CachedTextMeasurement`, `NodeContext::Text`, `hash_view_visual`), `PositionedText`/`QueuedText` propagation, `TextInstanceCache` span hashing.
- **Stage 3 — All 4 rendering lanes & decorations (`lumina`):**
  Per-glyph color/dilation/paper in plain raster; per-span `GlyphStyle` rows in styled raster & SDF; `generate_text_decoration_quads` (`under_text` backgrounds + `over_text` underlines/strikethroughs/selections/carets with `clip_rect`); flat, clipped (`record.rs` + `damage_plan.rs`), and `rtt.rs` wiring; `TextHitCache` per-row bounds.
- **Stage 4 — Demo & `lumina` tests:**
  Update `rich_text_editor_demo.rs` to render real styled spans under the caret; add unit tests (measurement, hit-testing, caret/selection across bold/italic/mixed-size spans, AccessKit `EditTextLayout` on rich buffers, cache invalidation, damage hashing) and GPU visual tests (`tests/visual/`).
- **Stage 5 — `lumina-ui` widgets & tests:**
  Add `.spans(...)` + IME preedit offset-shifting/underlining + password masking guard to `text_input` and `text_area`; migrate `rich_label` to `View::rich_text`; add unit & visual tests in `lumina-ui` (syntax-highlighted `text_area`, mention-styled `text_input`, inline-wrapped `rich_label`); run `review_renders.sh` on both repos and verify `lumina-builder` builds cleanly; check `wasm32-unknown-unknown` and `--no-default-features` (no-text parity).
- **Stage 6 — Housekeeping:**
  Move plan to `docs/completed/`, remove the closed entry from `~/Notes/claude-code/lumina/project_open_gaps.md`, and update `~/Notes/projects/lumina-launch-roadmap.md`.

## Verification Gates

- `lumina`: `cargo test --features testing`, `cargo test --features testing,hdr,text-sdf,svg -- --ignored`, `cargo check --no-default-features`, `cargo check --target wasm32-unknown-unknown --no-default-features --features text,webgpu`, `cargo lint`, `scripts/review_renders.sh`.
- `lumina-ui`: `cargo test --config 'paths=["../lumina-styled-spans"]' --features testing`, `cargo lint`, `scripts/review_renders.sh` (via paired scratch tree), live MCP visual check of a styled `text_area`/`text_input` scene.
- `lumina-builder`: `cargo check --all-targets` against both worktrees.
