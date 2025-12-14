//! System tray icon support.
//!
//! This module provides cross-platform system tray functionality using
//! the `tray-icon` crate. System tray icons appear in the OS notification
//! area and can display context menus.
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{SystemTray, TrayConfig, TrayMenuItem, TrayMenuEntry};
//!
//! // Create a 16x16 RGBA icon (all white)
//! let icon_rgba = vec![255u8; 16 * 16 * 4];
//!
//! let config = TrayConfig {
//!     tooltip: "My App".to_string(),
//!     icon_rgba,
//!     icon_width: 16,
//!     icon_height: 16,
//!     menu_items: vec![
//!         TrayMenuEntry::Item(TrayMenuItem::new("show", "Show Window")),
//!         TrayMenuEntry::Separator,
//!         TrayMenuEntry::Item(TrayMenuItem::new("quit", "Quit")),
//!     ],
//! };
//!
//! let tray = SystemTray::new(config)?;
//!
//! // In your event loop, poll for menu events
//! if let Some(action) = tray.poll() {
//!     match action.as_str() {
//!         "show" => { /* show window */ }
//!         "quit" => { /* exit app */ }
//!         _ => {}
//!     }
//! }
//! ```
//!
//! # Platform Behavior
//!
//! - **Windows**: Icon appears in the system tray
//! - **macOS**: Icon appears in the menu bar
//! - **Linux**: Uses libappindicator or similar (depending on desktop environment)

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// Error type for tray operations.
#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    /// Failed to create the tray icon.
    #[error("Failed to create tray icon: {0}")]
    Creation(String),
    /// Failed to load or process the icon image.
    #[error("Failed to load icon: {0}")]
    Icon(String),
    /// Failed to create or modify the menu.
    #[error("Menu error: {0}")]
    Menu(String),
}

/// A menu item for the system tray context menu.
///
/// # Example
///
/// ```rust
/// use lumina::TrayMenuItem;
///
/// let item = TrayMenuItem::new("settings", "Settings...");
/// let disabled_item = TrayMenuItem::new("update", "No Updates").disabled();
/// ```
#[derive(Debug, Clone)]
pub struct TrayMenuItem {
    /// Unique identifier for this menu item.
    pub id: String,
    /// Display label for the menu item.
    pub label: String,
    /// Whether the menu item is enabled (clickable).
    pub enabled: bool,
}

impl TrayMenuItem {
    /// Create a new enabled menu item.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            enabled: true,
        }
    }

    /// Mark this menu item as disabled.
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// An entry in the tray context menu.
///
/// Can be either a menu item or a separator.
#[derive(Debug, Clone)]
pub enum TrayMenuEntry {
    /// A clickable menu item.
    Item(TrayMenuItem),
    /// A visual separator line.
    Separator,
}

impl TrayMenuEntry {
    /// Create a menu item entry.
    pub fn item(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Item(TrayMenuItem::new(id, label))
    }

    /// Create a separator entry.
    pub fn separator() -> Self {
        Self::Separator
    }
}

/// Configuration for creating a system tray icon.
///
/// # Icon Format
///
/// The icon should be provided as raw RGBA bytes (4 bytes per pixel).
/// Common sizes are 16x16, 22x22, or 32x32 pixels.
///
/// # Example
///
/// ```rust
/// use lumina::{TrayConfig, TrayMenuItem, TrayMenuEntry};
///
/// // Create a simple 16x16 red icon
/// let mut icon_rgba = Vec::with_capacity(16 * 16 * 4);
/// for _ in 0..(16 * 16) {
///     icon_rgba.extend_from_slice(&[255, 0, 0, 255]); // RGBA red
/// }
///
/// let config = TrayConfig {
///     tooltip: "My App".to_string(),
///     icon_rgba,
///     icon_width: 16,
///     icon_height: 16,
///     menu_items: vec![
///         TrayMenuEntry::item("action", "Do Something"),
///         TrayMenuEntry::separator(),
///         TrayMenuEntry::item("quit", "Quit"),
///     ],
/// };
/// ```
pub struct TrayConfig {
    /// Tooltip text shown when hovering over the icon.
    pub tooltip: String,
    /// Icon data as RGBA bytes (4 bytes per pixel).
    pub icon_rgba: Vec<u8>,
    /// Icon width in pixels.
    pub icon_width: u32,
    /// Icon height in pixels.
    pub icon_height: u32,
    /// Context menu entries.
    pub menu_items: Vec<TrayMenuEntry>,
}

