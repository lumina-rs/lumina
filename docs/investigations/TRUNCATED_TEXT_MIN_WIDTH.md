# A truncating label can't be narrower than its text

> **Status:** Fixed 2026-09-26 on the `truncate-min-width` branch (lumina and
> lumina-ui), as "The change" describes. The one case it left open, text on a
> view with children, was closed 2026-10-02 by an anonymous text leaf
> (`TEXT_ON_A_VIEW_WITH_CHILDREN.md`). Found while writing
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

**The injection is a truncating run's only size.** Only a lazily measured
run carries a `NodeContext`, so taffy never measures a truncating leaf: the
injected minimum is the whole of its width, and deleting it alone collapses
every hugging label to its padding. And lumina maps a view's `Overflow` to
taffy's but a truncating label doesn't set `Overflow::Hidden` on itself (text
overflow is a text property here, not the view's), so taffy never gives it a
zero automatic minimum.

## Who it affects

lumina-ui truncates chrome text in 16 files (`grep -rln "truncate()" src`):
tabs, table cells, menu items, breadcrumbs, select, badges, toasts, dialog
titles, shortcut labels, colour picker, toolbar. Only the toolbar title and
the typography demo set `min_width(0.0)` on the text. No golden scene squeezes
any of the others: the full lumina-ui golden suite renders identically before
and after the fix, so none of them was seen overflowing, and none changes.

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

Deleting the injection alone would not do: a truncating leaf has no measure
context, so without the injection it has no width at all.

### The change

All in `src/layout/tree_helpers.rs`, on the text build path:

- `text_node_context`: every non-empty run on a leaf carries a
  `NodeContext::Text`, not only wrapping ones. A truncating run's context has
  `wrap: false`, so `compute_with_measure` answers every probe with its
  single-line size: it hugs its text, and its min-content width is its text.
- `text_taffy_style`: a view whose text overflow is `Clip`, `Ellipsis` or
  `MiddleEllipsis` gets taffy `overflow.x = Hidden` when its own overflow on
  that axis is `Visible`. Its automatic minimum width is then 0, and taffy
  clamps it by an explicit width.
- `text_min_size` replaces `apply_text_min_size`. It keeps the height minimum
  (one line plus padding) for single-line and empty runs, and sets a width
  minimum only for text on a view with children (below).
- The style hash covers whether the text truncates, the pinned minimums, and
  whether the node has a context. A reused node's context is replaced when it
  has one and cleared when its style changed, so a run whose text becomes
  empty stops measuring its old text.

A truncating label behaves as in CSS: an explicit width wins, it hugs its text
when there is room, and it shrinks — to nothing, if pressed — in a flex row
without `min_width(0.0)`.

### Open: text on a view with children

> Closed 2026-10-02: such a view lays its text out in an anonymous leaf, and
> `text_min_size`'s width fallback is gone (`TEXT_ON_A_VIEW_WITH_CHILDREN.md`).

Taffy measures leaves only, so text set on a view that also has children
(lumina-ui's gel button: label on the button, blurred highlights as absolute
children) cannot carry a measure context. For those views `text_min_size`
keeps the old width minimum — text plus padding — which is the only width they
have; without it every Aqua button collapses to its padding (`aqua_buttons`,
`aqua_widgets`, `aqua_graphite_buttons`). Such a view still cannot be narrower
than its text, and wrapping text on such a view has no size at all (as
before). The missing primitive is laying out a view's own text as an anonymous
leaf, so it is measured wherever it sits. Handover: `TEXT_ON_A_VIEW_WITH_CHILDREN.md`.

### Rejected

- **The ellipsis glyph's width as the minimum** (a label bottoms out at "…").
  Needs the ellipsis width through `TextMeasurer` and changes the measure
  function's min-content answers. CSS and AppKit both let a truncating label
  shrink to nothing; a widget that wants a floor sets `min_width`.
- **Clamp the injection by the specified width.** Fixes the explicit-width case
  only; every truncating label that flexes keeps needing `min_width(0.0)`.

### Consequences

- **A `.truncate()` button can shrink below its label** in a crowded row,
  except a gel button (text on a view with children). A widget that must not
  shrink sets `flex_shrink(0.0)`.
- **Toolbar fold measurement is unaffected.** A slot measures its item at its
  content size, and a truncating label's min-content width is still its text.
  lumina-ui `tests/toolbar_overflow.rs` and every `toolbar_*` golden pass
  unchanged.
- **lumina-ui drops the text workarounds:** the toolbar title
  (`src/widgets/toolbar.rs`) and the typography demo
  (`src/example_scenes/widgets_demo/typography.rs`). The image viewer's
  `min_width(0.0)` is on the `viewer-pane` column, not on text, and stays, as
  do those in `scroll_view.rs` and `split_view.rs`.

## Tests

- `view_tree_tests.rs`: `truncating_label_takes_its_explicit_width`,
  `truncating_label_shrinks_in_a_row_and_hugs_with_room`,
  `truncating_text_on_a_view_with_children_holds_its_text_width`,
  `truncating_label_emptied_on_rebuild_drops_its_measured_width`.
- `tests/features/text_clip.rs` builds its label without `min_width(0.0)`.
- lumina-ui `tests/toolbar_overflow.rs`: `a_title_gives_way_to_the_items_after_it`
  fails against the old layout (Info ends at 528 px in a 240 px bar).
- Goldens: lumina-ui's full suite, regenerated on one machine before the change
  and compared after it, moves no image.
