//! Safe Android `WindowInsets` reader for Lumina.
//!
//! On Android 15 (API 35) and edge-to-edge activities, `NativeActivity`'s
//! `content_rect()` reports the full window surface rather than subtracting
//! status bars, navigation/gesture bars, display cutouts, or the soft keyboard.
//! Reading the real insets requires querying `DecorView.getRootWindowInsets()`
//! via JNI, which needs one `unsafe` cast to borrow `AndroidApp`'s Activity
//! reference. This tiny crate isolates that single cast behind a safe,
//! panic-free API so `lumina` itself stays `unsafe_code = "forbid"`.

#![warn(missing_docs)]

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

#[cfg(target_os = "android")]
mod android_impl {
    use android_activity::AndroidApp;
    use jni::objects::{JObject, JValue};
    use jni::refs::Global;
    use jni::{Env, JavaVM, jni_sig, jni_str};

    use super::PhysicalInsets;

    pub(super) fn read_window_insets(
        app: &AndroidApp,
    ) -> Result<Option<PhysicalInsets>, jni::errors::Error> {
        let vm = JavaVM::singleton()?;
        vm.attach_current_thread(
            |env| -> Result<Option<PhysicalInsets>, jni::errors::Error> {
                let result = read_with_env(env, app);
                if matches!(result, Err(jni::errors::Error::JavaException)) {
                    env.exception_clear();
                }
                result
            },
        )
    }

    fn read_with_env(
        env: &mut Env,
        app: &AndroidApp,
    ) -> Result<Option<PhysicalInsets>, jni::errors::Error> {
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        if raw.is_null() {
            return Ok(None);
        }
        // SAFETY: android-activity documents `activity_as_ptr` as a valid JNI
        // global reference owned by `AndroidApp` for the lifetime of `app`.
        // `app` is borrowed for this whole call and `activity` is dropped before
        // returning.
        #[allow(unsafe_code)]
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw) }?;

        let window = env
            .call_method(
                &*activity,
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
