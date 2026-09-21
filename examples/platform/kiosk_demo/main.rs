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
//! - User must be in the `video` and `input` groups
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
//! cargo run --release --example kiosk_demo --features embedded
//! ```
//!
//! Set `LUMINA_DRM_CARD=/dev/dri/card0` to choose the GPU that drives the
//! display. Tap the buttons; press ESC to exit.

#[cfg(target_os = "linux")]
mod kiosk;

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    kiosk::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("kiosk_demo drives DRM/KMS and evdev directly, so it runs only on Linux.");
}
