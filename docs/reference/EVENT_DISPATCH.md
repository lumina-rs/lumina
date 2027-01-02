# Event Dispatch

How an input event finds the handlers that see it. The code is
`src/layout/view_tree_events.rs`; the tests that pin each rule are named at the end.

Every rule below is a walk along one of two paths:

- **The hit path**: the deepest view under the pointer (`node_at`, which honours
  `pointer_events(false)`, `hit_slop`, inert subtrees, transforms and scroll offsets), then its
  ancestors up to the root (`hit_path`, `path_to_root`).
- **The focus path**: the focused view, then its ancestors.

An event reaches a view, and if that view has no handler for it or its handler returns
`EventResult::Propagate`, the walk continues to the parent. Any other result stops it. A view's
`event_filter` runs whenever the event reaches that view.

Overlay layers are separate trees. Pointer and scroll events route to the frontmost layer under the
pointer (or stop at a blocking one) before any walk begins, and keys go to the topmost
focus-trapping layer first.

## Pointer capture

`EventResult::ConsumeAndCapture` gives one view every later move and release of the sequence, and
none of them bubble, whatever the handler returns. Capture is an explicit claim: a drag's moves
must not drive whatever sits behind the dragged thing. A press that arrives during capture (a
second button) goes to the holder alone. A release always ends capture.

## Presses

A press walks the hit path from the deepest view up. The first view that either

1. returns anything but `Propagate` from `on_pointer_down`, or
2. has a click-family handler (`on_click`, `on_double_click`, `on_context_menu`) or is a drag
   source

becomes the **press owner** and the walk stops. A view with none of these is transparent to
presses: a label, a tooltip trigger, a hover-styled box, a scroll viewport. A press nothing claims
has no owner.

The owner receives the release and the synthesized click, as the widget that accepts a press does
in Qt and AppKit. That settles the two shapes single-view dispatch got wrong:

- A text field consumes its press, so it owns the press and a click never reaches the row around
  it.
- A stepper inside a number field has `on_click`, so it claims its press before the field's
  `on_pointer_down` sees it.