impl TrayConfig {
    /// Create a new tray configuration with the given icon.
    ///
    /// # Arguments
    ///
    /// * `tooltip` - Text shown when hovering over the tray icon
    /// * `icon_rgba` - Icon data as RGBA bytes
    /// * `icon_width` - Icon width in pixels
    /// * `icon_height` - Icon height in pixels
    pub fn new(
        tooltip: impl Into<String>,
        icon_rgba: Vec<u8>,
        icon_width: u32,
        icon_height: u32,
    ) -> Self {
        Self {
            tooltip: tooltip.into(),
            icon_rgba,
            icon_width,
            icon_height,
            menu_items: Vec::new(),
        }
    }

    /// Add a menu item.
    pub fn item(mut self, id: impl Into<String>, label: impl Into<String>) -> Self {
        self.menu_items.push(TrayMenuEntry::item(id, label));
        self
    }

    /// Add a separator.
    pub fn separator(mut self) -> Self {
        self.menu_items.push(TrayMenuEntry::separator());
        self
    }

    /// Add a disabled menu item.
    pub fn disabled_item(mut self, id: impl Into<String>, label: impl Into<String>) -> Self {
        self.menu_items
            .push(TrayMenuEntry::Item(TrayMenuItem::new(id, label).disabled()));
        self
    }
}

/// System tray icon manager.
///
/// Creates a system tray icon with a context menu and receives click events.
/// The tray icon will be removed when this struct is dropped.
///
/// # Event Handling
///
/// Menu click events are delivered via the `poll()` or `try_recv()` methods.
/// You should call one of these in your event loop to handle user interactions.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::{SystemTray, TrayConfig, TrayMenuEntry};
///
/// let config = TrayConfig::new("My App", icon_rgba, 16, 16)
///     .item("show", "Show Window")
///     .separator()
///     .item("quit", "Quit");
///
/// let tray = SystemTray::new(config)?;
///
/// // In event loop
/// while let Some(action) = tray.poll() {
///     match action.as_str() {
///         "quit" => break,
///         _ => {}
///     }
/// }
/// ```
pub struct SystemTray {
    // Keep the tray icon alive
    _tray: TrayIcon,
    // Receiver for menu events
    event_receiver: Receiver<String>,
}

impl SystemTray {
    /// Create a new system tray icon.
    ///
    /// # Errors
    ///
    /// Returns an error if the icon cannot be created or the menu fails to build.
    pub fn new(config: TrayConfig) -> Result<Self, TrayError> {
        // Create the icon
        let icon = Icon::from_rgba(config.icon_rgba, config.icon_width, config.icon_height)
            .map_err(|e| TrayError::Icon(e.to_string()))?;

        // Build the context menu
        let menu = Menu::new();
        let mut item_map: Vec<(tray_icon::menu::MenuId, String)> = Vec::new();

        for entry in &config.menu_items {
            match entry {
                TrayMenuEntry::Item(item) => {
                    let menu_item = MenuItem::new(&item.label, item.enabled, None);
                    item_map.push((menu_item.id().clone(), item.id.clone()));
                    menu.append(&menu_item)
                        .map_err(|e| TrayError::Menu(e.to_string()))?;
                }
                TrayMenuEntry::Separator => {
                    menu.append(&PredefinedMenuItem::separator())
                        .map_err(|e| TrayError::Menu(e.to_string()))?;
                }
            }
        }

        // Create the tray icon
        let tray = TrayIconBuilder::new()
            .with_tooltip(&config.tooltip)
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .build()
            .map_err(|e| TrayError::Creation(e.to_string()))?;

        // Set up event channel
        let (tx, rx) = channel();

        // Spawn a thread to forward menu events
        std::thread::spawn(move || {
            let receiver = MenuEvent::receiver();
            loop {
                match receiver.recv() {
                    Ok(event) => {
                        // Find matching item ID
                        for (menu_id, custom_id) in &item_map {
                            if *menu_id == event.id {
                                if tx.send(custom_id.clone()).is_err() {
                                    // Channel closed, exit thread
                                    return;
                                }
                                break;
                            }
                        }
                    }
                    Err(_) => {
                        // Channel closed or error, exit thread
                        return;
                    }
                }
            }
        });

        Ok(Self {
            _tray: tray,
            event_receiver: rx,
        })
    }

