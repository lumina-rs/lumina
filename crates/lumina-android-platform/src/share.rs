//! Native Android Share Sheet backed by `Intent.ACTION_SEND` + `Intent.createChooser`.

/// Payload shared through Android's system share sheet (`Intent.ACTION_SEND`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SharePayload {
    /// Text body passed via `Intent.EXTRA_TEXT`.
    pub text: Option<String>,
    /// Optional subject line passed via `Intent.EXTRA_SUBJECT`.
    pub subject: Option<String>,
    /// Optional chooser dialog title passed to `Intent.createChooser`.
    pub chooser_title: Option<String>,
}

impl SharePayload {
    /// Creates an empty [`SharePayload`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a [`SharePayload`] by mutating [`Self::default`] inside `f`.
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut payload = Self::default();
        f(&mut payload);
        payload
    }

    /// Returns a modified copy of `self` after running `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets the shared text body (`Intent.EXTRA_TEXT`).
    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Sets the optional share subject (`Intent.EXTRA_SUBJECT`).
    #[must_use]
    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// Sets the optional chooser sheet title.
    #[must_use]
    pub fn with_chooser_title(mut self, title: impl Into<String>) -> Self {
        self.chooser_title = Some(title.into());
        self
    }

    /// Returns `true` when the payload carries non-empty text to share.
    pub fn has_content(&self) -> bool {
        self.text.as_deref().is_some_and(|t| !t.is_empty())
    }
}

/// Presents Android's native Share Sheet (`Intent.ACTION_SEND` wrapped in
/// `Intent.createChooser`).
///
/// Returns `false` if `payload` has no non-empty text, or if JNI /
/// `startActivity` fails (logged via `tracing::warn!`, never panics, clears
/// pending Java exceptions).
#[cfg(target_os = "android")]
pub fn present_share_sheet(app: &android_activity::AndroidApp, payload: &SharePayload) -> bool {
    if !payload.has_content() {
        return false;
    }
    match android_impl::present_share_sheet(app, payload) {
        Ok(presented) => presented,
        Err(err) => {
            tracing::warn!("failed to present Android share sheet: {err}");
            false
        }
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use android_activity::AndroidApp;
    use jni::objects::{JObject, JString, JValue};
    use jni::{Env, jni_sig, jni_str};

    use super::SharePayload;
    use crate::android_impl::with_activity;

    /// `Intent.FLAG_ACTIVITY_NEW_TASK`.
    const FLAG_ACTIVITY_NEW_TASK: i32 = 0x1000_0000;

    pub(super) fn present_share_sheet(
        app: &AndroidApp,
        payload: &SharePayload,
    ) -> Result<bool, jni::errors::Error> {
        let Some(text) = payload.text.as_deref().filter(|t| !t.is_empty()) else {
            return Ok(false);
        };
        let subject = payload.subject.as_deref().filter(|s| !s.is_empty());
        let chooser_title = payload.chooser_title.as_deref().filter(|t| !t.is_empty());

        with_activity(app, false, |env, activity| {
            start_chooser(env, activity, text, subject, chooser_title)
        })
    }

    fn start_chooser(
        env: &mut Env,
        activity: &JObject<'_>,
        text: &str,
        subject: Option<&str>,
        chooser_title: Option<&str>,
    ) -> Result<bool, jni::errors::Error> {
        let action = JString::from_jni_str(env, jni_str!("android.intent.action.SEND"))?;
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&action)],
        )?;

        let mime = JString::from_jni_str(env, jni_str!("text/plain"))?;
        let _ = env
            .call_method(
                &intent,
                jni_str!("setType"),
                jni_sig!("(Ljava/lang/String;)Landroid/content/Intent;"),
                &[JValue::Object(&mime)],
            )?
            .l()?;

        let extra_text_key = JString::from_jni_str(env, jni_str!("android.intent.extra.TEXT"))?;
        let extra_text_val = JString::from_str(env, text)?;
        let _ = env
            .call_method(
                &intent,
                jni_str!("putExtra"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;"),
                &[
                    JValue::Object(&extra_text_key),
                    JValue::Object(&extra_text_val),
                ],
            )?
            .l()?;

        if let Some(subject) = subject {
            let extra_subject_key =
                JString::from_jni_str(env, jni_str!("android.intent.extra.SUBJECT"))?;
            let extra_subject_val = JString::from_str(env, subject)?;
            let _ = env
                .call_method(
                    &intent,
                    jni_str!("putExtra"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;"),
                    &[
                        JValue::Object(&extra_subject_key),
                        JValue::Object(&extra_subject_val),
                    ],
                )?
                .l()?;
        }

        let chooser = match chooser_title {
            Some(title) => {
                let jtitle = JString::from_str(env, title)?;
                env.call_static_method(
                    jni_str!("android/content/Intent"),
                    jni_str!("createChooser"),
                    jni_sig!(
                        "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;"
                    ),
                    &[JValue::Object(&intent), JValue::Object(&jtitle)],
                )?
                .l()?
            }
            None => {
                let null_title = JObject::null();
                env.call_static_method(
                    jni_str!("android/content/Intent"),
                    jni_str!("createChooser"),
                    jni_sig!(
                        "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;"
                    ),
                    &[JValue::Object(&intent), JValue::Object(&null_title)],
                )?
                .l()?
            }
        };
        if chooser.is_null() {
            return Ok(false);
        }

        // Calling startActivity on a non-Activity Context requires FLAG_ACTIVITY_NEW_TASK.
        if !env.is_instance_of(activity, jni_str!("android/app/Activity"))? {
            let _ = env
                .call_method(
                    &chooser,
                    jni_str!("addFlags"),
                    jni_sig!("(I)Landroid/content/Intent;"),
                    &[JValue::Int(FLAG_ACTIVITY_NEW_TASK)],
                )?
                .l()?;
        }

        env.call_method(
            activity,
            jni_str!("startActivity"),
            jni_sig!("(Landroid/content/Intent;)V"),
            &[JValue::Object(&chooser)],
        )?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_payload_defaults_and_builders() {
        let empty = SharePayload::default();
        assert_eq!(empty, SharePayload::new());
        assert!(!empty.has_content());
        assert_eq!(empty.text, None);
        assert_eq!(empty.subject, None);
        assert_eq!(empty.chooser_title, None);

        let blank_text = SharePayload::new().with_text("");
        assert!(!blank_text.has_content());

        let built = SharePayload::build(|p| {
            p.text = Some("https://lumina-rs.org".to_string());
            p.subject = Some("Lumina".to_string());
        })
        .with(|p| {
            p.chooser_title = Some("Share link".to_string());
        });
        assert!(built.has_content());
        assert_eq!(built.text.as_deref(), Some("https://lumina-rs.org"));
        assert_eq!(built.subject.as_deref(), Some("Lumina"));
        assert_eq!(built.chooser_title.as_deref(), Some("Share link"));

        let fluent = SharePayload::new()
            .with_text("Hello Android")
            .with_subject("Greeting")
            .with_chooser_title("Share message");
        assert!(fluent.has_content());
        assert_eq!(fluent.text.as_deref(), Some("Hello Android"));
        assert_eq!(fluent.subject.as_deref(), Some("Greeting"));
        assert_eq!(fluent.chooser_title.as_deref(), Some("Share message"));
    }
}
