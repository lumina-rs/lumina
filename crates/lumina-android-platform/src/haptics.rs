//! Native Android haptic feedback backed by `View.performHapticFeedback(int)`.

/// `HapticFeedbackConstants.LONG_PRESS` (API 3+).
pub const HAPTIC_LONG_PRESS: i32 = 0;

/// `HapticFeedbackConstants.VIRTUAL_KEY` (API 5+).
pub const HAPTIC_VIRTUAL_KEY: i32 = 1;

/// `HapticFeedbackConstants.KEYBOARD_TAP` (API 8+).
pub const HAPTIC_KEYBOARD_TAP: i32 = 3;

/// `HapticFeedbackConstants.CLOCK_TICK` (API 21+).
pub const HAPTIC_CLOCK_TICK: i32 = 4;

/// `HapticFeedbackConstants.CONTEXT_CLICK` (API 23+).
pub const HAPTIC_CONTEXT_CLICK: i32 = 6;

/// `HapticFeedbackConstants.CONFIRM` (API 30+).
pub const HAPTIC_CONFIRM: i32 = 16;

/// `HapticFeedbackConstants.REJECT` (API 30+).
pub const HAPTIC_REJECT: i32 = 17;

/// Minimum Android API level providing `CONFIRM` and `REJECT` haptic constants.
pub const CONFIRM_REJECT_MIN_SDK: i32 = 30;

/// Tactile feedback pattern mapped to Android's `HapticFeedbackConstants`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HapticKind {
    /// Light physical impact (`CLOCK_TICK`).
    ImpactLight,
    /// Medium physical impact (`VIRTUAL_KEY`).
    ImpactMedium,
    /// Heavy physical impact (`LONG_PRESS`).
    ImpactHeavy,
    /// Soft, cushioned impact (`KEYBOARD_TAP`).
    ImpactSoft,
    /// Rigid, crisp impact (`CONTEXT_CLICK`).
    ImpactRigid,
    /// Discrete UI selection tick (`CLOCK_TICK`).
    Selection,
    /// Task succeeded (`CONFIRM` on API 30+, `VIRTUAL_KEY` on API 26–29).
    NotificationSuccess,
    /// Task completed with a warning (`REJECT` on API 30+, `LONG_PRESS` on API 26–29).
    NotificationWarning,
    /// Task failed (`REJECT` on API 30+, `LONG_PRESS` on API 26–29).
    NotificationError,
}

/// Maps `kind` and the running Android API level (`sdk_int`) to the appropriate
/// `android.view.HapticFeedbackConstants` integer value.
///
/// Uses `CONFIRM` / `REJECT` on API 30+ and falls back to `VIRTUAL_KEY` /
/// `LONG_PRESS` on API 26–29.
pub fn haptic_constant_for_kind(kind: HapticKind, sdk_int: i32) -> i32 {
    match kind {
        HapticKind::ImpactLight | HapticKind::Selection => HAPTIC_CLOCK_TICK,
        HapticKind::ImpactSoft => HAPTIC_KEYBOARD_TAP,
        HapticKind::ImpactMedium => HAPTIC_VIRTUAL_KEY,
        HapticKind::ImpactRigid => HAPTIC_CONTEXT_CLICK,
        HapticKind::ImpactHeavy => HAPTIC_LONG_PRESS,
        HapticKind::NotificationSuccess => {
            if sdk_int >= CONFIRM_REJECT_MIN_SDK {
                HAPTIC_CONFIRM
            } else {
                HAPTIC_VIRTUAL_KEY
            }
        }
        HapticKind::NotificationWarning | HapticKind::NotificationError => {
            if sdk_int >= CONFIRM_REJECT_MIN_SDK {
                HAPTIC_REJECT
            } else {
                HAPTIC_LONG_PRESS
            }
        }
    }
}

/// Triggers native Android haptic feedback via `DecorView.performHapticFeedback(int)`.
///
/// Uses the single-argument overload so the user's system "Touch feedback"
/// setting is honored. Returns `true` if `performHapticFeedback` returned
/// `true`, or `false` if the window/decor view was unavailable or JNI raised
/// an error (logged via `tracing::warn!`, never panics, clears Java exceptions).
#[cfg(target_os = "android")]
pub fn trigger_haptic(app: &android_activity::AndroidApp, kind: HapticKind) -> bool {
    match android_impl::trigger_haptic(app, kind) {
        Ok(performed) => performed,
        Err(err) => {
            tracing::warn!("failed to trigger Android haptic feedback: {err}");
            false
        }
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use android_activity::AndroidApp;
    use jni::objects::{JObject, JValue};
    use jni::{Env, jni_sig, jni_str};

    use super::{HapticKind, haptic_constant_for_kind};
    use crate::android_impl::with_activity;

    pub(super) fn trigger_haptic(
        app: &AndroidApp,
        kind: HapticKind,
    ) -> Result<bool, jni::errors::Error> {
        with_activity(app, false, |env, activity| {
            perform_on_decor_view(env, activity, kind)
        })
    }

    fn perform_on_decor_view(
        env: &mut Env,
        activity: &JObject<'_>,
        kind: HapticKind,
    ) -> Result<bool, jni::errors::Error> {
        let window = env
            .call_method(
                activity,
                jni_str!("getWindow"),
                jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        if window.is_null() {
            return Ok(false);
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
            return Ok(false);
        }

        let constant = haptic_constant_for_kind(kind, AndroidApp::sdk_version());
        env.call_method(
            &decor_view,
            jni_str!("performHapticFeedback"),
            jni_sig!("(I)Z"),
            &[JValue::Int(constant)],
        )?
        .z()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haptic_constants_map_api_30_plus_and_api_26_to_29_fallbacks() {
        for sdk in [26, 29] {
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactLight, sdk),
                HAPTIC_CLOCK_TICK
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactSoft, sdk),
                HAPTIC_KEYBOARD_TAP
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactMedium, sdk),
                HAPTIC_VIRTUAL_KEY
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactRigid, sdk),
                HAPTIC_CONTEXT_CLICK
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactHeavy, sdk),
                HAPTIC_LONG_PRESS
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::Selection, sdk),
                HAPTIC_CLOCK_TICK
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::NotificationSuccess, sdk),
                HAPTIC_VIRTUAL_KEY
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::NotificationWarning, sdk),
                HAPTIC_LONG_PRESS
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::NotificationError, sdk),
                HAPTIC_LONG_PRESS
            );
        }

        for sdk in [30, 31, 35, 36] {
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactLight, sdk),
                HAPTIC_CLOCK_TICK
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactSoft, sdk),
                HAPTIC_KEYBOARD_TAP
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactMedium, sdk),
                HAPTIC_VIRTUAL_KEY
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactRigid, sdk),
                HAPTIC_CONTEXT_CLICK
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::ImpactHeavy, sdk),
                HAPTIC_LONG_PRESS
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::Selection, sdk),
                HAPTIC_CLOCK_TICK
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::NotificationSuccess, sdk),
                HAPTIC_CONFIRM
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::NotificationWarning, sdk),
                HAPTIC_REJECT
            );
            assert_eq!(
                haptic_constant_for_kind(HapticKind::NotificationError, sdk),
                HAPTIC_REJECT
            );
        }
    }
}
