//! The D-Bus side: our own proxies for `org.freedesktop.login1` and a
//! blocking wrapper the kiosk loop can poll.
//!
//! Why not `logind-zbus`: its `TakeDevice` hands back the descriptor as a
//! `RawFd`, and turning that into an `OwnedFd` is `unsafe`. Declaring the
//! method here with `zvariant::OwnedFd` lets zbus own the descriptor from the
//! moment it leaves the socket.
//!
//! Signals are read on a dedicated thread and forwarded over a channel; the
//! render loop drains [`LogindSession::try_event`] each frame the way it
//! drains input, so nothing here blocks it.

use std::os::fd::OwnedFd;
use std::os::linux::fs::MetadataExt;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use thiserror::Error;
use zbus::blocking::Connection;
use zbus::proxy;
use zbus::zvariant::OwnedObjectPath;

use super::state::PauseKind;

/// `org.freedesktop.login1.Manager`, only what finding our session needs.
#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Manager {
    /// The session of the process with `pid`; 0 means the caller.
    fn get_session_by_pid(&self, pid: u32) -> zbus::Result<OwnedObjectPath>;
    /// The session with this id (`$XDG_SESSION_ID`).
    fn get_session(&self, id: &str) -> zbus::Result<OwnedObjectPath>;
}

/// `org.freedesktop.login1.Session`, the controller half.
#[proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1"
)]
trait Session {
    /// Become the session controller. `force` evicts a current controller.
    fn take_control(&self, force: bool) -> zbus::Result<()>;
    /// Give control back; logind closes every device it opened for us.
    fn release_control(&self) -> zbus::Result<()>;
    /// Open a device node by major/minor. Returns the descriptor and whether
    /// the device is *inactive* (paused) at the time of the call.
    fn take_device(&self, major: u32, minor: u32) -> zbus::Result<(zbus::zvariant::OwnedFd, bool)>;
    /// Forget a device taken with `take_device`.
    fn release_device(&self, major: u32, minor: u32) -> zbus::Result<()>;
    /// Acknowledge a `PauseDevice` of kind `pause`.
    fn pause_device_complete(&self, major: u32, minor: u32) -> zbus::Result<()>;

    /// Whether this session currently owns the seat.
    #[zbus(property)]
    fn active(&self) -> zbus::Result<bool>;
    /// The seat this session belongs to, as `(id, object path)`.
    #[zbus(property)]
    fn seat(&self) -> zbus::Result<(String, OwnedObjectPath)>;
    /// The VT number, 0 when the session has none.
    #[zbus(property)]
    fn vtnr(&self) -> zbus::Result<u32>;
}

/// `org.freedesktop.login1.Seat`, only the switch.
#[proxy(
    interface = "org.freedesktop.login1.Seat",
    default_service = "org.freedesktop.login1"
)]
trait Seat {
    /// Switch the seat to the session on VT `vt`.
    fn switch_to(&self, vt: u32) -> zbus::Result<()>;
}

/// What logind tells the session controller, decoded.
#[derive(Debug)]
#[non_exhaustive]
pub enum SessionEvent {
    /// A device is being taken away. `Pause` wants
    /// [`LogindSession::pause_complete`] once the app has stopped using it.
    PauseDevice {
        /// The device's major number.
        major: u32,
        /// The device's minor number.
        minor: u32,
        /// How it is being taken.
        kind: PauseKind,
    },
    /// A device is usable again. For an evdev node `fd` is a fresh
    /// descriptor and the one held so far is dead; for a DRM node it is the
    /// same descriptor, made master again.
    ResumeDevice {
        /// The device's major number.
        major: u32,
        /// The device's minor number.
        minor: u32,
        /// The descriptor to use from now on.
        fd: OwnedFd,
    },
    /// logind asks the session to lock its screen (`Lock`).
    Lock,
    /// logind asks the session to unlock (`Unlock`).
    Unlock,
}

