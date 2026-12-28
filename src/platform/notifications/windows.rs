//! Windows desktop toast notifications via WinRT (`ToastNotificationManager`).
//!
//! Pure XML escaping, ToastGeneric payload construction, and UTF-16 tag
//! truncation compile on every host in tests so macOS and Linux hosts verify
//! the exact XML payload delivered to WinRT `XmlDocument::LoadXml`.

use crate::api::Notification;
#[cfg(target_os = "windows")]
use crate::api::NotificationError;

/// Maximum length of a WinRT `ToastNotification::Tag` value in UTF-16 code
/// units (Windows 10/11 rejects longer tags with `E_INVALIDARG`).
pub(super) const MAX_TOAST_TAG_UTF16_UNITS: usize = 64;

/// Escapes `input` for XML 1.0 text content and attribute values, stripping
/// disallowed XML 1.0 C0 control characters so arbitrary user text can never
/// produce malformed XML or inject tags.
#[cfg(test)]
pub(super) fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    escape_xml_into(input, &mut out);
    out
}

fn escape_xml_into(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 forbids C0 controls other than HT, LF, and CR; WinRT
            // `XmlDocument::LoadXml` rejects them with `XML_E_INVALID_CHAR`.
            c if c < '\u{20}' && !matches!(c, '\t' | '\n' | '\r') => {}
            other => out.push(other),
        }
    }
}

/// Builds a Windows `ToastGeneric` XML payload for `notification`.
pub(super) fn build_toast_xml(notification: &Notification) -> String {
    let mut xml = String::from("<toast><visual><binding template=\"ToastGeneric\">");
    xml.push_str("<text>");
    escape_xml_into(&notification.title, &mut xml);
    xml.push_str("</text>");
    if let Some(ref subtitle) = notification.subtitle
        && !subtitle.is_empty()
    {
        xml.push_str("<text>");
        escape_xml_into(subtitle, &mut xml);
        xml.push_str("</text>");
    }
    if !notification.body.is_empty() {
        xml.push_str("<text>");
        escape_xml_into(&notification.body, &mut xml);
        xml.push_str("</text>");
    }
    xml.push_str("</binding></visual>");
    if !notification.sound {
        xml.push_str("<audio silent=\"true\"/>");
    }
    xml.push_str("</toast>");
    xml
}

/// Truncates `tag` to at most [`MAX_TOAST_TAG_UTF16_UNITS`] UTF-16 code units
/// on a valid Unicode scalar boundary (never splitting a UTF-16 surrogate pair).
pub(super) fn truncate_toast_tag(tag: &str) -> &str {
    let mut utf16_units = 0usize;
    for (byte_idx, ch) in tag.char_indices() {
        let char_units = ch.len_utf16();
        if utf16_units + char_units > MAX_TOAST_TAG_UTF16_UNITS {
            return &tag[..byte_idx];
        }
        utf16_units += char_units;
    }
    tag
}

/// Resolves an optional notification identifier into a WinRT toast replacement
/// tag, returning `None` when absent or empty.
pub(super) fn toast_tag_for(identifier: Option<&str>) -> Option<&str> {
    identifier
        .filter(|id| !id.is_empty())
        .map(truncate_toast_tag)
        .filter(|tag| !tag.is_empty())
}

