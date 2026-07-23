# Android Support Plan

> **Status:** IN PROGRESS — the two input problems are solved (touch dispatch is on
> main; the IME editor side is built and device-verified as the standalone
> `android-text-input` crate). The remaining critical path is engine work: bootstrap
> (Phase 1) and surface lifecycle (Phase 2).
>
> **Problem:** Lumina targets desktop (macOS/Linux/Windows) and web, but not Android. The
> dependency stack is already Android-capable — winit 0.30 and wgpu 29 both ship Android
> backends — yet neither lumina nor lumina-ui contains a single `target_os = "android"`
> gate. Booting on a phone today fails at the entry point, and the renderer cannot
> survive Android's surface destroy/recreate lifecycle.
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
2. **Drivers, not branches.** Lumina abstracts IME behind `ImeEvent` (`src/api/ime.rs`)
   with two drivers: winit events on desktop and `WebIme` (`src/web/ime.rs`) on web.
   Android adds a third driver behind the same interface. The same pattern applies to
   touch → pointer translation.
3. **Touch is a pointer type, not a new event system.** `WindowEvent::Touch` is
   translated in lumina's winit layer (`ViewTree::handle_window_event` →
   `handle_touch`, `src/layout/view_tree_winit.rs:556`); widgets consume ordinary
   pointer events tagged `PointerType::Touch`.
4. **`android-text-input`, not GameTextInput.** The soft-keyboard path is the
   standalone `android-text-input` crate (`<workspace>/android-text-input`): the editor side
   of Android's input-method framework, event-shaped, activity-flavor-agnostic,
   gradle-free (embedded DEX). It is built through its Phase 4 and device-verified
   (see Phase 4 below). Because it does not require GameActivity, packaging stays on
   the gradle-less NativeActivity path. GameTextInput remains the documented fallback
   if the crate hits a wall on the keyboard matrix.
5. **Fail loudly on unsupported.** Until a phase lands, the corresponding capability
   should be visibly absent (e.g. a log warning that text input is not yet wired), never
   silently broken.

---

## Current State

### What already works in our favor

| Piece | Status | Evidence |
|-------|--------|----------|
| winit Android backend | Available | winit 0.30.12 with `android-native-activity` feature |
| wgpu Vulkan/GLES | Available | `vulkan` / `gles` feature flags already in Cargo.toml |
| Window created in `resumed()` | Done (wasm port) | lumina-ui `src/app.rs` `resumed()` handler |
| Cross-platform time | Done | `web_time` re-exports `std::time` on native |
| Bundled fonts | Done | `default-fonts` feature (Inter) — no system-font dependency |
| IME abstraction with driver pattern | Done | `src/api/ime.rs` + `src/web/ime.rs` precedent |
| `ImeEvent::ReplaceRange` | Done | `src/api/ime.rs:232` — exact-range edits (autocorrect, `deleteSurroundingText`) are expressible; widgets handle it |
| `ime_allowed` in layout output | Done | `src/layout/view_tree_winit.rs`, applied in `src/platform/winit.rs` |
| Touch dispatch | Done | `ViewTree::handle_touch` (`src/layout/view_tree_winit.rs:666`): slop-based scroll arbitration, capture stealing, `PointerEventKind::Cancel`; routed from `WindowEvent::Touch` on any winit target; device-verified via mobile web |
| IME editor side | Built | `android-text-input` crate, Phases 1–4; Gboard English/Pinyin + fullscreen extract verified on device (Pixel 9 Pro, API 35); 53 host unit tests |
| Safe-area inset API | Done (engine) | `src/api/safe_area.rs`; lumina-ui consumes via `safe_area_insets()` — needs an Android publisher |
| Responsive layout | Done | lumina-ui viewport signal + `SizeClass`/`adaptive()`; `sidebar_layout`/`list_detail`/`form` restructure live on breakpoint crossings |
| Touch-first theme abstractions | Done | lumina-ui `Density`, `InteractionFeedback::Ripple`, `ScrollOverscroll::Glow` |

