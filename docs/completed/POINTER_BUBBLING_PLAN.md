# Pointer Bubbling

> **Status:** COMPLETE — landed on `main` 2026-09-17 (branch `pointer-bubbling`, with its
> lumina-ui and lumina-builder counterparts). Decisions 1–5 settled 2026-09-16, 6–7 on 2026-09-17.
> The system as built is documented in `docs/reference/EVENT_DISPATCH.md`.
> **Goal:** an event the view under the pointer does not handle reaches the ancestors that do.
> A tooltip, a hover style or a label never takes a click from the row it sits in. A press focuses
> the nearest focusable view, not whatever it hit.

## Problem

A pointer event goes to exactly one view: the capture holder, else the nearest *interactive* view
under the pointer, else the deepest one (`handle_pointer_event_internal`,
`src/layout/view_tree_events.rs:579-605`). A view counts as interactive if it has any handler,
interactive style, `user_data`, drag, pan or `hit_testable` (`View::is_interactive`,
`src/api/view.rs:1349`). A handler's `EventResult::Propagate` goes nowhere. Its documented meaning
is "Event was not handled, continue propagation" (`src/api/events.rs:183`,
`docs/reference/API_DESIGN_STANDARDS.md:257`), but nothing continues.

So any view with *something* on it is a dead end for every event it does not handle:

- **lumina-builder palette.** The tooltip on a widget's name (`palette.rs:385`) makes the name the
  click target. The row's `on_click` fires only from the padding after the word. Reproduced
  headlessly: a row whose word carries `Tooltip::new(..)` never fires on a click on the word.
- **Checkbox.** The box has hover and pressed styles and no `on_click`, and callers put `on_click`
  on the container (`lumina-ui/src/widgets/checkbox.rs:226`). Clicking the box itself does
  nothing. The builder inspector wraps checkboxes in `pointer_events_none` to work around a
  different half of this (`lumina-builder/src/inspector.rs:1250`), and it still fails on the box.
- **Focus on press.** Pressing focuses the hit view's own key without checking focusability
  (`view_tree_events.rs:644-650`). Every view is auto-keyed (`assign_auto_keys`,
  `src/layout/view_tree.rs:690`), so this always happens: pressing a plain label or a gap focuses
  it.
- **Keys reach only the focused view.** A pane's key handler dies whenever focus is on anything
  inside it. A tile in the lumina-ui image viewer has `on_click` (`library.rs:326`), which makes it
  focusable, so clicking one focuses the tile. The pane's arrows, Enter and Escape
  (`library.rs:186`) stop until something else is clicked. The focus walk (stage 1) does not fix
  this, because the tile *is* focusable. Key bubbling (stage 4) does.
- **Drag and drop.** A drag arms only if the hit view itself is a drag source
  (`view_tree_events.rs:655`). A drop lands only on the hit view itself
  (`find_drop_target_at`, `:1710`). A tooltip on a draggable row's label blocks both.

Nothing in the repo chose single-target dispatch. It is the one-step walk that finds a button when
its label is clicked (`find_interactive_ancestor`). Commit `840f00ae` (2025-12-29) made
`user_data` count as interactive so tooltip triggers got hover tracking, and that is what
turned every tooltip into a click absorber. Two completed docs record the behaviour as a
constraint to design around (`docs/completed/INTERACTIVE_GESTURE_TRANSITION_PLAN.md:93`,
`OVERLAY_KEYBOARD_DISMISS_PLAN.md:29`). Where someone did think about propagation, the engine
walks ancestors already: scroll and magnify (`find_scrollable_ancestor`,
`find_magnifiable_ancestor`) and pan's decline-and-yield (`yield_pan_to_next_ancestor`,
`:2080`).

## Prior art

Every toolkit that matters routes an event its target does not handle to that target's ancestors.
The differences are in *what a press claims*.

