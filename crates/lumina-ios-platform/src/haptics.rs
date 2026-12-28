//! Native iOS Taptic Engine haptic feedback (`UIFeedbackGenerator`).

/// Tactile feedback pattern mapped to UIKit's feedback generators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HapticKind {
    /// Light physical impact (`UIImpactFeedbackStyle::Light`).
    ImpactLight,
    /// Medium physical impact (`UIImpactFeedbackStyle::Medium`).
    ImpactMedium,
    /// Heavy physical impact (`UIImpactFeedbackStyle::Heavy`).
    ImpactHeavy,
    /// Soft, cushioned impact (`UIImpactFeedbackStyle::Soft`).
    ImpactSoft,
    /// Rigid, crisp impact (`UIImpactFeedbackStyle::Rigid`).
    ImpactRigid,
    /// Discrete UI selection tick (`UISelectionFeedbackGenerator`).
    Selection,
    /// Task succeeded (`UINotificationFeedbackType::Success`).
    NotificationSuccess,
    /// Task completed with a warning (`UINotificationFeedbackType::Warning`).
    NotificationWarning,
    /// Task failed (`UINotificationFeedbackType::Error`).
    NotificationError,
}

/// Triggers a native iOS haptic feedback pulse on the main thread.
///
/// Returns `true` on iOS after dispatching the feedback generator, or `false`
/// on non-iOS targets (safe no-op).
pub fn trigger_haptic(kind: HapticKind) -> bool {
    #[cfg(target_os = "ios")]
    {
        ios::trigger_haptic(kind)
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = kind;
        false
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2_ui_kit::{
        UIImpactFeedbackGenerator, UIImpactFeedbackStyle, UINotificationFeedbackGenerator,
        UINotificationFeedbackType, UISelectionFeedbackGenerator,
    };

    use super::HapticKind;
    use crate::ios_util::{find_active_window, run_on_main};

    pub(super) fn trigger_haptic(kind: HapticKind) -> bool {
        run_on_main(move |mtm| {
            let active_window = find_active_window(mtm);
            match kind {
                HapticKind::ImpactLight
                | HapticKind::ImpactMedium
                | HapticKind::ImpactHeavy
                | HapticKind::ImpactSoft
                | HapticKind::ImpactRigid => {
                    let style = match kind {
                        HapticKind::ImpactLight => UIImpactFeedbackStyle::Light,
                        HapticKind::ImpactMedium => UIImpactFeedbackStyle::Medium,
                        HapticKind::ImpactHeavy => UIImpactFeedbackStyle::Heavy,
                        HapticKind::ImpactSoft => UIImpactFeedbackStyle::Soft,
                        HapticKind::ImpactRigid => UIImpactFeedbackStyle::Rigid,
                        _ => UIImpactFeedbackStyle::Medium,
                    };
                    let generator = match active_window.as_deref() {
                        Some(window) => {
                            UIImpactFeedbackGenerator::feedbackGeneratorWithStyle_forView(
                                style, window,
                            )
                        }
                        None =>
                        {
                            #[allow(deprecated)]
                            UIImpactFeedbackGenerator::initWithStyle(mtm.alloc(), style)
                        }
                    };
                    generator.prepare();
                    generator.impactOccurred();
                }
                HapticKind::Selection => {
                    let generator = match active_window.as_deref() {
                        Some(window) => {
                            UISelectionFeedbackGenerator::feedbackGeneratorForView(window)
                        }
                        None => UISelectionFeedbackGenerator::new(mtm),
                    };
                    generator.prepare();
                    generator.selectionChanged();
                }
                HapticKind::NotificationSuccess
                | HapticKind::NotificationWarning
                | HapticKind::NotificationError => {
                    let feedback_type = match kind {
                        HapticKind::NotificationSuccess => UINotificationFeedbackType::Success,
                        HapticKind::NotificationWarning => UINotificationFeedbackType::Warning,
                        HapticKind::NotificationError => UINotificationFeedbackType::Error,
                        _ => UINotificationFeedbackType::Success,
                    };
                    let generator = match active_window.as_deref() {
                        Some(window) => {
                            UINotificationFeedbackGenerator::feedbackGeneratorForView(window)
                        }
                        None => UINotificationFeedbackGenerator::new(mtm),
                    };
                    generator.prepare();
                    generator.notificationOccurred(feedback_type);
                }
            }
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_trigger_haptic_is_safe_noop() {
        for kind in [
            HapticKind::ImpactLight,
            HapticKind::ImpactMedium,
            HapticKind::ImpactHeavy,
            HapticKind::ImpactSoft,
            HapticKind::ImpactRigid,
            HapticKind::Selection,
            HapticKind::NotificationSuccess,
            HapticKind::NotificationWarning,
            HapticKind::NotificationError,
        ] {
            assert!(!trigger_haptic(kind), "{kind:?}");
        }
    }
}
