# A truncating label can't be narrower than its text

> **Status:** OPEN — handover (2026-09-26). Cause located and confirmed at the
> layout level; direction decided (see "Decision"), not started. Found while
> writing `tests/features/text_clip.rs` for `FADES_AS_FILTER_LAYERS_PLAN.md`.

## The symptom

A view whose text overflow is `Clip`, `Ellipsis` or `MiddleEllipsis` lays out at
its text's full width, whatever its style says. Truncation — the reason those
modes exist — only happens when the caller also sets `.min_width(0.0)`.

Confirmed case: a label with `.style(Style::new().width(100.0).height(40.0))`,
`TextOverflow::Ellipsis`, and 24 px text about 608 px wide lays out **608 px
wide** (`tree.view_by_key` bounds), draws no ellipsis, and paints the whole
string. Adding `.min_width(0.0)` makes it 100 px and it truncates. Same for
`flex_shrink(0.0)` with no `min_width`: still 608.

In CSS the explicit width wins: a flex item's automatic minimum is
`min(content size suggestion, specified size suggestion)`, so `width: 100px`
gives 100. And a CSS element with `text-overflow: ellipsis` must set
`overflow: hidden`, which makes it a scroll container whose automatic minimum
is 0 — so a truncating label in a flex row shrinks without being told to.

## The cause

`apply_text_min_size` (`src/layout/tree_helpers.rs`, called from the three
build paths in `build_node_with_text_recursive_with_reuse` and the collection
variant) sets taffy's `min_size.width` to the measured text width plus
padding for every text view that isn't lazily measured, whenever the style's
`min_width` is `Auto`:

```rust
if matches!(style.min_width, Dimension::Auto) {
    taffy_style.min_size.width = LengthPercentageAuto::length(text_width + padding_h);
}
```

`needs_lazy_measure` is true only for non-empty `TextOverflow::Wrap` text. So
the injection now applies to exactly the three modes whose purpose is to be
narrower than their text (and to empty text).