- **Retained native toolkits: the view that accepts the press owns the gesture.**
  - Qt: an ignored `mousePressEvent` goes to the parent; the widget that accepts it becomes the
    implicit grabber for the moves and release.
  - AppKit: `NSView`'s default `mouseDown:` forwards to the next responder, and the view that
    handles it receives the drags and the up.
  - UIKit: a touch sequence stays with its hit-test view, and responders forward what they do not
    handle.
  - GTK4: capture, target and bubble phases, and a gesture that claims a sequence owns it.
  - Jetpack Compose: an Initial pass parent to child, a Main pass child to parent, and consumption
    flags.
  - Tooltips in all of these are properties of the control, never a view in the way.
- **DOM: every event type bubbles on its own.** `pointerdown`, `pointerup` and `click` each bubble
  independently. `click` targets the nearest common ancestor of the down and up targets. A
  text input inside a clickable `div` fires the div's `click`, and apps stop that with
  `stopPropagation`.
- **Flutter / SwiftUI: only views that handle the event compete for it.** Raw pointer events go to
  everything under the pointer. A tap is won by the innermost tap recognizer, so a hover region
  cannot take one.
- **Hover is a chain everywhere.** DOM `:hover` and `mouseenter`, Flutter `MouseRegion`, AppKit
  tracking areas, GTK4 motion controllers: moving from a container onto its child leaves the
  container hovered.
- **Keys bubble from the focused view.** DOM `keydown`, Qt ignored `keyPressEvent`, the AppKit
  responder chain, GTK4 key controllers, Flutter `Focus.onKeyEvent` returning `ignored`, and
  Compose `onKeyEvent` all do.
- **Focus on press walks up.**
  - The web focuses the nearest focusable ancestor of the pressed element, or blurs to the body if
    there is none.
  - Qt walks up to the first widget whose focus policy includes `ClickFocus`, and leaves focus
    alone if there is none.
  - AppKit leaves the first responder unchanged when the clicked view refuses it.

## The audit

The consumers were audited across lumina-ui, lumina-builder and lumina-devtools. lumina-devtools
has no view code. This is what decides the rules below.

- **`.on_click(Fn())` always consumes** (`src/api/view.rs:2046`). Every other handler returns what
  its closure returns.
- **Text fields consume the press but have no `on_click`**
  (`lumina-ui/src/widgets/text_input.rs:934`, `text_area.rs:687`, `number_input.rs:955`). Under
  per-kind bubbling, the synthesised click would leave the field. The builder's tree-rename field
  sits in a `tree_view` row whose click commits the rename (`lumina-builder/src/tree_panel.rs:299`).
  Placing the caret would end the rename.
- **`number_input`'s steppers have only `on_click`** (`number_input.rs:726,739`). A press on one
  would bubble into the field's `on_pointer_down`, which starts editing and captures the pointer.
- **Capture holders return `Propagate` from moves as a matter of course.** This covers slider,
  split view, table resize, xy pad, colour picker, and the inspector and profiler resize handles.
  Harmless today, because nothing receives a propagated event.
- **Many things get better, and some workarounds can be deleted:**
  - checkbox boxes, the palette, `ContextMenu` over interactive descendants
  - radio and toggle's duplicated click handlers (`radio.rs:409,453`, `toggle.rs:339,386`)
  - the builder inspector's `pointer_events_none` checkbox wrappers
- **Menu submenu hold timers rely on hover targeting the innermost view** (`menu.rs:1522-1540`).
- **Keys (if they bubble):**
  - A `scroll_view` viewport sits between a list's rows and the list's own key handler, and
    consumes arrows whenever it can scroll (`scroll_view.rs:696`). The lumina-ui image viewer's
    library pane has the same shape (`library.rs:166`).
  - `text_input` propagates keys it maps to no edit (`text_input.rs:1310`): Escape, Space,
    letters. It also propagates Up/Down, which the builder's screen-rename list would then act on
    mid-rename (`workspace.rs:2072`).
  - Lists and the library consume Escape even with nothing to clear (`list.rs:572`,
    `library.rs:201`). The lumina-ui runner suppresses app-level Escape and system back whenever
    the tree consumed it (`lumina-ui/src/app.rs:1625`).