/// Why the session could not be set up or used.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SessionError {
    /// No system bus, or logind is not on it: not a systemd machine, or a
    /// container. The DRM route then owns the console it started on.
    #[error("logind is not reachable: {0}")]
    Unavailable(#[source] zbus::Error),
    /// logind is present but this process has no session: started from a
    /// service rather than a login, or the session id is unknown.
    #[error("this process has no logind session: {0}")]
    NoSession(#[source] zbus::Error),
    /// A D-Bus call failed after setup.
    #[error("logind call failed: {0}")]
    Call(#[from] zbus::Error),
    /// The device node could not be stat'ed for its major/minor.
    #[error("cannot stat {path}: {source}")]
    Stat {
        /// The node.
        path: String,
        /// The error.
        #[source]
        source: std::io::Error,
    },
    /// `path` is not a character device.
    #[error("{0} is not a character device")]
    NotCharDevice(String),
    /// The signal thread could not be started.
    #[error("cannot start the logind signal thread: {0}")]
    Thread(#[source] std::io::Error),
}

/// A controlled logind session: the caller's, with control taken.
///
/// Dropping it releases control; logind then closes every descriptor it
/// handed out, so drop the [`DrmDevice`](crate::platform::DrmDevice) and the
/// input processor first or expect their calls to fail.
pub struct LogindSession {
    session: SessionProxyBlocking<'static>,
    seat: SeatProxyBlocking<'static>,
    events: Receiver<SessionEvent>,
    vt: u32,
}

impl std::fmt::Debug for LogindSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogindSession")
            .field("path", &self.session.inner().path().as_str())
            .field("vt", &self.vt)
            .finish_non_exhaustive()
    }
}

impl LogindSession {
    /// Connects to the system bus, finds the calling process's session and
    /// takes control of it.
    ///
    /// The session is the one logind associates with this PID, else the one
    /// `$XDG_SESSION_ID` names. Control is taken without `force`: evicting
    /// another controller is a decision the app should make knowingly.
    ///
    /// # Errors
    ///
    /// [`SessionError::Unavailable`] when there is no logind to talk to, which
    /// a kiosk on a systemd-less image treats as "own the console";
    /// [`SessionError::NoSession`] when logind knows no session for this
    /// process; [`SessionError::Call`] when `TakeControl` is refused, for
    /// example because the session is not on a VT or another controller
    /// holds it.
    pub fn connect() -> Result<Self, SessionError> {
        let connection = Connection::system().map_err(SessionError::Unavailable)?;
        let manager = ManagerProxyBlocking::new(&connection).map_err(SessionError::Unavailable)?;

        let path = match manager.get_session_by_pid(0) {
            Ok(path) => path,
            Err(by_pid) => match std::env::var("XDG_SESSION_ID") {
                Ok(id) => manager.get_session(&id).map_err(SessionError::NoSession)?,
                Err(_) => return Err(SessionError::NoSession(by_pid)),
            },
        };

        let session = SessionProxyBlocking::builder(&connection)
            .path(path)?
            .build()?;
        let (_seat_id, seat_path) = session.seat()?;
        let seat = SeatProxyBlocking::builder(&connection)
            .path(seat_path)?
            .build()?;
        let vt = session.vtnr()?;

        session.take_control(false)?;

        // Subscribe before returning so a switch that lands between
        // TakeControl and the first poll is not lost.
        let signals = session.inner().receive_all_signals()?;
        let (sender, events) = mpsc::channel();
        thread::Builder::new()
            .name("lumina-logind".into())
            .spawn(move || {
                for message in signals {
                    let Some(event) = decode(&message) else {
                        continue;
                    };
                    if sender.send(event).is_err() {
                        break;
                    }
                }
            })
            .map_err(SessionError::Thread)?;

        Ok(Self {
            session,
            seat,
            events,
            vt,
        })
    }

    /// The VT this session runs on, or 0 if it has none.
    #[must_use]
    pub fn vt(&self) -> u32 {
        self.vt
    }

    /// Whether logind currently considers the session active.
    ///
    /// # Errors
    ///
    /// The property read fails.
    pub fn is_active(&self) -> Result<bool, SessionError> {
        Ok(self.session.active()?)
    }

    /// Asks logind for the device at `path`, a DRM or evdev node.
    ///
    /// Returns the descriptor and whether the device is currently paused
    /// (the session is not active), in which case a `ResumeDevice` follows
    /// when it is.
    ///
    /// # Errors
    ///
    /// The node cannot be stat'ed, is not a character device, or logind
    /// refuses it (not a device class it manages, or the session does not
    /// hold the seat).
    pub fn take_device(&self, path: impl AsRef<Path>) -> Result<(OwnedFd, bool), SessionError> {
        let (major, minor) = device_numbers(path.as_ref())?;
        let (fd, inactive) = self.session.take_device(major, minor)?;
        Ok((fd.into(), inactive))
    }

    /// Tells logind the device at `path` is no longer needed. Drop the
    /// descriptor too.
    ///
    /// # Errors
    ///
    /// As [`take_device`](Self::take_device).
    pub fn release_device(&self, path: impl AsRef<Path>) -> Result<(), SessionError> {
        let (major, minor) = device_numbers(path.as_ref())?;
        Ok(self.session.release_device(major, minor)?)
    }

    /// Answers a [`SessionEvent::PauseDevice`] of kind [`PauseKind::Pause`]:
    /// the app has stopped using the device and logind may finish the
    /// switch.
    ///
    /// # Errors
    ///
    /// The call fails.
    pub fn pause_complete(&self, major: u32, minor: u32) -> Result<(), SessionError> {
        Ok(self.session.pause_device_complete(major, minor)?)
    }

    /// Switches the seat to the session on VT `vt`, which is what
    /// Ctrl+Alt+F*n* maps to once the keyboard comes through logind and the
    /// kernel no longer sees the chord.
    ///
    /// # Errors
    ///
    /// The call fails.
    pub fn switch_to(&self, vt: u32) -> Result<(), SessionError> {
        Ok(self.seat.switch_to(vt)?)
    }

    /// The next signal from logind, if one is waiting. Never blocks.
    ///
    /// Returns `None` both when nothing is queued and when the signal thread
    /// has ended, which happens when the bus connection is gone.
    pub fn try_event(&self) -> Option<SessionEvent> {
        self.events.try_recv().ok()
    }

    /// The channel the signal thread feeds, for a loop that wants to block
    /// on it rather than poll.
    #[must_use]
    pub fn events(&self) -> &Receiver<SessionEvent> {
        &self.events
    }
}

impl Drop for LogindSession {
    fn drop(&mut self) {
        // Best effort: the process may be exiting, and logind releases
        // control when the bus name goes away anyway.
        let _ = self.session.release_control();
    }
}

/// Decodes one signal on the session object, or `None` for one we ignore
/// (property changes, signals with malformed bodies).
fn decode(message: &zbus::message::Message) -> Option<SessionEvent> {
    let header = message.header();
    let body = message.body();
    match header.member()?.as_str() {
        "PauseDevice" => {
            let (major, minor, kind): (u32, u32, String) = body.deserialize().ok()?;
            let kind = PauseKind::parse(&kind)?;
            Some(SessionEvent::PauseDevice { major, minor, kind })
        }
        "ResumeDevice" => {
            let (major, minor, fd): (u32, u32, zbus::zvariant::OwnedFd) =
                body.deserialize().ok()?;
            Some(SessionEvent::ResumeDevice {
                major,
                minor,
                fd: fd.into(),
            })
        }
        "Lock" => Some(SessionEvent::Lock),
        "Unlock" => Some(SessionEvent::Unlock),
        _ => None,
    }
}

/// The `(major, minor)` of the character device at `path`.
pub fn device_numbers(path: &Path) -> Result<(u32, u32), SessionError> {
    let display = path.display().to_string();
    let metadata = std::fs::metadata(path).map_err(|source| SessionError::Stat {
        path: display.clone(),
        source,
    })?;
    if !metadata.file_type().is_char_device() {
        return Err(SessionError::NotCharDevice(display));
    }
    let rdev = metadata.st_rdev();
    let major = u32::try_from(nix::sys::stat::major(rdev))
        .map_err(|_| SessionError::NotCharDevice(display.clone()))?;
    let minor = u32::try_from(nix::sys::stat::minor(rdev))
        .map_err(|_| SessionError::NotCharDevice(display))?;
    Ok((major, minor))
}
