# Web accessibility: publishing the tree to the browser

**Status:** not started. Scheduled after the desktop role work
(`docs/reference/ACCESSIBILITY_ROLES.md`), which settles what each widget claims to be; this plan is
about getting those claims to a browser's assistive technology at all.

**What is wrong today:** on web there is no accessibility tree.
`a11y::web::WebAccessibilityBridge` takes a flat `&[AccessibilityAttrs]` and builds one
visually-hidden DOM element per entry. Nothing in Lumina or lumina-ui calls it with a `ViewTree`, so
an app published to the browser presents a canvas and nothing else: a screen reader finds one
graphic where the desktop build publishes a full tree with roles, names, state, focus and actions.

Read first: `src/a11y/bridge.rs` (the desktop bridge, which this mirrors), `src/a11y/web.rs`,
`src/layout/view_tree_accessibility.rs`, and `docs/reference/EVENT_DISPATCH.md`'s "Assistive
technology actions" section, whose rules the web path must keep rather than reinvent.

## The shape to copy

The desktop path is the specification. `build_tree_update` walks every tree assistive technology can
reach (`ViewTree::accessible_trees`), hangs each from one window node in paint order, derives node
ids from view keys scoped by layer, computes bounds in window space, advertises the actions each
view answers, and resolves `labelled_by` only against nodes that made it into the update. None of
that is platform-specific reasoning — only the sink is. Web needs the same walk with a DOM sink.

So the target is not "a second accessibility implementation" but one walk with two sinks. Whether
that becomes a shared trait or a shared function with a generic sink is a decision for slice 2,
after slice 1 has shown how much of `build_nodes_recursive` is genuinely AccessKit-shaped.

## Order

1. Fix the four defects in the existing bridge. They are small, independent, and every later slice
   inherits them.
2. Walk a `ViewTree` into the DOM, with reach and layer rules as desktop has them.
3. Keep element identity across frames.
4. Bounds, so focus rectangles and touch exploration land on the right pixels.
5. Focus, in both directions.
6. Actions, in both directions.

## 1. Defects in the bridge as it stands

- **`Role::StaticText` maps to `"none"`.** That is ARIA's presentational role: it removes the
  element's semantics. Every caption, heading and line of copy — which desktop now publishes as
  static text carrying its own name — would be hidden on web. It should have no `role` attribute at
  all, with the text as the element's content.
- **`Role::MenuItem` maps to an HTML `<menuitem>` element.** That element was removed from HTML; a
  browser parses it as an unknown element. `element_tag_for_role` should return `div` and leave the
  semantics to `role="menuitem"`, as it already does for `Role::Alert`.
- **`Role::Label` maps to `"note"`**, a document landmark for an aside. A Lumina `Label` is a name
  for something else; on web that is `aria-labelledby` from the named element, not a role on the
  label. Decide with slice 2, when relations arrive.
- **`sync` clears and rebuilds every element.** Removing a DOM element that has focus moves focus to
  the body, so with a per-frame sync a screen reader user could never keep focus anywhere. Slice 3
  is the real fix; nothing before it should run per frame.

Each is a test in `src/a11y/web.rs`'s `wasm_bindgen_test` module.

## 2. The walk

A `WebAccessibilityBridge::update(&ViewTree, Option<ViewId>)` mirroring the desktop signature.

- Iterate `ViewTree::accessible_trees()` — the main tree and each reachable overlay layer, with the
  focus-trap rule already applied there. It is `pub(crate)` and `a11y::web` is in the same crate,
  so nothing needs widening.
- One container element per reachable tree, in paint order, inside the bridge's container: the
  browser's equivalent of the window node's children.
- Nest elements as the views nest, skipping `a11y_hidden` subtrees, so a screen reader's
  tree navigation matches the desktop tree and the visual one.
- `labelled_by` becomes `aria-labelledby` against the target element's id. The desktop rule — drop a
  relation whose target is not published — holds here too, though for a gentler reason: ARIA
  silently names the element nothing, where `accesskit_consumer` panics.
- Text content: a static-text element carries its text as its content, not only as `aria-label`,
  because that is what a browser reads and what a caption relation points at.