## Design

### The hit path

Every pointer dispatch starts from the **hit path**: the deepest view under the pointer
(`node_at`, which already honours `pointer_events(false)`, inert subtrees, transforms and scroll
offsets), then its ancestors up to the root. One helper builds it (`hit_path`, over
`path_to_root`) as a `Vec<ViewId>` in O(depth) from the `view_paths` index. One short allocation
per event does not justify a `smallvec` dependency. The `find_*_ancestor` queries are walks along
the same path. `interactive_view_at` stays for callers that want it, such as hover in
stage 1 and lumina-ui's `scroll_view` test, but no dispatch uses it.

### A press claims the sequence (decision 1)

On `Down`, walk the hit path from the deepest view up. At each view:

1. If it has `on_pointer_down`, call it. `Consume` or `ConsumeAndCapture` makes this view the
   **press owner**, and the walk stops. `ConsumeAndCapture` captures as today.
2. Otherwise, if it has any click-family handler (`on_click`, `on_double_click`,
   `on_context_menu`) or is a drag source, it **claims** the press and becomes the owner. The walk
   stops, even if step 1 ran and propagated.
3. Otherwise continue to the parent.

A view with none of these is transparent to presses. That covers a label, a tooltip trigger, a
hover-styled box, and a scroll viewport whose only handler is `on_scroll`. If the walk reaches the
root, there is no owner. The press still focuses (below) and still arms pan (unchanged).

This is Qt and AppKit's rule in lumina's vocabulary. It settles the audit's two hard cases with no
consumer changes:

- A text field consumes its press, so it owns the press and its click never reaches the row.
- A stepper has `on_click`, so it claims its press before the field's `on_pointer_down` sees it.

**What the owner gets:**

- **Pressed state.** It goes to every view on the hit path from the deepest view up to and
  including the owner, plus each one's `pressed_delegates`. The checkbox box and its container
  both depress, as DOM `:active` does along the chain. Views above the owner do not.
- **`on_pointer_up`.** It goes to the owner. If the owner returns `Propagate`, it bubbles to the
  owner's ancestors that have `on_pointer_up`.
- **Click synthesis.** It runs if the release point is inside the owner (press-drag-cancel,
  unchanged in spirit), in today's order:
  1. **Context menu**, secondary button only.
  2. **Double-click**, if `click_count >= 2`.
  3. **Click**, **primary button only**. Today a right-click whose `on_context_menu` does not
     consume falls through to `on_click` (`:757-803`). Under bubbling that would carry right-clicks
     up through every row, so it is fixed here, matching DOM `click`.

  Each kind starts at the owner. If the owner returns `Propagate` or lacks that handler, the event
  bubbles to the owner's ancestors that have it. The first kind consumed ends synthesis.

  **An owner that consumed the press keeps the click.** When the owner took the press by
  consuming `on_pointer_down`, its click is delivered to the owner alone and never bubbles. A text
  field has no `on_click`, so without this its click would reach the row it sits in, and the
  field's consumed press would settle nothing. An owner that only *claimed* the press, by having
  click handlers, bubbles what they propagate. The owner records which of the two it is
  (`PressOwner::consumed_press`), and the record survives rebuilds with the owner.
- **Capture is exclusive.** A captured view receives every move and up, and they do not bubble,
  whatever the handler returns. A press that arrives during capture (a second button) goes to the
  holder alone. Capture is an explicit claim, and the capture holders the audit
  found return `Propagate` from moves as a matter of course. A drag's moves reaching the canvas
  behind it would be a regression for nobody's benefit.

**Uncaptured moves** go to the deepest view with `on_pointer_move` on the hit path, and bubble on
`Propagate`.

