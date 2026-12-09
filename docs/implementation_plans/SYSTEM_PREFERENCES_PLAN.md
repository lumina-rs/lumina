# System Preferences

> **Status:** slices 1–3 done (2026-10-30), slice 5 done (2026-11-01) and checked live on KDE Plasma, not yet on GNOME; slice 6 (Windows) done 2026-11-05 and checked live on Windows 11; slice 4 (lumina-ui) done 2026-11-13.
> **Repos touched:** `lumina` (types, readers, renderer, compositor), `lumina-ui`
> (theme and motion follow the renderer), `lumina-builder` (reads the colour scheme).

## Problem

An app should look and move the way its user has asked the system for: dark or
light, reduced motion, reduced transparency, increased contrast. Lumina reads
two of the four, reads them once, and delivers neither to most of what should
respond.

| Preference | Read today | Followed while running | Wrong today |
|---|---|---|---|
| Colour scheme | a process per read (`defaults`, `reg`, `busctl`/`gsettings`) | `Renderer` on winit's `ThemeChanged` | lumina-ui's `ThemeContext` follows only if the app calls `apply_color_scheme` itself; the Linux portal reply is parsed by searching for the characters `1` and `2` |
| Reduced motion | the same processes | **never**: lumina-ui caches the first read for the life of the process | Windows reads `MinAnimate` (the minimize animation), not `SPI_GETCLIENTAREAANIMATION`, the setting browsers read; Linux reads a GNOME key rather than the portal's own `reduced-motion` |
| Reduced transparency | **not read** | — | `BackdropConfig::reduced_transparency` exists, but nothing sets it from the system, and the clipped render path (every `ViewTree`) ignores it: such a region blurs anyway |
| Increased contrast | **not read** | — | — |

The types exist three times: `api::MotionPreference`, `platform::{ColorScheme,
SystemPreferences}` (the struct only with the `desktop` feature), and the web's
own `WebColorScheme`/`WebMotionPreference`/`WebPreferences`.

## Goal

One set of preferences, read correctly on every platform, followed while the
app runs, and acted on by everything that should respond, with no code in the
app. An app can override any preference (an in-app accessibility screen, a
test), and a headless render never reads the machine it runs on.

## Non-goals

- **Forced colours** (Windows contrast themes, CSS `forced-colors: active`):
  the system dictates a palette. A theme concern of its own; increased
  contrast is reported for it meanwhile.
- **Fitted accessibility states of the glass materials**: the measured glass
  plan's slice 6 measured what the reference does (reduced transparency is a
  near-opaque frost, increased contrast a heavier fill); fitting them is that
  plan's work.
- Text size, accent colour, Android and iOS readers.

## Shape

### Types (`api`, every target)

```rust
pub struct SystemPreferences {
    pub color_scheme: ColorScheme,          // Light, Dark
    pub motion: MotionPreference,           // NoPreference, Reduce
    pub transparency: TransparencyPreference, // NoPreference, Reduce
    pub contrast: ContrastPreference,       // NoPreference, More, Less
}

pub struct PreferenceOverrides {            // None follows the system
    pub color_scheme: Option<ColorScheme>,
    pub motion: Option<MotionPreference>,
    pub transparency: Option<TransparencyPreference>,
    pub contrast: Option<ContrastPreference>,
}
```

These are CSS's user-preference media features, axis for axis; contrast is
its own axis, not a colour scheme (this replaces lumina-ui's planned
`ColorScheme::HighContrast*` variants). `ColorScheme` moves from `platform` to
`api` beside `MotionPreference`. `SystemPreferences::detect()` reads all four;
the per-axis `ColorScheme::detect()` and `MotionPreference::detect()` stay as
the same reads.

### Readers

| Platform | Source | Change signal | Notes |
|---|---|---|---|
| macOS | `NSWorkspace.accessibilityDisplayShould{ReduceMotion,ReduceTransparency,IncreaseContrast}`; `AppleInterfaceStyle` from `NSUserDefaults` | none subscribed: re-read (below) | safe in objc2-app-kit / objc2-foundation 0.3 |
| Windows | WinRT `UISettings` (`AnimationsEnabled`, `AdvancedEffectsEnabled`, colour values), `AccessibilitySettings::HighContrast` | `UISettings`' `…Changed` events; a contrast theme raises `ColorValuesChanged` | safe in `windows` 0.62; `HighContrastChanged` needs a `CoreWindow` |
| Linux | XDG portal `org.freedesktop.appearance`: `color-scheme`, `contrast`, `reduced-motion`; where a standard key is missing, the desktop's own through the same portal (slice 5) | `SettingChanged` | a `zbus` proxy, like the logind one; there is no transparency key, so Linux reports none |
| Web | `matchMedia`: `prefers-color-scheme`, `prefers-reduced-motion`, `prefers-reduced-transparency`, `prefers-contrast` | each query's `change` event | `prefers-reduced-transparency` is not in every browser; absent reads as no preference |

