//! Desktop integration features for standalone applications.
//!
//! This module provides OS-level desktop features that make Lumina viable
//! for standalone desktop applications:
//!
//! - **File Dialogs**: Native open/save file dialogs
//! - **File Manager Reveal**: Highlight a file or directory in the OS file manager
//! - **System Tray**: System tray icon with context menu
//! - **Clipboard**: Text and image clipboard support
//!
//! # Feature Gate
//!
//! This module requires the `desktop` feature to be enabled:
//!
//! ```toml
//! [dependencies]
//! lumina-engine = { version = "0.1", features = ["desktop"] }
//! ```
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{FileDialog, FileDialogConfig, FileFilter, Clipboard};
//!
//! // Open a file dialog without blocking the UI event loop
//! let config = FileDialogConfig::new()
//!     .title("Open Image")
//!     .filter(FileFilter::IMAGE);
//!
//! FileDialog::present_open_file(config, |path| {
//!     if let Some(path) = path {
//!         println!("Selected: {:?}", path);
//!     }
//! });
//!
//! // Access clipboard
//! let mut clipboard = Clipboard::new()?;
//! clipboard.set_text("Hello, World!")?;
//! ```

// The clipboard stands alone (`clipboard` feature) so text-editing builds can
// paste without the rest of the desktop bundle; everything else is `desktop`.
#[cfg(feature = "clipboard")]
mod clipboard;
#[cfg(feature = "desktop")]
mod dialogs;
#[cfg(feature = "desktop")]
mod reveal;
#[cfg(feature = "desktop")]
mod tray;

#[cfg(feature = "clipboard")]
pub use clipboard::{Clipboard, ClipboardError, ClipboardImage, RichClipboardPayload};
#[cfg(feature = "desktop")]
pub use dialogs::{FileDialog, FileDialogConfig, FileFilter};
#[cfg(feature = "desktop")]
pub use reveal::{RevealError, reveal_in_file_manager};
#[cfg(feature = "desktop")]
pub use tray::{SystemTray, TrayConfig, TrayError, TrayMenuEntry, TrayMenuItem};
