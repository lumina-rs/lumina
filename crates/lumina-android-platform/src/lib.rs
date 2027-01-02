//! Safe Android JNI Activity platform bridge for Lumina.
//!
//! Isolates the single `unsafe` JNI cast needed to borrow `AndroidApp`'s
//! Activity global reference behind a safe, panic-free API (zero exported
//! `unsafe fn`) so `lumina` itself stays `unsafe_code = "forbid"`:
//! - `window_insets` queries `DecorView.getRootWindowInsets()` (`systemBars() |
//!   displayCutout() | ime()` on API 30+, `getSystemWindowInset*` on API
//!   26–29) so Android 15 edge-to-edge layouts clear status/navigation bars,
//!   display cutouts, and the soft keyboard where `NativeActivity`'s
//!   `content_rect()` reports the full surface.
//! - `move_task_to_back` invokes `Activity.moveTaskToBack(true)` for Android
//!   12+ root-back behavior without terminating `NativeActivity`.
//! - [`preferences`] reads `Configuration` (`uiMode`, `fontScale`),
//!   `Settings.Global` (`animator_duration_scale`), `Settings.Secure`
//!   (`high_text_contrast_enabled`), and Material You dynamic accent
//!   (`android.R.color.system_accent1_500` on API 31+) into [`AndroidPreferences`].
//! - [`haptics`] triggers native haptic feedback via
//!   `DecorView.performHapticFeedback(int)`.
//! - [`clipboard`] reads, writes (plain text and HTML), and clears Android's
//!   `ClipboardManager`.
//! - [`a11y`] bridges Android TalkBack on `NativeActivity` via
//!   `accesskit_android::InjectingAdapter` (embedded DEX, behind the `a11y`
//!   feature) and queries/announces through `AccessibilityManager`.
//! - [`pickers`] presents Android's Storage Access Framework document picker
//!   (`ACTION_OPEN_DOCUMENT`) and Photo Picker (`ACTION_PICK_IMAGES`) via an
//!   embedded-DEX headless `Fragment` with zero Gradle or manifest edits.
//! - [`share`] presents Android's system Share Sheet via `Intent.ACTION_SEND`
//!   and `Intent.createChooser`.

pub mod a11y;
pub mod clipboard;
pub mod haptics;
pub mod pickers;
pub mod preferences;
pub mod share;

#[cfg(all(target_os = "android", feature = "a11y"))]
pub use a11y::AndroidAccessibilityAdapter;
pub use a11y::{AndroidAccessibilityStatus, AnnouncementPriority, sanitize_announcement_text};
#[cfg(target_os = "android")]
pub use a11y::{accessibility_status, is_talkback_running, post_announcement};
pub use clipboard::{CLEAR_PRIMARY_CLIP_MIN_SDK, uses_clear_primary_clip};
#[cfg(target_os = "android")]
pub use clipboard::{clear_clipboard, get_clipboard_text, set_clipboard_html, set_clipboard_text};
#[cfg(target_os = "android")]
pub use haptics::trigger_haptic;
pub use haptics::{
    CONFIRM_REJECT_MIN_SDK, HAPTIC_CLOCK_TICK, HAPTIC_CONFIRM, HAPTIC_CONTEXT_CLICK,
    HAPTIC_KEYBOARD_TAP, HAPTIC_LONG_PRESS, HAPTIC_REJECT, HAPTIC_VIRTUAL_KEY, HapticKind,
    haptic_constant_for_kind,
};
pub use pickers::{
    DEFAULT_DOCUMENT_MIME, DocumentPickerConfig, MAX_PICKER_FILE_BYTES, PhotoPickerResult,
    PickerResult, normalize_mime_types,
};
#[cfg(target_os = "android")]
pub use pickers::{present_document_picker, present_photo_picker};
#[cfg(target_os = "android")]
pub use preferences::read_preferences;
pub use preferences::{
    AndroidPreferences, MATERIAL_YOU_MIN_SDK, UI_MODE_NIGHT_MASK, UI_MODE_NIGHT_YES, argb_to_srgb,
    read_preferences_default, sanitize_font_scale, ui_mode_is_dark,
};
pub use share::SharePayload;
#[cfg(target_os = "android")]
pub use share::present_share_sheet;

/// Window insets in physical pixels (the coordinate space Android's
/// `WindowInsets` reports).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhysicalInsets {
    /// Top inset in physical pixels (status bar / top cutout).
    pub top: i32,
    /// Right inset in physical pixels (landscape nav bar / side cutout).
    pub right: i32,
    /// Bottom inset in physical pixels (navigation/gesture bar / soft keyboard).
    pub bottom: i32,
    /// Left inset in physical pixels (landscape nav bar / side cutout).
    pub left: i32,
}

impl PhysicalInsets {
    /// All-zero insets.
    pub const ZERO: Self = Self {
        top: 0,
        right: 0,
        bottom: 0,
        left: 0,
    };
}

/// Queries the current combined `systemBars() | displayCutout() | ime()`
/// window insets in physical pixels from the activity's `DecorView`.
///
/// Uses `WindowInsets.getInsets(int)` on API 30+ and falls back to
/// `getSystemWindowInset{Left,Top,Right,Bottom}()` on API 26–29.
///
/// Returns `None` if the activity window or root `WindowInsets` is not yet
/// attached, or if any JNI call fails (logged via `tracing::warn!`, never
/// panics and always clears pending Java exceptions).
#[cfg(target_os = "android")]
pub fn window_insets(app: &android_activity::AndroidApp) -> Option<PhysicalInsets> {
    match android_impl::read_window_insets(app) {
        Ok(insets) => insets,
        Err(err) => {
            tracing::warn!("failed to read Android WindowInsets: {err}");
            None
        }
    }
}

