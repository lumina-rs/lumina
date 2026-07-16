//! Native application menu bar.
//!
//! This module provides cross-platform native menu bar functionality using
//! the `muda` crate. Menu bars appear at the top of windows (Windows/Linux)
//! or at the top of the screen (macOS).
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::{AppMenuBar, SubmenuDef, MenuItemDef, Shortcut};
//!
//! // Create a menu bar with File and Edit menus
//! let menu_bar = AppMenuBar::new(vec![
//!     AppMenuBar::file_menu(),
//!     AppMenuBar::edit_menu(),
//!     AppMenuBar::help_menu("My App"),
//! ])?;
//!
//! // Or build custom menus
//! let custom_menu = SubmenuDef::new("Tools")
//!     .item(MenuItemDef::new("compile", "Compile").shortcut(Shortcut::new_file()))
//!     .separator()
//!     .item(MenuItemDef::new("settings", "Settings..."));
//! ```
//!
//! # Platform Behavior
//!
//! - **Windows**: Menu bar appears at the top of the window
//! - **macOS**: Menu bar appears at the top of the screen (application-global)
//! - **Linux**: Behavior depends on desktop environment (GTK/Qt style)

use crate::api::shortcuts::Shortcut;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Error type for menu operations.
#[derive(Debug, thiserror::Error)]
pub enum MenuError {
    /// Failed to create the menu bar.
    #[error("Failed to create menu: {0}")]
    Creation(String),
    /// Failed to add or modify a menu item.
    #[error("Failed to add item: {0}")]
    Item(String),
}

/// Definition for a menu item.
///
/// Use the builder pattern to configure the item.
///
/// # Example
///
/// ```rust
/// use lumina::{MenuItemDef, Shortcut};
///
/// let item = MenuItemDef::new("save", "Save")
///     .shortcut(Shortcut::save());
///
/// let disabled_item = MenuItemDef::new("undo", "Undo")
///     .disabled();
/// ```
#[derive(Debug, Clone)]
pub struct MenuItemDef {
    /// Unique identifier for this menu item.
    pub id: String,
    /// Display label for the menu item.
    pub label: String,
    /// Optional keyboard shortcut.
    pub shortcut: Option<Shortcut>,
    /// Whether the menu item is enabled.
    pub enabled: bool,
}

impl MenuItemDef {
    /// Create a new enabled menu item.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            enabled: true,
        }
    }

    /// Set the keyboard shortcut for this item.
    pub fn shortcut(mut self, shortcut: Shortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    /// Mark this item as disabled.
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// Definition for a submenu (dropdown menu).
///
/// # Example
///
/// ```rust
/// use lumina::{SubmenuDef, MenuItemDef, Shortcut};
///
/// let file_menu = SubmenuDef::new("File")
///     .item(MenuItemDef::new("new", "New").shortcut(Shortcut::new_file()))
///     .item(MenuItemDef::new("open", "Open...").shortcut(Shortcut::open()))
///     .separator()
///     .item(MenuItemDef::new("quit", "Quit").shortcut(Shortcut::quit()));
/// ```
#[derive(Debug, Clone)]
pub struct SubmenuDef {
    /// Display label for the submenu.
    pub label: String,
    /// Menu entries (items, separators, or nested submenus).
    pub items: Vec<MenuEntry>,
}

impl SubmenuDef {
    /// Create a new empty submenu.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            items: Vec::new(),
        }
    }

    /// Add a menu item.
    pub fn item(mut self, item: MenuItemDef) -> Self {
        self.items.push(MenuEntry::Item(item));
        self
    }

    /// Add a separator line.
    pub fn separator(mut self) -> Self {
        self.items.push(MenuEntry::Separator);
        self
    }

    /// Add a nested submenu.
    pub fn submenu(mut self, submenu: SubmenuDef) -> Self {
        self.items.push(MenuEntry::Submenu(submenu));
        self
    }
}

/// An entry in a menu.
#[derive(Debug, Clone)]
pub enum MenuEntry {
    /// A clickable menu item.
    Item(MenuItemDef),
    /// A visual separator line.
    Separator,
    /// A nested submenu.
    Submenu(SubmenuDef),
}

