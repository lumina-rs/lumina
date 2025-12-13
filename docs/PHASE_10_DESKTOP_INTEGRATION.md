# Phase 10: Desktop Integration

**Goal:** Implement OS-level desktop features that make Lumina viable for standalone desktop applications (keyboard shortcuts, file dialogs, system tray, native menus, drag & drop).

**Motivation:** The [Slint "Making Desktop Ready" article](https://slint.dev/blog/making-slint-desktop-ready) identified these as "table stakes" features for desktop applications. Without them, User Story 2 (Indie Desktop Tool) cannot reach full viability.

**New Dependencies:** `rfd` (native file dialogs), `tray-icon` (system tray), `muda` (native menus), `arboard` (clipboard)

---

## 10.1: Keyboard Shortcut System

A platform-aware keyboard shortcut system that automatically maps Ctrl→Cmd on macOS.

**New File: `src/input/shortcuts.rs`**

```rust
//! Platform-aware keyboard shortcut system

use std::collections::HashMap;

/// A keyboard modifier (Ctrl/Cmd, Shift, Alt)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modifier {
    /// Ctrl on Windows/Linux, Cmd on macOS
    Primary,
    /// Shift
    Shift,
    /// Alt/Option
    Alt,
    /// Ctrl (always Ctrl, even on macOS)
    Ctrl,
    /// Cmd (macOS only, no-op on other platforms)
    Cmd,
}

/// A physical key
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    A, B, C, D, E, F, G, H, I, J, K, L, M,
    N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    Escape, Tab, Space, Enter, Backspace, Delete,
    Up, Down, Left, Right,
    Home, End, PageUp, PageDown,
    Plus, Minus, Comma, Period, Slash, Backslash,
}

/// A keyboard shortcut with modifiers
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub modifiers: Vec<Modifier>,
    pub key: Key,
}

impl Shortcut {
    /// Create a new shortcut with a single modifier
    pub fn new(modifier: Modifier, key: Key) -> Self {
        Self {
            modifiers: vec![modifier],
            key,
        }
    }

    /// Create a shortcut with multiple modifiers
    pub fn with_modifiers(modifiers: impl IntoIterator<Item = Modifier>, key: Key) -> Self {
        Self {
            modifiers: modifiers.into_iter().collect(),
            key,
        }
    }

    /// Common shortcuts
    pub fn save() -> Self { Self::new(Modifier::Primary, Key::S) }
    pub fn open() -> Self { Self::new(Modifier::Primary, Key::O) }
    pub fn new_file() -> Self { Self::new(Modifier::Primary, Key::N) }
    pub fn close() -> Self { Self::new(Modifier::Primary, Key::W) }
    pub fn quit() -> Self { Self::new(Modifier::Primary, Key::Q) }
    pub fn copy() -> Self { Self::new(Modifier::Primary, Key::C) }
    pub fn cut() -> Self { Self::new(Modifier::Primary, Key::X) }
    pub fn paste() -> Self { Self::new(Modifier::Primary, Key::V) }
    pub fn undo() -> Self { Self::new(Modifier::Primary, Key::Z) }
    pub fn redo() -> Self {
        Self::with_modifiers([Modifier::Primary, Modifier::Shift], Key::Z)
    }
    pub fn select_all() -> Self { Self::new(Modifier::Primary, Key::A) }
    pub fn find() -> Self { Self::new(Modifier::Primary, Key::F) }

    /// Check if this shortcut matches a key event
    pub fn matches(&self, key: Key, ctrl: bool, shift: bool, alt: bool, cmd: bool) -> bool {
        if self.key != key {
            return false;
        }

        for modifier in &self.modifiers {
            let satisfied = match modifier {
                Modifier::Primary => {
                    if cfg!(target_os = "macos") { cmd } else { ctrl }
                }
                Modifier::Shift => shift,
                Modifier::Alt => alt,
                Modifier::Ctrl => ctrl,
                Modifier::Cmd => cmd,
            };
            if !satisfied {
                return false;
            }
        }

        // Ensure no extra modifiers are pressed
        let expected_ctrl = self.modifiers.contains(&Modifier::Ctrl) ||
            (!cfg!(target_os = "macos") && self.modifiers.contains(&Modifier::Primary));
        let expected_shift = self.modifiers.contains(&Modifier::Shift);
        let expected_alt = self.modifiers.contains(&Modifier::Alt);
        let expected_cmd = self.modifiers.contains(&Modifier::Cmd) ||
            (cfg!(target_os = "macos") && self.modifiers.contains(&Modifier::Primary));

        ctrl == expected_ctrl && shift == expected_shift &&
            alt == expected_alt && cmd == expected_cmd
    }

    /// Get the display string for this shortcut (platform-aware)
    pub fn display(&self) -> String {
        let mut parts = Vec::new();

        for modifier in &self.modifiers {
            let s = match modifier {
                Modifier::Primary => {
                    if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" }
                }
                Modifier::Shift => {
                    if cfg!(target_os = "macos") { "⇧" } else { "Shift" }
                }
                Modifier::Alt => {
                    if cfg!(target_os = "macos") { "⌥" } else { "Alt" }
                }
                Modifier::Ctrl => {
                    if cfg!(target_os = "macos") { "⌃" } else { "Ctrl" }
                }
                Modifier::Cmd => "⌘",
            };
            parts.push(s);
        }

        let key_str = format!("{:?}", self.key);
        parts.push(&key_str);

        if cfg!(target_os = "macos") {
            parts.join("")
        } else {
            parts.join("+")
        }
    }
}

/// Shortcut registry that maps shortcuts to action IDs
pub struct ShortcutRegistry<T: Clone> {
    shortcuts: HashMap<Shortcut, T>,
}

impl<T: Clone> ShortcutRegistry<T> {
    pub fn new() -> Self {
        Self {
            shortcuts: HashMap::new(),
        }
    }

    /// Register a shortcut for an action
    pub fn register(&mut self, shortcut: Shortcut, action: T) {
        self.shortcuts.insert(shortcut, action);
    }

    /// Remove a shortcut
    pub fn unregister(&mut self, shortcut: &Shortcut) {
        self.shortcuts.remove(shortcut);
    }

    /// Check if a key event matches any registered shortcut
    pub fn check(&self, key: Key, ctrl: bool, shift: bool, alt: bool, cmd: bool) -> Option<T> {
        for (shortcut, action) in &self.shortcuts {
            if shortcut.matches(key, ctrl, shift, alt, cmd) {
                return Some(action.clone());
            }
        }
        None
    }
}

impl<T: Clone> Default for ShortcutRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}
```

---

## 10.2: Native File Dialogs

Integration with native file open/save dialogs via the `rfd` crate.

**New File: `src/platform/dialogs.rs`**

```rust
//! Native file dialog integration

use std::path::PathBuf;

/// File dialog filter for specific file types
#[derive(Debug, Clone)]
pub struct FileFilter {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
}

impl FileFilter {
    pub const fn new(name: &'static str, extensions: &'static [&'static str]) -> Self {
        Self { name, extensions }
    }

    // Common filters
    pub const IMAGE: Self = Self::new("Images", &["png", "jpg", "jpeg", "gif", "bmp", "webp"]);
    pub const AUDIO: Self = Self::new("Audio", &["mp3", "wav", "ogg", "flac", "aac"]);
    pub const VIDEO: Self = Self::new("Video", &["mp4", "mkv", "avi", "mov", "webm"]);
    pub const TEXT: Self = Self::new("Text", &["txt", "md", "json", "toml", "yaml"]);
    pub const ALL: Self = Self::new("All Files", &["*"]);
}

/// Configuration for a file dialog
#[derive(Debug, Clone, Default)]
pub struct FileDialogConfig {
    pub title: Option<String>,
    pub directory: Option<PathBuf>,
    pub default_name: Option<String>,
    pub filters: Vec<FileFilter>,
}

impl FileDialogConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.directory = Some(path.into());
        self
    }

    pub fn default_name(mut self, name: impl Into<String>) -> Self {
        self.default_name = Some(name.into());
        self
    }

    pub fn filter(mut self, filter: FileFilter) -> Self {
        self.filters.push(filter);
        self
    }

    pub fn filters(mut self, filters: impl IntoIterator<Item = FileFilter>) -> Self {
        self.filters.extend(filters);
        self
    }
}

/// Native file dialog operations
pub struct FileDialog;

impl FileDialog {
    /// Open a single file
    pub fn open_file(config: FileDialogConfig) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }

        dialog.pick_file()
    }

    /// Open multiple files
    pub fn open_files(config: FileDialogConfig) -> Vec<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }

        dialog.pick_files().unwrap_or_default()
    }

    /// Open a directory
    pub fn open_directory(config: FileDialogConfig) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }

        dialog.pick_folder()
    }

    /// Save file dialog
    pub fn save_file(config: FileDialogConfig) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();

        if let Some(title) = &config.title {
            dialog = dialog.set_title(title);
        }
        if let Some(dir) = &config.directory {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = &config.default_name {
            dialog = dialog.set_file_name(name);
        }
        for filter in &config.filters {
            dialog = dialog.add_filter(filter.name, filter.extensions);
        }

        dialog.save_file()
    }

    /// Show a message box
    pub fn message(title: &str, message: &str) {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Info)
            .show();
    }

    /// Show an error dialog
    pub fn error(title: &str, message: &str) {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }

    /// Show a confirmation dialog (returns true if user clicked OK/Yes)
    pub fn confirm(title: &str, message: &str) -> bool {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(message)
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::OkCancel)
            .show()
    }
}
```

---

## 10.3: System Tray Support

Cross-platform system tray icon with context menu.

**New File: `src/platform/tray.rs`**

```rust
//! System tray icon support

use tray_icon::{
    TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuItem, PredefinedMenuItem, MenuEvent},
    Icon,
};
use std::sync::mpsc::{channel, Receiver};

/// Error type for tray operations
#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    #[error("Failed to create tray icon: {0}")]
    Creation(String),
    #[error("Failed to load icon: {0}")]
    Icon(String),
    #[error("Menu error: {0}")]
    Menu(String),
}

/// A menu item for the system tray
#[derive(Debug, Clone)]
pub struct TrayMenuItem {
    pub id: String,
    pub label: String,
    pub enabled: bool,
}

impl TrayMenuItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            enabled: true,
        }
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// System tray configuration
pub struct TrayConfig {
    pub tooltip: String,
    pub icon_rgba: Vec<u8>,
    pub icon_width: u32,
    pub icon_height: u32,
    pub menu_items: Vec<TrayMenuEntry>,
}

/// Entry in the tray menu
pub enum TrayMenuEntry {
    Item(TrayMenuItem),
    Separator,
}

/// System tray manager
pub struct SystemTray {
    _tray: TrayIcon,
    event_receiver: Receiver<String>,
}

impl SystemTray {
    /// Create a new system tray icon
    pub fn new(config: TrayConfig) -> Result<Self, TrayError> {
        let icon = Icon::from_rgba(
            config.icon_rgba,
            config.icon_width,
            config.icon_height,
        ).map_err(|e| TrayError::Icon(e.to_string()))?;

        // Build menu
        let menu = Menu::new();
        let mut item_ids = Vec::new();

        for entry in &config.menu_items {
            match entry {
                TrayMenuEntry::Item(item) => {
                    let menu_item = MenuItem::new(&item.label, item.enabled, None);
                    item_ids.push((menu_item.id().clone(), item.id.clone()));
                    menu.append(&menu_item)
                        .map_err(|e| TrayError::Menu(e.to_string()))?;
                }
                TrayMenuEntry::Separator => {
                    menu.append(&PredefinedMenuItem::separator())
                        .map_err(|e| TrayError::Menu(e.to_string()))?;
                }
            }
        }

        let tray = TrayIconBuilder::new()
            .with_tooltip(&config.tooltip)
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .build()
            .map_err(|e| TrayError::Creation(e.to_string()))?;

        // Set up event forwarding
        let (tx, rx) = channel();
        let item_ids_clone = item_ids.clone();

        std::thread::spawn(move || {
            loop {
                if let Ok(event) = MenuEvent::receiver().recv() {
                    // Find matching item ID
                    for (menu_id, custom_id) in &item_ids_clone {
                        if *menu_id == event.id {
                            let _ = tx.send(custom_id.clone());
                            break;
                        }
                    }
                }
            }
        });

        Ok(Self {
            _tray: tray,
            event_receiver: rx,
        })
    }

    /// Poll for menu events (non-blocking)
    pub fn poll(&self) -> Option<String> {
        self.event_receiver.try_recv().ok()
    }

    /// Wait for next menu event (blocking)
    pub fn wait(&self) -> Option<String> {
        self.event_receiver.recv().ok()
    }
}
```

---

## 10.4: Native Menu Bar

Application menu bar with accelerators.

**New File: `src/platform/menu.rs`**

```rust
//! Native application menu bar

use muda::{
    Menu, MenuBar, MenuItem, PredefinedMenuItem, Submenu,
    accelerator::Accelerator,
    MenuEvent,
};
use crate::input::shortcuts::Shortcut;

/// Error type for menu operations
#[derive(Debug, thiserror::Error)]
pub enum MenuError {
    #[error("Failed to create menu: {0}")]
    Creation(String),
    #[error("Failed to add item: {0}")]
    Item(String),
}

/// A menu item definition
#[derive(Debug, Clone)]
pub struct MenuItemDef {
    pub id: String,
    pub label: String,
    pub shortcut: Option<Shortcut>,
    pub enabled: bool,
}

impl MenuItemDef {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            enabled: true,
        }
    }

    pub fn shortcut(mut self, shortcut: Shortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// A submenu definition
#[derive(Debug, Clone)]
pub struct SubmenuDef {
    pub label: String,
    pub items: Vec<MenuEntry>,
}

impl SubmenuDef {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            items: Vec::new(),
        }
    }

    pub fn item(mut self, item: MenuItemDef) -> Self {
        self.items.push(MenuEntry::Item(item));
        self
    }

    pub fn separator(mut self) -> Self {
        self.items.push(MenuEntry::Separator);
        self
    }

    pub fn submenu(mut self, submenu: SubmenuDef) -> Self {
        self.items.push(MenuEntry::Submenu(submenu));
        self
    }
}

/// Entry in a menu
#[derive(Debug, Clone)]
pub enum MenuEntry {
    Item(MenuItemDef),
    Separator,
    Submenu(SubmenuDef),
}

/// Application menu bar
pub struct AppMenuBar {
    _menu_bar: MenuBar,
}

impl AppMenuBar {
    /// Create a new menu bar with the given submenus
    pub fn new(submenus: Vec<SubmenuDef>) -> Result<Self, MenuError> {
        let menu_bar = MenuBar::new();

        for submenu_def in submenus {
            let submenu = Submenu::new(&submenu_def.label, true);
            Self::populate_menu(&submenu, &submenu_def.items)?;
            menu_bar.append(&submenu)
                .map_err(|e| MenuError::Creation(e.to_string()))?;
        }

        Ok(Self { _menu_bar: menu_bar })
    }

    fn populate_menu(parent: &Submenu, items: &[MenuEntry]) -> Result<(), MenuError> {
        for entry in items {
            match entry {
                MenuEntry::Item(item_def) => {
                    let accelerator = item_def.shortcut.as_ref().map(|s| {
                        // Convert Lumina Shortcut to muda Accelerator
                        // This is a simplified conversion
                        s.display()
                    });

                    let item = MenuItem::new(&item_def.label, item_def.enabled, None);
                    parent.append(&item)
                        .map_err(|e| MenuError::Item(e.to_string()))?;
                }
                MenuEntry::Separator => {
                    parent.append(&PredefinedMenuItem::separator())
                        .map_err(|e| MenuError::Item(e.to_string()))?;
                }
                MenuEntry::Submenu(sub_def) => {
                    let submenu = Submenu::new(&sub_def.label, true);
                    Self::populate_menu(&submenu, &sub_def.items)?;
                    parent.append(&submenu)
                        .map_err(|e| MenuError::Item(e.to_string()))?;
                }
            }
        }
        Ok(())
    }

    /// Attach to a winit window (platform-specific)
    #[cfg(target_os = "windows")]
    pub fn attach_to_window(&self, window: &winit::window::Window) {
        use winit::raw_window_handle::HasWindowHandle;
        if let Ok(handle) = window.window_handle() {
            // self._menu_bar.init_for_hwnd(handle);
        }
    }

    #[cfg(target_os = "macos")]
    pub fn attach_to_window(&self, _window: &winit::window::Window) {
        // On macOS, menus are application-global
        // self._menu_bar.init_for_nsapp();
    }

    #[cfg(target_os = "linux")]
    pub fn attach_to_window(&self, _window: &winit::window::Window) {
        // Linux menu handling depends on desktop environment
    }

    /// Create a standard "File" menu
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

    /// Create a standard "Edit" menu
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

    /// Create a standard "Help" menu
    pub fn help_menu(app_name: &str) -> SubmenuDef {
        SubmenuDef::new("Help")
            .item(MenuItemDef::new("about", &format!("About {}", app_name)))
    }
}
```

---

## 10.5: Clipboard Support

Cross-platform clipboard read/write.

**New File: `src/platform/clipboard.rs`**

```rust
//! Clipboard operations

use arboard::Clipboard as ArboardClipboard;

/// Error type for clipboard operations
#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("Clipboard access failed: {0}")]
    Access(String),
    #[error("Clipboard is empty or contains unsupported data")]
    Empty,
    #[error("Image format error: {0}")]
    Image(String),
}

/// Clipboard manager
pub struct Clipboard {
    inner: ArboardClipboard,
}

impl Clipboard {
    /// Create a new clipboard instance
    pub fn new() -> Result<Self, ClipboardError> {
        let inner = ArboardClipboard::new()
            .map_err(|e| ClipboardError::Access(e.to_string()))?;
        Ok(Self { inner })
    }

    /// Get text from clipboard
    pub fn get_text(&mut self) -> Result<String, ClipboardError> {
        self.inner.get_text()
            .map_err(|_| ClipboardError::Empty)
    }

    /// Set text to clipboard
    pub fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.inner.set_text(text)
            .map_err(|e| ClipboardError::Access(e.to_string()))
    }

    /// Get image from clipboard (RGBA bytes)
    pub fn get_image(&mut self) -> Result<ClipboardImage, ClipboardError> {
        let image = self.inner.get_image()
            .map_err(|_| ClipboardError::Empty)?;

        Ok(ClipboardImage {
            width: image.width as u32,
            height: image.height as u32,
            rgba: image.bytes.into_owned(),
        })
    }

    /// Set image to clipboard
    pub fn set_image(&mut self, image: &ClipboardImage) -> Result<(), ClipboardError> {
        let img_data = arboard::ImageData {
            width: image.width as usize,
            height: image.height as usize,
            bytes: std::borrow::Cow::Borrowed(&image.rgba),
        };

        self.inner.set_image(img_data)
            .map_err(|e| ClipboardError::Image(e.to_string()))
    }

    /// Clear clipboard
    pub fn clear(&mut self) -> Result<(), ClipboardError> {
        self.inner.clear()
            .map_err(|e| ClipboardError::Access(e.to_string()))
    }
}

/// Image data from clipboard
#[derive(Debug, Clone)]
pub struct ClipboardImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
```

---

## 10.6: Drag & Drop Support

File drag & drop handling via winit integration.

**New File: `src/input/drag_drop.rs`**

```rust
//! Drag and drop support

use std::path::PathBuf;

/// State of a drag operation
#[derive(Debug, Clone)]
pub enum DragState {
    /// No drag in progress
    None,
    /// Drag is hovering over the window
    Hovering {
        position: (f32, f32),
        paths: Vec<PathBuf>,
    },
    /// Files were dropped
    Dropped {
        position: (f32, f32),
        paths: Vec<PathBuf>,
    },
}

/// Drag and drop handler
pub struct DragDropHandler {
    state: DragState,
    accept_filter: Option<Box<dyn Fn(&PathBuf) -> bool + Send + Sync>>,
}

impl DragDropHandler {
    pub fn new() -> Self {
        Self {
            state: DragState::None,
            accept_filter: None,
        }
    }

    /// Set a filter for accepted file types
    pub fn filter<F>(mut self, predicate: F) -> Self
    where
        F: Fn(&PathBuf) -> bool + Send + Sync + 'static,
    {
        self.accept_filter = Some(Box::new(predicate));
        self
    }

    /// Filter to only accept certain extensions
    pub fn accept_extensions(self, extensions: &[&'static str]) -> Self {
        let extensions: Vec<String> = extensions.iter().map(|s| s.to_lowercase()).collect();
        self.filter(move |path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| extensions.contains(&ext.to_lowercase()))
                .unwrap_or(false)
        })
    }

    /// Called when files enter the window
    pub fn on_hover(&mut self, x: f32, y: f32, paths: Vec<PathBuf>) {
        let filtered = self.filter_paths(paths);
        if !filtered.is_empty() {
            self.state = DragState::Hovering {
                position: (x, y),
                paths: filtered,
            };
        }
    }

    /// Called when drag leaves the window
    pub fn on_leave(&mut self) {
        self.state = DragState::None;
    }

    /// Called when files are dropped
    pub fn on_drop(&mut self, x: f32, y: f32, paths: Vec<PathBuf>) {
        let filtered = self.filter_paths(paths);
        if !filtered.is_empty() {
            self.state = DragState::Dropped {
                position: (x, y),
                paths: filtered,
            };
        }
    }

    /// Get current drag state
    pub fn state(&self) -> &DragState {
        &self.state
    }

    /// Take dropped files (clears the dropped state)
    pub fn take_dropped(&mut self) -> Option<(f32, f32, Vec<PathBuf>)> {
        if let DragState::Dropped { position, paths } = &self.state {
            let result = Some((*position, paths.clone()));
            self.state = DragState::None;
            result.map(|(pos, paths)| (pos.0, pos.1, paths))
        } else {
            None
        }
    }

    /// Check if currently hovering with valid files
    pub fn is_hovering(&self) -> bool {
        matches!(self.state, DragState::Hovering { .. })
    }

    fn filter_paths(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        match &self.accept_filter {
            Some(filter) => paths.into_iter().filter(|p| filter(p)).collect(),
            None => paths,
        }
    }
}

impl Default for DragDropHandler {
    fn default() -> Self {
        Self::new()
    }
}
```

---

## 10.7: Tooltip Support

Tooltip management with positioning and timing.

**New File: `src/ui/tooltip.rs`**

```rust
//! Tooltip system

use std::time::{Duration, Instant};

/// Tooltip configuration
#[derive(Debug, Clone)]
pub struct TooltipConfig {
    /// Delay before showing tooltip
    pub show_delay: Duration,
    /// Duration to show tooltip (None = until mouse moves)
    pub show_duration: Option<Duration>,
    /// Offset from cursor
    pub offset: (f32, f32),
}

impl Default for TooltipConfig {
    fn default() -> Self {
        Self {
            show_delay: Duration::from_millis(500),
            show_duration: None,
            offset: (12.0, 12.0),
        }
    }
}

/// Current tooltip state
#[derive(Debug, Clone)]
pub enum TooltipState {
    /// No tooltip active
    Hidden,
    /// Waiting to show tooltip
    Pending {
        text: String,
        position: (f32, f32),
        started: Instant,
    },
    /// Tooltip is visible
    Visible {
        text: String,
        position: (f32, f32),
        shown_at: Instant,
    },
}

/// Tooltip manager
pub struct TooltipManager {
    config: TooltipConfig,
    state: TooltipState,
    last_position: (f32, f32),
}

impl TooltipManager {
    pub fn new(config: TooltipConfig) -> Self {
        Self {
            config,
            state: TooltipState::Hidden,
            last_position: (0.0, 0.0),
        }
    }

    /// Request to show a tooltip at a position
    pub fn show(&mut self, text: impl Into<String>, x: f32, y: f32) {
        let text = text.into();
        let position = (x + self.config.offset.0, y + self.config.offset.1);

        match &self.state {
            TooltipState::Hidden => {
                self.state = TooltipState::Pending {
                    text,
                    position,
                    started: Instant::now(),
                };
            }
            TooltipState::Pending { text: current, .. } if *current == text => {
                // Same tooltip, just update position
            }
            TooltipState::Visible { text: current, .. } if *current == text => {
                // Already visible with same text
            }
            _ => {
                // Different tooltip requested
                self.state = TooltipState::Pending {
                    text,
                    position,
                    started: Instant::now(),
                };
            }
        }
    }

    /// Hide the tooltip
    pub fn hide(&mut self) {
        self.state = TooltipState::Hidden;
    }

    /// Update cursor position (hides tooltip if moved too far)
    pub fn update_cursor(&mut self, x: f32, y: f32) {
        let dx = x - self.last_position.0;
        let dy = y - self.last_position.1;
        let distance = (dx * dx + dy * dy).sqrt();

        self.last_position = (x, y);

        // Hide if cursor moved significantly
        if distance > 20.0 {
            if let TooltipState::Visible { .. } = &self.state {
                self.state = TooltipState::Hidden;
            }
        }
    }

    /// Update tooltip state (call each frame)
    pub fn update(&mut self) {
        match &self.state {
            TooltipState::Pending { text, position, started } => {
                if started.elapsed() >= self.config.show_delay {
                    self.state = TooltipState::Visible {
                        text: text.clone(),
                        position: *position,
                        shown_at: Instant::now(),
                    };
                }
            }
            TooltipState::Visible { shown_at, .. } => {
                if let Some(duration) = self.config.show_duration {
                    if shown_at.elapsed() >= duration {
                        self.state = TooltipState::Hidden;
                    }
                }
            }
            TooltipState::Hidden => {}
        }
    }

    /// Get the tooltip to render (if any)
    pub fn get_visible(&self) -> Option<(&str, f32, f32)> {
        if let TooltipState::Visible { text, position, .. } = &self.state {
            Some((text.as_str(), position.0, position.1))
        } else {
            None
        }
    }
}

impl Default for TooltipManager {
    fn default() -> Self {
        Self::new(TooltipConfig::default())
    }
}
```

---

## Feature Flag Integration

**Cargo.toml:**
```toml
[features]
desktop = ["winit", "rfd", "tray-icon", "muda", "arboard"]

[dependencies]
rfd = { version = "0.15", optional = true }
tray-icon = { version = "0.19", optional = true }
muda = { version = "0.15", optional = true }
arboard = { version = "3.4", optional = true }
```

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 30 new tests.**

### 10.1 Tests: Keyboard Shortcuts

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_save_uses_primary_modifier() {
        let shortcut = Shortcut::save();
        assert!(shortcut.modifiers.contains(&Modifier::Primary));
        assert_eq!(shortcut.key, Key::S);
    }

    #[test]
    fn shortcut_matches_ctrl_s_on_non_mac() {
        let shortcut = Shortcut::save();
        #[cfg(not(target_os = "macos"))]
        assert!(shortcut.matches(Key::S, true, false, false, false));
    }

    #[test]
    fn shortcut_matches_cmd_s_on_mac() {
        let shortcut = Shortcut::save();
        #[cfg(target_os = "macos")]
        assert!(shortcut.matches(Key::S, false, false, false, true));
    }

    #[test]
    fn shortcut_rejects_extra_modifiers() {
        let shortcut = Shortcut::save();
        // Ctrl+Shift+S should not match Ctrl+S
        assert!(!shortcut.matches(Key::S, true, true, false, false));
    }

    #[test]
    fn shortcut_redo_requires_shift() {
        let shortcut = Shortcut::redo();
        assert!(shortcut.modifiers.contains(&Modifier::Shift));
    }

    #[test]
    fn shortcut_display_platform_aware() {
        let shortcut = Shortcut::save();
        let display = shortcut.display();
        #[cfg(target_os = "macos")]
        assert!(display.contains("⌘"));
        #[cfg(not(target_os = "macos"))]
        assert!(display.contains("Ctrl"));
    }

    #[test]
    fn registry_register_and_check() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save_action");

        #[cfg(not(target_os = "macos"))]
        {
            let action = registry.check(Key::S, true, false, false, false);
            assert_eq!(action, Some("save_action"));
        }
    }

    #[test]
    fn registry_unregister_removes_shortcut() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save_action");
        registry.unregister(&Shortcut::save());

        let action = registry.check(Key::S, true, false, false, false);
        assert!(action.is_none());
    }
}
```

### 10.2-10.7 Tests

Similar test patterns for file dialogs, clipboard, drag/drop, and tooltips, testing:
- Configuration builders
- State transitions
- Edge cases (empty clipboard, cancelled dialogs, etc.)
- Platform-specific behavior

---

## Verification Checklist

- [ ] Ctrl+S / Cmd+S triggers save action
- [ ] File→Open shows native file picker
- [ ] System tray icon visible with context menu
- [ ] Native menu bar renders correctly per platform
- [ ] Clipboard copy/paste works with text and images
- [ ] Drag & drop files into window works
- [ ] Tooltips appear after hover delay
- [ ] All features disabled when `desktop` feature is off

---

## Phase 7 Review (Required After Completion)

After completing Phase 10, apply the Phase 7 Review Process.

### Types to Review

| Type | File | Review Focus |
|------|------|--------------|
| `Shortcut` | `src/input/shortcuts.rs` | Builder pattern, `matches()` logic |
| `ShortcutRegistry` | `src/input/shortcuts.rs` | Generic over action type |
| `FileDialogConfig` | `src/platform/dialogs.rs` | Builder pattern |
| `FileFilter` | `src/platform/dialogs.rs` | Const constructors |
| `SystemTray` | `src/platform/tray.rs` | Error handling |
| `TrayError` | `src/platform/tray.rs` | thiserror, actionable messages |
| `AppMenuBar` | `src/platform/menu.rs` | Platform attachment |
| `Clipboard` | `src/platform/clipboard.rs` | Result types throughout |
| `DragDropHandler` | `src/input/drag_drop.rs` | State machine clarity |
| `TooltipManager` | `src/ui/tooltip.rs` | Timing configuration |

### Re-exports Required

Add to `src/lib.rs`:
```rust
#[cfg(feature = "desktop")]
pub mod platform {
    pub use crate::platform::{
        FileDialog, FileDialogConfig, FileFilter,
        SystemTray, TrayConfig, TrayMenuItem, TrayMenuEntry, TrayError,
        AppMenuBar, MenuItemDef, SubmenuDef, MenuEntry, MenuError,
        Clipboard, ClipboardImage, ClipboardError,
    };
}

pub mod input {
    pub use crate::input::{
        Shortcut, Modifier, Key, ShortcutRegistry,
        DragDropHandler, DragState,
    };
}

pub mod ui {
    pub use crate::ui::{
        TooltipManager, TooltipConfig, TooltipState,
    };
}
```
