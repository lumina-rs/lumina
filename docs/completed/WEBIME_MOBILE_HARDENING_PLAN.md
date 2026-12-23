# WebIme Wiring and Mobile Hardening Plan

> **Status:** ENGINE SIDE IMPLEMENTED (2026-07-15) — all five phases landed in
> lumina. The design shifted in one significant way during implementation: the
> driver is owned by the **Renderer**, not the lumina-ui runner. Renderer
> already applies `PlatformOutput` per dispatched event on every platform, so
> wiring there gives web text input to every winit-based embedder with zero
> runner changes — and the per-event application is what makes IME enable
> gesture-synchronous on iOS by construction (no fast path needed). A second
> discovery: focusing the hidden input steals winit's canvas keyboard events,
> so the driver re-dispatches cloned keyboard events onto the canvas in
> desktop mode (winit's web backend reads only event fields; shortcuts and
> plain typing flow unchanged).
>
> **Desktop-browser verification (2026-07-15/16, macOS, via
> lumina-ui's `examples/form_demo_web` trunk harness):** pinyin composition
> commits and renders (needs a CJK font registered — wasm has no system
> fonts; the harness bundles Noto Sans CJK SC), plain typing, selection,
> platform keyboard conventions, and system-clipboard copy/cut/paste all
> confirmed working. Getting there surfaced and fixed four latent bugs the
> plan's audit missed, each worth knowing on any future platform driver:
>
> 1. `handle_window_event` returned `PlatformOutput::default()` from five
>    arms — a `default` claims `ime_allowed: false`, so every
>    `ModifiersChanged` disabled/re-enabled IME, blurring the hidden input
>    per keystroke and erasing modifier state (no Shift/⌘/⌥ chords ever
>    reached widgets). Handled events must report *current* state.
> 2. Keyboard conventions were `cfg!(target_os = "macos")` — never true on
>    wasm, one binary serves all platforms. Now runtime:
>    `platform::mac_keyboard_conventions()`.
> 3. Clipboard: TextField's arboard path is native-only; on web the browser
>    performs copy/cut/paste against the hidden input's mirrored selection
>    (chords keep their default; cut/paste edits return via `beforeinput`).
>    `ImeEvent::Commit` now replaces an active selection — paste arrives as
>    a commit.
> 4. `#[wasm_bindgen]` impls on C-style enums never bindgen'd; nothing in CI
>    runs wasm-bindgen or a trunk build, which is why 1, 2, and 4 sat
>    latent. A wasm-example CI job would have caught them.
>
> Remaining: lumina-ui consumers beyond the widgets already declaring
> `View::ime_content`, and the device matrix below (phone-browser behaviors
> — summon, autocorrect/ReplaceRange, occlusion — are implemented but not
> yet device-verified).
>
> **Problem:** Running lumina apps in mobile browsers is the cheapest route to phones —
> the browser's own `InputConnection` (Chrome) / `UITextInput` (Safari) implementation
> does the native IME work that `android-text-input` and a future iOS crate otherwise
> spend weeks on. But the component that should collect that dividend, `WebIme`
> (`src/web/ime.rs`), is **orphaned**: it is exported and documented, and nothing
> constructs it. The wasm arm of `view_tree_winit.rs:448` skips `WindowEvent::Ime`
> with a comment claiming "handled via WebIme bridge" — no bridge is connected.
> CJK composition on web is broken today, desktop included; plain typing works only
> because desktop browsers deliver real key events through winit's keyboard path,
> which mobile soft keyboards do not.
>
> **Constraint:** Same as the Android plan — no forked app model. Widgets keep
> consuming `ImeEvent`; everything here lives in the web driver, the runner's wasm
> paths, and small engine primitives that all platforms share.

---

## Current State (audited 2026-07-15)

| Piece | Status | Evidence |
|-------|--------|----------|
| `WebIme` component | Complete, **zero consumers** | `src/web/ime.rs`; no `WebIme::new` callsite in lumina, lumina-ui, or examples |
| Composition events → `ImeEvent` | Done (in the orphan) | `compositionstart/update/end` listeners, `ime.rs:172-234` |
| Runner IME routing on wasm | **Missing** | lumina-ui `app.rs` tracks `ime_allowed` only for cursor blink (`app.rs:1821`); never calls `handle_ime_event` on wasm |
| Caret rect → platform | **Missing on all platforms** | `PlatformOutput` has `ime_allowed` only; `text/field.rs:803` documents `set_ime_cursor_area` but nothing calls it — desktop candidate windows are unpositioned too |
| Plain-text input events | **Missing** | `WebIme` listens to composition events only; mobile keyboards deliver text via `beforeinput` (key events arrive as the unusable `keyCode 229`) |
| Mobile input attributes | Actively wrong for mobile | `ime.rs:151-154` hardcodes `autocorrect/autocapitalize off` — right for desktop CJK bridging, wrong for phone typing |
| Content-type hints | Missing | No way for a widget to say Password/Number/Email → `inputmode`/`type`/`enterkeyhint` |
| Keyboard occlusion handling | Missing | No `visualViewport` usage anywhere |
| `ImeEvent::ReplaceRange` | Missing | Needed for browser autocorrect on committed text; same variant the `android-text-input` driver wants (`ANDROID_SUPPORT_PLAN.md` Phase 4) |

Real wasm consumers for verification: `lumina/examples/web_demo`, `lumina/examples/rich_text_web`, lumina-builder (trunk).

---

## Design Principles

1. **Wire before hardening.** Desktop-web CJK is the cheapest end-to-end proof of the
   bridge; every mobile behavior builds on the same wiring. Phase 1 has no mobile
   content at all.
2. **The hidden input is a driver, not a widget.** It never becomes visible, never
   owns layout. All state it needs (caret rect, surrounding text, content type) flows
   through `PlatformOutput` — the same channel every other platform driver reads.
3. **Engine primitives are cross-platform or they don't go in.** `ime_cursor_rect`
   and `ime_content_type` on `PlatformOutput` serve desktop (`set_ime_cursor_area`),
   web (input positioning/attributes), and the Android/iOS drivers later. Nothing in
   this plan is web-only except the `WebIme` internals themselves.
4. **Gesture-synchronous or it silently fails.** iOS Safari only shows the keyboard
   when `focus()` runs inside a user-gesture call stack. Any design where IME enable
   is deferred to the next frame is wrong by construction on iOS.
5. **Match the platform's typing model.** Desktop: keys via winit, composition via
   the bridge, assistive features off. Mobile: *all* text via the bridge
   (`beforeinput` + composition), assistive features on and context-fed. The
   attribute set is a mode, not a constant.

---

## Implementation

### Phase 1: Wire the bridge (desktop web first)

Goal: Japanese/Chinese composition works in `web_demo` on desktop Chrome and Safari.

- lumina-ui `app.rs`, wasm path: construct `WebIme` at init (canvas id is already
  known to the runner), queue events from its callback into an
  `Rc<RefCell<Vec<ImeEvent>>>`, drain the queue into
  `tree.handle_ime_event(...)` in the event loop — mirroring how desktop routes
  `WindowEvent::Ime`.
- Drive `enable()`/`disable()` from `ime_allowed` transitions in `PlatformOutput`
  (the same edge-detection `WinitState::apply` does on desktop,
  `platform/winit.rs:115`).
- Fix known bugs in the orphan while wiring it:
  - `compositionstart` → `ImeEvent::Enabled` is a wrong mapping (`Enabled` means
    "IME available", not "composition began"). Map lifecycle correctly.
  - Input positioning is `position: absolute` relative to the canvas parent, but
    `set_cursor_position` takes viewport coordinates — resolve against the canvas
    bounding rect.
- Delete the JS-flavored doc examples on the module (`ime.rs:20-42`) — this is a Rust
  API consumed by the runner, and the examples describe an integration that has never
  existed.

Deliverable: CJK composition verified in `web_demo` on desktop; preedit renders in
lumina text widgets; no behavior change on native targets.

### Phase 2: Caret rect as an engine primitive

Goal: candidate windows appear at the caret — on desktop *and* web.

- Add `ime_cursor_rect: Option<Rect>` (logical coords) to `PlatformOutput`, produced
  from the focused text widget's existing caret-rect helpers
  (`text/field.rs:803`, `text/renderer.rs:2168`).
- Desktop: `WinitState::apply` calls `window.set_ime_cursor_area` on change — this
  fixes a standing desktop gap discovered in this audit, not just a web need.
- Web: runner forwards to `WebIme::set_cursor_rect` (which also keeps the hidden
  input inside the viewport so browsers' scroll-into-view targets the caret).
- Remember the clipped-path lesson: `Rect` here is logical; scale is applied at the
  platform boundary, once.

Deliverable: Japanese candidate window tracks the caret in `web_demo` (desktop) and
in a desktop native example. Golden tests unaffected (IME chrome is OS-drawn).

### Phase 3: Mobile keyboard summon and plain typing

Goal: tap a lumina text field on a phone browser → keyboard appears → typing works.

- **Gesture-synchronous enable.** Audit the tap → widget focus → `ime_allowed` →
  `enable()` chain: on wasm the entire chain must execute inside the `pointerup`/
  `click` dispatch, not on the next `requestAnimationFrame`. If `ime_allowed` is only
  computed during frame output today, add a fast path: the runner pre-computes "will
  this tap focus an IME view" during event dispatch (the hit-test result is already
  available) and calls `enable()` immediately. This is the one structural change in
  the plan; everything else is additive.
- **`beforeinput` handling** in `WebIme`: `insertText` → `Commit`,
  `deleteContentBackward`/`deleteContentForward` → the corresponding events,
  `insertLineBreak` → commit `\n` or action per content type. Suppress double
  delivery on desktop (where the same keystroke also arrives via winit keys):
  mobile mode listens to `beforeinput`, desktop mode does not — detect via pointer
  type / `navigator.maxTouchPoints`, decided once, logged.
- **Enter-key action:** set `enterkeyhint` from content type so the keyboard shows
  Done/Next/Search/Send.

Deliverable: on iOS Safari and Chrome Android, tapping each text widget in `web_demo`
summons the keyboard and English typing (without autocorrect yet) is correct.

### Phase 4: Content types and assistive typing

Goal: mobile typing feels native — autocorrect, autocapitalize, correct keyboards.

- Add `ime_content_type` to `PlatformOutput` (Text / Password / Number / Email / Uri
  + action), declared by lumina-ui text widgets. Maps to:
  - web: `type=`, `inputmode=`, `autocomplete=`, `enterkeyhint=`,
    `autocorrect`/`autocapitalize`/`spellcheck` per type
  - desktop: no-op today; Android/iOS drivers consume the same field later
    (`android-text-input` already models `ContentType` — keep the vocabularies
    aligned).
- **Surrounding-text mirroring:** an empty hidden input gives the browser no context —
  autocorrect can't correct a committed word and autocapitalize can't see sentence
  position. Mirror the focused field's text (or a window around the caret) plus
  selection into the hidden input; browser edits arrive via `beforeinput` with
  `getTargetRanges()` → exact ranges.
- **`ImeEvent::ReplaceRange { range, text }`:** the new variant those ranges feed.
  This is the same extension the Android driver design anticipates
  (`ANDROID_SUPPORT_PLAN.md` Phase 4) — land it here first with the web driver as its
  first producer, and lumina text widgets as its consumer, so the Android/iOS work
  inherits it settled.
- Password fields: never mirrored, assistive features forced off, `type=password`.

Deliverable: mid-sentence autocorrect and auto-capitalization work in `web_demo` on
both mobile browsers; number/email fields show the right keyboards; passwords leak
nothing into keyboard learning.

### Phase 5: Keyboard occlusion

Goal: the focused field is never hidden behind the keyboard.

- Subscribe to `visualViewport` `resize`/`scroll`; expose the occluded region through
  the same safe-area/inset surface the Android plan's Phase 5 sketches
  (`safe_area_insets()` on the runner context) — one API, three platforms.
- lumina-ui behavior: scroll the focused widget into the visible region on keyboard
  show and inset change (scroll_view already owns programmatic scrolling; this is a
  consumer of it, not a new primitive).
- Keep the hidden input positioned at the caret *within the visual viewport* so the
  browser's own scroll-into-view cooperates instead of fighting.

Deliverable: focusing the bottom-most field in a form demo on a phone scrolls it
above the keyboard; rotating with the keyboard open recovers cleanly.

---

## Testing

- **Host/CI:** `ImeEvent` routing and the `beforeinput`-to-event mapping factor into
  plain functions unit-tested off-DOM; `wasm-bindgen-test` in headless Chrome covers
  bridge construction, attribute modes, and event synthesis.
- **Device matrix** (manual, per phase deliverables — the mobile analog of golden
  inspection):

| Browser | Must pass |
|---------|-----------|
| iOS Safari | keyboard summon on tap, English + autocorrect, Japanese romaji, dictation, rotation with keyboard open |
| Chrome Android (Gboard) | summon, English + autocorrect + swipe, Pinyin (candidates at caret), emoji |
| One third-party Android keyboard | summon + basic typing (regression canary) |

- The `android-text-input` harness findings transfer as expectations (e.g. Gboard
  Pinyin composes in its own UI and commits hanzi — the web driver will see bare
  `Commit`s there too; that is correct behavior, not a bug).

## Phase ordering and risk

Phases 1–2 are unblocking work with desktop payoff and no mobile dependency — do them
first and ship them alone. Phase 3's gesture-synchronous enable is the only structural
risk (it may touch event-dispatch ordering in the runner); prototype it before
committing to the fast-path design. Phases 4–5 are additive. `ImeEvent::ReplaceRange`
(Phase 4) is the one engine change with cross-platform blast radius — coordinate its
shape with the `android-text-input` driver design so it lands once.

Relationship to the native plans: this path ships lumina on phones *before*
`ANDROID_SUPPORT_PLAN.md` Phases 1–3 land, at browser-app fidelity. Nothing here is
throwaway — the hardened `WebIme` remains the web driver permanently, and
`ime_cursor_rect`/`ime_content_type`/`ReplaceRange` are the primitives the native
drivers consume on arrival.
