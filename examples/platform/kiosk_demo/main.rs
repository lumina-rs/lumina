//! Embedded kiosk demo - a touch UI with no display server.
//!
//! The full embedded route: a `ViewTree` rendered by the GPU, read back,
//! copied into a DRM dumb buffer and page-flipped (`DrmPresenter`), with
//! touch, mouse and keyboard arriving from evdev
//! (`ViewTree::handle_evdev_event`).
//!
//! # Requirements
//!
//! - Linux with DRM/KMS support, on a GPU no display server is presenting on
//! - Either a logind session (log in on a virtual console) and the
//!   `platform-logind` feature, or membership of the `video` and `input`
//!   groups:
//!
//! ```bash
//! sudo usermod -a -G video,input $USER
//! # Log out and back in for group changes to take effect
//! ```
//!
//! # Running
//!
//! From a virtual console (Ctrl+Alt+F3):
//!
//! ```bash
//! cargo run --release --example kiosk_demo --features embedded,platform-logind
//! ```
//!
//! Set `LUMINA_DRM_CARD=/dev/dri/card0` to choose the GPU that drives the
//! display. Tap the buttons; press ESC to exit. Under logind, Ctrl+Alt+F*n*
//! switches VT: the kiosk stops presenting and reading input, acknowledges
//! the pause, and redoes its mode set when the seat comes back.

#[cfg(target_os = "linux")]
mod kiosk;
#[cfg(all(target_os = "linux", feature = "platform-logind"))]
mod session;

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    kiosk::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("kiosk_demo drives DRM/KMS and evdev directly, so it runs only on Linux.");
}