**macOS subscribes to nothing (decided 2026-10-28).** The change notification
(`NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`) can only be
observed through `unsafe` calls: a split crate would own three of them (the
notification name is an `extern static`, `addObserverForName…` and
`removeObserver`). The reads are safe and cost a few message sends, so the
renderer re-reads them on every frame it draws and when the window gains
focus, is shown or changes theme. What that misses: an app that is idle and
unfocused while the user flips the switch beside it updates when it is next
focused or drawn. winit offers nothing to ride on: it drops appearance changes
that differ only in contrast.

### Delivery

The `Renderer` owns the preferences. It reads them when it is created, re-reads
them on the window events it already receives (`handle_window_event`: focus,
visibility, theme) and, on macOS, on every frame. On platforms that push
changes it holds the watcher, which records the new value and wakes the window
with `request_redraw`; the next frame applies it. Any loop that forwards window
events to the renderer, `AppLoop`, lumina-ui's runner or a hand-written one,
follows the system with no further code.

- `Renderer::preferences()` is the effective value: the system's, with
  `Renderer::set_preference_overrides` applied over it.
  `Renderer::system_preferences()` is the system's reading under them, so an
  appearance setting can say what "follow the system" means and drop an
  override that asks for what the system already prefers.
- `HeadlessConfig::preferences` fixes a headless context's preferences
  (default: no preference anywhere); headless never reads the machine.
- A `Compositor` driven directly takes the one preference it acts on,
  transparency, through a setter; such an app reads with
  `SystemPreferences::detect()`.

### What responds

- **Motion**: the renderer gives every tree it lays out its motion preference
  (`Renderer::layout_view_tree`, `HeadlessContext::layout_view_tree`), so
  presence, layout animation, shared elements and screen transitions follow it.
- **Transparency**: one decision, `BackdropConfig::uses_solid_fallback(preference)`
  (the region asks for it, or the preference is `Reduce`), made by every path
  that meets a backdrop. A reduced region draws its solid fallback under the
  element instead of a blur.
- **The fallback's colour (decided 2026-10-30).** Once the preference made
  every region fall back, every config's default fallback, near-white, turned
  dark glass white under its light text. `BackdropConfig::solid_fallback_color`
  is now an `Option`: a config that names none takes the grey of the effective
  colour scheme (`BackdropConfig::solid_fallback`), sRGB 246 light and 51 dark,
  the reference glass's surface under its reduce-transparency setting.
  `Material::glass` names the grey measured for each variant (regular, menu and
  tool tip 246 and 51; clear 71 and 7), `frosted_glass` names 246 and
  `vibrant_dark` 51; the neutral presets follow the scheme. The compositor
  therefore holds all the preferences (`Compositor::set_preferences`), not only
  transparency. lumina-ui's glass-workshop inspector takes the `Option` too.
- **Colour scheme and contrast**: the engine draws nothing differently for
  them, beyond the fallback's grey. lumina-ui's `ThemeContext` follows both
  from `Renderer::preferences()`: the light/dark pair for the scheme, and
  under `More` the context's high-contrast pair, `HighContrastTheme` light or
  dark for the default context.

## Slices

1. **Engine (done 2026-10-28).** The types and their move into `api`; the
   renderer holding system preferences and overrides; headless preferences;
   motion applied at layout; transparency decided once. As built:
   - The clipped path ignored the region flag before: a `ViewTree` region
     asking for reduced transparency blurred. It and the simple path now insert
     each fallback just before its element (`with_fallbacks`), in the element's
     own shape, rotation and clip (`fallback_beneath`); the walk classifies by
     `BackdropNeed`. Nothing is copied when nothing falls back.
   - The simple path used to report every backdrop as dropped; one that falls
     back is drawn instead. The feedback path draws a falling-back region's
     solid quad between the scene and the foreground and reports only the
     regions that blur.
   - The auto and feedback paths keep the region's rounded-rect fallback
     (`BackdropRegion::solid_fallback_quad`), which ignores rotation and clip
     shape; for an unrotated rounded rect it draws what the clipped path draws,
     which the tests compare byte for byte.
   - Tests: the overrides axis by axis; the fallback helpers; on the GPU, a
     reduced region by its flag and by the preference on the clipped path, the
     preference on the plain, simple and feedback paths, each against the auto
     path or a plain quad; headless preferences reaching the compositor and the
     layout, and a removed row snapping away under reduced motion. Each fails
     with its fix taken out.
   - No platform reads transparency or contrast yet: they read as their
     defaults until slices 2, 3, 5 and 6.