/// Moves the activity's task to the background (`Activity.moveTaskToBack(true)`).
///
/// Used on Android when a system Back press is unconsumed at the root screen
/// (or when an app calls `request_close()`): calling `event_loop.exit()` would
/// finish `NativeActivity` while Android keeps the process alive, causing
/// winit's one-shot `EVENT_LOOP_CREATED` guard to reject a subsequent relaunch.
/// Moving the task to the background matches Android 12+'s root-back behavior
/// and drives the normal `suspended()` / `resumed()` surface lifecycle instead.
///
/// Returns `true` if `moveTaskToBack(true)` succeeded, or `false` if the
/// activity handle was unavailable or JNI raised an error (logged via
/// `tracing::warn!`, never panics and always clears pending Java exceptions).
#[cfg(target_os = "android")]
pub fn move_task_to_back(app: &android_activity::AndroidApp) -> bool {
    match android_impl::move_task_to_back(app) {
        Ok(moved) => moved,
        Err(err) => {
            tracing::warn!("failed to call Activity.moveTaskToBack(true): {err}");
            false
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) mod android_impl {
    use android_activity::AndroidApp;
    use jni::objects::{JObject, JValue};
    use jni::refs::Global;
    use jni::{Env, JavaVM, jni_sig, jni_str};

    use super::PhysicalInsets;

    /// Borrows `app`'s JNI Activity global reference inside an attached JNI
    /// thread and clears any pending Java exception if `f` raises one.
    pub(crate) fn with_activity<T>(
        app: &AndroidApp,
        default: T,
        f: impl FnOnce(&mut Env, &JObject<'_>) -> Result<T, jni::errors::Error>,
    ) -> Result<T, jni::errors::Error> {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        if raw.is_null() {
            return Ok(default);
        }
        let vm = JavaVM::singleton()?;
        vm.attach_current_thread(|env| -> Result<T, jni::errors::Error> {
            // SAFETY: android-activity documents `activity_as_ptr` as a valid
            // JNI global reference owned by `AndroidApp` for the lifetime of
            // `app`. `app` is borrowed for this whole call and `activity` is
            // dropped before returning.
            #[allow(unsafe_code)]
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw) }?;
            let result = f(env, &activity);
            if matches!(result, Err(jni::errors::Error::JavaException)) {
                env.exception_clear();
            }
            result
        })
    }

    pub(super) fn move_task_to_back(app: &AndroidApp) -> Result<bool, jni::errors::Error> {
        with_activity(app, false, |env, activity| {
            env.call_method(
                activity,
                jni_str!("moveTaskToBack"),
                jni_sig!("(Z)Z"),
                &[JValue::Bool(true)],
            )?
            .z()
        })
    }

    pub(super) fn read_window_insets(
        app: &AndroidApp,
    ) -> Result<Option<PhysicalInsets>, jni::errors::Error> {
        with_activity(app, None, read_with_env)
    }

    fn read_with_env(
        env: &mut Env,
        activity: &JObject<'_>,
    ) -> Result<Option<PhysicalInsets>, jni::errors::Error> {
        let window = env
            .call_method(
                activity,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        if window.is_null() {
            return Ok(None);
        }

        let decor_view = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        if decor_view.is_null() {
            return Ok(None);
        }

        let root_insets = env
            .call_method(
                &decor_view,
                jni_str!("getRootWindowInsets"),
                jni_sig!("()Landroid/view/WindowInsets;"),
                &[],
            )?
            .l()?;
        if root_insets.is_null() {
            return Ok(None);
        }

        if AndroidApp::sdk_version() >= 30 {
            let system_bars = env
                .call_static_method(
                    jni_str!("android/view/WindowInsets$Type"),
                    jni_str!("systemBars"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let display_cutout = env
                .call_static_method(
                    jni_str!("android/view/WindowInsets$Type"),
                    jni_str!("displayCutout"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let ime = env
                .call_static_method(
                    jni_str!("android/view/WindowInsets$Type"),
                    jni_str!("ime"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let mask = system_bars | display_cutout | ime;

            let insets = env
                .call_method(
                    &root_insets,
                    jni_str!("getInsets"),
                    jni_sig!("(I)Landroid/graphics/Insets;"),
                    &[JValue::Int(mask)],
                )?
                .l()?;
            if insets.is_null() {
                return Ok(None);
            }

            let top = env
                .get_field(&insets, jni_str!("top"), jni_sig!("I"))?
                .i()?;
            let right = env
                .get_field(&insets, jni_str!("right"), jni_sig!("I"))?
                .i()?;
            let bottom = env
                .get_field(&insets, jni_str!("bottom"), jni_sig!("I"))?
                .i()?;
            let left = env
                .get_field(&insets, jni_str!("left"), jni_sig!("I"))?
                .i()?;

            Ok(Some(PhysicalInsets {
                top: top.max(0),
                right: right.max(0),
                bottom: bottom.max(0),
                left: left.max(0),
            }))
        } else {
            let top = env
                .call_method(
                    &root_insets,
                    jni_str!("getSystemWindowInsetTop"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let right = env
                .call_method(
                    &root_insets,
                    jni_str!("getSystemWindowInsetRight"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let bottom = env
                .call_method(
                    &root_insets,
                    jni_str!("getSystemWindowInsetBottom"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let left = env
                .call_method(
                    &root_insets,
                    jni_str!("getSystemWindowInsetLeft"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;

            Ok(Some(PhysicalInsets {
                top: top.max(0),
                right: right.max(0),
                bottom: bottom.max(0),
                left: left.max(0),
            }))
        }
    }
}
