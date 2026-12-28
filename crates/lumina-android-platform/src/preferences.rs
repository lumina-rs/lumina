//! Android `Configuration`, `Settings`, and Material You system preference reader.
//!
//! Reads the user's dark mode (`Configuration.uiMode`), font scale
//! (`Configuration.fontScale`), animation scale (`Settings.Global`
//! `animator_duration_scale`), high-contrast text (`Settings.Secure`
//! `high_text_contrast_enabled`), and Material You primary accent color
//! (`android.R.color.system_accent1_500` on API 31+) via the shared safe JNI
//! Activity bridge.

/// Bitmask for `Configuration.UI_MODE_NIGHT_MASK`.
pub const UI_MODE_NIGHT_MASK: i32 = 0x30;

/// Bit value for `Configuration.UI_MODE_NIGHT_YES`.
pub const UI_MODE_NIGHT_YES: i32 = 0x20;

/// Minimum Android API level providing Material You dynamic system palette
/// resources (`android.R.color.system_accent1_500`, Android 12).
pub const MATERIAL_YOU_MIN_SDK: i32 = 31;

/// Snapshot of Android appearance, accessibility, font scale, and Material You
/// accent settings.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct AndroidPreferences {
    /// `true` when `Configuration.uiMode & UI_MODE_NIGHT_MASK == UI_MODE_NIGHT_YES`.
    pub dark_mode: bool,
    /// `Configuration.fontScale`, sanitized to a finite positive scale (default `1.0`).
    pub text_scale: f32,
    /// `true` when `Settings.Global.animator_duration_scale == 0.0` (Developer
    /// Options or Accessibility "Remove animations").
    pub reduce_motion: bool,
    /// `true` when `Settings.Secure.high_text_contrast_enabled != 0` (Android
    /// Accessibility High Contrast Text).
    pub high_contrast: bool,
    /// Resolved Material You `android.R.color.system_accent1_500` as opaque
    /// sRGB `[r, g, b, 1.0]` in `[0.0, 1.0]` on API 31+, or `None` on earlier
    /// API levels or ROMs without the dynamic color resource.
    pub accent_color: Option<[f32; 4]>,
}

impl Default for AndroidPreferences {
    fn default() -> Self {
        Self {
            dark_mode: false,
            text_scale: 1.0,
            reduce_motion: false,
            high_contrast: false,
            accent_color: None,
        }
    }
}

/// Returns whether an Android `Configuration.uiMode` bitfield indicates active
/// night (dark) mode.
pub fn ui_mode_is_dark(ui_mode: i32) -> bool {
    (ui_mode & UI_MODE_NIGHT_MASK) == UI_MODE_NIGHT_YES
}

/// Sanitizes an Android `Configuration.fontScale` value, falling back to `1.0`
/// for non-finite or non-positive values.
pub fn sanitize_font_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// Converts a packed Android ARGB `0xAARRGGBB` color integer into an opaque
/// sRGB `[r, g, b, 1.0]` tuple with each channel normalized to `[0.0, 1.0]`.
pub fn argb_to_srgb(argb: i32) -> [f32; 4] {
    let [_a, r, g, b] = argb.to_be_bytes();
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ]
}

/// Returns default Android preferences (safe fallback / non-Android baseline).
pub fn read_preferences_default() -> AndroidPreferences {
    AndroidPreferences::default()
}

