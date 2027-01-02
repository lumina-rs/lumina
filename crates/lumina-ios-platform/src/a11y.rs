//! VoiceOver and UIKit accessibility notification helpers for iOS.
//!
//! Queries live assistive-technology status (`UIAccessibilityIsVoiceOverRunning`,
//! `UIAccessibilityIsSwitchControlRunning`, `UIAccessibilityIsSpeakScreenEnabled`,
//! `UIAccessibilityIsAssistiveTouchRunning`) and posts UIKit accessibility
//! notifications (`UIAccessibilityAnnouncementNotification`,
//! `UIAccessibilityLayoutChangedNotification`,
//! `UIAccessibilityScreenChangedNotification`) synchronously on the iOS main
//! thread.
//!
//! On non-iOS targets, every query returns its inactive default and every
//! notification helper returns `false` without panicking.

/// Priority of a VoiceOver announcement posted via [`post_announcement`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AnnouncementPriority {
    /// Queued announcement spoken after current speech finishes
    /// (`UIAccessibilityPriorityLow`).
    #[default]
    Polite,
    /// High-priority announcement interrupting queued lower-priority speech
    /// (`UIAccessibilityPriorityHigh`).
    Assertive,
}

/// Snapshot of active iOS assistive technologies reported by UIKit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct IosAccessibilityStatus {
    /// `true` when VoiceOver is running (`UIAccessibilityIsVoiceOverRunning`).
    pub voiceover_running: bool,
    /// `true` when Switch Control is running (`UIAccessibilityIsSwitchControlRunning`).
    pub switch_control_running: bool,
    /// `true` when Speak Screen is enabled (`UIAccessibilityIsSpeakScreenEnabled`).
    pub speak_screen_enabled: bool,
    /// `true` when AssistiveTouch is running (`UIAccessibilityIsAssistiveTouchRunning`).
    pub assistive_touch_running: bool,
}

impl IosAccessibilityStatus {
    /// Returns `true` if any queried assistive technology is currently active.
    pub const fn any_active(&self) -> bool {
        self.voiceover_running
            || self.switch_control_running
            || self.speak_screen_enabled
            || self.assistive_touch_running
    }
}