History: the injection dates from `bea34fd1` (2025-12-16, "Add View text content
for intrinsic layout sizing"), when all text was single-line and the goal was a
button that never squeezes below its label. Wrapping later became the default
and lazily measured, which removed the injection from ordinary text and left it
only on truncating text.

**The measure function has the same shape.** Removing the injection alone is
not enough: `Layout::compute_with_measure` (`src/layout/taffy_layout.rs`)
answers every probe of a non-wrapping run with its intrinsic width — its
`max_width` is `None` unless `wrap` — so taffy's own automatic minimum for the
leaf (its min-content size) is also the full text width. And lumina maps a
view's `Overflow` to taffy's but a truncating label doesn't set
`Overflow::Hidden` on itself (text overflow is a text property here, not the
view's), so taffy never treats it as a scroll container with a zero minimum.

## Who it affects

lumina-ui truncates chrome text in 16 files (`grep -rln "truncate()" src`):
tabs, table cells, menu items, breadcrumbs, select, badges, toasts, dialog
titles, shortcut labels, colour picker, toolbar. Only the toolbar title
(`src/widgets/toolbar.rs`, `bar_label(..).with_style(|s| s.flex_grow(1.0)
.flex_shrink(1.0).min_width(0.0))`), the image viewer (`example_scenes/
image_viewer/mod.rs`) and the typography demo set `min_width(0.0)` on the text.
**Unverified:** that the others overflow their containers when space runs short
(a narrow table column, a crowded tab strip). Verify before claiming it — lay
one out narrow and read its bounds, or render it.

The toolbar's handover note records the workaround as the rule ("an ellipsized
label's min-content width is nothing" only once `min_width(0.0)` is set), so
the convention exists but is easy to miss, and nothing fails when it is.

## Decision: truncating text lays out as `overflow-x: hidden`

Decided 2026-09-26. Two facts from taffy 0.14's source settle it:

- **taffy already clamps the automatic minimum by the specified width.**
  `compute/flexbox.rs` (§4.5, "Automatic Minimum Size of Flex Items") takes the
  min-content size `.maybe_min(child.size.main(dir))`, so a `width(100)` item
  gets a minimum of at most 100. The injected `min_size` bypasses that clamp —
  the explicit-width case is entirely ours.
- **An `Overflow::Hidden` or `Scroll` item's automatic minimum is 0**, in
  flexbox (`flexbox.rs`, `child.min_size.or(child.overflow.map(
  Overflow::maybe_into_automatic_min_size))`) and grid (`grid_item.rs`).
  `Overflow::Clip` keeps the content-based minimum. This is CSS: a
  `text-overflow: ellipsis` element must set `overflow: hidden`, which makes it
  shrinkable.

Deleting the injection alone would not do: with no `min_size`, taffy measures
the leaf's min-content width, and the measure function answers a non-wrapping
run with its full width — so a truncating label that flexes would still hold
at its text width.

### The change

- `convert_style_to_taffy` (`src/layout/style_convert.rs`): a view whose text
  overflow is `Clip`, `Ellipsis` or `MiddleEllipsis` gets taffy
  `overflow.x = Hidden`, unless the view's own overflow on that axis is already
  `Scroll`. Only the horizontal axis — text truncates horizontally.
- `apply_text_min_size` (`src/layout/tree_helpers.rs`) stops setting
  `min_size.width`. With truncating text exempt, the only views still reaching
  it are empty text, where the value is 0 plus padding — which taffy's own
  padding-and-border floor already gives. Keep the height minimum: single-line
  text keeps its line height.
- Roughly 10–20 lines; no API change, no measurer change. The layout hash
  (`style_hash` in `build_node_with_text_recursive_with_reuse`) already covers
  text overflow through `view.style`/text content changes — confirm a mode
  change still invalidates the node.

A truncating label then behaves as in CSS: an explicit width wins, it hugs its
text when there is room, and it shrinks — to nothing, if pressed — in a flex
row without `min_width(0.0)`.

### Rejected

- **The ellipsis glyph's width as the minimum** (a label bottoms out at "…").
  Needs the ellipsis width through `TextMeasurer` and changes the measure
  function's min-content answers. CSS and AppKit both let a truncating label
  shrink to nothing; a widget that wants a floor sets `min_width`.
- **Clamp the injection by the specified width.** Fixes the explicit-width case
  only; every truncating label that flexes keeps needing `min_width(0.0)`.

### Consequences to handle in the same change

- **A `.truncate()` button can shrink below its label** in a crowded row. That
  is what truncation asks for; a widget that must not shrink sets
  `flex_shrink(0.0)` (lumina-ui's `button_truncate` test is the place to state
  which).
- **Toolbar fold measurement is the main risk — verify it first.** The toolbar
  wraps each item in a content-sized slot to measure what to fold, and a
  truncating title once laid out 0 px wide in one (lumina-ui `44ea5fd`).
  Toolbar item labels use `.truncate()` (`bar_label`), so run lumina-ui
  `tests/toolbar_overflow.rs` and check the `toolbar_*` goldens. If a label
  collapses in its slot, the slot must measure its item at max-content rather
  than rely on the label's minimum.
- **Remove the workarounds** in lumina-ui where `min_width(0.0)` sits on text
  only to defeat this: the toolbar title (`src/widgets/toolbar.rs`), the image
  viewer (`src/example_scenes/image_viewer/mod.rs`), the typography demo
  (`src/example_scenes/widgets_demo/typography.rs`). The `min_width(0.0)` calls
  in `scroll_view.rs` and `split_view.rs` are on containers and stay.

## How to test it

- The confirmed case as a unit test in `view_tree_tests.rs`: a `.truncate()`
  label with `width(100)` lays out 100 wide (`MockMeasurer` makes text width
  `chars × font_size × 0.6`). Fails today.
- A truncating label in a 150 px row next to a fixed 100 px sibling shrinks to
  50 without `min_width(0.0)`; a hugging row with room keeps it at its text
  width.
- `view_tree_text_min_size_prevents_shrinking` (`view_tree_tests.rs`) pins the
  button behaviour for **wrapping** text with `flex_shrink(0.0)`; it should
  keep passing. Check `wrap_breaks_lines_and_truncate_keeps_one` too.
- `tests/features/text_clip.rs` builds its label with `min_width(0.0)`; after
  the fix, drop that and it should still pass.
- lumina-ui: expect golden changes wherever a truncating label now fits its
  slot (tables, tabs, menus). Inspect each; a label that newly shows an
  ellipsis is the fix working. Then remove `min_width(0.0)` from the text sites
  listed above where it only works around this.