/// Application menu bar.
///
/// Creates a native menu bar with submenus and handles menu events.
///
/// # Event Handling
///
/// Menu click events are delivered via the `poll()` method.
/// You should call this in your event loop to handle user interactions.
///
/// # Example
///
/// ```rust,ignore
/// use lumina::AppMenuBar;
///
/// let menu_bar = AppMenuBar::new(vec![
///     AppMenuBar::file_menu(),
///     AppMenuBar::edit_menu(),
/// ])?;
///
/// // Attach to window (platform-specific)
/// menu_bar.init_for_window(&window);
///
/// // In event loop
/// if let Some(action) = menu_bar.poll() {
///     match action.as_str() {
///         "new" => { /* create new document */ }
///         "open" => { /* show open dialog */ }
///         "quit" => { /* exit application */ }
///         _ => {}
///     }
/// }
/// ```
pub struct AppMenuBar {
    /// Owns the muda menu for the bar's lifetime. Some platforms only ever
    /// touch it during setup (Linux attaches via gtk), so it can read as
    /// dead there — dropping it would tear the menu down.
    #[allow(dead_code)]
    menu: Menu,
    event_receiver: Receiver<String>,
}

impl AppMenuBar {
    /// Create a new menu bar with the given submenus.
    ///
    /// # Errors
    ///
    /// Returns an error if the menu bar cannot be created.
    pub fn new(submenus: Vec<SubmenuDef>) -> Result<Self, MenuError> {
        let menu = Menu::new();
        let mut item_map: HashMap<muda::MenuId, String> = HashMap::new();

        for submenu_def in submenus {
            let submenu = Submenu::new(&submenu_def.label, true);
            Self::populate_menu(&submenu, &submenu_def.items, &mut item_map)?;
            menu.append(&submenu)
                .map_err(|e| MenuError::Creation(e.to_string()))?;
        }

        // Set up event channel
        let (tx, rx) = channel();

        // Spawn thread to forward menu events
        std::thread::spawn(move || {
            let receiver = MenuEvent::receiver();
            loop {
                match receiver.recv() {
                    Ok(event) => {
                        if let Some(custom_id) = item_map.get(&event.id)
                            && tx.send(custom_id.clone()).is_err()
                        {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        });

        Ok(Self {
            menu,
            event_receiver: rx,
        })
    }

    fn populate_menu(
        parent: &Submenu,
        items: &[MenuEntry],
        item_map: &mut HashMap<muda::MenuId, String>,
    ) -> Result<(), MenuError> {
        for entry in items {
            match entry {
                MenuEntry::Item(item_def) => {
                    let accelerator = item_def
                        .shortcut
                        .as_ref()
                        .and_then(Self::shortcut_to_accelerator);
                    let item = MenuItem::new(&item_def.label, item_def.enabled, accelerator);
                    item_map.insert(item.id().clone(), item_def.id.clone());
                    parent
                        .append(&item)
                        .map_err(|e| MenuError::Item(e.to_string()))?;
                }
                MenuEntry::Separator => {
                    parent
                        .append(&PredefinedMenuItem::separator())
                        .map_err(|e| MenuError::Item(e.to_string()))?;
                }
                MenuEntry::Submenu(sub_def) => {
                    let submenu = Submenu::new(&sub_def.label, true);
                    Self::populate_menu(&submenu, &sub_def.items, item_map)?;
                    parent
                        .append(&submenu)
                        .map_err(|e| MenuError::Item(e.to_string()))?;
                }
            }
        }
        Ok(())
    }

    /// Convert a Lumina Shortcut to a muda Accelerator.
    fn shortcut_to_accelerator(shortcut: &Shortcut) -> Option<Accelerator> {
        use crate::api::shortcuts::{Key, Modifier};

        let mut modifiers = Modifiers::empty();

        for modifier in &shortcut.modifiers {
            match modifier {
                Modifier::Primary => {
                    if cfg!(target_os = "macos") {
                        modifiers |= Modifiers::META;
                    } else {
                        modifiers |= Modifiers::CONTROL;
                    }
                }
                Modifier::Shift => modifiers |= Modifiers::SHIFT,
                Modifier::Alt => modifiers |= Modifiers::ALT,
                Modifier::Ctrl => modifiers |= Modifiers::CONTROL,
                Modifier::Cmd => modifiers |= Modifiers::META,
            }
        }

        let code = match shortcut.key {
            Key::A => Code::KeyA,
            Key::B => Code::KeyB,
            Key::C => Code::KeyC,
            Key::D => Code::KeyD,
            Key::E => Code::KeyE,
            Key::F => Code::KeyF,
            Key::G => Code::KeyG,
            Key::H => Code::KeyH,
            Key::I => Code::KeyI,
            Key::J => Code::KeyJ,
            Key::K => Code::KeyK,
            Key::L => Code::KeyL,
            Key::M => Code::KeyM,
            Key::N => Code::KeyN,
            Key::O => Code::KeyO,
            Key::P => Code::KeyP,
            Key::Q => Code::KeyQ,
            Key::R => Code::KeyR,
            Key::S => Code::KeyS,
            Key::T => Code::KeyT,
            Key::U => Code::KeyU,
            Key::V => Code::KeyV,
            Key::W => Code::KeyW,
            Key::X => Code::KeyX,
            Key::Y => Code::KeyY,
            Key::Z => Code::KeyZ,
            Key::Num0 => Code::Digit0,
            Key::Num1 => Code::Digit1,
            Key::Num2 => Code::Digit2,
            Key::Num3 => Code::Digit3,
            Key::Num4 => Code::Digit4,
            Key::Num5 => Code::Digit5,
            Key::Num6 => Code::Digit6,
            Key::Num7 => Code::Digit7,
            Key::Num8 => Code::Digit8,
            Key::Num9 => Code::Digit9,
            Key::F1 => Code::F1,
            Key::F2 => Code::F2,
            Key::F3 => Code::F3,
            Key::F4 => Code::F4,
            Key::F5 => Code::F5,
            Key::F6 => Code::F6,
            Key::F7 => Code::F7,
            Key::F8 => Code::F8,
            Key::F9 => Code::F9,
            Key::F10 => Code::F10,
            Key::F11 => Code::F11,
            Key::F12 => Code::F12,
            Key::Escape => Code::Escape,
            Key::Tab => Code::Tab,
            Key::Space => Code::Space,
            Key::Enter => Code::Enter,
            Key::Backspace => Code::Backspace,
            Key::Delete => Code::Delete,
            Key::Up => Code::ArrowUp,
            Key::Down => Code::ArrowDown,
            Key::Left => Code::ArrowLeft,
            Key::Right => Code::ArrowRight,
            Key::Home => Code::Home,
            Key::End => Code::End,
            Key::PageUp => Code::PageUp,
            Key::PageDown => Code::PageDown,
            Key::Plus => Code::NumpadAdd,
            Key::Minus => Code::Minus,
            Key::Comma => Code::Comma,
            Key::Period => Code::Period,
            Key::Slash => Code::Slash,
            Key::Backslash => Code::Backslash,
            Key::Semicolon => Code::Semicolon,
            Key::Quote => Code::Quote,
            Key::Backtick => Code::Backquote,
            Key::BracketLeft => Code::BracketLeft,
            Key::BracketRight => Code::BracketRight,
            Key::Equal => Code::Equal,
        };

        Some(Accelerator::new(Some(modifiers), code))
    }

    /// Initialize the menu bar for a winit window.
    ///
    /// This should be called once after creating the window.
    /// The exact behavior is platform-specific.
    #[cfg(target_os = "windows")]
    pub fn init_for_window(&self, window: &winit::window::Window) {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                let _ = self.menu.init_for_hwnd(win32.hwnd.get() as isize);
            }
        }
    }

    /// Initialize the menu bar for a winit window (macOS).
    #[cfg(target_os = "macos")]
    pub fn init_for_window(&self, _window: &winit::window::Window) {
        // On macOS, the menu bar is application-global
        self.menu.init_for_nsapp();
    }

    /// Initialize the menu bar for a winit window (Linux/other).
    ///
    /// Note: On Linux, menu bar initialization requires GTK integration
    /// which may not be available in all environments.
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub fn init_for_window(&self, _window: &winit::window::Window) {
        // On Linux, menu bar initialization requires additional GTK setup
        // which is beyond the scope of the basic desktop integration.
        // Applications can still use the menu as a context menu or
        // integrate with their own GTK setup.
        //
        // For context menu usage on Linux:
        // let position = muda::Position::Logical(muda::LogicalPosition { x: 100.0, y: 100.0 });
        // self.menu.show_context_menu_for_gtk_window(&gtk_window, Some(position));
    }

    /// Poll for a menu event (non-blocking).
    ///
    /// Returns `Some(action_id)` if a menu item was clicked.
    pub fn poll(&self) -> Option<String> {
        match self.event_receiver.try_recv() {
            Ok(action) => Some(action),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Wait for the next menu event (blocking).
    pub fn wait(&self) -> Option<String> {
        self.event_receiver.recv().ok()
    }

    // Standard menu presets

    /// Create a standard "File" menu.
    ///
    /// Includes: New, Open, Save, Save As, Close, Quit
    pub fn file_menu() -> SubmenuDef {
        SubmenuDef::new("File")
            .item(MenuItemDef::new("new", "New").shortcut(Shortcut::new_file()))
            .item(MenuItemDef::new("open", "Open...").shortcut(Shortcut::open()))
            .separator()
            .item(MenuItemDef::new("save", "Save").shortcut(Shortcut::save()))
            .item(MenuItemDef::new("save_as", "Save As..."))
            .separator()
            .item(MenuItemDef::new("close", "Close").shortcut(Shortcut::close()))
            .item(MenuItemDef::new("quit", "Quit").shortcut(Shortcut::quit()))
    }

    /// Create a standard "Edit" menu.
    ///
    /// Includes: Undo, Redo, Cut, Copy, Paste, Select All
    pub fn edit_menu() -> SubmenuDef {
        SubmenuDef::new("Edit")
            .item(MenuItemDef::new("undo", "Undo").shortcut(Shortcut::undo()))
            .item(MenuItemDef::new("redo", "Redo").shortcut(Shortcut::redo()))
            .separator()
            .item(MenuItemDef::new("cut", "Cut").shortcut(Shortcut::cut()))
            .item(MenuItemDef::new("copy", "Copy").shortcut(Shortcut::copy()))
            .item(MenuItemDef::new("paste", "Paste").shortcut(Shortcut::paste()))
            .separator()
            .item(MenuItemDef::new("select_all", "Select All").shortcut(Shortcut::select_all()))
    }

    /// Create a standard "View" menu.
    ///
    /// Includes: Zoom In, Zoom Out, Reset Zoom, Fullscreen
    pub fn view_menu() -> SubmenuDef {
        use crate::api::shortcuts::{Key, Modifier};

        SubmenuDef::new("View")
            .item(
                MenuItemDef::new("zoom_in", "Zoom In")
                    .shortcut(Shortcut::new(Modifier::Primary, Key::Equal)),
            )
            .item(
                MenuItemDef::new("zoom_out", "Zoom Out")
                    .shortcut(Shortcut::new(Modifier::Primary, Key::Minus)),
            )
            .item(
                MenuItemDef::new("zoom_reset", "Reset Zoom")
                    .shortcut(Shortcut::new(Modifier::Primary, Key::Num0)),
            )
            .separator()
            .item(
                MenuItemDef::new("fullscreen", "Toggle Fullscreen")
                    .shortcut(Shortcut::fullscreen()),
            )
    }

    /// Create a standard "Help" menu.
    ///
    /// Includes: About <app_name>
    pub fn help_menu(app_name: &str) -> SubmenuDef {
        SubmenuDef::new("Help").item(MenuItemDef::new("about", format!("About {}", app_name)))
    }
}

impl std::fmt::Debug for AppMenuBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppMenuBar").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::shortcuts::{Key, Modifier, Shortcut};

    // MenuItemDef tests

    #[test]
    fn test_menu_item_def_new() {
        let item = MenuItemDef::new("test_id", "Test Label");
        assert_eq!(item.id, "test_id");
        assert_eq!(item.label, "Test Label");
        assert!(item.enabled);
        assert!(item.shortcut.is_none());
    }

    #[test]
    fn test_menu_item_def_shortcut() {
        let item = MenuItemDef::new("save", "Save").shortcut(Shortcut::save());
        assert!(item.shortcut.is_some());
    }

    #[test]
    fn test_menu_item_def_disabled() {
        let item = MenuItemDef::new("undo", "Undo").disabled();
        assert!(!item.enabled);
    }

    #[test]
    fn test_menu_item_def_debug() {
        let item = MenuItemDef::new("id", "Label");
        let debug_str = format!("{:?}", item);
        assert!(debug_str.contains("MenuItemDef"));
    }

    // SubmenuDef tests

    #[test]
    fn test_submenu_def_new() {
        let submenu = SubmenuDef::new("File");
        assert_eq!(submenu.label, "File");
        assert!(submenu.items.is_empty());
    }

    #[test]
    fn test_submenu_def_item() {
        let submenu = SubmenuDef::new("File").item(MenuItemDef::new("new", "New"));
        assert_eq!(submenu.items.len(), 1);
        assert!(matches!(submenu.items[0], MenuEntry::Item(_)));
    }

    #[test]
    fn test_submenu_def_separator() {
        let submenu = SubmenuDef::new("File")
            .item(MenuItemDef::new("new", "New"))
            .separator()
            .item(MenuItemDef::new("quit", "Quit"));
        assert_eq!(submenu.items.len(), 3);
        assert!(matches!(submenu.items[1], MenuEntry::Separator));
    }

    #[test]
    fn test_submenu_def_nested() {
        let nested = SubmenuDef::new("Recent Files").item(MenuItemDef::new("file1", "file1.txt"));

        let submenu = SubmenuDef::new("File")
            .item(MenuItemDef::new("open", "Open"))
            .submenu(nested);

        assert_eq!(submenu.items.len(), 2);
        assert!(matches!(submenu.items[1], MenuEntry::Submenu(_)));
    }

    #[test]
    fn test_submenu_def_debug() {
        let submenu = SubmenuDef::new("Edit");
        let debug_str = format!("{:?}", submenu);
        assert!(debug_str.contains("SubmenuDef"));
        assert!(debug_str.contains("Edit"));
    }

    // MenuEntry tests

    #[test]
    fn test_menu_entry_debug() {
        let entry = MenuEntry::Separator;
        let debug_str = format!("{:?}", entry);
        assert!(debug_str.contains("Separator"));
    }

    // Standard menu tests

    #[test]
    fn test_file_menu_preset() {
        let menu = AppMenuBar::file_menu();
        assert_eq!(menu.label, "File");
        assert!(!menu.items.is_empty());

        // Should have quit item
        let has_quit = menu.items.iter().any(|item| {
            if let MenuEntry::Item(def) = item {
                def.id == "quit"
            } else {
                false
            }
        });
        assert!(has_quit);
    }

    #[test]
    fn test_edit_menu_preset() {
        let menu = AppMenuBar::edit_menu();
        assert_eq!(menu.label, "Edit");

        // Should have undo and redo
        let ids: Vec<_> = menu
            .items
            .iter()
            .filter_map(|item| {
                if let MenuEntry::Item(def) = item {
                    Some(def.id.as_str())
                } else {
                    None
                }
            })
            .collect();

        assert!(ids.contains(&"undo"));
        assert!(ids.contains(&"redo"));
        assert!(ids.contains(&"copy"));
        assert!(ids.contains(&"paste"));
    }

    #[test]
    fn test_view_menu_preset() {
        let menu = AppMenuBar::view_menu();
        assert_eq!(menu.label, "View");

        let ids: Vec<_> = menu
            .items
            .iter()
            .filter_map(|item| {
                if let MenuEntry::Item(def) = item {
                    Some(def.id.as_str())
                } else {
                    None
                }
            })
            .collect();

        assert!(ids.contains(&"zoom_in"));
        assert!(ids.contains(&"fullscreen"));
    }

    #[test]
    fn test_help_menu_preset() {
        let menu = AppMenuBar::help_menu("Test App");
        assert_eq!(menu.label, "Help");

        if let MenuEntry::Item(about) = &menu.items[0] {
            assert!(about.label.contains("Test App"));
        } else {
            panic!("Expected about item");
        }
    }

    // MenuError tests

    #[test]
    fn test_menu_error_creation() {
        let err = MenuError::Creation("test".to_string());
        assert!(err.to_string().contains("Failed to create menu"));
    }

    #[test]
    fn test_menu_error_item() {
        let err = MenuError::Item("test".to_string());
        assert!(err.to_string().contains("Failed to add item"));
    }

    // Shortcut conversion test

    #[test]
    fn test_shortcut_to_accelerator() {
        let shortcut = Shortcut::new(Modifier::Primary, Key::S);
        let accel = AppMenuBar::shortcut_to_accelerator(&shortcut);
        assert!(accel.is_some());
    }

    #[test]
    fn test_shortcut_to_accelerator_with_shift() {
        let shortcut = Shortcut::with_modifiers([Modifier::Primary, Modifier::Shift], Key::Z);
        let accel = AppMenuBar::shortcut_to_accelerator(&shortcut);
        assert!(accel.is_some());
    }
}