### The gaps

1. **Entry point.** Android loads the app as a `cdylib` and calls
   `android_main(app: AndroidApp)`; there is no `fn main`. lumina-ui's runner hard-codes
   `EventLoop::new()` (`src/app.rs:813`); Android requires
   `EventLoop::builder().with_android_app(app).build()`.
2. **Surface lifecycle.** Android destroys the GPU surface whenever the app is
   backgrounded and delivers a new native window on resume. The runner has no
   `suspended()` handler, and `resumed()` assumes it runs once. The Renderer holds a
   `wgpu::Surface<'window>` created once and cannot drop and recreate it while
   preserving pipelines/atlases/state.
3. **IME driver glue.** The `AndroidIme` driver translating `android-text-input`'s
   `InputEvent` vocabulary into `ImeEvent` does not exist yet, and lumina-ui has no
   touch text-selection chrome (handles, magnifier, clipboard menu).
4. **Platform polish.** No Android cfg gates exist for filesystem paths, process exit,
   back-button handling, or accessibility; no Android driver publishes safe-area
   insets.

---

## Implementation

### Phase 1: Bootstrap and packaging

Goal: a lumina-ui example renders a static scene on a physical device.

- Add an Android entry path to lumina-ui's `AppBuilder`. Mirror the desktop/web split
  already present at `src/app.rs:989`/`1000` (`run_app` vs `spawn_app`):

  ```rust
  #[cfg(target_os = "android")]
  pub fn run_android(self, app: android_activity::AndroidApp) {
      use winit::platform::android::EventLoopBuilderExtAndroid;
      let event_loop = EventLoop::builder().with_android_app(app).build().unwrap();
      // ... same runner as desktop from here
  }
  ```

- Enable `winit/android-native-activity` under `#[cfg(target_os = "android")]`
  (target-specific dependency table, zero cost elsewhere).
- New example crate `examples/widgets_demo_android/` (sibling to `widgets_demo_web`):
  `crate-type = ["cdylib"]`, `#[no_mangle] android_main`, built gradle-free with
  cargo-apk or xbuild — NativeActivity needs no AAR. The `android-text-input` harness
  (`<workspace>/android-text-input/harness/`) is the working reference for this packaging.
- **Link with `-Wl,-z,max-page-size=16384`** (until NDK r28+ defaults to it): devices
  with 16 KB pages reject 4 KB-aligned ELF segments. New flagships — foldables
  prominent among them — hit this first.
- Minimum API level 26: `android-text-input`'s `InMemoryDexClassLoader` floor, and a
  reasonable floor overall.
