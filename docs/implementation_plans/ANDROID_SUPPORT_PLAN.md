# Android Support Plan

> **Status:** PROPOSED
>
> **Problem:** Lumina targets desktop (macOS/Linux/Windows) and web, but not Android. The
> dependency stack is already Android-capable — winit 0.30 and wgpu 29 both ship Android
> backends — yet neither lumina nor lumina-ui contains a single `target_os = "android"`
> gate. Booting on a phone today fails at the entry point, and even with scaffolding in
> place, three engine gaps make the result unusable: no surface lifecycle handling, no
> touch-event dispatch, and no soft-keyboard/IME path.
>
> **Constraint:** Android support must not fork the app model. The same
> `AppBuilder::build(|ctx| view).run()` application code must compile and behave correctly
> on all targets, exactly as the wasm32 port achieved. Platform divergence lives in the
> runner and in lumina platform drivers, never in application or widget code.

---

## Design Principles

1. **One app model.** Android is an entry-point and driver problem, not an app-model
   problem. The wasm port already forced the hard architectural changes (window creation
   in `resumed()`, async-capable GPU init, `web_time`); Android reuses them.
2. **Drivers, not branches.** Lumina already abstracts IME behind `ImeEvent`
   (`src/api/ime.rs`) with two drivers: winit events on desktop and `WebIme`
   (`src/web/ime.rs`) on web. Android adds a third driver behind the same interface.
   The same pattern applies to touch → pointer translation.
3. **Touch is a pointer type, not a new event system.** `PointerType::Touch` already
   exists in `src/api/events.rs`. Widgets keep consuming pointer events; only the
   translation layer is new.
4. **GameActivity, not NativeActivity.** GameActivity's GameTextInput integration is the
   only *existing* soft-keyboard path in the Rust ecosystem today (see Phase 4). Since
   text input is a hard requirement (lumina-ui: "IME support is required"), we commit to
   GameActivity from the start rather than migrating later. A scoped alternative — the
   `android-text-input` crate (see the Phase 4 alternative) — would lift this
   constraint; it is activity-flavor-agnostic, so starting on GameActivity does not
   foreclose it.
5. **Fail loudly on unsupported.** Until a phase lands, the corresponding capability
   should be visibly absent (e.g. a log warning that text input is not yet wired), never
   silently broken.

---

## Current State

### What already works in our favor

| Piece | Status | Evidence |
|-------|--------|----------|
| winit Android backend | Available | winit 0.30.12 with `android-game-activity` feature |
| wgpu Vulkan/GLES | Available | `vulkan` / `gles` feature flags already in Cargo.toml |
| Window created in `resumed()` | Done (wasm port) | lumina-ui `src/app.rs` `resumed()` handler |
| Cross-platform time | Done | `web_time` re-exports `std::time` on native |
| Bundled fonts | Done | `default-fonts` feature (Inter) — no system-font dependency |
| IME abstraction with driver pattern | Done | `src/api/ime.rs` + `src/web/ime.rs` precedent |
| `ime_allowed` in layout output | Done | `src/layout/view_tree_winit.rs`, applied in `src/platform/winit.rs` |
| Touch pointer type | Done | `PointerType::Touch` in `src/api/events.rs` |
| Touch-first theme abstractions | Done | lumina-ui `Density`, `InteractionFeedback::Ripple`, `ScrollOverscroll::Glow` |

### The gaps

1. **Entry point.** Android loads the app as a `cdylib` and calls
   `android_main(app: AndroidApp)`; there is no `fn main`. lumina-ui's runner hard-codes
   `EventLoop::new()` (`src/app.rs:717`); Android requires
   `EventLoop::builder().with_android_app(app).build()`.
2. **Surface lifecycle.** Android destroys the GPU surface whenever the app is
   backgrounded and delivers a new native window on resume. The runner has no
   `suspended()` handler, and `resumed()` assumes it runs once. The Renderer cannot
   currently drop and recreate its surface while preserving pipelines/atlases/state.