/// Reads the current Android display, accessibility, and Material You accent
/// preferences from `app`'s active `Activity`.
///
/// Never panics and clears any pending Java exceptions; individual optional
/// queries (`Settings.Global`, `Settings.Secure`, Material You accent) fall
/// back independently if unavailable on a given API level or OEM ROM.
#[cfg(target_os = "android")]
pub fn read_preferences(app: &android_activity::AndroidApp) -> AndroidPreferences {
    match android_impl::read_preferences(app) {
        Ok(prefs) => prefs,
        Err(err) => {
            tracing::warn!("failed to read Android system preferences: {err}");
            AndroidPreferences::default()
        }
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use android_activity::AndroidApp;
    use jni::objects::{JObject, JString, JValue};
    use jni::{Env, jni_sig, jni_str};

    use super::{
        AndroidPreferences, MATERIAL_YOU_MIN_SDK, argb_to_srgb, sanitize_font_scale,
        ui_mode_is_dark,
    };
    use crate::android_impl::with_activity;

    pub(super) fn read_preferences(
        app: &AndroidApp,
    ) -> Result<AndroidPreferences, jni::errors::Error> {
        with_activity(app, AndroidPreferences::default(), read_with_env)
    }

    fn clear_if_java_exception(env: &mut Env, err: &jni::errors::Error) {
        if matches!(err, jni::errors::Error::JavaException) {
            env.exception_clear();
        }
    }

    fn read_with_env(
        env: &mut Env,
        activity: &JObject<'_>,
    ) -> Result<AndroidPreferences, jni::errors::Error> {
        let mut prefs = AndroidPreferences::default();

        let resources = env
            .call_method(
                activity,
                jni_str!("getResources"),
                jni_sig!("()Landroid/content/res/Resources;"),
                &[],
            )?
            .l()?;

        if !resources.is_null() {
            let config = env
                .call_method(
                    &resources,
                    jni_str!("getConfiguration"),
                    jni_sig!("()Landroid/content/res/Configuration;"),
                    &[],
                )?
                .l()?;
            if !config.is_null() {
                if let Ok(ui_mode) = env
                    .get_field(&config, jni_str!("uiMode"), jni_sig!("I"))
                    .and_then(|v| v.i())
                {
                    prefs.dark_mode = ui_mode_is_dark(ui_mode);
                }
                if let Ok(font_scale) = env
                    .get_field(&config, jni_str!("fontScale"), jni_sig!("F"))
                    .and_then(|v| v.f())
                {
                    prefs.text_scale = sanitize_font_scale(font_scale);
                }
            }
        }

        match env
            .call_method(
                activity,
                jni_str!("getContentResolver"),
                jni_sig!("()Landroid/content/ContentResolver;"),
                &[],
            )
            .and_then(|v| v.l())
        {
            Ok(resolver) if !resolver.is_null() => {
                if let Some(scale) = read_animator_duration_scale(env, &resolver) {
                    prefs.reduce_motion = scale == 0.0;
                }
                if let Some(high_contrast) = read_high_text_contrast(env, &resolver) {
                    prefs.high_contrast = high_contrast;
                }
            }
            Ok(_) => {}
            Err(err) => clear_if_java_exception(env, &err),
        }

        if !resources.is_null() && AndroidApp::sdk_version() >= MATERIAL_YOU_MIN_SDK {
            prefs.accent_color = read_material_you_accent(env, activity, &resources);
        }

        Ok(prefs)
    }

    fn read_animator_duration_scale(env: &mut Env, resolver: &JObject<'_>) -> Option<f32> {
        let key = match JString::from_jni_str(env, jni_str!("animator_duration_scale")) {
            Ok(s) => s,
            Err(err) => {
                clear_if_java_exception(env, &err);
                return None;
            }
        };
        let res = env
            .call_static_method(
                jni_str!("android/provider/Settings$Global"),
                jni_str!("getFloat"),
                jni_sig!("(Landroid/content/ContentResolver;Ljava/lang/String;F)F"),
                &[
                    JValue::Object(resolver),
                    JValue::Object(&key),
                    JValue::Float(1.0),
                ],
            )
            .and_then(|v| v.f());
        match res {
            Ok(scale) => Some(scale),
            Err(err) => {
                clear_if_java_exception(env, &err);
                None
            }
        }
    }

    fn read_high_text_contrast(env: &mut Env, resolver: &JObject<'_>) -> Option<bool> {
        let key = match JString::from_jni_str(env, jni_str!("high_text_contrast_enabled")) {
            Ok(s) => s,
            Err(err) => {
                clear_if_java_exception(env, &err);
                return None;
            }
        };
        let res = env
            .call_static_method(
                jni_str!("android/provider/Settings$Secure"),
                jni_str!("getInt"),
                jni_sig!("(Landroid/content/ContentResolver;Ljava/lang/String;I)I"),
                &[
                    JValue::Object(resolver),
                    JValue::Object(&key),
                    JValue::Int(0),
                ],
            )
            .and_then(|v| v.i());
        match res {
            Ok(enabled) => Some(enabled != 0),
            Err(err) => {
                clear_if_java_exception(env, &err);
                None
            }
        }
    }

    fn read_material_you_accent(
        env: &mut Env,
        activity: &JObject<'_>,
        resources: &JObject<'_>,
    ) -> Option<[f32; 4]> {
        let name = JString::from_jni_str(env, jni_str!("system_accent1_500")).ok()?;
        let def_type = JString::from_jni_str(env, jni_str!("color")).ok()?;
        let def_pkg = JString::from_jni_str(env, jni_str!("android")).ok()?;

        let res_id = match env
            .call_method(
                resources,
                jni_str!("getIdentifier"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)I"),
                &[
                    JValue::Object(&name),
                    JValue::Object(&def_type),
                    JValue::Object(&def_pkg),
                ],
            )
            .and_then(|v| v.i())
        {
            Ok(id) if id > 0 => id,
            Ok(_) => return None,
            Err(err) => {
                clear_if_java_exception(env, &err);
                return None;
            }
        };

        match env
            .call_method(
                activity,
                jni_str!("getColor"),
                jni_sig!("(I)I"),
                &[JValue::Int(res_id)],
            )
            .and_then(|v| v.i())
        {
            Ok(argb) => Some(argb_to_srgb(argb)),
            Err(err) => {
                clear_if_java_exception(env, &err);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preferences_match_standard_android_baseline() {
        let prefs = AndroidPreferences::default();
        assert!(!prefs.dark_mode);
        assert_eq!(prefs.text_scale, 1.0);
        assert!(!prefs.reduce_motion);
        assert!(!prefs.high_contrast);
        assert_eq!(prefs.accent_color, None);
        assert_eq!(read_preferences_default(), prefs);
    }

    #[test]
    fn ui_mode_night_mask_detects_dark_regardless_of_type_bits() {
        // UI_MODE_NIGHT_UNDEFINED (0x00), UI_MODE_NIGHT_NO (0x10), UI_MODE_NIGHT_YES (0x20)
        assert!(!ui_mode_is_dark(0x00));
        assert!(!ui_mode_is_dark(0x01)); // TYPE_NORMAL | NIGHT_UNDEFINED
        assert!(!ui_mode_is_dark(0x10)); // NIGHT_NO
        assert!(!ui_mode_is_dark(0x11)); // TYPE_NORMAL | NIGHT_NO
        assert!(!ui_mode_is_dark(0x13)); // TYPE_CAR | NIGHT_NO
        assert!(!ui_mode_is_dark(0x30)); // MASK (both bits set, not YES)

        assert!(ui_mode_is_dark(0x20)); // NIGHT_YES
        assert!(ui_mode_is_dark(0x21)); // TYPE_NORMAL | NIGHT_YES
        assert!(ui_mode_is_dark(0x23)); // TYPE_CAR | NIGHT_YES
        assert!(ui_mode_is_dark(0x24)); // TYPE_TELEVISION | NIGHT_YES
    }

    #[test]
    fn sanitize_font_scale_accepts_positive_finite_and_rejects_invalid() {
        assert_eq!(sanitize_font_scale(1.0), 1.0);
        assert_eq!(sanitize_font_scale(0.85), 0.85);
        assert_eq!(sanitize_font_scale(1.3), 1.3);
        assert_eq!(sanitize_font_scale(2.0), 2.0);

        assert_eq!(sanitize_font_scale(0.0), 1.0);
        assert_eq!(sanitize_font_scale(-1.0), 1.0);
        assert_eq!(sanitize_font_scale(f32::NAN), 1.0);
        assert_eq!(sanitize_font_scale(f32::INFINITY), 1.0);
        assert_eq!(sanitize_font_scale(f32::NEG_INFINITY), 1.0);
    }

    #[test]
    fn argb_to_srgb_decodes_signed_and_unsigned_packed_colors() {
        // Material You baseline purple #6750A4 with opaque alpha 0xFF (negative as i32)
        let purple = i32::from_be_bytes([0xFF, 0x67, 0x50, 0xA4]);
        let srgb = argb_to_srgb(purple);
        assert!((srgb[0] - 103.0 / 255.0).abs() < 1e-6);
        assert!((srgb[1] - 80.0 / 255.0).abs() < 1e-6);
        assert!((srgb[2] - 164.0 / 255.0).abs() < 1e-6);
        assert_eq!(srgb[3], 1.0);

        // Pure black, white, and primary channels
        assert_eq!(argb_to_srgb(0x00_00_00_00), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            argb_to_srgb(i32::from_be_bytes([0xFF, 0xFF, 0xFF, 0xFF])),
            [1.0, 1.0, 1.0, 1.0]
        );
        assert_eq!(
            argb_to_srgb(i32::from_be_bytes([0x80, 0xFF, 0x00, 0x00])),
            [1.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            argb_to_srgb(i32::from_be_bytes([0x00, 0x00, 0xFF, 0x00])),
            [0.0, 1.0, 0.0, 1.0]
        );
        assert_eq!(
            argb_to_srgb(i32::from_be_bytes([0xFF, 0x00, 0x00, 0xFF])),
            [0.0, 0.0, 1.0, 1.0]
        );
    }
}