    /// Poll for a menu event (non-blocking).
    ///
    /// Returns `Some(action_id)` if a menu item was clicked,
    /// or `None` if no event is pending.
    pub fn poll(&self) -> Option<String> {
        match self.event_receiver.try_recv() {
            Ok(action) => Some(action),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Wait for the next menu event (blocking).
    ///
    /// Returns `Some(action_id)` when a menu item is clicked,
    /// or `None` if the event channel is closed.
    pub fn wait(&self) -> Option<String> {
        self.event_receiver.recv().ok()
    }

    /// Try to receive a menu event without blocking.
    ///
    /// This is an alias for `poll()` with more explicit error handling.
    pub fn try_recv(&self) -> Result<String, TryRecvError> {
        self.event_receiver.try_recv()
    }
}

impl std::fmt::Debug for SystemTray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemTray").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TrayMenuItem tests

    #[test]
    fn test_tray_menu_item_new() {
        let item = TrayMenuItem::new("test_id", "Test Label");
        assert_eq!(item.id, "test_id");
        assert_eq!(item.label, "Test Label");
        assert!(item.enabled);
    }

    #[test]
    fn test_tray_menu_item_disabled() {
        let item = TrayMenuItem::new("test_id", "Test Label").disabled();
        assert!(!item.enabled);
    }

    #[test]
    fn test_tray_menu_item_debug() {
        let item = TrayMenuItem::new("id", "Label");
        let debug_str = format!("{:?}", item);
        assert!(debug_str.contains("TrayMenuItem"));
        assert!(debug_str.contains("id"));
    }

    // TrayMenuEntry tests

    #[test]
    fn test_tray_menu_entry_item() {
        let entry = TrayMenuEntry::item("action", "Do Action");
        match entry {
            TrayMenuEntry::Item(item) => {
                assert_eq!(item.id, "action");
                assert_eq!(item.label, "Do Action");
            }
            _ => panic!("Expected Item variant"),
        }
    }

    #[test]
    fn test_tray_menu_entry_separator() {
        let entry = TrayMenuEntry::separator();
        assert!(matches!(entry, TrayMenuEntry::Separator));
    }

    #[test]
    fn test_tray_menu_entry_debug() {
        let entry = TrayMenuEntry::separator();
        let debug_str = format!("{:?}", entry);
        assert!(debug_str.contains("Separator"));
    }

    // TrayConfig tests

    #[test]
    fn test_tray_config_new() {
        let icon = vec![0u8; 16 * 16 * 4];
        let config = TrayConfig::new("Test App", icon, 16, 16);

        assert_eq!(config.tooltip, "Test App");
        assert_eq!(config.icon_width, 16);
        assert_eq!(config.icon_height, 16);
        assert!(config.menu_items.is_empty());
    }

    #[test]
    fn test_tray_config_builder() {
        let icon = vec![0u8; 16 * 16 * 4];
        let config = TrayConfig::new("Test", icon, 16, 16)
            .item("show", "Show")
            .separator()
            .item("quit", "Quit");

        assert_eq!(config.menu_items.len(), 3);
    }

    #[test]
    fn test_tray_config_disabled_item() {
        let icon = vec![0u8; 16 * 16 * 4];
        let config = TrayConfig::new("Test", icon, 16, 16).disabled_item("disabled", "Can't Click");

        match &config.menu_items[0] {
            TrayMenuEntry::Item(item) => {
                assert!(!item.enabled);
            }
            _ => panic!("Expected Item"),
        }
    }

    // TrayError tests

    #[test]
    fn test_tray_error_creation() {
        let err = TrayError::Creation("test error".to_string());
        let msg = err.to_string();
        assert!(msg.contains("Failed to create tray icon"));
        assert!(msg.contains("test error"));
    }

    #[test]
    fn test_tray_error_icon() {
        let err = TrayError::Icon("bad format".to_string());
        let msg = err.to_string();
        assert!(msg.contains("Failed to load icon"));
        assert!(msg.contains("bad format"));
    }

    #[test]
    fn test_tray_error_menu() {
        let err = TrayError::Menu("menu issue".to_string());
        let msg = err.to_string();
        assert!(msg.contains("Menu error"));
        assert!(msg.contains("menu issue"));
    }

    #[test]
    fn test_tray_error_debug() {
        let err = TrayError::Creation("test".to_string());
        let debug_str = format!("{:?}", err);
        assert!(debug_str.contains("Creation"));
    }
}