/// Normalizes an announcement string before handing it to UIKit.
///
/// Trims surrounding whitespace and collapses empty or whitespace-only inputs
/// to `None` so callers never post silent announcements.
pub fn sanitize_announcement_text(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Queries live iOS assistive-technology status from UIKit.
///
/// Runs synchronously on the iOS main thread (inline when already on it).
/// Returns [`IosAccessibilityStatus::default`] on non-iOS targets.
pub fn accessibility_status() -> IosAccessibilityStatus {
    #[cfg(target_os = "ios")]
    {
        ios::accessibility_status()
    }
    #[cfg(not(target_os = "ios"))]
    {
        IosAccessibilityStatus::default()
    }
}

/// Returns `true` if iOS VoiceOver is currently running.
///
/// Returns `false` on non-iOS targets.
pub fn is_voiceover_running() -> bool {
    accessibility_status().voiceover_running
}

/// Posts a spoken VoiceOver announcement via `UIAccessibilityAnnouncementNotification`.
///
/// Uses an `NSAttributedString` carrying
/// `UIAccessibilitySpeechAttributeAnnouncementPriority` (`High` for
/// [`AnnouncementPriority::Assertive`], `Low` for [`AnnouncementPriority::Polite`]).
///
/// Returns `true` on iOS when a non-empty announcement was posted, or `false`
/// for empty/whitespace-only text and on non-iOS targets.
pub fn post_announcement(text: &str, priority: AnnouncementPriority) -> bool {
    let Some(trimmed) = sanitize_announcement_text(text) else {
        return false;
    };
    #[cfg(target_os = "ios")]
    {
        ios::post_announcement(trimmed, priority)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (trimmed, priority);
        false
    }
}

/// Posts `UIAccessibilityLayoutChangedNotification` on the iOS main thread to
/// notify VoiceOver that on-screen layout changed without a full screen switch.
///
/// Returns `true` on iOS, or `false` on non-iOS targets.
pub fn post_layout_changed() -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::post_layout_changed()
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

/// Posts `UIAccessibilityScreenChangedNotification` on the iOS main thread to
/// notify VoiceOver that the active screen or modal context changed.
///
/// Returns `true` on iOS, or `false` on non-iOS targets.
pub fn post_screen_changed() -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::post_screen_changed()
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2::AnyThread;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSAttributedString, NSDictionary, NSString};
    use objc2_ui_kit::{
        UIAccessibilityAnnouncementNotification, UIAccessibilityIsAssistiveTouchRunning,
        UIAccessibilityIsSpeakScreenEnabled, UIAccessibilityIsSwitchControlRunning,
        UIAccessibilityIsVoiceOverRunning, UIAccessibilityLayoutChangedNotification,
        UIAccessibilityPostNotification, UIAccessibilityPriorityHigh, UIAccessibilityPriorityLow,
        UIAccessibilityScreenChangedNotification,
        UIAccessibilitySpeechAttributeAnnouncementPriority,
    };

    use super::{AnnouncementPriority, IosAccessibilityStatus};
    use crate::ios_util::run_on_main;

    pub(super) fn accessibility_status() -> IosAccessibilityStatus {
        run_on_main(|_mtm| IosAccessibilityStatus {
            voiceover_running: UIAccessibilityIsVoiceOverRunning(),
            switch_control_running: UIAccessibilityIsSwitchControlRunning(),
            speak_screen_enabled: UIAccessibilityIsSpeakScreenEnabled(),
            assistive_touch_running: UIAccessibilityIsAssistiveTouchRunning(),
        })
    }

    pub(super) fn post_announcement(text: &str, priority: AnnouncementPriority) -> bool {
        let owned = text.to_owned();
        run_on_main(move |_mtm| {
            let ns_text = NSString::from_str(&owned);
            // SAFETY: UIKit speech-attribute key and priority statics are
            // immutable framework constants available on iOS 17+, and
            // `UIAccessibilityPostNotification` accepts an `NSAttributedString`
            // argument for `UIAccessibilityAnnouncementNotification`.
            #[allow(unsafe_code)]
            unsafe {
                let priority_val = match priority {
                    AnnouncementPriority::Polite => UIAccessibilityPriorityLow,
                    AnnouncementPriority::Assertive => UIAccessibilityPriorityHigh,
                };
                let keys = [UIAccessibilitySpeechAttributeAnnouncementPriority];
                let priority_obj: &AnyObject = priority_val;
                let values = [priority_obj];
                let attrs = NSDictionary::from_slices(&keys, &values);
                let attributed = NSAttributedString::initWithString_attributes(
                    NSAttributedString::alloc(),
                    &ns_text,
                    Some(&attrs),
                );
                let arg: &AnyObject = &attributed;
                UIAccessibilityPostNotification(UIAccessibilityAnnouncementNotification, Some(arg));
            }
            true
        })
    }

    pub(super) fn post_layout_changed() -> bool {
        run_on_main(|_mtm| {
            // SAFETY: `UIAccessibilityLayoutChangedNotification` is a UIKit
            // constant notification; `None` requests a general layout refresh.
            #[allow(unsafe_code)]
            unsafe {
                UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, None);
            }
            true
        })
    }

    pub(super) fn post_screen_changed() -> bool {
        run_on_main(|_mtm| {
            // SAFETY: `UIAccessibilityScreenChangedNotification` is a UIKit
            // constant notification; `None` requests a general screen refresh.
            #[allow(unsafe_code)]
            unsafe {
                UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, None);
            }
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_announcement_trims_and_rejects_empty() {
        assert_eq!(sanitize_announcement_text(""), None);
        assert_eq!(sanitize_announcement_text("   \n\t  "), None);
        assert_eq!(sanitize_announcement_text("Saved"), Some("Saved"));
        assert_eq!(
            sanitize_announcement_text("  Form submitted  \n"),
            Some("Form submitted")
        );
    }

    #[test]
    fn accessibility_status_any_active_reflects_each_flag() {
        let inactive = IosAccessibilityStatus::default();
        assert!(!inactive.any_active());

        let mut vo = inactive;
        vo.voiceover_running = true;
        assert!(vo.any_active());

        let mut sc = inactive;
        sc.switch_control_running = true;
        assert!(sc.any_active());

        let mut ss = inactive;
        ss.speak_screen_enabled = true;
        assert!(ss.any_active());

        let mut at = inactive;
        at.assistive_touch_running = true;
        assert!(at.any_active());
    }

    #[test]
    fn default_announcement_priority_is_polite() {
        assert_eq!(
            AnnouncementPriority::default(),
            AnnouncementPriority::Polite
        );
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_a11y_helpers_are_safe_noops() {
        assert_eq!(accessibility_status(), IosAccessibilityStatus::default());
        assert!(!is_voiceover_running());
        assert!(!post_announcement("", AnnouncementPriority::Assertive));
        assert!(!post_announcement("Hello", AnnouncementPriority::Polite));
        assert!(!post_announcement("Alert", AnnouncementPriority::Assertive));
        assert!(!post_layout_changed());
        assert!(!post_screen_changed());
    }
}