2. **macOS reader (done 2026-10-30)** and the re-read points. As built:
   - `platform/preferences/macos.rs` reads every axis in process and compiles
     on every macOS build, not only with `desktop`: reading preferences is
     accessibility, and lumina-ui apps reached the old readers only because
     its `file-dialogs` feature turns `desktop` on. Linux and Windows lose the
     gate with their readers.
   - The renderer holds a `PreferenceState` (system reading, overrides, and
     whether a reading changed what it acts on) and takes a reading at the
     start of every `frame` and on `Focused(true)`, `Occluded(false)` and
     `ThemeChanged` where `POLLED` (macOS). A reading costs about 0.5 µs on an
     M4. Every change is logged at info.
   - Checked on macOS 27.0.1 with `refractive_glass_demo` running: reduce
     transparency (the glass went solid and came back), increase contrast,
     reduce motion and Light/Dark appearance each reached the renderer within
     a frame of the switch, once each, with nothing observing the change
     notification.
3. **Web reader (done 2026-10-30)** and listeners. As built:
   - `web/preferences.rs` reads all four axes from `matchMedia`; `prefers-contrast: custom`
     and a browser that does not know `prefers-reduced-transparency` read as no
     preference. A `PreferenceWatcher` listens for `change` on each of the five
     queries, notes it and wakes the window; dropping it removes its listeners.
   - The renderer makes one in `set_window` (waking with `request_redraw`) and
     reads again at the next `frame` after a change. `LuminaApp`, which drives a
     `Compositor` itself, sets the transparency preference when it is created
     and reads again before the next render after a change.
   - Tests (`./scripts/test_web.sh web::preferences`, headless Chrome): with
     `matchMedia` stubbed for the five queries, each query reads its own axis, a
     change to any one wakes the page once, and a dropped watcher leaves no
     listener (one left behind throws on every later change). Each fails with
     its fix taken out.
   - Checked in Chrome 154 over the DevTools protocol: under
     `Emulation.setEmulatedMedia` each of the five query strings answers, and
     its list fires `change` when set and when reset; the dark-scheme query
     with Light emulated, since headless Chrome follows the host's Dark mode.
4. **lumina-ui (done 2026-11-13)** follows the renderer: the `reduce_motion`
   cache is gone, and the theme follows the scheme and contrast. As built:
   - `lumina_ui::preferences()` is the renderer's effective preferences, a
     signal the runner publishes with `follow_renderer` before each frame's
     rebuild check and again after the frame is drawn, since the renderer
     reads the system as `frame()` starts. Nothing in lumina-ui reads the
     system. A headless context is followed with `follow_preferences`.
   - `set_reduce_motion` became `set_preference_overrides`: the app's
     overrides for every axis, which `follow_renderer` hands to the renderer,
     so the theme, the glass fallback and motion act on one answer. An
     override made on the renderer in `on_setup` is adopted as the app's.
   - **A switch and the system together.** `toggle_color_scheme()` shows the
     other scheme: it overrides the system's, and a switch back onto what the
     system prefers drops the override, so the app follows the system again.
     That needs the system's reading under an override, which the renderer
     did not give: `Renderer::system_preferences()` is new, published as
     `lumina_ui::system_preferences()`. Every example with a dark-mode
     shortcut uses the toggle and holds no scheme of its own.
   - A `ThemeContext` is not switched by anyone: the theme in effect is
     picked from `preferences()` each time it is read, so a context is in
     step from the moment it is made, and the build Effect reads the
     preferences so a change rebuilds. `apply_color_scheme` is gone.
     `from_color_scheme` holds a scheme for a scene that must look one way;
     `set` shows one theme whatever the preferences.
   - **Contrast.** A context has an optional high-contrast pair
     (`with_high_contrast`). `ThemeContext::system()`, the one an app gets by
     default, carries `HighContrastTheme` light and dark. An app's own pair
     without one keeps its design under `More`: lumina-ui does not put
     another design over the app's. `Less` picks nothing.
   - `HighContrastTheme::dark()` is new, white on black: the light palette
     mirrored role for role, each foreground 7:1 or better on black. Without
     it a dark-scheme user asking for more contrast would have been given a
     white app.
   - Tests: a context under each scheme and contrast, held and set contexts,
     an effect re-running on a change; reduced motion through followed
     preferences in the navigation stack and the overlay resolver; on the
     GPU, a scene on the system context under each preference against the
     same scene on the theme it should pick, byte for byte, and the dark
     high-contrast theme through the light one's seven scenes. Each fails
     with its fix taken out. The runner's own wiring needs a window, so no
     test covers it.
   - Checked on macOS 27.2 with a window that set overrides from a timer:
     with no theme code it opened on the system's dark scheme in Obsidian,
     and dark with more contrast, light with more contrast, light with
     reduced motion and no override at all each reached the renderer, the
     rebuilt theme and the tree's motion preference in the frame after it
     was set, one build each. `toggle_color_scheme` from the same timer went
     light over the system's dark, back to following it with the override
     dropped, and light again, with the system's reading still dark
     throughout.
   - Checked on macOS 27.2 with `navigation_demo` left idle on its Settings
     screen behind System Settings: Light and Dark, Increase contrast on and
     off twice, and Reduce motion on and off each reached the renderer once.
     The window took the appearance at once, as winit reports it, and high
     contrast and reduced motion when it was next hovered or focused, which
     is what subscribing to nothing on macOS allows; its two switches moved
     with the system's.
   - The toggle and the system together, same demo: ⌘D went light over a
     dark system and ⌘D again went back to dark; the system switched to
     Light and back was then followed, so the second press had dropped the
     override. With the demo toggled light and the system then switched to
     Light, nothing changed, and one ⌘D went dark: no dead press.
