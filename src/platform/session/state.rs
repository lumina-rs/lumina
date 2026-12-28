//! The session state machine, pure and bus-free.
//!
//! logind's contract, from `org.freedesktop.login1.Session`:
//!
//! - `PauseDevice(major, minor, "pause")`: stop using the device, then call
//!   `PauseDeviceComplete`. logind waits for that (with a timeout) before it
//!   completes the switch.
//! - `PauseDevice(major, minor, "force")`: access is already gone; no
//!   acknowledgement is expected.
//! - `PauseDevice(major, minor, "gone")`: the device was unplugged.
//! - `ResumeDevice(major, minor, fd)`: the session is active again. For a
//!   DRM node the same descriptor is master again; for an evdev node the
//!   descriptor is a fresh one and the old one is dead.
//!
//! What the app must do on each is decided here, so it can be tested as a
//! table rather than on a TTY. The rule that matters most is that a pause of
//! *any* kind releases everything held — keys, buttons, touches — and that a
//! resume redoes the full mode set rather than a page flip, because the other
//! session changed the CRTC.

/// How logind is taking a device away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PauseKind {
    /// Stop using the device and acknowledge; logind waits for the ack.
    Pause,
    /// Access was revoked already; nothing to acknowledge.
    Force,
    /// The device is gone (unplugged); it will not resume.
    Gone,
}

impl PauseKind {
    /// Parses the `type` argument of a `PauseDevice` signal.
    #[must_use]
    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "pause" => Some(Self::Pause),
            "force" => Some(Self::Force),
            "gone" => Some(Self::Gone),
            _ => None,
        }
    }
}

/// Which kind of device a pause or resume refers to, as the app knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    /// The DRM node the presenter drives.
    Drm,
    /// An evdev node the input processor reads.
    Input,
}

/// What the app should do in response to a session signal, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionAction {
    /// Release every held key, button and touch on all input devices, and
    /// stop reading them. Section 2's cancel path.
    ReleaseInput,
    /// Stop rendering: no more page flips until resumed.
    StopPresenting,
    /// Answer logind with `PauseDeviceComplete` for this device.
    AcknowledgePause {
        /// The device's major number.
        major: u32,
        /// The device's minor number.
        minor: u32,
    },
    /// The session is active again: redo the full mode set
    /// (`set_framebuffer`, not `page_flip`) before presenting.
    Remodeset,
    /// Read input again. An evdev device arrives with a fresh descriptor,
    /// which the caller has already registered by the time this is returned.
    ResumeInput,
    /// The device will not come back; drop it.
    DropDevice,
}

/// The session's phase, as seen from the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionPhase {
    /// Devices are usable and the app presents frames.
    #[default]
    Active,
    /// A pause is in flight: input is released and presenting stopped, and
    /// logind has been (or is about to be) acknowledged.
    Paused,
}

/// Tracks whether the session is active and turns logind's signals into
/// [`SessionAction`]s.
///
/// One state for the whole session rather than per device: logind pauses
/// every device the session holds when it switches away, and the app has one
/// render loop to stop and one input set to release. The first pause of a
/// switch does the releasing; later pauses in the same switch only add their
/// acknowledgement.
#[derive(Debug, Clone, Default)]
pub struct SessionState {
    phase: SessionPhase,
}

