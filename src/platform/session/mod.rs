//! Session handling for the DRM route through logind.
//!
//! A compositor on a Linux console is one of several sessions that may own
//! the seat. systemd-logind arbitrates: after [`LogindSession::connect`]
//! takes control of the calling process's session, device nodes come from
//! `TakeDevice` (no `video` or `input` group needed), and a VT switch arrives
//! as a [`SessionEvent::PauseDevice`] that the app answers with
//! [`LogindSession::pause_complete`] once it has stopped touching the device.
//! logind revokes DRM master and evdev access itself, puts the VT in graphics
//! mode and disables the kernel keyboard, so no VT ioctl is needed here —
//! which is what keeps this crate free of `unsafe`
//! (`docs/analyses/UNSAFE_BOUNDARY.md`).
//!
//! The D-Bus half is [`logind`]; the decisions about what to do on each
//! signal are the pure [`SessionState`] machine in [`state`], which is tested
//! without a bus.

mod logind;
mod state;

pub use logind::{LogindSession, SessionError, SessionEvent, device_numbers};
pub use state::{DeviceClass, PauseKind, SessionAction, SessionPhase, SessionState};
