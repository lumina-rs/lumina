//! The logind half of the kiosk: devices from `TakeDevice`, VT switches as
//! pause/resume, Ctrl+Alt+Fn mapped to `SwitchTo`.
//!
//! Compiled only with `platform-logind`; without it `kiosk.rs` opens the
//! nodes itself and owns the console it started on.

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use lumina::layout::InteractionContext;
use lumina::platform::input::keys::{
    KEY_F1, KEY_F11, KEY_F12, KEY_LEFTALT, KEY_LEFTCTRL, KEY_RIGHTALT, KEY_RIGHTCTRL,
};
use lumina::platform::{
    DeviceClass, DrmDevice, DrmPresenter, InputEvent, InputProcessor, LogindSession, SessionAction,
    SessionError, SessionEvent, SessionState, device_numbers,
};

/// What the render loop should do this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// The seat is ours: read input, render, present.
    Run,
    /// Another session holds the seat: do nothing until resumed.
    Paused,
}

/// A controlled logind session plus what the kiosk took from it.
pub struct Logind {
    session: LogindSession,
    state: SessionState,
    /// Every device taken, by major/minor, so a signal names a path.
    devices: HashMap<(u32, u32), PathBuf>,
    drm: Option<(u32, u32)>,
    /// An event `wait` received while paused, for the next `pump`.
    pending: Option<SessionEvent>,
    ctrl: bool,
    alt: bool,
}

impl Logind {
    /// Takes control of the caller's session, or explains why the kiosk is
    /// running without one.
    pub fn connect() -> Option<Self> {
        match LogindSession::connect() {
            Ok(session) => {
                println!("logind session on VT {}", session.vt());
                Some(Self {
                    session,
                    state: SessionState::new(),
                    devices: HashMap::new(),
                    drm: None,
                    pending: None,
                    ctrl: false,
                    alt: false,
                })
            }
            Err(e @ (SessionError::Unavailable(_) | SessionError::NoSession(_))) => {
                println!("No logind session ({e}); owning the console instead.");
                None
            }
            Err(e) => {
                eprintln!("logind refused control ({e}); owning the console instead.");
                None
            }
        }
    }