5. **Linux reader (done 2026-11-01)** and its watcher. As built:
   - `platform/preferences/portal.rs` reads on every Linux build, not only
     with `desktop`; zbus becomes a plain Linux dependency, already in every
     default build through AccessKit and rfd. The `busctl` and `gsettings`
     processes are gone, and `desktop/preferences.rs` holds only Windows.
   - A `Watcher` reads on a thread of its own: rfd compiles zbus with tokio,
     whose blocking calls panic on a thread already inside an app's tokio
     runtime. It subscribes to `SettingChanged` before its `ReadAll`, so a
     change between the two still arrives, and wakes the window on a change.
     Dropping it closes a channel the thread races against the signals, and
     joins the thread.
   - The renderer starts the watcher before it creates its GPU device and
     takes the first reading after, waiting at most `FIRST_READING_TIMEOUT`
     (250 ms, in `LIMITS.md`) from the start. A cold portal answered in
     89–112 ms and device creation took 177–187 ms on the same desktop, so a
     working portal adds nothing to startup; a later answer arrives as a
     change. `SystemPreferences::detect` reads through the same watcher.
   - `PreferenceSource` (`platform/preferences`) now holds how every platform
     learns of a change: the portal, the media queries, winit's theme event,
     macOS's per-frame reading. The renderer keeps one field and no platform
     `cfg` for it.
   - Which portals answer what, from the backends' sources and this desktop's
     bus: GNOME's added `contrast` (from `high-contrast`) in 2024 and
     `reduced-motion` late in 2025; KDE's added `reduced-motion` (from
     `AnimationDurationFactor` = 0) late in 2025 and has no `contrast`; the
     GTK backend answers `color-scheme` and `contrast`, never
     `reduced-motion`. **Decided (2026-11-01):** a standard key wins
     wherever it is reported; where it is not, the desktop's own key from the
     same portal stands in: GNOME's `enable-animations` (what its Reduce
     Animation switch set, and what Firefox reads as reduced motion on GTK),
     KDE's `AnimationDurationFactor`, GNOME's `high-contrast`. Standard keys
     only would have read no preference for motion on every GNOME before 50.
   - Checked live on KDE Plasma 6.8.2 (xdg-desktop-portal 1.22.1, `kde;gtk`
     for Settings) with `per_edge_border_demo` idle: Light, Dark, Instant
     animations and back each reached the renderer once, 0.10–0.19 ms after
     the portal's signal. KDE's portal announces no change to
     `AnimationDurationFactor`; the GTK backend's `enable-animations` changed
     with it. GNOME not yet checked.
   - Tests: the watcher against a fake portal over a socket pair: the first
     reading, a change and its one wake, a restatement and an outranked key
     waking nothing, a desktop's own key followed, a change during the read,
     no portal and no bus answering at once, a reading past the timeout, a
     drop mid-read; the keys and their precedence directly. Each fails with
     its fix taken out.