/// Delivers `notification` via WinRT `XmlDocument` and
/// `ToastNotificationManager`.
#[cfg(target_os = "windows")]
pub(super) fn send(notification: &Notification) -> Result<(), NotificationError> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    let xml = build_toast_xml(notification);
    let doc =
        XmlDocument::new().map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;
    doc.LoadXml(&HSTRING::from(xml.as_str()))
        .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;

    let toast = ToastNotification::CreateToastNotification(&doc)
        .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;

    if let Some(tag) = toast_tag_for(notification.identifier.as_deref()) {
        toast
            .SetTag(&HSTRING::from(tag))
            .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;
    }

    let app_id = super::current_app_name();
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id.as_str()))
            .or_else(|_| ToastNotificationManager::CreateToastNotifier())
            .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))?;

    notifier
        .Show(&toast)
        .map_err(|err| NotificationError::DeliveryFailed(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_xml_escapes_all_special_entities_and_strips_illegal_controls() {
        assert_eq!(
            escape_xml(r#"A & B <tag attr="1" alt='2'>"#),
            "A &amp; B &lt;tag attr=&quot;1&quot; alt=&apos;2&apos;&gt;"
        );
        assert_eq!(
            escape_xml("Hello\0\x07\x08\t\n\rWorld 🚀 日本語"),
            "Hello\t\n\rWorld 🚀 日本語"
        );
    }

    #[test]
    fn build_toast_xml_formats_fields_escapes_injection_and_handles_sound() {
        let notif = Notification::new("Build <Ready> & \"OK\"", "Finished 'all' checks 🎉")
            .with_subtitle("Lumina <CI>")
            .with_sound(false);

        let xml = build_toast_xml(&notif);
        assert_eq!(
            xml,
            "<toast><visual><binding template=\"ToastGeneric\">\
             <text>Build &lt;Ready&gt; &amp; &quot;OK&quot;</text>\
             <text>Lumina &lt;CI&gt;</text>\
             <text>Finished &apos;all&apos; checks 🎉</text>\
             </binding></visual><audio silent=\"true\"/></toast>"
        );
    }

    #[test]
    fn build_toast_xml_omits_empty_subtitle_body_and_audio_when_audible() {
        let title_only = Notification::new("Ping", "");
        assert_eq!(
            build_toast_xml(&title_only),
            "<toast><visual><binding template=\"ToastGeneric\">\
             <text>Ping</text>\
             </binding></visual></toast>"
        );

        let empty_subtitle = Notification::new("Ping", "Body").with_subtitle("");
        assert_eq!(
            build_toast_xml(&empty_subtitle),
            "<toast><visual><binding template=\"ToastGeneric\">\
             <text>Ping</text><text>Body</text>\
             </binding></visual></toast>"
        );
    }

    #[test]
    fn truncate_toast_tag_respects_utf16_limit_and_surrogate_pairs() {
        assert_eq!(toast_tag_for(None), None);
        assert_eq!(toast_tag_for(Some("")), None);
        assert_eq!(toast_tag_for(Some("lumina.build")), Some("lumina.build"));

        // Exact 64 ASCII characters pass unchanged; 65th is trimmed.
        let ascii_64 = "a".repeat(MAX_TOAST_TAG_UTF16_UNITS);
        assert_eq!(truncate_toast_tag(&ascii_64), ascii_64);
        let ascii_80 = "a".repeat(80);
        let trimmed_ascii = truncate_toast_tag(&ascii_80);
        assert_eq!(
            trimmed_ascii.encode_utf16().count(),
            MAX_TOAST_TAG_UTF16_UNITS
        );

        // 63 ASCII chars + 1 emoji (2 UTF-16 code units = 65 total) must drop
        // the whole emoji rather than exceeding 64 UTF-16 units.
        let boundary = format!("{}🔥", "x".repeat(MAX_TOAST_TAG_UTF16_UNITS - 1));
        let trimmed_boundary = truncate_toast_tag(&boundary);
        assert_eq!(trimmed_boundary.len(), MAX_TOAST_TAG_UTF16_UNITS - 1);
        assert_eq!(
            trimmed_boundary.encode_utf16().count(),
            MAX_TOAST_TAG_UTF16_UNITS - 1
        );

        // 33 emoji (66 UTF-16 units) truncates cleanly to 32 emoji (64 UTF-16 units).
        let emojis = "🚀".repeat(33);
        let trimmed_emojis = truncate_toast_tag(&emojis);
        assert_eq!(trimmed_emojis.chars().count(), 32);
        assert_eq!(
            trimmed_emojis.encode_utf16().count(),
            MAX_TOAST_TAG_UTF16_UNITS
        );
    }
}