## 3. Element identity

Key each element by the same `(layer, view key)` pair the desktop node ids come from, and reconcile
against the previous frame: update attributes in place, create what is new, remove what is gone.

This is what makes the bridge safe to run every frame, and it is what keeps DOM focus, a screen
reader's virtual cursor, and an in-progress touch exploration from being thrown away 60 times a
second. It also means the bridge no longer needs `shadow_nodes: Vec<Element>` — a map from key to
element replaces it.

## 4. Bounds

Desktop publishes each node's bounds so assistive technology can draw a focus highlight; on web the
element's own box is that information. Two options, and they are not equivalent:

- **Keep `VISUALLY_HIDDEN_STYLE`.** Simple, and screen-reader navigation works. But VoiceOver and
  TalkBack explore by touch: a user drags a finger over the screen and hears what is under it. With
  every element parked off-screen at 1×1px, that finds nothing.
- **Position each element over its view**, absolutely, at the laid-out rect, `pointer-events: none`,
  transparent. Touch exploration then lands on the right control, and focus rings drawn by the
  browser sit where the widget is.

Recommend the second: it is the same information desktop already publishes, and the cost is a
`style` string per element per change. Guard it behind the identity work in slice 3, or the layout
thrash is per frame.

## 5. Focus

- **Lumina to DOM:** the focused view's element takes `tabindex="0"` and `.focus()`; every other
  focusable element takes `tabindex="-1"`. Mirrors `ViewTree::accessibility_focus`.
- **DOM to Lumina:** a `focusin` on an element moves Lumina's focus to that view. Without it,
  browser-driven focus (a Tab the canvas did not see, a screen reader's own navigation) and Lumina's
  focus diverge, and the ring is drawn in one place while typing goes to another.
- The canvas itself should stop being focusable once the tree is: two focusable things where the
  user sees one is how a Tab order goes wrong.

## 6. Actions

The desktop bridge turns an `ActionRequest` into an `AccessibilityAction` and the frame loop
performs it. The DOM equivalents are events on the shadow elements — `click`, `input`, `focus` —
and they resolve to the same three actions plus the same reveal request:

| Desktop | Web |
|---|---|
| `Action::Click` | a `click` listener on the element |
| `Action::Focus` | `focusin` (slice 5) |
| `Action::SetValue` | `input` on a `contenteditable` or `<input>` |
| `Action::Increment` / `Decrement` | the arrow keys the control already answers, as desktop does |
| `Action::ScrollIntoView` | the browser's own `scrollIntoView` has nothing to scroll; record the reveal request as desktop does |

Reuse `AccessibilityAction` so the frame loop performs them through exactly one path.

## Where it is driven from

`Renderer::sync_accessibility` is where desktop drains actions, performs them, and publishes. The
wasm build compiles that function to nothing. Filling it in for wasm keeps both targets publishing
from the same place in the frame — after layout, before scene generation — which is what makes an
activation's synthesized click land on the view as painted.

That also settles ownership: the bridge belongs to the `Renderer`, as on desktop, not to the app.
`WebAccessibilityBridge::create_with_container` stays for an app that drives the compositor itself.

## Tests

`wasm_bindgen_test` in headless Chrome, as `src/a11y/web.rs` already uses. CI's `wasm` job runs
`cargo test --test wgsl_web_validation -- --ignored` in a browser already, so the runner has Chrome;
this needs `wasm-pack test --headless --chrome` (or `wasm-bindgen-test-runner`) added to that job,
which is the one piece of CI work in this plan.

What the tests must cover, at the shape a browser produces: a tree walk nesting as the views nest; a
hidden subtree absent; an overlay layer published beside the main tree and lower layers omitted
under a focus trap; an element surviving a second `update` with the same key (identity); focus
moving both ways; a click on an element reaching the view's handler.

## Out of scope

- Naming the document. Desktop names its window node from the title the window was created with
  (`AccessibilityBridge::new`); on web the page title is the browser's, already announced, so there
  is likely nothing to do — confirm it with a screen reader before adding anything.
- Anything that needs a role Lumina does not have: this plan publishes the vocabulary as it stands.