**A release always ends the press**, including one outside every view (off the window's content):
pressed state clears and the owner is dropped. A new press first clears whatever the last one left
pressed. The keys a press marked are recorded (`PressFeedback`), so ending it clears exactly those.

**Return value.** `handle_pointer_event` returns `true` if any handler on any walk consumed, or a
drag or pan armed. That is today's contract, widened to the walk.

### Focus on press (decision 2)

On `Down`, walk the hit path for the first view where `is_view_focusable` holds, and focus it. This
is the same predicate Tab traversal uses. It is independent of the press owner: pressing a
non-focusable tile focuses the focusable pane around it.

If no view on the path is focusable, focus is left unchanged, as in Qt, AppKit and GTK. The web
blurs to the body instead. `set_focus_visible(false)` stays.

### Drag and drop

- **Drag source.** A drag source is a press claimant (rule 2 above), so a drag arms on the press
  owner if it is a source. Pressing a button inside a draggable row clicks the button and does not
  drag the row. Pressing the row's label drags the row, which fixes the palette.
- **Drop target.** The drop target is the first view on the hit path whose `DropTarget` exists and
  accepts the payload, skipping the source's own subtree. A drop onto a label inside a drop zone
  reaches the zone.

### Pan and scroll

- **Pan.** `arm_pan` already walks ancestors. It starts from the deepest hit view instead of the
  interactive one, and nothing else changes.
- **Magnify** keeps its nearest-handler rule, built on the hit path.
- **Scroll walks the hit path** (`INTERACTIVE_GESTURE_FOLLOWUPS_PLAN.md` §7, decision 5): the
  event goes to each scroller from the deepest up until one consumes. Only a scroller that
  declines passes it on, so the result is still `Consumed`, `Declined` (some scroller saw it) or
  `NoTarget` (none did), which the touch layer arbitrates on.
- **A gesture latches onto the scroller that took it** (decision 6). The walk runs for a gesture's
  `Started`, for any event with no phase (a mouse wheel), and for moves while nothing has taken
  the gesture yet. The first scroller to consume a finger's `Started` or `Moved` becomes the latch.
  The gesture's later moves, its `Ended` or `Cancelled`, and the OS momentum after it go to the
  latch alone, and a decline there is final. So a fling that runs a list out stops at the list, and
  the next gesture scrolls the page. The latch is held by key on the tree (`scroll_latch`), so it
  survives rebuilds. A gesture in flight routes to the tree that holds its latch, wherever the
  pointer has gone. A new gesture releases every tree's latch before routing, and a momentum
  `Ended` releases it too. §2's sheet hand-off is untouched: a latched list pinned at its edge
  still declines, and the waiting pan takes the drag.
- **The walk ends at an armed pan's view.** A drag the scrollers below a sheet's body pan declined
  belongs to that pan, not to a scroller behind the sheet (the runner's root wrapper included).
- **`Style::contain_scroll`** ends the walk at its view (decision 7): CSS `overscroll-behavior:
  contain`, for a modal body, a map or an editor. It works on any view, not only a scroller, so a
  container can contain the scrollers inside it.
- **Consumers.** A scroller joins the chain by returning `Propagate` when it cannot move in the
  event's direction, as lumina-ui's `scroll_view`, `table`, `tree_view` and the runner's root
  wrapper do. Canvases and zoomable panes consume everything, which leaves them
  contained without a flag.

### Hover (decision 3)

- **Hover becomes the hit path's interactive views.** `on_mouse_enter` and `on_mouse_leave` fire
  per view as the pointer crosses into or out of that view's subtree, as DOM `mouseenter` does.
  Moving from a container onto its child fires the child's enter and no container leave. Leaves
  fire before enters, deepest first; enters fire outermost first. A move into another tree (an
  overlay) fires the leaves of the whole path in the tree that owns it, at any overlay depth.
  Every hovered view with a reveal highlight tracks the pointer.
- **`hover_style`** applies to every hovered view on the path. A draggable row keeps its lift under
  its label, and a list row keeps its highlight over a trailing button.
- **The cursor** is `ViewTree::hovered_cursor`: the deepest cursor set on the path from the
  deepest hovered view to the root, as CSS `cursor` inherits. A non-interactive view below the
  deepest hovered one does not count; it never has, and a view that asks for a cursor is one the
  pointer interacts with. `platform_output` and the renderer both read it.
- **What changes underneath.** `InteractionContext`'s single hovered key becomes an ordered path
  (`hover_path`, `set_hover_path`). `hovered()` keeps returning the deepest key, for tooltips and
  the overlay resolver, `is_hovered(key)` answers for the whole path, and `set_hovered` hovers a
  path of one.
- **Menu submenus change with it.** A submenu's end of its hold is its container, not its rows:
  the container is entered once when the pointer arrives anywhere in the submenu and left once
  when it leaves, so rows keep only their highlight and their own submenu. Under single-target
  hover a row's leave onto a separator scheduled a close that nothing cancelled. A nested submenu
  lives in a tree of its own, so entering it leaves every enclosing submenu's container; its hold
  carries the enclosing holds (`HoverHold::within`), and holding or releasing it does the same to
  them. The timer asymmetry decided in lumina-ui's `THEME_TIMING_PLAN.md` is kept.

### Keys (decision 4)

- **Keys go to the focused view, then bubble** through its ancestors' `on_key_down` / `on_key_up`
  until one consumes. A `Char` bubbles through `on_key_down` like the key that typed it. Tab and
  arrow focus groups keep their places ahead of the handlers.
- **Space/Enter activation follows the key handlers.** A Space or Enter that nothing consumed
  activates the focused view: a click that bubbles from it. Activation used to run first; a DOM
  element's activation behaviour follows `keydown`, and the library shows why: the tile clicks to
  select and the pane opens on Enter, so activation first re-selected the tile and the pane never
  opened. An ancestor that gives Enter or Space a meaning now pre-empts a focused descendant's
  activation, as `preventDefault` on `keydown` does, so such handlers consume only when they did
  something.
- **IME events do not bubble.** Composition belongs to the editor.
- **Consumer migrations the audit makes necessary.** They land in the same stage, before the
  engine change is merged anywhere else:
  - **Text editors consume every key they gave meaning to.** That includes the `Down` of a key
    that produced text (Space, letters), so an ancestor never sees a typed key; `Key::is_character`
    is the one definition of such a key, and lumina-ui's `types_character` adds "without Ctrl or
    Cmd". Single-line fields also consume Up and Down, moving to the start and end, as single-line
    fields on macOS do. The builder's screen-rename list stops changing screens mid-rename.
    `number_input` consumes Escape only while editing.
  - **Keyboard scrolling in `scroll_view` becomes a fallback.** A list, virtual list or library
    that owns navigation turns the viewport's key handling off (`keyboard_scroll(false)`, passed
    through `virtual_list`), and scrolls through scroll-into-view on its selection as it already
    does. This is the web's model, where arrows scroll only if no handler consumed them. Turning
    it off also drops the viewport's key handler, which made the viewport a stray Tab stop.
  - **Escape consumes only when it did something.** List and library propagate Escape with nothing
    selected, as table already does (`table.rs:546`), so app back still works. The library's
    Enter/Space open only a selection, so a focused tile's Space still selects it, and the menu
    bar's Escape closes only an open menu.
  - **The builder's tree rename cancels on Escape**, through a wrapper around the field that the
    field's propagated Escape now reaches (its comment described the wrapper before it existed).
  - **lumina-ui `APP_RUNNER.md` gains one sentence:** "the tree consumed it" now includes ancestor
    handlers.

### Accessibility activation

`dispatch_click` bubbles from the view it is given, like a synthesised click. When this plan was
written AccessKit actions were queued and never drained; that was out of scope here, and was fixed
afterwards (see Found alongside).

## Staging

Each stage leaves lumina, lumina-ui and lumina-builder green together. The engine commits land on
lumina `main` with their consumer changes in the sibling repos.

1. **Hit path + press claiming + click synthesis + pressed chain + primary-only click + focus
   walk + drag source / drop target.** Engine tests are migrated to the new rules (list below).
   lumina-ui and lumina-builder then delete their workarounds:
   - radio and toggle duplicate handlers
   - builder inspector `pointer_events_none` checkbox wrappers
   - the palette needs nothing
2. **Scroll chaining on `Declined`** (decision 5).
3. **Hover path, cursor inheritance, and the menu hold-timer rework** (decision 3).
4. **Key bubbling, with its consumer migrations** (decision 4).
5. **Docs.**
   - `docs/reference/EVENT_DISPATCH.md` describes dispatch as built, and `EventResult`'s rustdoc
     summarises propagation for readers of the API docs.
   - `API_DESIGN_STANDARDS.md` stays true, finally.
   - lumina-ui `docs/reference/UX_PATTERNS.md:428` and `API_REFERENCE.md:152` are rewritten.
   - Completed plans are left as the history they are.
   - Comments the audit found stale:
     - lumina-ui `glass_workshop/canvas.rs:423`
     - `rotatable.rs:33`
     - `layout/composition.rs:349`
     - `list.rs:521`
     - image viewer `library.rs:166`
     - lumina-builder `tree_panel.rs:262`, which describes an Escape wrapper that does not exist

## Tests

**Engine, new** (`src/layout/view_tree_events.rs`):
- a tooltip-wrapped (`user_data`-only) child inside an `on_click` row: a click on the child fires
  the row
- a hover-styled child inside an `on_click` container: a click on the child fires the container,
  and both carry pressed state during the press
- a text-field-shaped child (`on_pointer_down` → `ConsumeAndCapture`, no `on_click`) inside an
  `on_click` row: the row's click does not fire
- a button (`on_click`) inside a view with `on_pointer_down` → capture: the button's click fires,
  and the ancestor's `on_pointer_down` is never called
- a child `on_click_event` returning `Propagate` inside an `on_click` parent: both are called,
  child first
- a right-click on an `on_click` view with no context menu handler: no click
- release outside the owner: no click; release inside the owner but on a sibling of the hit view:
  click
- a captured view whose move returns `Propagate`: its ancestor's `on_pointer_move` is not called
- a press on a non-focusable child of a focusable pane: the pane is focused; a press on a path with
  nothing focusable: focus unchanged
- a drag source row with a tooltip label: a press on the label and a move past the threshold start
  the row's drag; a button child inside a drag source row: clicks, no drag
- a drop on a label inside an accepting zone: the zone receives it
- stage 2 (`src/layout/scroll_chaining_tests.rs`): a scroller pinned at its edge hands a new
  gesture to the outer one; a latched gesture, its momentum and its end stay with its scroller; a
  wheel chains per event; containment and an armed pan end the walk; the latch follows its tree
  under an overlay, is released by a new gesture in another tree, and survives a rebuild
- stage 3 (`src/layout/hover_path_tests.rs`): container → child fires child enter and no
  container leave, and back leaves only the child; enters outermost first, leaves deepest first;
  siblings leave then enter under a parent that stays hovered; the container's hover spring aims
  at its hover style; every hovered reveal is lit; the cursor inherits; a move into an overlay
  leaves the whole path
- stage 4 (`src/layout/key_bubbling_tests.rs`): an ancestor `on_key_down` receives a key the
  focused child propagates; a consumed key stops; key ups and characters bubble; an ancestor
  that consumes Enter pre-empts the focused click; an unconsumed Space activates the focused view
  and activation bubbles; IME does not bubble

**Engine, migrated.** The `view_tree_events.rs` and `view_tree_hit_test.rs` tests the audit listed
as pinning single-target behaviour are rewritten, not deleted. Most place a button directly under a
plain root and pass unchanged. The ones that change meaning:
- `pointer_down_sets_focus`, `focus_change_fires_on_focus_callback`: the focused key is now the
  focusable view
- `pointer_move_sets_hover` and the enter/leave tests (stage 3)
- `key_*_dispatched_to_focused_view` (stage 4)
- `find_interactive_ancestor_*` and `interactive_view_at_*`: kept, now documented as hover-only

**lumina-ui:**
- runtime shape (`app.rs`, real touch through the runner's root wrapper): a drag on a list at its
  end scrolls the page; a drag that runs a list out does not
- `table`, `tree_view`: pinned at the top, an upward scroll declines and a downward one scrolls
- `checkbox`: a press on the box toggles
- `number_input`: a stepper click steps without starting an edit
- menu (stage 3): the submenu stays open while the pointer crosses from a row onto its
  separator; a nested submenu holds the submenu it opens from, and leaving the innermost for
  nothing closes the chain
- list: arrows navigate after clicking a row, and Escape with no selection reaches app back
  (stage 4)
- image viewer: clicking a tile then pressing Enter opens it, and arrows move the selection
  (stage 4, with the library's viewport key handling off); Escape with nothing selected is not
  the library's
- text input (stage 4): a typed key and its character never reach the field's ancestors; Up and
  Down move a single-line caret to its ends; Escape passes through

**lumina-builder:**
- palette: a click on the name adds the widget
- tree rename: a click in the field does not commit it; Escape in it cancels (stage 4)
- screen rename: Up/Down do not change screens (stage 4)

## Decisions

All settled 2026-09-16, each asked separately.

1. **A press claims its sequence (Qt/AppKit), or every event kind bubbles on its own (DOM).**
   **Decided 2026-09-16: claims.** It settles the text-field-in-row and stepper cases with no consumer code.
   It matches every native toolkit. It keeps press-drag-cancel on the view that was pressed. The
   DOM rule would need `stopPropagation`-style consumption added to every field, slider and
   divider.
2. **A press with nothing focusable on its path: leave focus, or clear it.**
   **Decided 2026-09-16: leave** (Qt, AppKit, GTK). Clicking a label next to a focused text field keeps the
   caret. The web clears.
3. **Hover becomes a path in this plan.** **Decided 2026-09-16: yes, as stage 3.** It is the same
   single-target defect and every toolkit models hover as a chain. It is staged separately because
   menu timers depend on today's rule.
4. **Keys bubble in this plan.** **Decided 2026-09-16: yes, as stage 4, with its migrations.** It is the
   largest behaviour change, and the audit's high-risk items are all keys. It fixes pane handlers
   dying when focus is on a child, which is why lumina-ui routes Escape through app shortcuts
   today.
5. **Scroll chaining on `Declined` folds in.** **Decided 2026-09-16: yes, as stage 2.** The follow-ups plan
   already chose this, and with a hit-path walker it is a loop.
6. **Scroll chains per event, or latches per gesture.** **Decided 2026-09-17: latches.** Browsers
   and AppKit latch: a fling that reaches the end of an inner list stops there. Handing off
   mid-gesture (Android nested scrolling) would have to reroute `Ended` and momentum to the outer
   scroller, and it contends with §2's hand-off to a sheet's pan. A wheel with no phases still
   chains per event.
7. **The containment knob lands with chaining.** **Decided 2026-09-17: yes.**
   `Style::contain_scroll`, default chaining.

## Found alongside

Not part of this plan. All four were resolved on 2026-09-17, after it landed.

- **`on_drag_start`'s return value was ignored**, although its doc said `Propagate` cancels the
  drag. *Resolved:* `Propagate` declines the drag at its threshold and the press carries on as an
  ordinary press (`docs/reference/EVENT_DISPATCH.md`, Drag and drop).
- **AccessKit actions were queued and never drained**, and no node advertised `Click`.
  *Resolved:* actions are performed and the tree is published on both render paths
  (`EVENT_DISPATCH.md`, Assistive technology actions).
- ~~**`is_interactive` does not include `scroll_timeline`**, although
  `SCROLL_TIMELINE_PLAN.md` D9 says it does.~~ *Not a defect:* that plan had already withdrawn D9
  in its as-built notes, which this entry missed. A timeline must not count as interactive, since
  interactivity decides hover.
- **A blocking overlay cleared hover without firing `on_mouse_leave`.** *Resolved:* it fires the
  leaves of what was hovered under it (`EVENT_DISPATCH.md`, Hover).
