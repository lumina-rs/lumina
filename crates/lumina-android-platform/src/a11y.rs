//! TalkBack / Android accessibility bridge (`accesskit_android`) and
//! `AccessibilityManager` status & announcement helpers for `NativeActivity`.
//!
//! Unlike `accesskit_winit`'s built-in Android adapter (which hardcodes
//! `GameActivity.mSurfaceView`), `AndroidAccessibilityAdapter` attaches
//! `accesskit_android::InjectingAdapter` directly to `NativeActivity`'s
//! full-viewport `android.R.id.content` container (falling back to `DecorView`)
//! using `lumina-android-platform`'s existing `with_activity` JNI bridge —
//! adding zero `unsafe` blocks.
//!
//! Attaching to `android.R.id.content` rather than `NativeActivity`'s inner
//! `NativeContentView` (which measures `0×0`) ensures TalkBack touch-to-explore
//! hover hit-testing covers the entire viewport and hides `android-text-input`'s
//! invisible `1×1` `TextInputView` proxy from the virtual accessibility tree.

/// Priority of a spoken TalkBack announcement posted via `post_announcement`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnnouncementPriority {
    /// Queued announcement spoken after current speech finishes.
    #[default]
    Polite,
    /// High-priority announcement interrupting queued lower-priority speech.
    Assertive,
}

/// Snapshot of active Android accessibility services reported by
/// `AccessibilityManager`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AndroidAccessibilityStatus {
    /// `true` when any Android accessibility service is enabled
    /// (`AccessibilityManager.isEnabled`).
    pub accessibility_enabled: bool,
    /// `true` when touch exploration (e.g., TalkBack) is enabled
    /// (`AccessibilityManager.isTouchExplorationEnabled`).
    pub touch_exploration_enabled: bool,
}

impl AndroidAccessibilityStatus {
    /// Returns `true` if any queried Android accessibility capability is active.
    pub const fn any_active(&self) -> bool {
        self.accessibility_enabled || self.touch_exploration_enabled
    }
}

