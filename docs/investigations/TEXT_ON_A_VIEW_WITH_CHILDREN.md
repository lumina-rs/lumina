# Text on a view with children is not measured

> **Status:** Resolved 2026-10-02 on the `text-leaf` branch (lumina and
> lumina-ui): a view with both text and children lays its text out in an
> anonymous leaf, as recommended below. See "Resolution". Left open by
> `TRUNCATED_TEXT_MIN_WIDTH.md`, whose fix covers text on leaves only.

## The symptom

A view that carries its own text *and* has children sizes its text by a
minimum injected from the text's measured width, not by taffy. So:

| View (MockMeasurer: text 60 px wide, row parent 400 px) | Width |
|---|---|
| wrapping text, leaf | 60 |
| wrapping text, one absolute child | **0** |
| truncating text, leaf, `width(30)` | 30 |
| truncating text, one absolute child, `width(30)` | **60** |
| truncating text, one in-flow 20 px child | 60 |

- **Wrapping text has no width at all.** Nothing injects a minimum for it, and
  there is no measure function to ask.
- **Truncating text can't be narrower than its text**, which is the bug
  `TRUNCATED_TEXT_MIN_WIDTH.md` fixed for leaves: an explicit width loses, and
  the view doesn't shrink in a crowded row.
- **In-flow children share the text's box.** The text's minimum and the child's
  size don't add up: the view is as wide as the wider of the two, and they
  overlap.

Drawing is unaffected by children: a view's text is laid out, aligned and
clipped in the view's content box (its laid-out bounds minus padding) in all
three text walks: `view_tree_scene.rs:1064` (the combined scene walk), and
`view_tree_text.rs:236` and `generate_clipped_text_recursive` (the text-only
walks). Only its size is wrong.

A view's sizing therefore changes when it gains a child. lumina-ui's buttons
show it: a focused button in a theme whose focus indicator is an underline gets
an absolute underline child (`build_focus_underline`, `src/widgets/button.rs`),
so it stops shrinking while it has focus.

## The cause

Taffy measures leaves only. `TaffyTree::compute_child_layout` (taffy 0.14,
`src/tree/taffy_tree.rs:310`) dispatches a node with children to flexbox, grid
or block layout; only a childless node reaches the measure function. So
`text_node_context` (`src/layout/tree_helpers.rs`) gives a context to leaves
only, and `text_min_size` keeps the pre-fix width minimum (text plus padding)
for truncating text on a view with children, the only width it has. Wrapping
text on such a view gets neither.

## Who it affects

