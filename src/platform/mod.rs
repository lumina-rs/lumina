//! Platform integration for direct rendering and desktop features.
//!
//! This module provides:
//!
//! - **Winit**: Integration helpers for winit-based applications (cursor, etc.)
//! - **DRM/KMS**: Direct rendering on Linux without a window manager
//! - **Desktop**: Native OS integration (file dialogs, system tray, menus, clipboard)
//!
//! # Winit Integration
//!
//! For winit-based applications, use the [`winit`] module to apply platform effects:
//!
//! ```rust,ignore
//! use lumina::platform::winit as lumina_winit;
//!
//! let output = renderer.frame(clear, time)?
//!     .animated_view_tree(&tree)
//!     .present()?;
//!
//! // Apply cursor changes automatically
//! lumina_winit::apply_cursor(&window, output.cursor);
//! ```
//!
//! # Feature Flags
//!
//! - `platform-drm`: Enables DRM/KMS and evdev input (Linux only, no C library dependencies)
//! - `platform-logind`: Session handling for the DRM route through logind over D-Bus
//! - `platform-gbm`: Adds GBM buffer support for zero-copy GPU rendering (requires libgbm)
//! - `desktop`: Enables desktop integration features (not available on WASM)
//!
//! # DRM/KMS Usage
//!
//! ```rust,ignore
//! use lumina::platform::{DrmDevice, DisplayConfig, InputProcessor};
//!
//! // Open the default DRM device
//! let device = DrmDevice::open_default()?;
//!
//! // Find connected displays
//! let connectors = device.connectors()?;
//! let display = connectors.iter().find(|c| c.connected).unwrap();
//!
//! // Configure the display with its preferred mode
//! let mode = display.modes.iter().find(|m| m.preferred).unwrap();
//! let mut presenter = DrmPresenter::new(&device, display.handle, mode.clone())?;
//!
//! // Set up input handling, positioned onto that mode
//! let mut input = InputProcessor::new(mode.width, mode.height)?;
//!
//! // Each frame: evdev into the tree, GPU render, copy to the display
//! for event in input.poll() {
//!     tree.handle_evdev_event(gpu.interaction_state_mut(), &event);
//! }
//! presenter.present_rgba(&gpu.render_view_tree(&tree, wgpu::Color::BLACK)?)?;
//! ```
//!
//! # Desktop Integration Usage
//!
//! ```rust,ignore
//! use lumina::{FileDialog, FileDialogConfig, FileFilter, Clipboard};
//!
//! // Open a file dialog without blocking the UI event loop
//! let config = FileDialogConfig::new()
//!     .title("Open Image")
//!     .filter(FileFilter::IMAGE);
//!
//! FileDialog::present_open_file(config, |path| {
//!     if let Some(path) = path {
//!         println!("Selected: {:?}", path);
//!     }
//! });
//!
//! // Access clipboard
//! let mut clipboard = Clipboard::new()?;
//! clipboard.set_text("Hello!")?;
//! ```
//!
//! # Permissions (Linux DRM/KMS)
//!
//! DRM access typically requires membership in the `video` group or
//! running as root:
//!
//! ```bash
//! sudo usermod -a -G video $USER
//! ```
//!
//! Input device access requires membership in the `input` group:
//!
//! ```bash
//! sudo usermod -a -G input $USER
//! ```

// Winit integration (always available since winit is a core dependency)
pub mod winit;

// Android platform services (haptics, ClipboardManager, share sheet) available
// cross-platform as safe no-ops on non-Android targets; soft-keyboard IME
// driver compiles on Android and host tests.
pub mod android;

// iOS platform services (haptics, UIPasteboard, share sheet, native pickers)
// available cross-platform as safe no-ops on non-iOS targets; soft-keyboard
// IME driver compiles on iOS and host tests.
pub mod ios;

// The user's display preferences, read from the system on every target.
pub(crate) mod preferences;

// Native desktop notification backends (macOS UserNotifications, Linux D-Bus,
// Windows WinRT ToastNotificationManager).
pub(crate) mod notifications;

// DRM/KMS module (Linux only with platform-drm feature)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod drm;

// evdev input module (Linux only with platform-drm feature)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod input;

// logind session handling for the DRM route (Linux only with platform-logind)
#[cfg(all(target_os = "linux", feature = "platform-logind"))]
pub mod session;

// Desktop integration module (desktop only — not wasm32, Android, or iOS;
// clipboard alone also lives here)
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    any(feature = "desktop", feature = "clipboard")
))]
pub mod desktop;

// Re-export DRM types for convenience
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use drm::{
    ConnectorHandle, ConnectorInfo, CrtcHandle, DisplayConfig, DrmDevice, DrmError, DrmPresenter,
    DumbBuffer, ModeInfo,
};

