# A truncating label can't be narrower than its text

> **Status:** OPEN — handover (2026-09-26). Cause located and confirmed at the
> layout level; the fix is not designed or started. Found while writing
> `tests/features/text_clip.rs` for `FADES_AS_FILTER_LAYERS_PLAN.md`.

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

## Directions (not decided)

Write the pseudocode for each against the real code before choosing.

1. **Truncating text's min-content width is small.** Stop injecting for
   `Clip`/`Ellipsis`/`MiddleEllipsis`, and have the measure function answer a
   min-content probe (`AvailableSpace::MinContent`, or a definite width
   narrower than the run) with the width it would truncate to — 0 for `Clip`,
   the ellipsis glyph's width for the ellipsis modes — while max-content stays
   the full width, so a label still hugs its text when there is room. This is
   the CSS behaviour: an explicit width wins, and a truncating label shrinks in
   a flex row by default. Needs the ellipsis width from the measurer (a
   `TextMeasurer` addition, or measuring "…" through it).
2. **Treat a truncating text view as `overflow: hidden` for layout.** Set
   taffy's overflow to `Hidden` on that axis in `convert_style_to_taffy` when
   the view's text truncates, and drop the injection; taffy then gives it a
   zero automatic minimum. Smaller change; the minimum is 0 rather than the
   ellipsis width, so a label can shrink to nothing (as in CSS).
3. **Keep the injection, clamp it by the specified width.** Fixes the explicit
   width case only; a `flex_grow` label in a row still needs `min_width(0.0)`.
   Listed for completeness — it leaves the trap in place.

Whichever lands, decide what a button whose label truncates should do. Today it
can't shrink below its label; under 1 or 2 it can, unless the widget sets
`flex_shrink(0.0)` or a minimum itself — which is the CSS answer, and makes the
widget state its intent.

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