A census (a temporary log line in `text_min_size`, the full lumina-ui
`--features testing` suite and lumina's lib tests) finds three views across
every scene:

- lumina-ui's **gel button** (Aqua themes): the label is the button's own text,
  and each blurred highlight (`SurfaceHighlight`) is an absolute child
  (`highlight_view`, `src/widgets/button.rs`). Save, Delete, Cancel in the
  `aqua_*` goldens. Without the fallback minimum they collapse to their padding.
- One lumina lib test builds wrapping text with an in-flow text child.
- `truncating_text_on_a_view_with_children_holds_its_text_width`, the test
  that pins the fallback.

No wrapping text on a view with children appears in lumina-ui. The underline
focus case exists in code but no test renders it. The button's icon path
already avoids the problem: it puts the label in a child leaf
(`button.rs`, "when icon present, text goes in a child").

## The missing primitive

A view's own text needs a taffy node of its own, so it is measured wherever it
sits: an **anonymous text leaf**, the counterpart of CSS's anonymous inline box.
When a view has both text and children, layout builds one extra leaf carrying
the text's `NodeContext`, as the view's first taffy child, and the text is laid
out, wrapped and drawn in that leaf's rectangle.

What it has to settle:

- **The leaf's box.** For the text to sit where it sits today, the leaf fills
  the view's content box: `flex_grow(1)`, `flex_shrink(1)`, stretched on the
  cross axis, and `overflow-x: hidden` when it truncates. Then a view whose
  children are all absolute (every case in use) lays out exactly as a leaf
  with the same text would.
- **In-flow siblings.** They lay out beside the leaf instead of on top of it.
  That changes what an in-flow child means today, but no view in either repo
  relies on the overlap.
- **Geometry lookups.** The text walks compute the text's rectangle from the
  view's layout (content box, above), and `measure_wrapped_runs` wraps a run
  at its node's content width. With a text leaf, all of them read the leaf's
  layout instead: a `view_to_text_node` map beside `view_to_node`, falling back
  to the view's node for a leaf view. When the leaf fills the content box the
  rectangles are identical, so only views with in-flow children draw
  differently. Hit testing and a11y keep the view's own bounds.
- **Incremental layout.** The leaf is keyed by its view's key, and reused and
  hashed like any other text node.

### Alternatives

- **Move the label into a child in the widget** (the gel button builds a label
  leaf, as its icon path does). Fixes the one real consumer in a few lines, but
  the engine keeps sizing text on a view with children differently, and nothing
  fails when a new widget does it.
- **Refuse text on a view with children** (a debug warning, or `child()` moving
  the text into a child). Moves the burden to every caller, and a warning isn't
  enforced.

**Recommendation:** the anonymous text leaf. It removes the last place where a
view's text isn't sized by the measure function, deletes the fallback minimum,
and makes a view's sizing independent of whether it has children. Then drop the
fallback test and add the table above as tests.

## How to verify

- The table above as unit tests in `view_tree_tests.rs`: every "with children"
  row matches its leaf row.
- A truncating gel button in a narrow row shrinks and truncates; the `aqua_*`
  goldens don't move (their buttons have room).
- A focused button in an underline-focus theme lays out the same width as the
  unfocused one.

## Resolution

The anonymous text leaf, built as recommended. In `src/layout/tree_helpers.rs`:

- `text_leaf_style` gives a view with laid-out text and children a leaf as its
  first layout child: `flex_grow(1)`, stretched on both self axes,
  `overflow-x: hidden` when its text truncates, and one line of minimum height
  for a single-line or empty run. The leaf carries the measure context; the
  view node carries none.
- `text_min_size` became `text_min_height`. The width fallback is gone; the
  view keeps its one-line-plus-padding minimum height, so a view with an
  explicit height below its line still grows to it, with children or without.
  A truncating view stays `overflow-x: hidden` itself: its min-content width is
  still its leaf's text, so without that it could not shrink.
- `text_insets` is the one answer to "where does this view's text lay out": its
  padding on a leaf, the leaf's rectangle otherwise. The three text walks and
  `measure_wrapped_runs` read it through `ViewTree::text_insets`, which looks
  the leaf up in `view_to_text_node`. On a leaf view the insets are the padding
  values, so every existing text placement is bit-identical.
- `PersistentNode::text_leaf` carries the leaf across rebuilds. A leaf is
  reused only while it is still a child of the node its view reuses
  (`Layout::parent`), so it can never be claimed twice, even under duplicate
  keys. The text-free builds (`set_root`'s, `patch_subtree`'s) size no text and
  make no leaves, so a `set_root` frees the leaves and the next text layout
  makes new ones; a text rebuild alone (new design tokens) reuses them.
  `patch_subtree` keeps the parent's leaf first in the child list it rewrites.
  All three builds free orphans through one `remove_orphaned_nodes`, which
  counts leaves as live.

The open questions, as settled:

- **The leaf's box** fills the view's content box, so a view whose children are
  all absolute lays out and draws exactly as the same view without them. Its
  three text walks were compared directly
  (`a_view_draws_its_text_where_it_would_without_absolute_children`).
- **In-flow children** lay out after the text, in the space it leaves; the
  text grows into whatever they don't take, so the view's `justify_content`
  has no free space to distribute. In a column the text takes the leftover
  height and `valign` places it there.
- **Grid** has no "fill the content box" placement that leaves the children's
  cells alone, so there the leaf is what CSS makes of text in a grid: an
  ordinary item, auto-placed into the first free cell and stretched across it.
  No grid view with text and children exists in either repo.
- **Unchanged:** a scroll container's own text does not scroll. Its leaf counts
  toward the content size; the walks still draw the text against the view's
  box, before the children's scroll offset.

Found while verifying the gel button, and fixed beside it: a run an ellipsis
cuts was aligned by its full width while shaped to its box, so a centered or
end-aligned label that truncated was drawn left of its box and clipped — wholly,
once its overflow passed half the box. That held for every truncating label
since the truncation fix let them shrink, children or not. It now aligns as a
box-wide run once it overflows, as CSS start-aligns an overflowing line
(`view_tree_text::aligned_width`).

Verified by `src/layout/text_leaf_tests.rs` (the table above, wrapping in the
leaf's width, in-flow, column and grid placement, leaf reuse and freeing), and
in lumina-ui by `a_truncating_gel_button_shrinks_in_a_narrow_row`,
`an_underline_focus_indicator_leaves_the_button_width_alone`, and the
`aqua_button_truncated` golden. No existing golden in either repo moves; the
`aqua_*` gel scenes render byte-identically before and after.