While the press is held, every keyed view from the deepest view up to and including the owner is
pressed, with its ripple, as `:active` applies along the DOM's chain; with no owner, the whole path
is. A part beside the path (a slider's thumb, while the press is on its track) shows the press by
following its interaction group, below. A new press first clears what the last one left pressed, and a release
anywhere, even outside every view, ends the press.

## Releases and clicks

`on_pointer_up` goes to the capture holder, else to the owner and then up the owner's ancestors,
else (no owner) along the hit path at the release point.

A click is synthesized only if the release lands inside the owner (its view is on the release's hit
path). In order, the first that some handler consumes ends synthesis:

1. **Context menu**: the secondary button, or Ctrl + primary on macOS.
2. **Double-click**: `click_count >= 2`.
3. **Click**: the primary button only. A right-click no context menu handled never climbs through
   clickable rows.

Each starts at the owner and bubbles up the owner's ancestors, **unless the owner consumed the
press in `on_pointer_down`**: then the sequence is the owner's alone and its click does not bubble.
Without that exception a text field, which has no `on_click`, would pass its click to the row it
sits in. An owner that only claimed the press passes on what its click handlers propagate. The
owner remembers which it is (`PressOwner::consumed_press`) across rebuilds.

`ViewTree::dispatch_click`, the entry point for activating a view programmatically (accessibility
actions, tests), bubbles from the view it is given the same way.

## Moves

A captured move goes to the holder alone. Otherwise it goes to the deepest view on the hit path with
`on_pointer_move` and bubbles on `Propagate`.

## Hover

Hover is the hit path's **interactive** views (`View::is_interactive`), deepest first, stored on
`InteractionContext` as a path of keys. `hovered()` is the deepest; `is_hovered(key)` is true for
every view on the path, so `hover_style` and hover springs apply to all of them. A row keeps its
highlight while the pointer is on its trailing button.

## Interaction groups

Hover, press and focus go to the views on a path, and a state style reads the state of the view it
is set on. A part of a control that sits beside the path rather than on it gets none of them: a
checkbox's box is not focused when Tab lands on its row, and is neither hovered nor pressed while
the pointer is on the row's label. `View::interaction_group()` marks the view that takes the input,
and a descendant's `follow_group(state)` makes that descendant's style for `state` read the nearest
group above it instead of itself, which is CSS's `.row:focus-visible .box`. Dispatch is unchanged:
only where a state style looks differs, through `InteractionContext::in_state(key, state)`, and the
follower's spring for the state still runs on the follower's own transition. A group is interactive,
so it is on the hover path whether or not it has a handler. A state that is not followed stays the
view's own, and a follower with no group above it never enters the followed state.

`on_mouse_enter` fires when the pointer crosses into a view's subtree and `on_mouse_leave` when it
crosses out, as DOM `mouseenter` does: moving from a container onto its child enters the child and
leaves nothing. Their results are ignored; they never propagate. On each move, leaves fire before
enters, leaves deepest first and enters outermost first, so a handler pair that schedules on leave
and cancels on enter sees a crossing between two views as schedule-then-cancel.

A move into another tree (an overlay) fires the leaves of the whole old path in whichever tree owns
it, at any overlay depth, before the new tree enters. A blocking overlay fires the leaves of what was
hovered under it, on the move that reaches it or on a press or release that arrives without one.

Every hovered view with `reveal_color` tracks the pointer.

**The cursor** is `ViewTree::hovered_cursor`: the deepest cursor set on the path from the deepest
hovered view to the root, as CSS `cursor` inherits. A non-interactive view below the deepest hovered
view does not count. `platform_output` and the renderer both read it, and `platform_output` puts
`InteractionContext::cursor_override` (set during a drag) ahead of it.

## Focus on press

A press focuses the first view on the hit path that `is_view_focusable` accepts (the predicate Tab
traversal uses), independent of the press owner: pressing a non-focusable tile focuses the pane
around it. With nothing focusable on the path, focus is cleared, as a click on a page's background
blurs its field: on a phone that is how a tap outside the field dismisses the keyboard. Focus
changes before any press handler runs, and a press hides the focus ring. A press on the editable
view that already has focus asks for the soft keyboard again (`PlatformOutput::ime_summon`,
`InteractionContext::request_ime_summon`), since a keyboard can be dismissed by its own key without
the field losing focus; the web driver shows it at the release, inside the tap's user activation.

## Drag and drop

A drag arms only on the press owner, if it is a drag source, and only for the primary button: a
button inside a draggable row clicks, and the row's label drags the row. The drop target is the
first view on the hit path, outside the source's own subtree, whose `DropTarget` accepts the
payload, so a drop on a label inside a drop zone reaches the zone.

`on_drag_start` runs when the pointer crosses the drag threshold, before that move enters any target.
Returning `Propagate` declines the drag, as cancelling DOM `dragstart` does: there is no drag, the
capture the drag took is released (a capture the source took on its own press stays), the move is
dispatched as an ordinary move, and the release clicks as usual. On touch, a pending drag has
already claimed the gesture from the scroll and pan arbitration, so a declined drag continues as a
press there too.

## Pan gestures

A pan is not a press handler. On a primary press the engine arms the nearest pan on the hit path
whose edge filter matches (`arm_pan`, from the deepest view), and the owner's press proceeds
untouched. If the pan's `Begin` is accepted once its threshold is crossed, it steals the sequence:
capture moves to the pan view and the owner's press is cancelled, so no click fires.

## Scroll

A scroll walks the scrollers (`on_scroll`) on the hit path from the deepest up until one consumes.
The result is a `ScrollDelivery`: `Consumed`; `Declined` (some scroller saw it and propagated, so
the touch layer keeps the sequence); or `NoTarget`.

- **A gesture latches onto the scroller that takes it.** The first scroller to consume a finger's
  `Started` or `Moved` becomes the tree's `scroll_latch`, held by key. The gesture's later moves,
  its `Ended` or `Cancelled`, and the OS momentum after it go to that scroller alone, and a decline
  there is final. A fling that runs a list out stops at the list; the next gesture can scroll the
  page. A momentum `Ended` or a `Cancelled` releases the latch, a new gesture releases every tree's
  latch before routing, and a gesture in flight routes to the tree holding its latch wherever the
  pointer has gone.
- **A wheel with no phases** (`ScrollPhase::Unknown`) never latches and walks on every event.
- **The walk stops at a view with `Style::contain_scroll`** (CSS `overscroll-behavior: contain`),
  scroller or not.
- **The walk stops at the view of an armed pan.** A drag the scrollers below a sheet's body pan
  declined belongs to that pan, not to a scroller behind the sheet.

A scroller joins the chain by returning `Propagate` when it cannot move in the event's direction,
judged on its clamped offset.

## Magnify

A pinch goes to the nearest view on the hit path with `on_magnify`.

## Keys

In order:

1. Escape cancels an active pan or drag.
2. Tab moves focus, in the web's `tabindex` order: views with a positive `tab_index` first, lowest
   first, then every other focusable view in tree order. A negative `tab_index` takes a view out
   of the order.
3. Arrows move focus within a focus group.
4. The key goes to the focused view's `on_key_down` (`on_key_up` for a release), then bubbles
   through its ancestors until one consumes it, as DOM `keydown` does. A `Char` bubbles through
   `on_key_down` like the key that typed it.
5. A Space or Enter nothing consumed **activates** the focused view: a click that bubbles from it.

### Overlay layers

A layer says how the keyboard reaches it (`OverlayFocus`):

- **`Trapped`** (a modal): the topmost such layer gets every key, before step 1, and its tree runs
  the steps above. Nothing beneath it is reachable. An Escape it declines closes it.
- **`InTabOrder`** (a toast stack, a popover that is not modal): its focusable views are stops in
  step 2, where the view that registered the layer sits in the tree (the view whose key is the
  layer's), and after every other stop when no view has that key. A view focused in the layer
  gets steps 3 to 5 in the layer's tree.
- **`Unreachable`** (a tooltip, a menu driven from its trigger), the default: Tab never enters,
  and a view in it receives no key.

Activation follows the handlers, as a DOM element's activation behaviour follows `keydown`. An
ancestor that gives Enter or Space a meaning pre-empts a focused descendant's activation, so such a
handler consumes only when it acts: a library pane opens its selection on Enter, and with nothing
selected lets the focused tile's Space select it.

IME events go to the focused view only; composition belongs to the editor.

The tree's return value, which apps use to decide whether their own Escape and back should run, is
true if any handler on the path consumed. A widget that gives a key no meaning must propagate it.
Text editors are the other side of that: they consume the `Down` of a key that types a character
(`Key::is_character`, without Ctrl or Cmd), whose text arrives as a separate `Char`, so a typed key
never reaches a pane's shortcuts.

## Assistive technology actions

On desktop, iOS, and Android, AccessKit (`accesskit_winit` on desktop/iOS and `lumina-android-platform`'s `accesskit_android::InjectingAdapter` on Android `NativeActivity`) delivers a screen reader's requests. `AccessibilityBridge` queues each one and asks the window for a redraw. The next animated frame (`animated_view_tree`) drains the queue after layout, performs each action, and then publishes the tree (`Frame::sync_accessibility`).

- **Node ids come from view keys** (`node_id_for`), scoped by the layer the view belongs to, so they
  survive the rebuilds that replace every `ViewId` and two trees can repeat a key without colliding
  (AccessKit rejects an update whose nodes share an id). A request resolves by that layer and key
  against the current trees, so a request sent against a tree that has since rebuilt — as a
  resolver's layers are every frame — still reaches the view in its place. A request for a node no
  longer present is dropped. The tree is re-sent after input, after any rebuild, and every frame a
  layer is open (a resolver builds its layers afresh, so no counter can say whether they changed).
- **Nodes advertise what they answer** (`advertise_actions`): Click for a view with `on_click` (and editable `TextField`s, so VoiceOver `accessibilityActivate` starts editing), Focus for a view `is_view_focusable` accepts, SetValue and SetTextSelection for editable attributes (`read_only` when non-editable), ScrollUp/ScrollDown/ScrollLeft/ScrollRight for views with `on_scroll` (for iOS VoiceOver three-finger `accessibilityScroll:`), and explicit non-auto view keys as `author_id` (UIKit `accessibilityIdentifier` / `AXIdentifier` / `AutomationId`). Screen readers offer only advertised actions.
- **Editability is derived, not declared.** An `on_ime` handler is the channel SetValue and
  SetTextSelection arrive on, so registering one makes the view editable (`View::on_ime`); an
  `ime_content` declaration makes it multiline or a password in the same way. A view that publishes
  itself uneditable refuses both even with a handler: what the tree publishes governs.
- **A password publishes bullets, never its text.** `ImeContentKind::Password` makes the node an
  `AkRole::PasswordInput` whose value is one bullet per character (`published_value`), so a reader
  can count the characters while the text, which the accessibility bus would carry to any process
  that can read it, stays home.
- **Stepping rides the arrow keys.** Increment and Decrement press the key the control already
  answers (`dispatch_key`, vertical arrow first: a spin button answers the horizontal ones with its
  caret). A control operable from the keyboard therefore needs nothing more to be operable from a
  screen reader, and one that is not operable from the keyboard advertises neither.
- **Reveal is a request, not an action the tree performs.** `ScrollIntoView` records the target's
  key (`ViewTree::take_reveal_request`); the frame loop drains it and scrolls, because scroll
  position belongs to whoever drives it — an app's signals, or lumina-ui's scroll registry, which
  its runner adjusts through `reveal_delta` and `scroll_ancestors_of_key`. Only a view with a scroll
  container above it advertises the action.
- **Numeric controls report a number, not a string.** `View::a11y_number(value, min..=max)` sets
  what a platform announces as a proportion; a `Role::ProgressBar` without one is announced as
  *indeterminate*.
- **Performing** (`ViewTree::perform_accessibility_action`): Click activates like Space or Enter
  (`dispatch_click`, bubbling) and, on an editable focusable view, focuses it and requests an IME
  summon so VoiceOver double-tap opens the soft keyboard; Focus moves focus with the ring shown,
  only to a view that takes focus; SetValue delivers `ImeEvent::ReplaceRange` over the value the
  view's attributes report; SetTextSelection maps AccessKit `TextRun` positions back to real-text
  byte offsets (mapping a password's bullets by grapheme index) and delivers
  `ImeEvent::SetSelection`; Scroll dispatches a synthetic phaseless `ScrollEvent` along the scroll
  container's ancestor path.

**Overlay layers are published beside the main tree** (`ViewTree::accessible_trees`). One window
node is the published root; the main tree and each layer hang from it in paint order, each at its
window position (a layer's own bounds come through its tree transform). A layer is not a child of
the view that opened it, as a document's popups are not children of their trigger.

A screen reader stands in for the keyboard, so it reaches what the keyboard reaches: every key goes
to the topmost focus-trapping layer, so that layer and those above it are published and everything
beneath — lower layers, the main tree — is left out and refuses actions. Without a trap in play,
every layer and the main tree are reachable. The focused view is reported by
`ViewTree::accessibility_focus`, which looks the focused key up where keys go first, then in the
other reachable layers, where a press can also have put focus.

A view's static text is published as the node's **value**, not only its label: AccessKit reads a
label node's platform name from the value (`label_comes_from_value`), so text carried only as a
label reaches Orca as an empty string.

**A text field publishes its text as the frame drew it.** The caret and selection are not
attributes: they are the edit state (`TextEditInfo`) of the view holding the field's value
(`edit_text_of`), and the frame's edit-decoration pass records that text's layout
(`EditTextLayout`) from the shaped buffer the caret is drawn from. On desktop the field gets one
AccessKit `TextRun` child per stretch of one direction of each drawn row: its characters (grapheme
clusters, a line's hard break the last of them), their positions and advances, its word starts by
the editor's word steps. Its selection is placed among them where the caret is drawn: after a space
a wrap swallowed, at the next row's start; after a hyphen it wraps at, at the earlier row's end. A
reader follows the caret from that, announcing moves and reading characters, words and lines as its
user has set it to. A password's runs are bullets and read as one word. AccessKit holds character
lengths and word starts in a `u8`, so an overlong cluster is published in pieces and a long row as
several runs on its line (`MAX_CHAR_BYTES`, `MAX_RUN_CHARS`). A frame that serves a scroll
container from its cached texture walks none of the text inside it, so the container's cache entry
keeps the records its render made (`EditTextRecord`: these runs, click-to-position's rows, the IME
anchor) and the frame files them again where the blit puts the texture (`served_shift`). A field
whose text the frame does not show at all publishes its value alone. The web bridge does not
publish a caret yet.

The text exists only once the frame has drawn, so the desktop bridge **stages** the tree in
`Frame::sync_accessibility` and sends it from `Frame::present`, after the scene draws. Built before,
a field's runs would pair this frame's caret with last frame's lines, and since the loop sleeps
after the last keystroke, those lines would stay published. A frame that fails to draw drops what
it staged, and the next frame builds it afresh. Nothing is staged while no reader listens.

**The web publishes the same walk.** `a11y::publish` walks the reachable trees once — node ids,
bounds, live scroll positions, advertised actions, and the caption rule (a published caption
replaces the control's own label; a missing one leaves it) — and each platform is a sink:
`AccessibilityBridge` converts the nodes to an AccessKit update, `WebAccessibilityBridge` to DOM
elements laid over the views. The web elements are keyed by the same `(layer, key)` ids and
reconciled in place, so DOM focus and a screen reader's cursor survive the frame; the focused view's
element takes DOM focus (unless the text-input driver's hidden input must keep it), a `focusin` from
the browser becomes a Focus action, a `click` with no pointer press behind it (`detail == 0`: a
screen reader's activation, `element.click()`) a Click, an `input` on an editable element a
SetValue. The elements take pointer events, because a screen reader's touch exploration is the
browser's own hit test and skips anything that opts out; so every pointer, wheel and key event on
an element is default-prevented and re-dispatched to the canvas as a clone winit reads like the
original (`web::pointer`, `web::ime::redispatch_to_canvas`). A tap therefore clicks its view
through winit and the tree, and the click the browser synthesizes from the tap is ignored. The
container refuses browser touch gestures (`touch-action: none`) so a drag is the app's. Both
bridges drain actions in `Frame::sync_accessibility`; the web bridge publishes there, the desktop
bridge stages there and sends from `Frame::present`. Both resend through the same gate
(`ResendGate`).

## The cursor

`ViewTree::hovered_cursor` walks from the deepest hovered view to the root and takes the first
cursor that is not the default, as CSS `cursor` inherits. A view's cursor is part of its style, so
an interaction state overrides it like any other property (`StyleOverride::cursor`): disabled
outranks being held, which outranks hover, which falls back to the built style — the order in which
those states take over a view's appearance. A grabbable surface therefore shows `Grabbing` while it
is held without rebuilding anything.

## Reactive batching

Every dispatched input event (`handle_window_event`, `handle_evdev_event`, `handle_touch`,
`handle_pointer_event`, `handle_key_event`, `handle_scroll_event`, `handle_magnify_event`,
`handle_ime_event`, `dispatch_click`, `dispatch_key`, `dismiss_topmost_overlay`), assistive
technology action (`perform_accessibility_action` and the frame's drained action batch),
animation callback (`AnimationCallbacks`), and timer tick (`InteractionContext::tick_timers`)
runs inside an automatic reactive [`batch`](../../src/api/state/mod.rs).

An event is therefore one transaction:

- A handler writing several `Signal`s flushes dependent `Effect`s once after dispatch returns,
  never against a mix of old and new values.
- Multi-handler transitions caused by one event — `on_blur` + `on_focus`, `on_mouse_leave` +
  `on_mouse_enter`, `on_pointer_up` + `on_click`, `KeyEvent::Down` + `KeyEvent::Char`, or
  co-expiring timers — coalesce into a single flush.
- Reading a `Signal` or `Computed` inside a handler still sees the latest written values
  immediately (push-pull resolution).
- If a handler panics, the batch closes on unwind without flushing effects against partial writes.

## Tests

- Presses, clicks, pressed state, focus, drag and drop: `src/layout/pointer_bubbling_tests.rs`
- Scroll walk, latch, containment, pan stop: `src/layout/scroll_chaining_tests.rs`
- Hover path, enter/leave order, reveal, cursor: `src/layout/hover_path_tests.rs`
- Key bubbling, activation, IME: `src/layout/key_bubbling_tests.rs`
- Reactive batching across dispatched events, timers, and assistive actions:
  `src/layout/event_batch_tests.rs`
- Assistive technology actions, including into and beneath overlay layers:
  `src/layout/a11y_action_tests.rs`; node ids, resolution, advertising and what each layer publishes
  in `src/a11y/tree.rs` and `src/a11y/bridge.rs`

The design record, with the prior art and the decisions behind each rule, is
`docs/completed/POINTER_BUBBLING_PLAN.md`.
