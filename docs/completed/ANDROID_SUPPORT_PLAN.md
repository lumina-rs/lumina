# Android Support Plan

> **Status:** LANDED (Phases 1–5 on `main`, verified on Pixel 9 Pro / Android 15 / Arm Mali Vulkan).
> Bootstrap/APK packaging, surface release/resume lifecycle, touch dispatch + touch hover clearing,
> touch text-selection handles/magnifier/edit toolbar, Android `WindowInsets`, `AndroidIme` driver
> onto `android-text-input`, Android `/system/fonts` + CJK/emoji `AndroidFallback`, system Back
> button + `moveTaskToBack(true)`, desktop `cfg` audit, and CI sibling checkouts are all in place.
> Remaining follow-ups are non-blocking: wider keyboard matrix rows (Samsung, SwiftKey, Japanese
> inline compose, Korean) and upstream `accesskit_winit` TalkBack support for `NativeActivity`.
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
   standalone `android-text-input` crate (sibling checkout `../android-text-input`): the editor side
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

### Phase 1: Bootstrap and packaging — LANDED (Pixel 9 Pro verified)

- `lumina`: `winit/android-native-activity` enabled under `[target.'cfg(target_os = "android")'.dependencies]`; desktop-only deps (`rfd`, `tray-icon`, `arboard`) excluded on Android; `Renderer::safe_area_insets()` derives Android insets from `window.content_rect()`; `glyph_coverage` in `common.wgsl` refactored to avoid `texture_2d` function parameters (which crashed Arm Mali's Vulkan `spir2lir::image_addr_is_yuv` compiler on Pixel 9 Pro).
- `lumina-ui`: `AppBuilder::run_android(self, app: AndroidApp)` shares `RunnerState` (`suspended()` + re-entrant `resumed()`) with `run()`; `AndroidApp` re-exported from `lumina_ui`; standalone gradle-free NativeActivity APK harness at `examples/form_demo_android/` (min API 26, target API 35, 16 KB ELF alignment via `RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"`).
- Hardware-verified on Pixel 9 Pro (Android 15): Vulkan rendering at native DPI, touch scroll + long-press selection handles/toolbar, landscape/portrait rotation, and repeated `Home` → `release_surface` → relaunch → `resume_window` cycles (~12 ms resume on the same PID).
- CI `aarch64-linux-android` check jobs added to `.github/workflows/extended.yml` in both repos.

### Phase 2: Surface lifecycle (lumina engine work) — LANDED (Pixel 9 Pro verified)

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

### Phase 3: Touch input dispatch — LANDED (Pixel 9 Pro verified)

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

Device-verified on mobile web and Pixel 9 Pro (Android 15):

- **Hover audit (closed):** `ViewTree::handle_touch_batched` clears the synthetic touch hover path (`clear_hover` → `on_mouse_leave` + `set_hovered(None)`) on `TouchPhase::Ended` and `TouchPhase::Cancelled`, so tapped controls never stay visually hovered after finger lift. `InteractionFeedback::Ripple` provides press-time feedback on touch-first themes.

### Phase 4: Soft keyboard and IME — LANDED (Pixel 9 Pro verified)

- `android-text-input`: added `TextInputSession::set_on_event` wake callback so Gboard keystrokes wake winit's `ControlFlow::Wait` loop immediately.
- `lumina`: added `src/platform/android/ime.rs` (`AndroidIme` + host-tested `AndroidImeTranslator`, 9 unit tests) wired into `Renderer` (`dispatch_to_tree` → `pump_android_input`, `apply_platform_output` → `apply_android_ime`, `release_surface` → `end_session`, winit's conflicting `set_ime_allowed` gated off on Android).
- `lumina`: added `crates/lumina-android-insets` querying `DecorView.getRootWindowInsets()` (`systemBars() | displayCutout() | ime()` on API 30+, `getSystemWindowInset*` on API 26–29) so Android 15 edge-to-edge layouts clear status/navigation bars and avoid soft-keyboard occlusion while keeping `lumina` `unsafe_code = "forbid"`.
- `lumina`: added Android `/system/fonts` scanning (`load_android_system_fonts`) and locale-aware `AndroidFallback` (`Noto Sans CJK SC/TC/HK/JP/KR`, `Noto Color Emoji`, and Noto script families) in `src/text/renderer.rs`, closing the `fontdb` no-op and empty `cosmic-text` Android fallback gap.
- `lumina-ui`: seeded `safe_area_insets()` in `finish_init()` and re-entrant `resumed()`, removed the Phase 4 deferred warning, and enabled `color-fonts` in `examples/form_demo_android/`.

Device-verified on Pixel 9 Pro (Android 15): edge-to-edge safe-area insets, Gboard English and Pinyin Chinese entry (`244` `/system/fonts` faces loaded in ~7 ms; Hanzi renders cleanly without tofu), and soft-keyboard clearance all verified live. Remaining keyboard matrix rows: Samsung Keyboard, SwiftKey, Gboard Japanese inline compose, and Korean in `android-text-input`.

Goal: text_input works with the soft keyboard, including CJK composition.

**Why not winit:** winit emits no `WindowEvent::Ime` and no reliable per-character input
on Android (upstream #1823/#2766/#2305). Waiting on upstream is not a plan.

**The path — `android-text-input`** (`../android-text-input`, plan of record in its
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
- Works under either android-activity backend (NativeActivity, GameActivity):
  `TextInputSession::begin(&AndroidApp, config, initial)`, on jni 0.22.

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

### Phase 5: Platform polish — LANDED (Pixel 9 Pro verified)

- **Back button (landed):** Verified from `winit` 0.30.13 (`platform_impl/android/keycodes.rs`) that `Keycode::Back` arrives as `logical_key = NamedKey::BrowserBack` with `physical_key = PhysicalKey::Unidentified(NativeKeyCode::Android(4))`, and winit marks it `InputStatus::Handled`. `lumina-ui` (`src/app.rs`: `is_system_back_key`) routes `BrowserBack` / `GoBack` through `crate::back::dispatch_back` (topmost overlay first, then innermost `BackHandlerRegistration` / `NavigationStack`). When unconsumed at the root screen on Android (and gated by `on_close`), `Renderer::move_android_task_to_back` calls `Activity.moveTaskToBack(true)` via `lumina-android-insets` instead of `event_loop.exit()`, matching Android 12+ root-back behavior and avoiding winit's one-shot `EVENT_LOOP_CREATED` relaunch error.
- **Insets / display cutout (landed):** `crates/lumina-android-insets` reads `DecorView.getRootWindowInsets()` (`systemBars() | displayCutout() | ime()` on API 30+, `getSystemWindowInset*` on API 26–29), seeded in `finish_init()` and re-entrant `resumed()`, with `content_rect()` fallback before window attachment.
- **cfg gates audit (landed):** Audited `lumina` and `lumina-ui` for desktop-only APIs: zero `std::process::exit` or `dirs` usages; `arboard`, `rfd`, `tray-icon`, `muda`, and desktop clipboard/file-dialog helpers are excluded on `target_os = "android"`; `lumina::platform::password_echo()` returns Android's 1500 ms echo delay; `request_close()` on Android routes through `moveTaskToBack(true)` rather than `event_loop.exit()`; CI workflows in both repos check out `../android-text-input` alongside `../fontdf`.
- **Accessibility / TalkBack (known upstream gap):** Verified in `accesskit_winit` 0.33.2 (`src/platform_impl/android.rs`) that its optional `accesskit_android` feature (`accesskit_android 0.7.5`, `embedded-dex`) hardcodes `GameActivity.mSurfaceView` (`Lcom/google/androidgamesdk/GameActivity$InputEnabledSurfaceView;`) and panics on `NativeActivity`. With that feature disabled, `accesskit_winit` compiles its `null` no-op adapter cleanly on Android. TalkBack on `NativeActivity` waits on upstream `accesskit_winit` (or passing `NativeActivity`'s content/decor `View` to `accesskit_android::InjectingAdapter` once prioritized) rather than a hand-rolled bridge.
- **Theme:** Touch-first theme tokens (`Density`, `InteractionFeedback::Ripple`, `ScrollOverscroll::Glow`) and shared touch text-selection chrome (handles, magnifier loupe, floating Cut/Copy/Paste/Select All bar) are already in `lumina-ui`.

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
