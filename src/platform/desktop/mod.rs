//! Desktop integration features for standalone applications.
//!
//! This module provides OS-level desktop features that make Lumina viable
//! for standalone desktop applications:
//!
//! - **File Dialogs**: Native open/save file dialogs
//! - **System Tray**: System tray icon with context menu
//! - **Menu Bar**: Native application menu bar
//! - **Clipboard**: Text and image clipboard support
//!
//! # Feature Gate
//!
//! This module requires the `desktop` feature to be enabled:
//!
//! ```toml
//! [dependencies]
//! lumina = { version = "0.1", features = ["desktop"] }
//! ```
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{FileDialog, FileDialogConfig, FileFilter, Clipboard};
//!
//! // Open a file dialog
//! let config = FileDialogConfig::new()
//!     .title("Open Image")
//!     .filter(FileFilter::IMAGE);
//!
//! if let Some(path) = FileDialog::open_file(config) {
//!     println!("Selected: {:?}", path);
//! }
//!
//! // Access clipboard
//! let mut clipboard = Clipboard::new()?;
//! clipboard.set_text("Hello, World!")?;
//! ```

mod clipboard;
mod dialogs;
mod menu;
mod preferences;
mod tray;

pub use clipboard::{Clipboard, ClipboardError, ClipboardImage};
pub use dialogs::{FileDialog, FileDialogConfig, FileFilter};
pub use menu::{AppMenuBar, MenuEntry, MenuError, MenuItemDef, SubmenuDef};
pub use preferences::{ColorScheme, MotionPreference, SystemPreferences};
pub use tray::{SystemTray, TrayConfig, TrayError, TrayMenuEntry, TrayMenuItem};