- wgpu backend: `vulkan` primary; document `gles` as the fallback for old devices.
- Scale factor: verify winit reports Android DPR correctly through the existing
  `set_scale_factor` path (same class of bug as wasm pitfall #4).

Deliverable: APK installs, renders the widget gallery at correct DPI. Touch interaction
should largely come for free (the dispatch path is target-agnostic) — treat it as
verification, not new work.

### Phase 2: Surface lifecycle (lumina engine work)

Goal: app survives background/foreground cycles, device rotation, and fold/unfold.

- Add `suspended()` to the runner's `ApplicationHandler` impl. On Android this must drop
  the wgpu surface (the native window it wraps is about to be destroyed).
- Add `Renderer::release_surface()` / `Renderer::resume_surface(window)` to lumina:
  destroy and recreate the surface + swapchain configuration while keeping the device,
  queue, pipelines, glyph atlas, and texture caches alive. This is testable on desktop
  (drop and rebuild against the same window) before any Android scaffolding exists —
  it is the highest-risk item in the plan and worth doing first for that reason.
- Make `resumed()` re-entrant: first call creates window + renderer (existing path);
  subsequent calls only recreate the surface.
- Rotation arrives as a resize + scale-factor change through existing handlers; verify
  rather than build.
- **Foldables:** moving between an outer and inner display is this same lifecycle —
  surface recreate plus a resize and possibly a density change. No foldable-specific
  engine work is needed: lumina-ui's viewport signal and size classes restructure
  layouts live (`sidebar_layout` drawer ↔ split view, `list_detail` drill-down ↔
  side-by-side). Posture/hinge awareness (Jetpack WindowManager `FoldingFeature`,
  half-open "flex mode", crease avoidance) is out of scope; if wanted later it slots
  in as another ambient signal alongside `viewport()`, not as engine work.

Deliverable: backgrounding, task-switching, rotating, and folding never crash or blank
the app.

### Phase 3: Touch input dispatch — LANDED (hover audit outstanding)

Touch dispatch lives in lumina's winit layer, not the lumina-ui runner:
`ViewTree::handle_window_event` translates `WindowEvent::Touch`
(`src/layout/view_tree_winit.rs:556`) into `handle_touch` (public at `:666`, so tests
and any native embedder can drive it directly). The semantics:

- Tap → pointer move + down/up tagged `PointerType::Touch`; click synthesis flows
  through the existing press-drag-cancel logic in `on_click`.
- `PointerEventKind::Cancel` + `handle_pointer_cancel` deliver cleanup without ever
  synthesizing a click.
- Scroll arbitration: 8px `TOUCH_SLOP`; capture-owning widgets are never stolen from;
  stolen sequences drive gesture-phased `ScrollEvent`s so the `Scroller` supplies
  momentum. The engine pan-gesture recognizer (`f5c4c16`) builds on the same capture
  model.
- Single-pointer model: first active touch ID wins, additional fingers ignored.
  Multi-touch (pinch zoom) is a future primitive.

Device-verified via mobile web (tap + drag-to-scroll). Remaining:

- **Hover audit:** touch has no hover; hover currently sticks on the last-touched
  widget (visual only). Widgets must not gate any *capability* behind hover;
  `InteractionFeedback::Ripple` provides press-time feedback on touch-first themes.
- On-device verification under the Android runner once Phase 1 lands.

### Phase 4: Soft keyboard and IME

Goal: text_input works with the soft keyboard, including CJK composition.

**Why not winit:** winit emits no `WindowEvent::Ime` and no reliable per-character input
on Android (upstream #1823/#2766/#2305). Waiting on upstream is not a plan.

**The path — `android-text-input`** (`<workspace>/android-text-input`, plan of record in its
`docs/IMPLEMENTATION_PLAN.md`): a standalone, toolkit-agnostic crate implementing the
editor side of Android's input-method framework — hidden focusable `View` + custom
`InputConnection`, shipped as embedded DEX (`build.rs` `javac`+`d8` →
`InMemoryDexClassLoader`), exposed to Rust as an event-shaped API. Rust owns the
editor state (`EditorState { text, selection, compose_region }`); the IME's calls
arrive as `InputEvent`s carrying exact byte ranges (`Compose`/`ComposeRegion`/
`Commit`/`ReplaceRange`/`Batch`).

State of the crate:

- Phases 1–4 implemented: DEX pipeline, keyboard visibility, full `InputConnection`
  core, composition APIs (`CursorAnchorInfo` for CJK candidate windows,
  `getExtractedText` + monitor for fullscreen landscape, password/number/email
  content types). 53 host unit tests on the state machine.
- Device-verified (Pixel 9 Pro, Android 15): Gboard English (typing, autocorrect,
  glide, emoji, backspace-over-emoji), Gboard Pinyin (composition via commit —
  matching native `EditText` behavior exactly), fullscreen extract mode.
- Outstanding: matrix rows for Samsung Keyboard, SwiftKey, Gboard Japanese (inline
  compose + moving candidate window), and Korean (jamo decompose) need those keyboards
  installed; the code paths are implemented and host-tested. Then its Phase 5
  (API review, publish).
- Works under either activity flavor: `begin_with_activity(jobject)` takes
  `AndroidApp::activity_as_ptr()` for android-activity/winit consumers.

**Lumina's work is the `AndroidIme` driver** (`src/platform/android/ime.rs`), the third
implementation of the pattern established by winit-IME and `WebIme` — days of glue,
not weeks:

1. `ime_allowed` transitions in `PlatformOutput` (the flag that drives
   `set_ime_allowed` on desktop, `src/platform/winit.rs:79`) map to session
   `begin`/`end` (which show/hide the keyboard).
2. Drain `session.events()` each frame; the translation to `ImeEvent` is direct:
   `Compose` → `Preedit`, `Commit` → `Commit`, `ReplaceRange` → `ReplaceRange`
   (`src/api/ime.rs:232`), `Batch` → flattened in order.
3. App-side buffer changes (programmatic edits, cursor moves) push back via
   `set_state`; the crate issues `restartInput`/`updateSelection`.
4. Caret rect from the focused widget's layout feeds `set_cursor_rect` →
   `CursorAnchorInfo`, so CJK candidate windows track the caret.

**Fallback:** GameTextInput (via GameActivity + android-activity's state-sync API)
remains viable if the crate fails the wider keyboard matrix — but it costs the Gradle/
AAR toolchain and a diff-based state-sync driver that must infer events from buffer
snapshots. Only take this path on demonstrated failure, not on speculation.

**Known gap — touch text selection (either path):** no library provides selection
handles, the magnifier, or the cut/copy/paste context menu; on Android those are
`EditText` chrome. lumina-ui must render its own for touch text editing. Scope it as a
lumina-ui follow-up alongside this phase — without it, text is typeable but not
selectable by touch.

Deliverable: on-device text entry in `widgets_demo`, verified with English autocorrect,
swipe typing, and a CJK keyboard (Japanese flick/romaji at minimum).

### Phase 5: Platform polish

- **Back button:** winit delivers it as a key event (`KeyCode::GoBack` /
  `NamedKey::BrowserBack` — verify which). Feed the existing back dispatcher
  (lumina-ui `src/back.rs`: overlay dismiss → `NavigationStack` pop → default), which
  desktop Escape/mouse-back already drive.
- **Insets / display cutout:** `src/api/safe_area.rs` and lumina-ui's
  `safe_area_insets()` consumer both exist; the work is an Android driver that
  publishes the window insets (cutout, gesture bar, and keyboard height).
- **cfg gates:** audit `dirs` usage, `std::process::exit`, quit shortcuts — same
  checklist as the wasm pitfalls, gated for Android.
- **Accessibility:** an AccessKit Android adapter (TalkBack) exists upstream; verify
  whether `accesskit_winit` 0.32 wires it on Android. If not, file it as a known gap in
  this doc — do not ship a hand-rolled bridge.
- **Theme:** a Material-leaning theme (Ripple feedback, Glow overscroll, 48dp density)
  is pure assembly of existing abstractions; belongs in lumina-ui once Phases 1–2 land.

---

## Testing

- Golden image tests are host-side and unaffected; Android correctness is validated via
  the example on hardware/emulator.
- Add an `aarch64-linux-android` `cargo check` to CI for both repos once Phase 1 lands —
  cfg-gate rot is otherwise guaranteed. (`android-text-input` already gates its CI this
  way and runs its state machine as host tests.)
- Phase 2 has a deterministic manual test script: launch → home → relaunch → rotate →
  home → relaunch; on a foldable, add fold/unfold at each step. Document it in the
  example's README.

## Phase ordering and risk

The historically risky parts of self-rendered Android — touch semantics and IME — are
done or de-risked: touch dispatch is on main and device-verified, and the IME editor
side exists as a working crate with the hard design questions (event vocabulary,
threading, batch semantics) already settled and host-tested. What remains is bounded
engine work, and the risk concentrates in Phase 2's surface release/recreate refactor —
which is desktop-testable and should be tackled first for exactly that reason.

Recommended slice: Phase 2's renderer refactor (desktop-verifiable), then Phase 1
bootstrap (renders + touch works on device, text input explicitly deferred with a
visible warning), then Phase 4's driver glue, then Phase 5 polish.