    /// The DRM device at `path`, or the first card logind will hand over.
    pub fn open_drm(&mut self, path: Option<&Path>) -> Result<DrmDevice, Box<dyn Error>> {
        let candidates: Vec<PathBuf> = match path {
            Some(path) => vec![path.to_path_buf()],
            None => (0..8)
                .map(|i| PathBuf::from(format!("/dev/dri/card{i}")))
                .collect(),
        };
        let mut last = None;
        for candidate in candidates {
            match self.take(&candidate) {
                Ok((fd, _inactive)) => {
                    self.drm = Some(device_numbers(&candidate)?);
                    return Ok(DrmDevice::from_fd(fd, candidate.to_string_lossy()));
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.map_or_else(|| "no DRM device found".into(), Into::into))
    }

    /// Every evdev node logind will hand over, or `None` if there are none.
    pub fn open_input(&mut self, width: u32, height: u32) -> Option<InputProcessor> {
        let mut input = InputProcessor::empty(width, height);
        let Ok(entries) = std::fs::read_dir("/dev/input") else {
            return None;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_event_node = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("event"));
            if !is_event_node {
                continue;
            }
            match self.take(&path) {
                Ok((fd, _inactive)) => {
                    if let Err(e) = input.add_device(&path, fd) {
                        eprintln!("{}: not usable as input: {e}", path.display());
                    }
                }
                Err(e) => eprintln!("{}: {e}", path.display()),
            }
        }
        (input.device_count() > 0).then_some(input)
    }

    fn take(&mut self, path: &Path) -> Result<(std::os::fd::OwnedFd, bool), SessionError> {
        let numbers = device_numbers(path)?;
        let taken = self.session.take_device(path)?;
        self.devices.insert(numbers, path.to_path_buf());
        Ok(taken)
    }

    /// Drains logind's signals and applies what they imply. Returns whether
    /// the loop may run this frame.
    pub fn pump(
        &mut self,
        presenter: &mut DrmPresenter<'_>,
        input: &mut Option<InputProcessor>,
        interaction: &mut InteractionContext,
    ) -> Result<Flow, Box<dyn Error>> {
        while let Some(event) = self.pending.take().or_else(|| self.session.try_event()) {
            match event {
                SessionEvent::PauseDevice { major, minor, kind } => {
                    println!("logind: pause {major}:{minor} ({kind:?})");
                    for action in self.state.on_pause(kind, major, minor) {
                        self.apply(action, (major, minor), None, presenter, input, interaction)?;
                    }
                }
                SessionEvent::ResumeDevice { major, minor, fd } => {
                    println!("logind: resume {major}:{minor}");
                    let class = if self.drm == Some((major, minor)) {
                        DeviceClass::Drm
                    } else {
                        DeviceClass::Input
                    };
                    let mut fd = Some(fd);
                    for action in self.state.on_resume(class) {
                        self.apply(
                            action,
                            (major, minor),
                            fd.take(),
                            presenter,
                            input,
                            interaction,
                        )?;
                    }
                }
                SessionEvent::Lock | SessionEvent::Unlock => {}
                _ => {}
            }
        }
        Ok(if self.state.is_active() {
            Flow::Run
        } else {
            Flow::Paused
        })
    }

    /// Blocks until logind speaks again. For the paused state, where there is
    /// nothing to render and no input to read.
    pub fn wait(&mut self) {
        // A closed channel means the bus is gone; `pump` will report the
        // session inactive forever, and the caller decides what to do.
        self.pending = self
            .session
            .events()
            .recv_timeout(std::time::Duration::from_secs(1))
            .ok();
    }

    fn apply(
        &mut self,
        action: SessionAction,
        device: (u32, u32),
        fd: Option<std::os::fd::OwnedFd>,
        presenter: &mut DrmPresenter<'_>,
        input: &mut Option<InputProcessor>,
        interaction: &mut InteractionContext,
    ) -> Result<(), Box<dyn Error>> {
        match action {
            SessionAction::ReleaseInput => {
                // Nothing held in the tree survives the switch: the release
                // events will go to the other session, not to us.
                interaction.clear_pressed();
                self.ctrl = false;
                self.alt = false;
            }
            SessionAction::StopPresenting => {}
            SessionAction::AcknowledgePause { major, minor } => {
                self.session.pause_complete(major, minor)?;
            }
            SessionAction::Remodeset => presenter.require_mode_set(),
            SessionAction::ResumeInput => {
                // logind delivers a fresh descriptor; the old one is dead.
                if let (Some(input), Some(path), Some(fd)) =
                    (input.as_mut(), self.devices.get(&device), fd)
                    && let Err(e) = input.add_device(path, fd)
                {
                    eprintln!("{}: not usable after resume: {e}", path.display());
                }
            }
            SessionAction::DropDevice => {
                if let Some(path) = self.devices.remove(&device) {
                    if let Some(input) = input.as_mut() {
                        input.remove_device(&path);
                    }
                    println!("logind: {} is gone", path.display());
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Tracks Ctrl and Alt and turns Ctrl+Alt+F*n* into a seat switch. With
    /// the keyboard taken through logind the kernel no longer sees the chord,
    /// so the app has to. Returns whether the event was consumed.
    pub fn on_key(&mut self, event: &InputEvent) -> Result<bool, Box<dyn Error>> {
        match *event {
            InputEvent::KeyPress {
                key: KEY_LEFTCTRL | KEY_RIGHTCTRL,
                ..
            } => self.ctrl = true,
            InputEvent::KeyRelease {
                key: KEY_LEFTCTRL | KEY_RIGHTCTRL,
            } => self.ctrl = false,
            InputEvent::KeyPress {
                key: KEY_LEFTALT | KEY_RIGHTALT,
                ..
            } => self.alt = true,
            InputEvent::KeyRelease {
                key: KEY_LEFTALT | KEY_RIGHTALT,
            } => self.alt = false,
            InputEvent::KeyPress { key, repeat: false } if self.ctrl && self.alt => {
                if let Some(vt) = function_key_vt(key) {
                    println!("Switching to VT {vt}");
                    self.session.switch_to(vt)?;
                    return Ok(true);
                }
            }
            _ => {}
        }
        Ok(false)
    }
}

/// The VT number a function key stands for: F1 is VT 1 through F12 is VT 12.
fn function_key_vt(key: u32) -> Option<u32> {
    match key {
        KEY_F1..=68 => Some(key - KEY_F1 + 1),
        KEY_F11 => Some(11),
        KEY_F12 => Some(12),
        _ => None,
    }
}