impl SessionState {
    /// A session that starts active, which is what `TakeControl` gives.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the app may present and read input right now.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.phase == SessionPhase::Active
    }

    /// A `PauseDevice` signal for one of the session's devices.
    ///
    /// Returns the actions to take, in order. Presenting may already be
    /// stopped by an earlier pause in the same switch, in which case only the
    /// acknowledgement (if the kind wants one) is returned.
    pub fn on_pause(&mut self, kind: PauseKind, major: u32, minor: u32) -> Vec<SessionAction> {
        let mut actions = Vec::new();
        if self.phase == SessionPhase::Active {
            // The whole session is leaving the seat, whatever device logind
            // named first: release everything at once so a key held across
            // the switch does not stay down in the other session's eyes.
            actions.push(SessionAction::ReleaseInput);
            actions.push(SessionAction::StopPresenting);
            self.phase = SessionPhase::Paused;
        }
        match kind {
            PauseKind::Pause => actions.push(SessionAction::AcknowledgePause { major, minor }),
            PauseKind::Force => {}
            PauseKind::Gone => actions.push(SessionAction::DropDevice),
        }
        actions
    }

    /// A `ResumeDevice` signal for a device of `class`.
    ///
    /// For the DRM device this restores presenting via a full mode set. For an
    /// input device it resumes reading. The first resume of a switch flips the
    /// phase back to active; a resume while already active (logind resumes
    /// each device separately) adds only its own action.
    pub fn on_resume(&mut self, class: DeviceClass) -> Vec<SessionAction> {
        self.phase = SessionPhase::Active;
        match class {
            DeviceClass::Drm => vec![SessionAction::Remodeset],
            DeviceClass::Input => vec![SessionAction::ResumeInput],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_kinds_parse_as_logind_spells_them() {
        assert_eq!(PauseKind::parse("pause"), Some(PauseKind::Pause));
        assert_eq!(PauseKind::parse("force"), Some(PauseKind::Force));
        assert_eq!(PauseKind::parse("gone"), Some(PauseKind::Gone));
        assert_eq!(PauseKind::parse("Pause"), None);
    }

    #[test]
    fn first_pause_releases_everything_and_acknowledges() {
        let mut state = SessionState::new();
        assert!(state.is_active());
        let actions = state.on_pause(PauseKind::Pause, 226, 0);
        assert_eq!(
            actions,
            [
                SessionAction::ReleaseInput,
                SessionAction::StopPresenting,
                SessionAction::AcknowledgePause {
                    major: 226,
                    minor: 0
                },
            ]
        );
        assert!(!state.is_active());
    }

    #[test]
    fn later_pauses_in_the_same_switch_only_acknowledge() {
        let mut state = SessionState::new();
        state.on_pause(PauseKind::Pause, 226, 0);
        let actions = state.on_pause(PauseKind::Pause, 13, 64);
        assert_eq!(
            actions,
            [SessionAction::AcknowledgePause {
                major: 13,
                minor: 64
            }]
        );
        let actions = state.on_pause(PauseKind::Pause, 13, 65);
        assert_eq!(
            actions,
            [SessionAction::AcknowledgePause {
                major: 13,
                minor: 65
            }]
        );
    }

    #[test]
    fn force_still_releases_but_never_acknowledges() {
        let mut state = SessionState::new();
        let actions = state.on_pause(PauseKind::Force, 13, 64);
        assert_eq!(
            actions,
            [SessionAction::ReleaseInput, SessionAction::StopPresenting]
        );
        assert!(!state.is_active());
    }

    #[test]
    fn gone_drops_the_device_after_releasing() {
        let mut state = SessionState::new();
        let actions = state.on_pause(PauseKind::Gone, 13, 64);
        assert_eq!(
            actions,
            [
                SessionAction::ReleaseInput,
                SessionAction::StopPresenting,
                SessionAction::DropDevice,
            ]
        );
        // A gone input device while paused: only the drop.
        let actions = state.on_pause(PauseKind::Gone, 13, 65);
        assert_eq!(actions, [SessionAction::DropDevice]);
    }

    #[test]
    fn resume_of_the_drm_device_forces_a_mode_set() {
        let mut state = SessionState::new();
        state.on_pause(PauseKind::Pause, 226, 0);
        state.on_pause(PauseKind::Pause, 13, 64);
        let actions = state.on_resume(DeviceClass::Drm);
        assert_eq!(actions, [SessionAction::Remodeset]);
        assert!(state.is_active());
        let actions = state.on_resume(DeviceClass::Input);
        assert_eq!(actions, [SessionAction::ResumeInput]);
    }

    #[test]
    fn a_second_switch_releases_again() {
        let mut state = SessionState::new();
        state.on_pause(PauseKind::Pause, 226, 0);
        state.on_resume(DeviceClass::Drm);
        let actions = state.on_pause(PauseKind::Pause, 226, 0);
        assert_eq!(actions[0], SessionAction::ReleaseInput);
    }
}
