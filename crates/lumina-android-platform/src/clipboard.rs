//! Native Android system clipboard backed by `android.content.ClipboardManager`.

/// Minimum Android API level providing `ClipboardManager.clearPrimaryClip()`
/// (Android 9 / API 28).
pub const CLEAR_PRIMARY_CLIP_MIN_SDK: i32 = 28;

/// Returns whether `ClipboardManager.clearPrimaryClip()` is available at
/// `sdk_int` (API 28+); earlier API levels overwrite the primary clip with an
/// empty `ClipData.newPlainText("", "")`.
pub fn uses_clear_primary_clip(sdk_int: i32) -> bool {
    sdk_int >= CLEAR_PRIMARY_CLIP_MIN_SDK
}

/// Reads plain text from Android's `ClipboardManager` primary clip.
///
/// Coerces the first clip item via `ClipData.Item.coerceToText(Context)` so
/// plain text and HTML items both read cleanly. Returns `None` if the
/// clipboard is empty, unavailable, or JNI raises an error (logged via
/// `tracing::warn!`, never panics, clears pending Java exceptions).
#[cfg(target_os = "android")]
pub fn get_clipboard_text(app: &android_activity::AndroidApp) -> Option<String> {
    match android_impl::get_clipboard_text(app) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!("failed to read Android clipboard text: {err}");
            None
        }
    }
}

/// Writes plain text to Android's `ClipboardManager` (`ClipData.newPlainText`).
///
/// Returns `true` on success, or `false` if the service was unavailable or JNI
/// raised an error (logged via `tracing::warn!`, never panics, clears Java
/// exceptions).
#[cfg(target_os = "android")]
pub fn set_clipboard_text(app: &android_activity::AndroidApp, text: &str) -> bool {
    match android_impl::set_clipboard_text(app, text) {
        Ok(ok) => ok,
        Err(err) => {
            tracing::warn!("failed to write Android clipboard text: {err}");
            false
        }
    }
}

/// Writes an HTML snippet paired with a plain-text fallback to Android's
/// `ClipboardManager` (`ClipData.newHtmlText`).
///
/// Returns `true` on success, or `false` if the service was unavailable or JNI
/// raised an error (logged via `tracing::warn!`, never panics, clears Java
/// exceptions).
#[cfg(target_os = "android")]
pub fn set_clipboard_html(
    app: &android_activity::AndroidApp,
    html: &str,
    plain_text: &str,
) -> bool {
    match android_impl::set_clipboard_html(app, html, plain_text) {
        Ok(ok) => ok,
        Err(err) => {
            tracing::warn!("failed to write Android clipboard HTML: {err}");
            false
        }
    }
}