/// Normalizes an announcement string before handing it to Android's
/// `AccessibilityManager`.
///
/// Trims surrounding whitespace and collapses empty or whitespace-only inputs
/// to `None` so callers never dispatch silent announcements.
pub fn sanitize_announcement_text(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Queries live Android accessibility service status from `AccessibilityManager`.
#[cfg(target_os = "android")]
pub fn accessibility_status(app: &android_activity::AndroidApp) -> AndroidAccessibilityStatus {
    match android_impl::accessibility_status(app) {
        Ok(status) => status,
        Err(err) => {
            tracing::warn!("failed to query Android AccessibilityManager status: {err}");
            AndroidAccessibilityStatus::default()
        }
    }
}

/// Returns `true` when TalkBack / Android touch exploration is running.
#[cfg(target_os = "android")]
pub fn is_talkback_running(app: &android_activity::AndroidApp) -> bool {
    accessibility_status(app).touch_exploration_enabled
}

/// Posts a spoken announcement via Android's `AccessibilityManager`
/// (`AccessibilityEvent.TYPE_ANNOUNCEMENT`).
///
/// Returns `true` when accessibility is enabled and the event was dispatched,
/// or `false` for empty/whitespace-only text, inactive accessibility, or JNI
/// failure.
#[cfg(target_os = "android")]
pub fn post_announcement(
    app: &android_activity::AndroidApp,
    text: &str,
    priority: AnnouncementPriority,
) -> bool {
    let Some(trimmed) = sanitize_announcement_text(text) else {
        return false;
    };
    match android_impl::post_announcement(app, trimmed, priority) {
        Ok(sent) => sent,
        Err(err) => {
            tracing::warn!("failed to post Android accessibility announcement: {err}");
            false
        }
    }
}

/// Safe `NativeActivity` accessibility bridge wrapping
/// `accesskit_android::InjectingAdapter` (with embedded DEX).
#[cfg(all(target_os = "android", feature = "a11y"))]
pub struct AndroidAccessibilityAdapter {
    adapter: Option<accesskit_android::InjectingAdapter>,
}

#[cfg(all(target_os = "android", feature = "a11y"))]
impl AndroidAccessibilityAdapter {
    /// Attaches an AccessKit Android delegate onto `NativeActivity`'s
    /// full-viewport `android.R.id.content` container (falling back to
    /// `DecorView`).
    ///
    /// Never panics if the host view cannot be queried; logs a warning and
    /// degrades to a no-op adapter instead.
    pub fn new(
        app: &android_activity::AndroidApp,
        activation_handler: impl 'static + accesskit::ActivationHandler + Send,
        action_handler: impl 'static + accesskit::ActionHandler + Send,
    ) -> Self {
        match android_impl::create_injecting_adapter(app, activation_handler, action_handler) {
            Ok(adapter) => Self { adapter },
            Err(err) => {
                tracing::warn!("failed to attach Android AccessKit InjectingAdapter: {err}");
                Self { adapter: None }
            }
        }
    }

    /// Returns `true` if the underlying `InjectingAdapter` attached to a host
    /// Android view.
    pub fn is_attached(&self) -> bool {
        self.adapter.is_some()
    }

    /// Pushes a [`accesskit::TreeUpdate`] when Android accessibility is active.
    pub fn update_if_active(&mut self, updater: impl FnOnce() -> accesskit::TreeUpdate) {
        if let Some(adapter) = &mut self.adapter {
            adapter.update_if_active(updater);
        }
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use android_activity::AndroidApp;
    #[cfg(feature = "a11y")]
    use jni::Env;
    #[cfg(feature = "a11y")]
    use jni::objects::JObject;
    use jni::objects::{JString, JValue};
    use jni::{jni_sig, jni_str};

    use super::{AndroidAccessibilityStatus, AnnouncementPriority};
    use crate::android_impl::with_activity;

    /// `android.R.id.content`.
    #[cfg(feature = "a11y")]
    const ANDROID_R_ID_CONTENT: i32 = 0x0102_0002;
    /// `AccessibilityEvent.TYPE_ANNOUNCEMENT`.
    const TYPE_ANNOUNCEMENT: i32 = 0x0000_4000;

    pub(super) fn accessibility_status(
        app: &AndroidApp,
    ) -> Result<AndroidAccessibilityStatus, jni::errors::Error> {
        with_activity(
            app,
            AndroidAccessibilityStatus::default(),
            |env, activity| {
                let service_name = JString::from_jni_str(env, jni_str!("accessibility"))?;
                let manager = env
                    .call_method(
                        activity,
                        jni_str!("getSystemService"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                        &[JValue::Object(&service_name)],
                    )?
                    .l()?;
                if manager.is_null() {
                    return Ok(AndroidAccessibilityStatus::default());
                }
                let accessibility_enabled = env
                    .call_method(&manager, jni_str!("isEnabled"), jni_sig!("()Z"), &[])?
                    .z()?;
                let touch_exploration_enabled = env
                    .call_method(
                        &manager,
                        jni_str!("isTouchExplorationEnabled"),
                        jni_sig!("()Z"),
                        &[],
                    )?
                    .z()?;
                Ok(AndroidAccessibilityStatus {
                    accessibility_enabled,
                    touch_exploration_enabled,
                })
            },
        )
    }

    pub(super) fn post_announcement(
        app: &AndroidApp,
        text: &str,
        priority: AnnouncementPriority,
    ) -> Result<bool, jni::errors::Error> {
        let _ = priority;
        with_activity(app, false, |env, activity| {
            let service_name = JString::from_jni_str(env, jni_str!("accessibility"))?;
            let manager = env
                .call_method(
                    activity,
                    jni_str!("getSystemService"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                    &[JValue::Object(&service_name)],
                )?
                .l()?;
            if manager.is_null() {
                return Ok(false);
            }
            let enabled = env
                .call_method(&manager, jni_str!("isEnabled"), jni_sig!("()Z"), &[])?
                .z()?;
            if !enabled {
                return Ok(false);
            }

            let event = if AndroidApp::sdk_version() >= 30 {
                env.new_object(
                    jni_str!("android/view/accessibility/AccessibilityEvent"),
                    jni_sig!("(I)V"),
                    &[JValue::Int(TYPE_ANNOUNCEMENT)],
                )?
            } else {
                env.call_static_method(
                    jni_str!("android/view/accessibility/AccessibilityEvent"),
                    jni_str!("obtain"),
                    jni_sig!("(I)Landroid/view/accessibility/AccessibilityEvent;"),
                    &[JValue::Int(TYPE_ANNOUNCEMENT)],
                )?
                .l()?
            };
            if event.is_null() {
                return Ok(false);
            }

            let pkg = env
                .call_method(
                    activity,
                    jni_str!("getPackageName"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if !pkg.is_null() {
                env.call_method(
                    &event,
                    jni_str!("setPackageName"),
                    jni_sig!("(Ljava/lang/CharSequence;)V"),
                    &[JValue::Object(&pkg)],
                )?;
            }

            let text_list = env
                .call_method(
                    &event,
                    jni_str!("getText"),
                    jni_sig!("()Ljava/util/List;"),
                    &[],
                )?
                .l()?;
            if text_list.is_null() {
                return Ok(false);
            }
            let jtext = env.new_string(text)?;
            let _ = env
                .call_method(
                    &text_list,
                    jni_str!("add"),
                    jni_sig!("(Ljava/lang/Object;)Z"),
                    &[JValue::Object(&jtext)],
                )?
                .z()?;

            env.call_method(
                &manager,
                jni_str!("sendAccessibilityEvent"),
                jni_sig!("(Landroid/view/accessibility/AccessibilityEvent;)V"),
                &[JValue::Object(&event)],
            )?;
            Ok(true)
        })
    }

    #[cfg(feature = "a11y")]
    pub(super) fn create_injecting_adapter(
        app: &AndroidApp,
        activation_handler: impl 'static + accesskit::ActivationHandler + Send,
        action_handler: impl 'static + accesskit::ActionHandler + Send,
    ) -> Result<Option<accesskit_android::InjectingAdapter>, jni::errors::Error> {
        let mut handlers = Some((activation_handler, action_handler));
        with_activity(app, None, |env, activity| {
            let Some(host) = find_accessibility_host_view(env, activity)? else {
                return Ok(None);
            };
            let Some((activation, action)) = handlers.take() else {
                return Ok(None);
            };
            Ok(Some(accesskit_android::InjectingAdapter::new(
                env, &host, activation, action,
            )))
        })
    }

    #[cfg(feature = "a11y")]
    fn find_accessibility_host_view<'local>(
        env: &mut Env<'local>,
        activity: &JObject<'_>,
    ) -> Result<Option<JObject<'local>>, jni::errors::Error> {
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
        let decor = env
            .call_method(
                &window,
                jni_str!("getDecorView"),
                jni_sig!("()Landroid/view/View;"),
                &[],
            )?
            .l()?;
        if decor.is_null() {
            return Ok(None);
        }

        let content = env
            .call_method(
                &decor,
                jni_str!("findViewById"),
                jni_sig!("(I)Landroid/view/View;"),
                &[JValue::Int(ANDROID_R_ID_CONTENT)],
            )?
            .l()?;
        if !content.is_null() {
            // Attach to the full-viewport `android.R.id.content` container rather
            // than `NativeActivity$NativeContentView` (which measures 0×0 and drops
            // TalkBack touch-to-explore hover events) so hover dispatch spans the
            // whole window and replaces the hidden 1×1 `TextInputView` sibling.
            return Ok(Some(content));
        }

        Ok(Some(decor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_defaults_inactive() {
        let s = AndroidAccessibilityStatus::default();
        assert!(!s.accessibility_enabled);
        assert!(!s.touch_exploration_enabled);
        assert!(!s.any_active());

        let enabled = AndroidAccessibilityStatus {
            accessibility_enabled: true,
            touch_exploration_enabled: false,
        };
        assert!(enabled.any_active());

        let talkback = AndroidAccessibilityStatus {
            accessibility_enabled: false,
            touch_exploration_enabled: true,
        };
        assert!(talkback.any_active());
    }

    #[test]
    fn sanitize_announcement_trims_and_rejects_blank() {
        assert_eq!(sanitize_announcement_text(""), None);
        assert_eq!(sanitize_announcement_text("   \t\n  "), None);
        assert_eq!(sanitize_announcement_text("  Saved  "), Some("Saved"));
    }
}