6. **Windows reader (done 2026-11-05)**, checked live on Windows 11. As built:
   - `platform/preferences/winrt.rs` reads every axis in process through
     `windows` 0.62's safe WinRT bindings, on every Windows build, not only
     with `desktop`; `desktop/preferences.rs` and its `reg` processes are
     gone. `windows` was already in every Windows build through wgpu's DX12
     backend and AccessKit; lumina turns on `Foundation`, `UI` and
     `UI_ViewManagement`.
   - The colour scheme is the test Microsoft documents for desktop apps: dark
     where `UISettings::GetColorValue(Foreground)` is light (`IsColorLight`,
     2R + 5G + B above 8 × 128). Motion is `AnimationsEnabled` (Settings'
     Animation effects), transparency `AdvancedEffectsEnabled` (Transparency
     effects), contrast `AccessibilitySettings::HighContrast` (a contrast
     theme is on), reported as `More` as the non-goals have it. An axis whose
     call fails reads as its default.
   - A `Watcher` subscribes to `UISettings`' `ColorValuesChanged`,
     `AdvancedEffectsEnabledChanged` and `AnimationsEnabledChanged` (Windows
     10 2004 on); the renderer's first reading comes after, so a change
     between the two is followed. Contrast has no event of its own:
     `AccessibilitySettings::HighContrastChanged` depends on a `CoreWindow`
     for the subscribing thread (Microsoft's reference says so, for WinUI 3
     desktop windows), a winit window has none, and subscribing fails with
     `0x80070490` "Element not found" on a test thread and in a windowed app
     alike. Switching a contrast theme on or off raises `ColorValuesChanged`,
     whose handler reads the contrast with the rest. The documented
     replacement, the Windows App SDK's `ThemeSettings.Changed`, needs that
     SDK's runtime installed. The system raises them
     on threads of its own. Each handler takes a whole reading there, under
     the watcher's lock so that of two racing events the later reading is
     kept, and wakes the window only when the reading differs; a frame takes
     the change without a WinRT call. Every handler reads every axis, because
     which events a desktop app is sent for a switch is the system's choice.
     Handlers read through settings objects of their own, so none keeps alive
     the object it is registered on; dropping the watcher removes them.
   - Nothing reads on focus or per frame: every switch raises an event the
     watcher follows on every supported Windows.
   - winit's `ThemeChanged` takes a whole reading rather than winit's scheme:
     winit reads light under every contrast theme
     (`should_apps_use_dark_mode() && !is_high_contrast()`, through an
     undocumented uxtheme ordinal), and the scheme keeps one source.
   - Tests: the scheme test at its threshold and by its weights; a changed
     reading waking once and taken once, a restatement waking nothing, the
     owner's reading leaving no change to report; a watcher subscribing to all
     three events and reading what `detect` reads. They run only on Windows:
     CI's Windows job compiles them (`clippy --all-targets`) and runs none.
     Run on Windows 11 (build 26300), each fails with its fix taken out. The
     restatement check is load-bearing outside the tests too: with it taken
     out the watcher test fails as well, because the system raised an event
     while it ran with nothing switched.
   - Checked live on Windows 11 (build 26300) with `per_edge_border_demo`
     idle and unfocused, the events each switch raised:

     | Switch | Events | Reached the renderer |
     |---|---|---|
     | Light, Dark | `ColorValuesChanged` and `AdvancedEffectsEnabledChanged`, two bursts 25–85 ms apart | once each |
     | Transparency effects off, on | `ColorValuesChanged` and `AdvancedEffectsEnabledChanged` | once each |
     | Animation effects off, on | `AnimationsEnabledChanged` only | once each |
     | Night sky, Desert (contrast themes) | `ColorValuesChanged` and `AdvancedEffectsEnabledChanged` three times, two bursts | once each |
     | Contrast theme None | the same | twice, 190 ms apart |

     Under a contrast theme the scheme follows the theme's text: Night sky
     reads dark, Desert light, as browsers' `prefers-color-scheme` follows
     the theme's canvas. Leaving one, the system clears its contrast flag
     before it restores the mode's colours, so for 190 ms it reports no
     contrast with the theme's foreground (Desert's black text, read as
     light) before the mode's dark one. Both readings are what the system
     reported at the time, so the renderer follows both; holding readings
     back to skip the first would delay every switch. Starting the watcher
     took 2.3 ms and the first reading 0.22 ms.

`docs/analyses/UNSAFE_BOUNDARY.md` records the macOS decision with slice 2.
