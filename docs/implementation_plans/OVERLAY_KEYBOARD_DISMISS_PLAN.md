# Overlay Keyboard Dismiss — Escape closes the topmost overlay, in the engine

**Status:** ✅ **Complete** — both halves on `main`. Engine: trait method + router dispatch + 11 unit tests. lumina-ui: `StandardResolver::handle_escape` (pre-nav-merge wiring) + 4 engine→resolver integration tests + `overlay_demo` cleanup. Verified: `cargo test` green in both repos (lumina 3207, lumina-ui 741; 2 pre-existing unrelated `theme::glass` failures), 0 new clippy warnings, and manually confirmed in `overlay_demo` (Escape dismisses the modal; `Q` quits).
**Date:** 2026-05-31 (implemented), 2026-06-01 (verified)
**Repos touched:** `lumina` (the primitive: trait method + router dispatch), `lumina-ui` (the resolver that honors it + demo cleanup)
**Outstanding:** the named shortcut-suppression follow-up below (engine consumption doesn't suppress lumina-ui app shortcuts) remains open by design; the nav branch will re-point the resolver's `Modal` arm at `Presentation` on merge (identical body).

## Summary

Pressing **Escape** should dismiss the topmost dismissible overlay (modal / sheet /
drawer / dropdown / context-menu) automatically — through the engine, not by every
app hand-wiring an Escape shortcut. The registration side already carried the intent
(`dismiss_on_escape`, `UserDismissReason::PressedEscape`) but nothing enforced it:
there was no Escape→overlay path anywhere in the engine.

This is the exact keyboard analog of the existing **backdrop-click** dismissal. The
engine already calls `OverlayResolver::handle_backdrop_click` when a pointer hits a
blocking overlay's backdrop and removes the overlay if it returns `true`. We add the
mirror — `OverlayResolver::handle_escape` — and wire it into key dispatch.

The change is **additive and non-breaking**: the trait method has a default body
returning `false`, so a tree with no resolver (or an older resolver) behaves exactly
as before.

---

## The crux: where does Escape actually go?

Key events do **not** bubble to ancestors. They are delivered only to the focused
view (`handle_key_event_internal` → `call_key_handler` → the `focused_id`). So you
cannot make Escape-dismiss work by putting an `on_key_down` on an overlay root — it
won't fire unless that root is the focused view. The dismissal must be an engine
dispatch step, like backdrop-click.

The subtlety is **focus-trapping overlays**. `ViewTree::handle_key_event` is a
*router* (`view_tree_events.rs:794`):

```rust
pub fn handle_key_event(&mut self, state, event) -> bool {
    for i in (0..self.overlays.len()).rev() {          // front-to-back
        if self.overlays[i].traps_focus {
            return self.overlays[i].tree.handle_key_event(state, event); // recurse into subtree
        }
    }
    self.handle_key_event_internal(state, event)       // no trap: main dispatch
}
```

When an overlay traps focus, the *whole* event is forwarded into that overlay's own
independent `ViewTree`, which recurses. The focused view therefore lives in the
overlay's subtree — **but the overlay being dismissed is registered in the parent
tree's `self.overlays`, not in its own subtree.** That is the trap: a naive
"dismiss in `handle_key_event_internal`" never sees the overlay it should close,
because that code runs one tree too deep.

**Overlays are flat.** `StandardResolver::resolve` (lumina-ui) discovers top-level
*and* nested registrations (the "Phase 2" submenu scan) and returns them as one flat
`Vec<OverlayLayer>`; the engine puts them all in the **main tree's** `self.overlays`.
The resolver itself is only ever set on the main tree. So overlay subtrees have
empty `overlays` and no resolver — the recursion into them is a harmless no-op, and
the main tree always holds both the resolver and every overlay. This is what makes
the design below correct without threading resolvers through subtrees.

---

## Design

### 1. Trait method (engine, additive)

`OverlayResolver`, mirroring `handle_backdrop_click`:

```rust
/// Escape was pressed and `overlay_key` is the topmost overlay eligible for
/// keyboard dismissal. Return `true` if the overlay should be removed.
/// Default: `false` (no resolver wired ⇒ no change in behavior).
fn handle_escape(&self, _tree: &ViewTree, _overlay_key: &str) -> bool { false }
```

### 2. Router dispatch (engine)

All overlay-escape logic lives in the **router** (`handle_key_event`), leaving
`handle_key_event_internal` (focused-view dispatch, Tab/arrows, drag-escape)
untouched. Two fall-back points, mutually exclusive per call:

```rust
pub fn handle_key_event(&mut self, state, event) -> bool {
    let is_escape_down = matches!(event, KeyEvent::Down { key: Key::Escape, .. });

    for i in (0..self.overlays.len()).rev() {
        if self.overlays[i].traps_focus {
            if self.overlays[i].tree.handle_key_event(state, event) {
                return true;                       // subtree (focused view / nested overlay) consumed
            }
            // Trapped overlay's subtree declined. Escape dismisses this tree's
            // topmost dismissible overlay; any other key is swallowed (focus is
            // trapped — it must not leak to the main tree).
            return is_escape_down && self.try_escape_dismiss();
        }
    }

    if self.handle_key_event_internal(state, event) {
        return true;
    }
    // No focus-trapping overlay: Escape can still dismiss a non-trapping
    // blocker (e.g. a context menu) once the focused view has declined it.
    is_escape_down && self.try_escape_dismiss()
}
```

`event` is moved exactly once on every path (into the subtree or into
`handle_key_event_internal`), so no clone is needed — the existing router already
relies on this move-in-loop-then-move-after shape.

### 3. The helper (engine)

```rust
fn try_escape_dismiss(&mut self) -> bool {
    // Topmost dismissible overlay = highest z_index / last-inserted among
    // overlays that block pointer or trap focus, skipping ones already closing.
    // `self.overlays` is kept sorted ascending by (z_index, insertion), so
    // reverse iteration is topmost-first — same convention as pointer routing.
    let Some(idx) = (0..self.overlays.len())
        .rev()
        .find(|&i| {
            let o = &self.overlays[i];
            (o.blocks_pointer || o.traps_focus) && !o.is_closing
        }) else { return false };

    let key = self.overlays[idx].key.clone();
    let blocks_pointer = self.overlays[idx].blocks_pointer;

    let Some(resolver) = self.overlay_resolver.take() else { return false };
    let dismissed = resolver.handle_escape(self, &key);
    self.overlay_resolver = Some(resolver);

    if dismissed {
        self.remove_overlay(&key);   // mirror backdrop-click's immediate removal
        true
    } else {
        // A blocking overlay swallows Escape so it cannot reach a lower overlay
        // or an app-level shortcut; a non-blocking one lets it propagate.
        blocks_pointer
    }
}
```

---

## Decisions & policy

- **Focused-view precedence.** The focused view inside a modal/dropdown gets first
  crack at Escape (it is dispatched by the recursion / `handle_key_event_internal`
  *before* the fall-back). A text field that uses Escape to clear its own content
  consumes it and the overlay stays. Only an unconsumed Escape dismisses an overlay.

- **One level per press; innermost first.** The recursion gives correct nested
  behavior for free: an open combobox inside a modal closes on the first Escape (its
  subtree/parent dismisses it and returns `true`, so the outer router short-circuits),
  the modal on the second. Only the topmost dismissible overlay closes per press.

- **Topmost dismissible = `blocks_pointer || traps_focus`, `!is_closing`.** Tooltips
  and floating overlays (neither blocking nor trapping) are never candidates, so a
  high-z tooltip never shadows the modal beneath it. An overlay mid-close is skipped.

- **Blocking-swallow.** If the topmost dismissible overlay *declines* (its resolver
  returns `false`) but it blocks pointer — e.g. a fullscreen cover whose
  `dismiss_on_escape` is `false` — Escape is consumed and nothing happens, rather than
  leaking down to a hidden overlay or an app "Escape to quit". A non-blocking decline
  falls through. This is why the lumina-ui resolver *enables* dropdown/context-menu
  dismissal (below) rather than leaving those as no-ops: a no-op + blocking-swallow
  would turn Escape into a dead key over an unfocused dropdown.

- **Drag-escape still wins.** An active drag cancels on Escape first
  (`handle_key_event_internal`'s existing guard runs before any overlay fall-back in
  the common no-trap path). Overlay logic is untouched.

- **No resolver ⇒ no change.** The whole feature is gated on a resolver being set,
  matching backdrop-click.

---

## lumina-ui half: `StandardResolver::handle_escape`

Mirrors `handle_backdrop_click` exactly, gated on the per-style dismiss flag:

| Registration | Gate | Action |
|---|---|---|
| `Modal` | `dismiss_on_escape` | `visible.set(false)`; fire `on_dismiss(PressedEscape)`; return `true` |
| `Dropdown` | `dismiss_on_outside` | `visible.set(false)`; return `true` |
| `ContextMenu` | `dismiss_on_outside` | `visible.set(false)`; return `true` |
| `Tooltip`, `Floating` | — | never dismiss; return `false` |

### Why enabling dropdown/context-menu is safe (the double-dismiss question)

The Menu widget already handles Escape internally: a focused menu item's
`on_key_down` calls its `NavState`, which sets the close signal and returns
`EventResult::Consume` (`menu.rs:379`). Because consumption short-circuits the router
*before* `try_escape_dismiss` runs, the menu path and the engine path are **mutually
exclusive — no double-dismiss is possible**:

- **Menu item focused** → the item consumes Escape → engine fall-back never runs.
- **Nothing focused in the dropdown** (e.g. a `Select` opens with focus still on its
  trigger — there is no auto-focus of a list item) → the menu's handler never fires →
  the engine fall-back dismisses via `dismiss_on_outside`. This is a genuine,
  non-redundant safety net, and matches what backdrop-click already does for the same
  registrations.

Fullscreen "explicit dismiss only" needs no special-casing: its `dismiss_on_escape`
is `false`, so `handle_escape` returns `false` and the blocking-swallow keeps it open.

---

## Known follow-up (out of scope, named per "missing primitives over workarounds")

**Engine key consumption does not suppress lumina-ui app shortcuts.** The app runner
calls `renderer.dispatch_event(tree, &event)` and then runs its shortcut table
unconditionally; `dispatch_event` returns `Option<PlatformOutput>` and
`handle_key_event`'s `bool` is dropped at `view_tree_winit.rs:409`. So when the engine
consumes Escape to close a modal, an app-level `Escape`→quit shortcut still fires on
the same press. The primitive therefore fully delivers for apps that do **not** also
bind Escape; an app that binds Escape-to-quit will double-act unless it guards on
overlay state.

Closing this cleanly means plumbing the consumed `bool` out of `dispatch_event` and
having the app runner skip shortcuts when a key was consumed — a cross-repo,
wide-blast-radius change (every consuming view would then shadow same-key shortcuts).
Deliberately left for a separate decision rather than bundled here.

For now, the `overlay_demo` cleanup removes its Escape-quit shortcut entirely: Escape
dismisses the modal (engine), and `Q` quits. This is the honest demonstration of the
primitive.

---

## Boundary with `feature/navigation-presentation`

That branch folds `Modal` into `OverlayRegistration::Presentation` and removes
`ModalRegistration` / `OverlayRegistration::Modal`. The engine half here is
independent of that (it only knows overlay keys and the trait). The lumina-ui half
was implemented against the **current** `OverlayRegistration::Modal` arm (option *a*):
`ModalRegistration` already carries `dismiss_on_escape`, so the arm body is identical
to the future `Presentation` arm — the nav branch swaps `Modal(reg)` →
`Presentation(reg)` on merge with no behavioral change. `PresentationRegistration`
carries `dismiss_on_escape`/`dismiss_on_backdrop`/`on_dismiss`, with per-style
defaults (Modal/Sheet/Drawer dismiss on Escape; Fullscreen does not).

---

## Tests

**Engine** (stub resolver, no lumina-ui):
- Escape with an active blocking overlay → consumes + calls `handle_escape` + removes it.
- Escape with no overlay → falls through to the focused view (not consumed by overlays).
- Focused view that consumes Escape pre-empts the overlay (nested case).
- `is_closing` overlay is skipped.
- Stacked overlays → only the topmost is targeted; one level per press.
- Blocking overlay that *declines* → Escape swallowed (consumed, nothing removed).
- Non-blocking overlay that declines → Escape falls through.
- Active drag → Escape cancels the drag, overlays untouched.

**lumina-ui** (integration):
- Modal open → Escape sets `visible=false` and fires `on_dismiss(PressedEscape)`.
- `dismiss_on_escape=false` → Escape no-ops.
- Stacked → only the top closes per press.