/// Clears the Android `ClipboardManager` primary clip.
///
/// Calls `clearPrimaryClip()` on API 28+ and falls back to setting an empty
/// plain-text `ClipData` on API 26–27. Returns `true` on success, or `false`
/// if unavailable or JNI raised an error.
#[cfg(target_os = "android")]
pub fn clear_clipboard(app: &android_activity::AndroidApp) -> bool {
    match android_impl::clear_clipboard(app) {
        Ok(ok) => ok,
        Err(err) => {
            tracing::warn!("failed to clear Android clipboard: {err}");
            false
        }
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use android_activity::AndroidApp;
    use jni::objects::{JObject, JString, JValue};
    use jni::{Env, jni_sig, jni_str};

    use super::uses_clear_primary_clip;
    use crate::android_impl::with_activity;

    fn clipboard_manager<'local>(
        env: &mut Env<'local>,
        activity: &JObject<'_>,
    ) -> Result<Option<JObject<'local>>, jni::errors::Error> {
        let service_name = JString::from_jni_str(env, jni_str!("clipboard"))?;
        let mgr = env
            .call_method(
                activity,
                jni_str!("getSystemService"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                &[JValue::Object(&service_name)],
            )?
            .l()?;
        if mgr.is_null() {
            Ok(None)
        } else {
            Ok(Some(mgr))
        }
    }

    pub(super) fn get_clipboard_text(
        app: &AndroidApp,
    ) -> Result<Option<String>, jni::errors::Error> {
        with_activity(app, None, |env, activity| {
            let Some(mgr) = clipboard_manager(env, activity)? else {
                return Ok(None);
            };
            let has_clip = env
                .call_method(&mgr, jni_str!("hasPrimaryClip"), jni_sig!("()Z"), &[])?
                .z()?;
            if !has_clip {
                return Ok(None);
            }
            let clip = env
                .call_method(
                    &mgr,
                    jni_str!("getPrimaryClip"),
                    jni_sig!("()Landroid/content/ClipData;"),
                    &[],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(None);
            }
            let count = env
                .call_method(&clip, jni_str!("getItemCount"), jni_sig!("()I"), &[])?
                .i()?;
            if count <= 0 {
                return Ok(None);
            }
            let item = env
                .call_method(
                    &clip,
                    jni_str!("getItemAt"),
                    jni_sig!("(I)Landroid/content/ClipData$Item;"),
                    &[JValue::Int(0)],
                )?
                .l()?;
            if item.is_null() {
                return Ok(None);
            }
            let text_cs = env
                .call_method(
                    &item,
                    jni_str!("coerceToText"),
                    jni_sig!("(Landroid/content/Context;)Ljava/lang/CharSequence;"),
                    &[JValue::Object(activity)],
                )?
                .l()?;
            if text_cs.is_null() {
                return Ok(None);
            }
            let text_str_obj = env
                .call_method(
                    &text_cs,
                    jni_str!("toString"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if text_str_obj.is_null() {
                return Ok(None);
            }
            let jstr = env.cast_local::<JString>(text_str_obj)?;
            Ok(Some(jstr.try_to_string(env)?))
        })
    }

    pub(super) fn set_clipboard_text(
        app: &AndroidApp,
        text: &str,
    ) -> Result<bool, jni::errors::Error> {
        with_activity(app, false, |env, activity| {
            let Some(mgr) = clipboard_manager(env, activity)? else {
                return Ok(false);
            };
            let label = JString::from_jni_str(env, jni_str!(""))?;
            let jtext = JString::from_str(env, text)?;
            let clip = env
                .call_static_method(
                    jni_str!("android/content/ClipData"),
                    jni_str!("newPlainText"),
                    jni_sig!("(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;"),
                    &[JValue::Object(&label), JValue::Object(&jtext)],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(false);
            }
            env.call_method(
                &mgr,
                jni_str!("setPrimaryClip"),
                jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;
            Ok(true)
        })
    }

    pub(super) fn set_clipboard_html(
        app: &AndroidApp,
        html: &str,
        plain_text: &str,
    ) -> Result<bool, jni::errors::Error> {
        with_activity(app, false, |env, activity| {
            let Some(mgr) = clipboard_manager(env, activity)? else {
                return Ok(false);
            };
            let label = JString::from_jni_str(env, jni_str!(""))?;
            let jplain = JString::from_str(env, plain_text)?;
            let jhtml = JString::from_str(env, html)?;
            let clip = env
                .call_static_method(
                    jni_str!("android/content/ClipData"),
                    jni_str!("newHtmlText"),
                    jni_sig!(
                        "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;Ljava/lang/String;)Landroid/content/ClipData;"
                    ),
                    &[
                        JValue::Object(&label),
                        JValue::Object(&jplain),
                        JValue::Object(&jhtml),
                    ],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(false);
            }
            env.call_method(
                &mgr,
                jni_str!("setPrimaryClip"),
                jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;
            Ok(true)
        })
    }

    pub(super) fn clear_clipboard(app: &AndroidApp) -> Result<bool, jni::errors::Error> {
        with_activity(app, false, |env, activity| {
            let Some(mgr) = clipboard_manager(env, activity)? else {
                return Ok(false);
            };
            if uses_clear_primary_clip(AndroidApp::sdk_version()) {
                env.call_method(&mgr, jni_str!("clearPrimaryClip"), jni_sig!("()V"), &[])?;
                return Ok(true);
            }
            let empty = JString::from_jni_str(env, jni_str!(""))?;
            let clip = env
                .call_static_method(
                    jni_str!("android/content/ClipData"),
                    jni_str!("newPlainText"),
                    jni_sig!("(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;"),
                    &[JValue::Object(&empty), JValue::Object(&empty)],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(false);
            }
            env.call_method(
                &mgr,
                jni_str!("setPrimaryClip"),
                jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_primary_clip_threshold_matches_android_9() {
        assert!(!uses_clear_primary_clip(26));
        assert!(!uses_clear_primary_clip(27));
        assert!(uses_clear_primary_clip(28));
        assert!(uses_clear_primary_clip(36));
    }
}