#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use input::{InputError, InputEvent, InputProcessor, TouchGesture, TouchState};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use drm::GbmBuffer;

#[cfg(all(target_os = "linux", feature = "platform-logind"))]
pub use session::{
    DeviceClass, LogindSession, PauseKind, SessionAction, SessionError, SessionEvent, SessionPhase,
    SessionState, device_numbers,
};

// Re-export desktop types for convenience
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "clipboard"
))]
pub use desktop::{Clipboard, ClipboardError, ClipboardImage, RichClipboardPayload};
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "desktop"
))]
pub use desktop::{
    FileDialog, FileDialogConfig, FileFilter, RevealError, SystemTray, TrayConfig, TrayError,
    TrayMenuEntry, TrayMenuItem, reveal_in_file_manager,
};

/// Triggers a native mobile haptic feedback pulse (iOS UIKit feedback
/// generators on iOS, `DecorView.performHapticFeedback` on Android).
///
/// Returns `true` when the active mobile platform performed the feedback, or
/// `false` on desktop/web targets (safe no-op).
pub fn trigger_haptic(kind: ios::HapticKind) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::trigger_haptic(kind)
    }
    #[cfg(target_os = "android")]
    {
        android::trigger_haptic(kind)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = kind;
        false
    }
}

/// Whether the host follows Apple keyboard conventions: ⌘ as the primary
/// shortcut modifier, ⌥ for word-wise movement, ⌘+arrows for line/document
/// jumps, and symbol-style shortcut display.
///
/// Native builds resolve this at compile time. Web builds resolve it at
/// runtime from the browser's platform string — one wasm binary serves every
/// visitor, so the host platform cannot be a compile-time fact there. All
/// keyboard-convention branching must go through this function, never
/// `cfg!(target_os = "macos")`, or Mac users in browsers get Windows-style
/// bindings.
pub fn mac_keyboard_conventions() -> bool {
    if let Some(forced) = MAC_CONVENTIONS_OVERRIDE.with(|cell| cell.get()) {
        return forced;
    }
    #[cfg(target_arch = "wasm32")]
    {
        thread_local! {
            static DETECTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
        }
        DETECTED.with(|cache| {
            if let Some(known) = cache.get() {
                return known;
            }
            let mac_like = web_sys::window()
                .map(|window| {
                    let navigator = window.navigator();
                    // `platform` is the reliable signal ("MacIntel", "iPhone",
                    // …); the user agent covers engines that stub it out.
                    let platform = navigator.platform().unwrap_or_default();
                    let user_agent = navigator.user_agent().unwrap_or_default();
                    ["Mac", "iPhone", "iPad", "iPod"]
                        .iter()
                        .any(|p| platform.contains(p))
                        || user_agent.contains("Mac OS X")
                })
                .unwrap_or(false);
            cache.set(Some(mac_like));
            mac_like
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(any(target_os = "macos", target_os = "ios"))
    }
}

thread_local! {
    static MAC_CONVENTIONS_OVERRIDE: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether the host is macOS, whose text is thickened by font smoothing in
/// its applications and browsers alike.
///
/// Native builds resolve this at compile time. Web builds resolve it at
/// runtime from the browser, as [`mac_keyboard_conventions`] does and for
/// the same reason. An iPhone or iPad is not macOS: Core Text on iOS/iPadOS
/// ignores font smoothing (`setShouldSmoothFonts(true)` draws identically to
/// `false`), and Mobile Safari matches unsmoothed Core Text at 2x and 3x — so
/// iOS/iPadOS stay [`GlyphDilation::Undilated`](crate::text::GlyphDilation::Undilated)
/// while sharing Apple's unhinted high-DPI rule through [`host_is_apple`].
/// An iPad that asks for desktop pages calls itself a Mac in every string and
/// is told apart by its touch screen.
pub fn host_is_macos() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        thread_local! {
            static DETECTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
        }
        DETECTED.with(|cache| {
            if let Some(known) = cache.get() {
                return known;
            }
            let macos = web_sys::window().is_some_and(|window| {
                let navigator = window.navigator();
                names_macos(
                    &navigator.platform().unwrap_or_default(),
                    &navigator.user_agent().unwrap_or_default(),
                    navigator.max_touch_points(),
                )
            });
            cache.set(Some(macos));
            macos
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(target_os = "macos")
    }
}

/// Whether a browser's `navigator.platform`, user agent and touch points are
/// those of a Mac. `platform` is the reliable string (`MacIntel` on every
/// Mac, Apple silicon included); the user agent covers an engine that stubs
/// it out. No Mac has a touch screen, and an iPad has five touch points.
#[cfg(any(target_arch = "wasm32", test))]
fn names_macos(platform: &str, user_agent: &str, touch_points: i32) -> bool {
    let mac = if platform.is_empty() {
        user_agent.contains("Macintosh")
    } else {
        platform.starts_with("Mac")
    };
    mac && touch_points <= 1
}

/// Whether the host is an Apple OS (macOS, iOS, or iPadOS), whose Core Text
/// rasterizer draws unhinted at 2x and 3x Retina densities (fitting only whole
/// sizes up to 18 device px per em).
///
/// Unlike [`host_is_macos`], this includes iPhone and iPad (both native
/// `target_os = "ios"` and Mobile Safari / WebKit, including an iPad in
/// desktop-site mode whose `navigator.platform` is `MacIntel`).
pub fn host_is_apple() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        thread_local! {
            static DETECTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
        }
        DETECTED.with(|cache| {
            if let Some(known) = cache.get() {
                return known;
            }
            let apple = web_sys::window().is_some_and(|window| {
                let navigator = window.navigator();
                names_apple(
                    &navigator.platform().unwrap_or_default(),
                    &navigator.user_agent().unwrap_or_default(),
                )
            });
            cache.set(Some(apple));
            apple
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(any(target_os = "macos", target_os = "ios"))
    }
}

/// Whether a browser's `navigator.platform` or user agent names an Apple OS
/// (macOS, iOS, or iPadOS).
#[cfg(any(target_arch = "wasm32", test))]
fn names_apple(platform: &str, user_agent: &str) -> bool {
    const PLATFORMS: [&str; 4] = ["Mac", "iPhone", "iPad", "iPod"];
    if !platform.is_empty() {
        return PLATFORMS.iter().any(|prefix| platform.starts_with(prefix));
    }
    ["Macintosh", "iPhone", "iPad", "iPod"]
        .iter()
        .any(|token| user_agent.contains(token))
}

/// Whether the host is Windows, whose text carries DirectWrite's grayscale
/// contrast enhancement and gamma-1.8 alpha correction in its applications
/// and browsers alike.
///
/// Native builds resolve this at compile time. Web builds resolve it at
/// runtime from the browser, as [`host_is_macos`] does.
pub fn host_is_windows() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        thread_local! {
            static DETECTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
        }
        DETECTED.with(|cache| {
            if let Some(known) = cache.get() {
                return known;
            }
            let windows = web_sys::window().is_some_and(|window| {
                let navigator = window.navigator();
                names_windows(
                    &navigator.platform().unwrap_or_default(),
                    &navigator.user_agent().unwrap_or_default(),
                )
            });
            cache.set(Some(windows));
            windows
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(target_os = "windows")
    }
}

/// Whether a browser's `navigator.platform` or user agent names Windows
/// (`Win32`/`Win64`, or `Windows` in the agent when `platform` is stubbed).
#[cfg(any(target_arch = "wasm32", test))]
fn names_windows(platform: &str, user_agent: &str) -> bool {
    if platform.is_empty() {
        user_agent.contains("Windows")
    } else {
        platform.starts_with("Win")
    }
}

/// Overrides [`mac_keyboard_conventions`] for the current thread.
///
/// `Some(value)` forces the answer; `None` restores platform detection.
/// For tests that render convention-dependent content (shortcut labels)
/// deterministically across platforms, and for embedders that let users
/// choose a keymap style explicitly.
pub fn set_mac_keyboard_conventions(forced: Option<bool>) {
    MAC_CONVENTIONS_OVERRIDE.with(|cell| cell.set(forced));
}

/// How long a password field shows the character just typed before masking
/// it, or `None` where the platform masks at once.
///
/// Phones show it, so a mistyped character on a soft keyboard can be caught:
/// Android for 1.5 s while its "Show passwords" setting is on (the default;
/// the delay is the one `PasswordTransformationMethod` hard-codes, and Qt and
/// Flutter use the same), iOS likewise. Desktops never do. Web builds decide
/// at runtime by whether typing happens on a soft keyboard, as the web input
/// method does.
///
/// Android's setting is not read: a user who turned it off still gets the
/// echo. [`set_password_echo`] lets an embedder that reads it say so.
pub fn password_echo() -> Option<std::time::Duration> {
    if let Some(forced) = PASSWORD_ECHO_OVERRIDE.with(|cell| cell.get()) {
        return forced;
    }
    let soft_keyboard = {
        #[cfg(target_arch = "wasm32")]
        {
            thread_local! {
                static DETECTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
            }
            DETECTED.with(|cache| {
                if let Some(known) = cache.get() {
                    return known;
                }
                let soft = web_sys::window()
                    .is_some_and(|window| crate::web::ime::types_on_soft_keyboard(&window));
                cache.set(Some(soft));
                soft
            })
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            cfg!(any(target_os = "android", target_os = "ios"))
        }
    };
    soft_keyboard.then_some(PHONE_PASSWORD_ECHO)
}

/// Android's `PasswordTransformationMethod` delay, which Qt's Android
/// platform integration and Flutter's three 500 ms cursor ticks match.
const PHONE_PASSWORD_ECHO: std::time::Duration = std::time::Duration::from_millis(1500);

thread_local! {
    static PASSWORD_ECHO_OVERRIDE: std::cell::Cell<Option<Option<std::time::Duration>>> =
        const { std::cell::Cell::new(None) };
}

/// Overrides [`password_echo`] for the current thread.
///
/// `Some(echo)` forces the answer (`Some(None)` turns the echo off);
/// `None` restores platform detection. For tests, and for embedders that
/// read a platform setting lumina does not, such as Android's "Show
/// passwords".
pub fn set_password_echo(forced: Option<Option<std::time::Duration>>) {
    PASSWORD_ECHO_OVERRIDE.with(|cell| cell.set(forced));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod host_tests {
    use super::{
        host_is_apple, host_is_macos, host_is_windows, names_apple, names_macos, names_windows,
    };

    const MAC_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15";
    const IPHONE_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)";
    const WIN_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

    #[test]
    fn a_native_build_knows_its_host_when_it_is_compiled() {
        assert_eq!(host_is_macos(), cfg!(target_os = "macos"));
        assert_eq!(
            host_is_apple(),
            cfg!(any(target_os = "macos", target_os = "ios"))
        );
        assert_eq!(host_is_windows(), cfg!(target_os = "windows"));
    }

    #[test]
    fn a_browser_on_windows_names_windows() {
        assert!(names_windows("Win32", WIN_AGENT));
        assert!(names_windows("Win64", WIN_AGENT));
        assert!(
            names_windows("", WIN_AGENT),
            "the agent stands in for a stubbed platform"
        );
        assert!(!names_windows("MacIntel", MAC_AGENT));
        assert!(!names_windows(
            "Linux x86_64",
            "Mozilla/5.0 (X11; Linux x86_64)"
        ));
        assert!(!names_windows("", ""));
    }

    #[test]
    fn a_browser_on_a_mac_names_macos() {
        assert!(names_macos("MacIntel", MAC_AGENT, 0));
        assert!(
            names_macos("", MAC_AGENT, 0),
            "the agent stands in for a stubbed platform"
        );
    }

    #[test]
    fn other_hosts_do_not() {
        assert!(!names_macos(
            "Win32",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
            0
        ));
        assert!(!names_macos(
            "Linux x86_64",
            "Mozilla/5.0 (X11; Linux x86_64)",
            0
        ));
        assert!(!names_macos("iPhone", IPHONE_AGENT, 5));
        assert!(!names_macos("", IPHONE_AGENT, 5));
        assert!(!names_macos("", "", 0));
    }

    /// Asking for desktop pages, an iPad gives a Mac's platform and agent;
    /// its touch screen is what a Mac does not have.
    #[test]
    fn an_ipad_calling_itself_a_mac_is_told_apart_by_its_touch_screen() {
        assert!(!names_macos("MacIntel", MAC_AGENT, 5));
        assert!(names_apple("MacIntel", MAC_AGENT));
        assert!(names_apple("iPhone", IPHONE_AGENT));
        assert!(names_apple("", IPHONE_AGENT));
        assert!(!names_apple("Win32", WIN_AGENT));
        assert!(!names_apple(
            "Linux x86_64",
            "Mozilla/5.0 (X11; Linux x86_64)"
        ));
        assert!(!names_apple("", ""));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod password_echo_tests {
    use super::{password_echo, set_password_echo};
    use std::time::Duration;

    #[test]
    fn phones_echo_and_desktops_do_not() {
        set_password_echo(None);
        let expected = cfg!(any(target_os = "android", target_os = "ios"))
            .then_some(Duration::from_millis(1500));
        assert_eq!(password_echo(), expected);
    }

    #[test]
    fn an_override_wins_until_it_is_cleared() {
        set_password_echo(Some(Some(Duration::from_millis(200))));
        assert_eq!(password_echo(), Some(Duration::from_millis(200)));
        set_password_echo(Some(None));
        assert_eq!(password_echo(), None);
        set_password_echo(None);
        assert_eq!(
            password_echo().is_some(),
            cfg!(any(target_os = "android", target_os = "ios"))
        );
    }
}