3. **Touch dispatch.** `WindowEvent::Touch` is used only to wake rendering from idle
   (lumina-ui `src/app.rs:1374`) — it is never translated into pointer events, and winit
   on Android does not synthesize mouse events from touch. An Android build renders but
   is completely inert.
4. **Soft keyboard / IME.** winit has no Android IME support (upstream issues #1823,
   #2766 — open for years, no synthesized `WindowEvent::Ime` on Android). Without extra
   work, text widgets are unusable.
5. **Platform polish.** No Android cfg gates exist for filesystem paths, process exit,
   back-button handling, display-cutout insets, or accessibility.

---

## Implementation

### Phase 1: Bootstrap and packaging

Goal: a lumina-ui example renders a static scene on a physical device.

- Add an Android entry path to lumina-ui's `AppBuilder`. Mirror the desktop/web split
  already present at `src/app.rs:886`/`891` (`run_app` vs `spawn_app`):

  ```rust
  #[cfg(target_os = "android")]
  pub fn run_android(self, app: android_activity::AndroidApp) {
      use winit::platform::android::EventLoopBuilderExtAndroid;
      let event_loop = EventLoop::builder().with_android_app(app).build().unwrap();
      // ... same runner as desktop from here
  }
  ```

- Enable `winit/android-game-activity` under `#[cfg(target_os = "android")]`
  (target-specific dependency table, zero cost elsewhere).
- New example crate `examples/widgets_demo_android/` (sibling to `widgets_demo_web`):
  `crate-type = ["cdylib"]`, `#[no_mangle] android_main`, built with **cargo-ndk + a
  minimal Gradle project**. GameActivity requires the Jetpack games AAR, which rules out
  the gradle-less `cargo-apk` path — accept the Gradle wrapper as part of the template.
- wgpu backend: `vulkan` primary; document `gles` as the fallback for old devices.
- Scale factor: verify winit reports Android DPR correctly through the existing
  `set_scale_factor` path (same class of bug as wasm pitfall #4).

Deliverable: APK installs, renders the widget gallery at correct DPI. No interaction yet.

### Phase 2: Surface lifecycle (lumina engine work)

Goal: app survives background/foreground cycles and device rotation.

- Add `suspended()` to the runner's `ApplicationHandler` impl. On Android this must drop
  the wgpu surface (the native window it wraps is about to be destroyed).
- Add `Renderer::release_surface()` / `Renderer::resume_surface(window)` to lumina:
  destroy and recreate the surface + swapchain configuration while keeping the device,
  queue, pipelines, glyph atlas, and texture caches alive.
- Make `resumed()` re-entrant: first call creates window + renderer (existing path);
  subsequent calls only recreate the surface.
- Rotation arrives as a resize + scale-factor change through existing handlers; verify
  rather than build.

Deliverable: backgrounding, task-switching, and rotating never crash or blank the app.

### Phase 3: Touch input dispatch

Goal: full interaction parity with mouse for tap, drag, and scroll.

> **Status (2026-07-16): dispatch landed on main (`e55dc38`), driven by mobile web
> hitting this first.** The translation lives in lumina's winit layer
> (`ViewTree::handle_touch` — public, so native Android and tests drive it
> directly), not the lumina-ui runner. The cancel primitive was indeed missing and
> was added as `PointerEventKind::Cancel` + `handle_pointer_cancel` (delivers
> `on_pointer_up` with kind Cancel for cleanup, never synthesizes a click); the
> scroll-slop arbitration likewise (8px `TOUCH_SLOP`, capture-owning widgets are
> never stolen from, stolen sequences drive gesture-phased `ScrollEvent`s so the
> `Scroller` supplies momentum). Remaining from this phase: the hover audit
> (hover currently sticks on the last-touched widget — visual only) and on-device
> verification.

- Translate `WindowEvent::Touch` in the runner where `CursorMoved`/`MouseInput` are
  handled today, tagging events `PointerType::Touch`:
  - `TouchPhase::Started` → pointer move (to position) + pointer down
  - `TouchPhase::Moved` → pointer move
  - `TouchPhase::Ended` → pointer up (click synthesis flows through the existing
    press-drag-cancel logic in `on_click`)
  - `TouchPhase::Cancelled` → pointer cancel (verify lumina's dispatch handles a
    cancel that must not fire `on_click`)
- Single-pointer model first: track the first active touch ID, ignore additional
  fingers. Multi-touch (pinch zoom) is out of scope; note it as a future primitive.
- Hover audit: touch has no hover. Widgets must not gate any *capability* behind hover
  (visual affordance only). Audit lumina-ui widgets; `InteractionFeedback::Ripple`
  provides the press-time feedback that replaces hover cues on touch-first themes.
- Scrolling: touch-drag on scroll views must scroll, not select. Verify scroll_view's
  pointer handling distinguishes drag-to-scroll from taps on children (slop threshold —
  likely a small lumina primitive if absent).

Deliverable: widget gallery fully drivable by touch on device; goldens unaffected.

### Phase 4: Soft keyboard and IME (the hard one)

Goal: text_input works with the soft keyboard, including CJK composition.

**Why not winit:** winit emits no `WindowEvent::Ime` and no reliable per-character input
on Android (upstream #1823/#2766/#2305). Waiting on upstream is not a plan.

**The path:** GameActivity embeds Google's GameTextInput library. android-activity
exposes it as a *state-synchronization* API on `AndroidApp`:

- `show_soft_input()` / `hide_soft_input()`
- `text_input_state()` → `{ text, selection, compose_region }`
- `set_text_input_state(state)`

This is not an event stream — the IME owns a shadow buffer and the app syncs with it.

**Design — `AndroidIme` driver in lumina (`src/platform/android/ime.rs`),** the third
implementation of the pattern established by winit-IME and `WebIme`:

1. The runner keeps a clone of the `AndroidApp` handle (winit permits this; its Android
   backend is itself built on android-activity).
2. `ime_allowed` transitions in `PlatformOutput` (the same flag that drives
   `set_ime_allowed` on desktop, `src/platform/winit.rs:79`) map to
   `show_soft_input` / `hide_soft_input`.
3. Each frame (or on `InputAvailable`), the driver polls `text_input_state()`, diffs
   against the last-seen state, and synthesizes lumina `ImeEvent`s:
   - compose_region active → `ImeEvent::Preedit { text, cursor }`
   - compose_region cleared with new text → `ImeEvent::Commit(text)`
   - plain insertions/deletions outside composition → commit of the delta
4. When the focused widget's buffer changes from the app side (programmatic set, cursor
   move), push `set_text_input_state` so the IME's shadow buffer stays coherent.

**Open design question (decide during implementation):** the diff-to-ImeEvent mapping in
step 3 assumes the widget's buffer and the IME shadow buffer can be kept in lockstep
through `ImeEvent`s alone. If GameTextInput's editing model (e.g. mid-string edits,
autocorrect replacing committed text) can't be expressed as Preedit/Commit, the honest
fix is extending `ImeEvent` — e.g. a `ReplaceRange` variant — in lumina, not massaging
diffs in the driver. Flag it the moment the assumption breaks.

**Alternative path — `android-text-input` (scoped 2026-07-14):** a standalone,
toolkit-agnostic crate implementing the editor side of Android's input-method framework
directly: a hidden focusable `View` + custom `InputConnection`, shipped as embedded DEX
(`build.rs` `javac`+`d8` → `InMemoryDexClassLoader`, Slint's proven technique), exposed
to Rust as an *event-shaped* API (`Compose`/`Commit`/`ReplaceRange`/`Batch`). Plan of
record: `<workspace>/android-text-input/docs/IMPLEMENTATION_PLAN.md`.

Trade against GameTextInput:

- The IME's `InputConnection` calls *are* events — the diff-to-`ImeEvent` mapping above,
  and its open design question, disappear. `ImeEvent::ReplaceRange` (if added) receives
  exact ranges from `deleteSurroundingText`/`replaceText` instead of ranges inferred
  from buffer diffs.
- Drops the GameActivity/Gradle/AAR requirement (the crate reaches the activity via
  `ndk-context`, either flavor); the gradle-less packaging path reopens.
- Cost: ~6–10 weeks to keyboard-matrix quality vs ~1–2 weeks for the GameTextInput
  driver, plus permanent ownership of keyboard behavioral variance (Gboard, Samsung,
  SwiftKey, CJK IMEs). It must also exceed the known ceilings of prior art:
  `CursorAnchorInfo` (CJK candidate-window positioning) and extracted-text support are
  both absent from Slint's implementation.

Decide when Phase 4 starts. Phases 1–3 are unaffected either way — the crate works
under GameActivity, so Phase 1's template needs no hedging — and both paths terminate
in the same `AndroidIme` driver surface.

**Known gap — touch text selection (both paths):** neither GameTextInput nor
`android-text-input` provides selection handles, the magnifier, or the cut/copy/paste
context menu. On Android those are `EditText` chrome; a self-rendered toolkit draws its
own (Slint reimplements them in its Java layer). For lumina this is toolkit-side work:
lumina-ui must render selection handles and a clipboard menu for touch text editing.
Scope it as a lumina-ui follow-up alongside Phase 4 — without it, text is typeable but
not selectable by touch.

Deliverable: on-device text entry in `widgets_demo`, verified with English autocorrect,
swipe typing, and a CJK keyboard (Japanese flick/romaji at minimum).

### Phase 5: Platform polish

- **Back button:** winit delivers it as a key event (`KeyCode::GoBack` /
  `NamedKey::BrowserBack` — verify which). Map to overlay dismiss first, then
  `NavigationStack` pop, then default (suspend). Wire through the existing shortcut
  registry so apps can override.
- **Insets / display cutout:** query safe-area insets so content avoids the camera
  notch and gesture bar. Likely a small lumina API (`safe_area_insets()` on the runner
  context) with a lumina-ui layout helper.
- **cfg gates:** audit `dirs` usage, `std::process::exit`, quit shortcuts — same
  checklist as the wasm pitfalls, gated for Android.
- **Accessibility:** an AccessKit Android adapter (TalkBack) exists upstream; verify
  whether `accesskit_winit` 0.32 wires it on Android. If not, file it as a known gap in
  this doc — do not ship a hand-rolled bridge.
- **Theme:** a Material-leaning theme (Ripple feedback, Glow overscroll, 48dp density)
  is pure assembly of existing abstractions; belongs in lumina-ui once Phases 1–3 land.

---

## Testing

- Golden image tests are host-side and unaffected; Android correctness is validated via
  the example on hardware/emulator.
- Add an `aarch64-linux-android` `cargo check` to CI for both repos once Phase 1 lands —
  cfg-gate rot is otherwise guaranteed.
- Phase 2 has a deterministic manual test script: launch → home → relaunch → rotate →
  home → relaunch. Document it in the example's README.

## Phase ordering and risk

Phases 1–3 are bounded, well-understood work (1 is scaffolding; 2 and 3 are the two real
engine primitives). Phase 4 carries the risk: GameTextInput's sync model is the part of
the design most likely to fight lumina's event-shaped IME model, and the `ImeEvent`
extension question can only be settled by building it. The `android-text-input`
alternative trades that design risk for schedule (weeks of InputConnection work) — the
GameTextInput-vs-crate decision is Phase 4's first task. Phase 5 is independent polish.

Recommended first slice: Phases 1–3 (renders + touch works, text input explicitly
deferred with a visible warning), then Phase 4 as its own effort.
