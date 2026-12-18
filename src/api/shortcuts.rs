//! Platform-aware keyboard shortcut system.
//!
//! This module provides a keyboard shortcut abstraction that automatically handles
//! platform-specific conventions (Ctrl on Windows/Linux, Cmd on macOS).
//!
//! # Example
//!
//! ```rust
//! use lumina::{Shortcut, ShortcutRegistry, Modifier, Key};
//!
//! // Create a registry for your application
//! let mut registry = ShortcutRegistry::new();
//!
//! // Register common shortcuts
//! registry.register(Shortcut::save(), "save");
//! registry.register(Shortcut::open(), "open");
//! registry.register(Shortcut::new(Modifier::Primary, Key::Z), "undo");
//!
//! // Check if a key event matches any registered shortcut
//! // (typically called from your event loop)
//! let ctrl = true;
//! let shift = false;
//! let alt = false;
//! let cmd = false;
//!
//! if let Some(action) = registry.check(Key::S, ctrl, shift, alt, cmd) {
//!     println!("Matched action: {}", action);
//! }
//! ```

/// A keyboard modifier key.
///
/// The `Primary` modifier automatically maps to Ctrl on Windows/Linux
/// and Cmd on macOS, following platform conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Modifier {
    /// Ctrl on Windows/Linux, Cmd on macOS.
    /// Use this for standard shortcuts like Save, Open, Copy, etc.
    Primary,
    /// Shift key.
    Shift,
    /// Alt (Windows/Linux) or Option (macOS).
    Alt,
    /// Ctrl key (always Ctrl, even on macOS).
    /// Use when you specifically need the Ctrl key, not the platform primary modifier.
    Ctrl,
    /// Cmd key (macOS only, ignored on other platforms).
    Cmd,
}

impl Modifier {
    /// The platform-conventional label for this modifier: a symbol on macOS
    /// (`⌘`, `⇧`, `⌥`, `⌃`), a word elsewhere (`Ctrl`, `Shift`, `Alt`).
    pub fn display(self) -> &'static str {
        let mac = crate::platform::mac_keyboard_conventions();
        match self {
            Modifier::Primary => {
                if mac {
                    "⌘"
                } else {
                    "Ctrl"
                }
            }
            Modifier::Shift => {
                if mac {
                    "⇧"
                } else {
                    "Shift"
                }
            }
            Modifier::Alt => {
                if mac {
                    "⌥"
                } else {
                    "Alt"
                }
            }
            Modifier::Ctrl => {
                if mac {
                    "⌃"
                } else {
                    "Ctrl"
                }
            }
            Modifier::Cmd => "⌘",
        }
    }

    /// Where this modifier sits in a shortcut's label. Both conventions put
    /// Control first, then Alt (Option), then Shift: Apple's style guide, as
    /// macOS menus draw them, ends with Command, and Microsoft's guidelines
    /// order Ctrl, Alt, Shift. So only the primary modifier moves, to the
    /// place of the key it is on each platform.
    fn label_rank(self) -> u8 {
        match self {
            Modifier::Ctrl => 0,
            Modifier::Alt => 1,
            Modifier::Shift => 2,
            Modifier::Cmd => 3,
            Modifier::Primary => {
                if crate::platform::mac_keyboard_conventions() {
                    3
                } else {
                    0
                }
            }
        }
    }
}

/// A physical keyboard key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Key {
    // Letters
    /// The A key
    A,
    /// The B key
    B,
    /// The C key
    C,
    /// The D key
    D,
    /// The E key
    E,
    /// The F key
    F,
    /// The G key
    G,
    /// The H key
    H,
    /// The I key
    I,
    /// The J key
    J,
    /// The K key
    K,
    /// The L key
    L,
    /// The M key
    M,
    /// The N key
    N,
    /// The O key
    O,
    /// The P key
    P,
    /// The Q key
    Q,
    /// The R key
    R,
    /// The S key
    S,
    /// The T key
    T,
    /// The U key
    U,
    /// The V key
    V,
    /// The W key
    W,
    /// The X key
    X,
    /// The Y key
    Y,
    /// The Z key
    Z,

    // Numbers
    /// The 0 key
    Num0,
    /// The 1 key
    Num1,
    /// The 2 key
    Num2,
    /// The 3 key
    Num3,
    /// The 4 key
    Num4,
    /// The 5 key
    Num5,
    /// The 6 key
    Num6,
    /// The 7 key
    Num7,
    /// The 8 key
    Num8,
    /// The 9 key
    Num9,

    // Function keys
    /// F1 key
    F1,
    /// F2 key
    F2,
    /// F3 key
    F3,
    /// F4 key
    F4,
    /// F5 key
    F5,
    /// F6 key
    F6,
    /// F7 key
    F7,
    /// F8 key
    F8,
    /// F9 key
    F9,
    /// F10 key
    F10,
    /// F11 key
    F11,
    /// F12 key
    F12,

    // Special keys
    /// Escape key
    Escape,
    /// Tab key
    Tab,
    /// Space bar
    Space,
    /// Enter/Return key
    Enter,
    /// Backspace key
    Backspace,
    /// Delete key
    Delete,

    // Arrow keys
    /// Up arrow
    Up,
    /// Down arrow
    Down,
    /// Left arrow
    Left,
    /// Right arrow
    Right,

    // Navigation
    /// Home key
    Home,
    /// End key
    End,
    /// Page Up key
    PageUp,
    /// Page Down key
    PageDown,

    // Punctuation
    /// Plus key (+)
    Plus,
    /// Minus key (-)
    Minus,
    /// Comma key (,)
    Comma,
    /// Period key (.)
    Period,
    /// Forward slash (/)
    Slash,
    /// Backslash (\)
    Backslash,
    /// Semicolon (;)
    Semicolon,
    /// Quote (')
    Quote,
    /// Backtick (`)
    Backtick,
    /// Open bracket ([)
    BracketLeft,
    /// Close bracket (])
    BracketRight,
    /// Equals sign (=)
    Equal,
}

impl Key {
    /// Whether this key types a character when pressed without Ctrl or Cmd:
    /// a letter, a digit, Space or punctuation.
    ///
    /// A text editor that receives the key's `Down` owns it even though the
    /// character itself arrives as a separate `Char` event, so the `Down`
    /// must not reach the editor's ancestors as an unhandled key.
    pub const fn is_character(self) -> bool {
        !matches!(
            self,
            Key::F1
                | Key::F2
                | Key::F3
                | Key::F4
                | Key::F5
                | Key::F6
                | Key::F7
                | Key::F8
                | Key::F9
                | Key::F10
                | Key::F11
                | Key::F12
                | Key::Escape
                | Key::Tab
                | Key::Enter
                | Key::Backspace
                | Key::Delete
                | Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
        )
    }

    /// Converts a winit `KeyCode` to a lumina `Key`.
    ///
    /// Maps main keyboard keys, function keys, navigation keys, punctuation,
    /// and numpad keys (`Numpad0..=Numpad9`, `NumpadEnter`, `NumpadAdd`,
    /// `NumpadSubtract`). Returns `None` for unrecognized key codes (such as
    /// media keys) rather than substituting a fallback key.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::Key;
    /// use winit::keyboard::KeyCode;
    ///
    /// let key = Key::from_winit(KeyCode::KeyA);
    /// assert_eq!(key, Some(Key::A));
    /// ```
    pub fn from_winit(code: winit::keyboard::KeyCode) -> Option<Self> {
        use winit::keyboard::KeyCode;
        Some(match code {
            // Letters
            KeyCode::KeyA => Key::A,
            KeyCode::KeyB => Key::B,
            KeyCode::KeyC => Key::C,
            KeyCode::KeyD => Key::D,
            KeyCode::KeyE => Key::E,
            KeyCode::KeyF => Key::F,
            KeyCode::KeyG => Key::G,
            KeyCode::KeyH => Key::H,
            KeyCode::KeyI => Key::I,
            KeyCode::KeyJ => Key::J,
            KeyCode::KeyK => Key::K,
            KeyCode::KeyL => Key::L,
            KeyCode::KeyM => Key::M,
            KeyCode::KeyN => Key::N,
            KeyCode::KeyO => Key::O,
            KeyCode::KeyP => Key::P,
            KeyCode::KeyQ => Key::Q,
            KeyCode::KeyR => Key::R,
            KeyCode::KeyS => Key::S,
            KeyCode::KeyT => Key::T,
            KeyCode::KeyU => Key::U,
            KeyCode::KeyV => Key::V,
            KeyCode::KeyW => Key::W,
            KeyCode::KeyX => Key::X,
            KeyCode::KeyY => Key::Y,
            KeyCode::KeyZ => Key::Z,

            // Numbers (main keyboard + numpad)
            KeyCode::Digit0 | KeyCode::Numpad0 => Key::Num0,
            KeyCode::Digit1 | KeyCode::Numpad1 => Key::Num1,
            KeyCode::Digit2 | KeyCode::Numpad2 => Key::Num2,
            KeyCode::Digit3 | KeyCode::Numpad3 => Key::Num3,
            KeyCode::Digit4 | KeyCode::Numpad4 => Key::Num4,
            KeyCode::Digit5 | KeyCode::Numpad5 => Key::Num5,
            KeyCode::Digit6 | KeyCode::Numpad6 => Key::Num6,
            KeyCode::Digit7 | KeyCode::Numpad7 => Key::Num7,
            KeyCode::Digit8 | KeyCode::Numpad8 => Key::Num8,
            KeyCode::Digit9 | KeyCode::Numpad9 => Key::Num9,

            // Function keys
            KeyCode::F1 => Key::F1,
            KeyCode::F2 => Key::F2,
            KeyCode::F3 => Key::F3,
            KeyCode::F4 => Key::F4,
            KeyCode::F5 => Key::F5,
            KeyCode::F6 => Key::F6,
            KeyCode::F7 => Key::F7,
            KeyCode::F8 => Key::F8,
            KeyCode::F9 => Key::F9,
            KeyCode::F10 => Key::F10,
            KeyCode::F11 => Key::F11,
            KeyCode::F12 => Key::F12,

            // Special keys
            KeyCode::Escape => Key::Escape,
            KeyCode::Tab => Key::Tab,
            KeyCode::Space => Key::Space,
            KeyCode::Enter | KeyCode::NumpadEnter => Key::Enter,
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Delete => Key::Delete,

            // Arrow keys
            KeyCode::ArrowUp => Key::Up,
            KeyCode::ArrowDown => Key::Down,
            KeyCode::ArrowLeft => Key::Left,
            KeyCode::ArrowRight => Key::Right,

            // Navigation
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,

            // Punctuation
            KeyCode::Equal => Key::Equal,
            KeyCode::NumpadAdd => Key::Plus,
            KeyCode::Minus | KeyCode::NumpadSubtract => Key::Minus,
            KeyCode::Comma => Key::Comma,
            KeyCode::Period => Key::Period,
            KeyCode::Slash => Key::Slash,
            KeyCode::Backslash => Key::Backslash,
            KeyCode::Semicolon => Key::Semicolon,
            KeyCode::Quote => Key::Quote,
            KeyCode::Backquote => Key::Backtick,
            KeyCode::BracketLeft => Key::BracketLeft,
            KeyCode::BracketRight => Key::BracketRight,

            _ => return None,
        })
    }
}

/// A keyboard shortcut with optional modifiers.
///
/// Shortcuts can be created with a single modifier or multiple modifiers.
/// Common shortcuts are available as associated functions.
///
/// # Example
///
/// ```rust
/// use lumina::{Shortcut, Modifier, Key};
///
/// // Single modifier
/// let save = Shortcut::new(Modifier::Primary, Key::S);
///
/// // Multiple modifiers (Ctrl+Shift+Z for redo)
/// let redo = Shortcut::with_modifiers([Modifier::Primary, Modifier::Shift], Key::Z);
///
/// // Using preset shortcuts
/// let copy = Shortcut::copy();  // Ctrl+C / Cmd+C
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Shortcut {
    /// The modifier keys required for this shortcut.
    pub modifiers: Vec<Modifier>,
    /// The main key for this shortcut.
    pub key: Key,
}

impl Shortcut {
    /// Create a new shortcut with a single modifier.
    pub fn new(modifier: Modifier, key: Key) -> Self {
        Self {
            modifiers: vec![modifier],
            key,
        }
    }

    /// Create a shortcut with no modifiers (just a key).
    pub fn key_only(key: Key) -> Self {
        Self {
            modifiers: Vec::new(),
            key,
        }
    }

    /// Create a shortcut with multiple modifiers.
    pub fn with_modifiers(modifiers: impl IntoIterator<Item = Modifier>, key: Key) -> Self {
        Self {
            modifiers: modifiers.into_iter().collect(),
            key,
        }
    }

    // Common shortcuts

    /// Save (Ctrl+S / Cmd+S)
    pub fn save() -> Self {
        Self::new(Modifier::Primary, Key::S)
    }

    /// Open (Ctrl+O / Cmd+O)
    pub fn open() -> Self {
        Self::new(Modifier::Primary, Key::O)
    }

    /// New file (Ctrl+N / Cmd+N)
    pub fn new_file() -> Self {
        Self::new(Modifier::Primary, Key::N)
    }

    /// Close (Ctrl+W / Cmd+W)
    pub fn close() -> Self {
        Self::new(Modifier::Primary, Key::W)
    }

    /// Quit (Ctrl+Q / Cmd+Q)
    pub fn quit() -> Self {
        Self::new(Modifier::Primary, Key::Q)
    }

    /// Copy (Ctrl+C / Cmd+C)
    pub fn copy() -> Self {
        Self::new(Modifier::Primary, Key::C)
    }

    /// Cut (Ctrl+X / Cmd+X)
    pub fn cut() -> Self {
        Self::new(Modifier::Primary, Key::X)
    }

    /// Paste (Ctrl+V / Cmd+V)
    pub fn paste() -> Self {
        Self::new(Modifier::Primary, Key::V)
    }

    /// Undo (Ctrl+Z / Cmd+Z)
    pub fn undo() -> Self {
        Self::new(Modifier::Primary, Key::Z)
    }

    /// Redo (Ctrl+Shift+Z / Cmd+Shift+Z)
    pub fn redo() -> Self {
        Self::with_modifiers([Modifier::Primary, Modifier::Shift], Key::Z)
    }

    /// Select all (Ctrl+A / Cmd+A)
    pub fn select_all() -> Self {
        Self::new(Modifier::Primary, Key::A)
    }

    /// Find (Ctrl+F / Cmd+F)
    pub fn find() -> Self {
        Self::new(Modifier::Primary, Key::F)
    }

    /// Find and replace (Ctrl+H / Cmd+H)
    pub fn replace() -> Self {
        Self::new(Modifier::Primary, Key::H)
    }

    /// Refresh (F5)
    pub fn refresh() -> Self {
        Self::key_only(Key::F5)
    }

    /// Full screen (F11)
    pub fn fullscreen() -> Self {
        Self::key_only(Key::F11)
    }

    /// Check if this shortcut matches a key event.
    ///
    /// # Arguments
    ///
    /// * `key` - The key that was pressed
    /// * `ctrl` - Whether Ctrl is held
    /// * `shift` - Whether Shift is held
    /// * `alt` - Whether Alt/Option is held
    /// * `cmd` - Whether Cmd is held (macOS only)
    ///
    /// # Returns
    ///
    /// `true` if the shortcut matches exactly (including no extra modifiers).
    pub fn matches(&self, key: Key, ctrl: bool, shift: bool, alt: bool, cmd: bool) -> bool {
        if self.key != key {
            return false;
        }

        // Check all required modifiers are pressed
        for modifier in &self.modifiers {
            let satisfied = match modifier {
                Modifier::Primary => {
                    if crate::platform::mac_keyboard_conventions() {
                        cmd
                    } else {
                        ctrl
                    }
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

        // Calculate expected modifier states
        let expected_ctrl = self.modifiers.contains(&Modifier::Ctrl)
            || (!crate::platform::mac_keyboard_conventions()
                && self.modifiers.contains(&Modifier::Primary));
        let expected_shift = self.modifiers.contains(&Modifier::Shift);
        let expected_alt = self.modifiers.contains(&Modifier::Alt);
        let expected_cmd = self.modifiers.contains(&Modifier::Cmd)
            || (crate::platform::mac_keyboard_conventions()
                && self.modifiers.contains(&Modifier::Primary));

        // Ensure no extra modifiers are pressed
        ctrl == expected_ctrl
            && shift == expected_shift
            && alt == expected_alt
            && cmd == expected_cmd
    }

    /// Returns a copy with modifiers sorted in a canonical, platform-independent
    /// order and deduplicated, so equivalent combinations compare and hash identically
    /// regardless of declaration order.
    pub fn normalized(&self) -> Self {
        fn canonical_rank(m: Modifier) -> u8 {
            match m {
                Modifier::Primary => 0,
                Modifier::Ctrl => 1,
                Modifier::Alt => 2,
                Modifier::Shift => 3,
                Modifier::Cmd => 4,
            }
        }
        let mut modifiers = self.modifiers.clone();
        modifiers.sort_by_key(|m| canonical_rank(*m));
        modifiers.dedup();
        Self {
            modifiers,
            key: self.key,
        }
    }

    /// Get the display string for this shortcut.
    ///
    /// Returns a platform-appropriate string representation, its modifiers
    /// in the platform's order whatever order they were declared in:
    /// - macOS: symbols, Control, Option, Shift, Command (`⌃⌥⇧⌘Z`)
    /// - Other platforms: words joined by `+`, Ctrl, Alt, Shift (`Ctrl+Alt+Shift+Z`)
    pub fn display(&self) -> String {
        let mut modifiers = self.modifiers.clone();
        modifiers.sort_by_key(|modifier| modifier.label_rank());
        // The primary modifier is Ctrl or Command, so it can name a key
        // already declared; the label names each key once.
        modifiers.dedup_by_key(|modifier| modifier.display());
        let mut parts: Vec<String> = modifiers
            .iter()
            .map(|modifier| modifier.display().to_string())
            .collect();
        parts.push(self.key_display());

        if crate::platform::mac_keyboard_conventions() {
            parts.join("")
        } else {
            parts.join("+")
        }
    }

    /// Get a human-readable display for the key.
    fn key_display(&self) -> String {
        match self.key {
            // Letters are just uppercase
            Key::A => "A".to_string(),
            Key::B => "B".to_string(),
            Key::C => "C".to_string(),
            Key::D => "D".to_string(),
            Key::E => "E".to_string(),
            Key::F => "F".to_string(),
            Key::G => "G".to_string(),
            Key::H => "H".to_string(),
            Key::I => "I".to_string(),
            Key::J => "J".to_string(),
            Key::K => "K".to_string(),
            Key::L => "L".to_string(),
            Key::M => "M".to_string(),
            Key::N => "N".to_string(),
            Key::O => "O".to_string(),
            Key::P => "P".to_string(),
            Key::Q => "Q".to_string(),
            Key::R => "R".to_string(),
            Key::S => "S".to_string(),
            Key::T => "T".to_string(),
            Key::U => "U".to_string(),
            Key::V => "V".to_string(),
            Key::W => "W".to_string(),
            Key::X => "X".to_string(),
            Key::Y => "Y".to_string(),
            Key::Z => "Z".to_string(),

            // Numbers
            Key::Num0 => "0".to_string(),
            Key::Num1 => "1".to_string(),
            Key::Num2 => "2".to_string(),
            Key::Num3 => "3".to_string(),
            Key::Num4 => "4".to_string(),
            Key::Num5 => "5".to_string(),
            Key::Num6 => "6".to_string(),
            Key::Num7 => "7".to_string(),
            Key::Num8 => "8".to_string(),
            Key::Num9 => "9".to_string(),

            // Function keys
            Key::F1 => "F1".to_string(),
            Key::F2 => "F2".to_string(),
            Key::F3 => "F3".to_string(),
            Key::F4 => "F4".to_string(),
            Key::F5 => "F5".to_string(),
            Key::F6 => "F6".to_string(),
            Key::F7 => "F7".to_string(),
            Key::F8 => "F8".to_string(),
            Key::F9 => "F9".to_string(),
            Key::F10 => "F10".to_string(),
            Key::F11 => "F11".to_string(),
            Key::F12 => "F12".to_string(),

            // Special keys
            Key::Escape => "Esc".to_string(),
            Key::Tab => "Tab".to_string(),
            Key::Space => "Space".to_string(),
            Key::Enter => "Enter".to_string(),
            Key::Backspace => "Backspace".to_string(),
            Key::Delete => "Delete".to_string(),

            // Arrows
            Key::Up => "↑".to_string(),
            Key::Down => "↓".to_string(),
            Key::Left => "←".to_string(),
            Key::Right => "→".to_string(),

            // Navigation
            Key::Home => "Home".to_string(),
            Key::End => "End".to_string(),
            Key::PageUp => "PageUp".to_string(),
            Key::PageDown => "PageDown".to_string(),

            // Punctuation
            Key::Plus => "+".to_string(),
            Key::Minus => "-".to_string(),
            Key::Comma => ",".to_string(),
            Key::Period => ".".to_string(),
            Key::Slash => "/".to_string(),
            Key::Backslash => "\\".to_string(),
            Key::Semicolon => ";".to_string(),
            Key::Quote => "'".to_string(),
            Key::Backtick => "`".to_string(),
            Key::BracketLeft => "[".to_string(),
            Key::BracketRight => "]".to_string(),
            Key::Equal => "=".to_string(),
        }
    }
}

/// A registry that maps keyboard shortcuts to actions.
///
/// The registry is generic over the action type, allowing you to use
/// strings, enums, or any other clonable type as actions.
///
/// # Example
///
/// ```rust
/// use lumina::{ShortcutRegistry, Shortcut, Modifier, Key};
///
/// #[derive(Clone, PartialEq, Debug)]
/// enum Action {
///     Save,
///     Open,
///     Undo,
/// }
///
/// let mut registry = ShortcutRegistry::new();
/// registry.register(Shortcut::save(), Action::Save);
/// registry.register(Shortcut::open(), Action::Open);
/// registry.register(Shortcut::undo(), Action::Undo);
/// ```
pub struct ShortcutRegistry<T: Clone> {
    /// Entries in registration order. A `Vec` rather than a `HashMap`:
    /// `check()` has to scan linearly anyway (it matches on key + modifier
    /// state, not on a hashable lookup key), registries hold tens of entries
    /// at most, and UI that lists shortcuts (help overlays, menus) needs a
    /// deterministic order.
    shortcuts: Vec<(Shortcut, T)>,
}

impl<T: Clone> ShortcutRegistry<T> {
    /// Create a new empty registry.
    pub fn new() -> Self {
        Self {
            shortcuts: Vec::new(),
        }
    }

    /// Register a shortcut for an action.
    ///
    /// If the shortcut was already registered, the old action is replaced
    /// and the shortcut keeps its original position.
    pub fn register(&mut self, shortcut: Shortcut, action: T) {
        if let Some((_, existing)) = self.shortcuts.iter_mut().find(|(s, _)| *s == shortcut) {
            *existing = action;
        } else {
            self.shortcuts.push((shortcut, action));
        }
    }

    /// Remove a shortcut from the registry.
    ///
    /// Returns the action that was registered, if any.
    pub fn unregister(&mut self, shortcut: &Shortcut) -> Option<T> {
        let index = self.shortcuts.iter().position(|(s, _)| s == shortcut)?;
        Some(self.shortcuts.remove(index).1)
    }

    /// Check if a key event matches any registered shortcut.
    ///
    /// Returns the action if a match is found, or `None` otherwise.
    /// Shortcuts are checked in registration order.
    pub fn check(&self, key: Key, ctrl: bool, shift: bool, alt: bool, cmd: bool) -> Option<T> {
        for (shortcut, action) in &self.shortcuts {
            if shortcut.matches(key, ctrl, shift, alt, cmd) {
                return Some(action.clone());
            }
        }
        None
    }

    /// Get the action registered for a shortcut, if any.
    pub fn get(&self, shortcut: &Shortcut) -> Option<&T> {
        self.shortcuts
            .iter()
            .find(|(s, _)| s == shortcut)
            .map(|(_, action)| action)
    }

    /// Check if a shortcut is registered.
    pub fn contains(&self, shortcut: &Shortcut) -> bool {
        self.shortcuts.iter().any(|(s, _)| s == shortcut)
    }

    /// Get the number of registered shortcuts.
    pub fn len(&self) -> usize {
        self.shortcuts.len()
    }

    /// Check if the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.shortcuts.is_empty()
    }

    /// Remove all registered shortcuts.
    pub fn clear(&mut self) {
        self.shortcuts.clear();
    }

    /// Iterate over all registered shortcuts and their actions,
    /// in registration order.
    pub fn iter(&self) -> impl Iterator<Item = (&Shortcut, &T)> {
        self.shortcuts.iter().map(|(s, action)| (s, action))
    }
}

impl<T: Clone> Default for ShortcutRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn character_keys_are_the_ones_that_type() {
        for key in [
            Key::A,
            Key::Z,
            Key::Num0,
            Key::Space,
            Key::Comma,
            Key::Equal,
        ] {
            assert!(key.is_character(), "{key:?} types a character");
        }
        for key in [
            Key::Enter,
            Key::Tab,
            Key::Escape,
            Key::Backspace,
            Key::Left,
            Key::F5,
        ] {
            assert!(!key.is_character(), "{key:?} types nothing");
        }
    }
    use super::*;

    // Shortcut creation tests

    #[test]
    fn test_shortcut_new_single_modifier() {
        let shortcut = Shortcut::new(Modifier::Primary, Key::S);
        assert_eq!(shortcut.modifiers.len(), 1);
        assert!(shortcut.modifiers.contains(&Modifier::Primary));
        assert_eq!(shortcut.key, Key::S);
    }

    #[test]
    fn test_shortcut_key_only() {
        let shortcut = Shortcut::key_only(Key::F5);
        assert!(shortcut.modifiers.is_empty());
        assert_eq!(shortcut.key, Key::F5);
    }

    #[test]
    fn test_shortcut_with_modifiers() {
        let shortcut = Shortcut::with_modifiers([Modifier::Primary, Modifier::Shift], Key::Z);
        assert_eq!(shortcut.modifiers.len(), 2);
        assert!(shortcut.modifiers.contains(&Modifier::Primary));
        assert!(shortcut.modifiers.contains(&Modifier::Shift));
        assert_eq!(shortcut.key, Key::Z);
    }

    // Common shortcut tests

    #[test]
    fn test_shortcut_save() {
        let shortcut = Shortcut::save();
        assert!(shortcut.modifiers.contains(&Modifier::Primary));
        assert_eq!(shortcut.key, Key::S);
    }

    #[test]
    fn test_shortcut_redo_has_shift() {
        let shortcut = Shortcut::redo();
        assert!(shortcut.modifiers.contains(&Modifier::Primary));
        assert!(shortcut.modifiers.contains(&Modifier::Shift));
        assert_eq!(shortcut.key, Key::Z);
    }

    #[test]
    fn test_all_common_shortcuts() {
        assert_eq!(Shortcut::save().key, Key::S);
        assert_eq!(Shortcut::open().key, Key::O);
        assert_eq!(Shortcut::new_file().key, Key::N);
        assert_eq!(Shortcut::close().key, Key::W);
        assert_eq!(Shortcut::quit().key, Key::Q);
        assert_eq!(Shortcut::copy().key, Key::C);
        assert_eq!(Shortcut::cut().key, Key::X);
        assert_eq!(Shortcut::paste().key, Key::V);
        assert_eq!(Shortcut::undo().key, Key::Z);
        assert_eq!(Shortcut::select_all().key, Key::A);
        assert_eq!(Shortcut::find().key, Key::F);
        assert_eq!(Shortcut::replace().key, Key::H);
        assert_eq!(Shortcut::refresh().key, Key::F5);
        assert_eq!(Shortcut::fullscreen().key, Key::F11);
    }

    // Matching tests (platform-conditional)

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn test_shortcut_matches_ctrl_s_on_non_mac() {
        let shortcut = Shortcut::save();
        assert!(shortcut.matches(Key::S, true, false, false, false));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_shortcut_matches_cmd_s_on_mac() {
        let shortcut = Shortcut::save();
        assert!(shortcut.matches(Key::S, false, false, false, true));
    }

    #[test]
    fn test_shortcut_rejects_wrong_key() {
        let shortcut = Shortcut::save();
        // Even with correct modifiers, wrong key should not match
        #[cfg(not(target_os = "macos"))]
        assert!(!shortcut.matches(Key::O, true, false, false, false));
        #[cfg(target_os = "macos")]
        assert!(!shortcut.matches(Key::O, false, false, false, true));
    }

    #[test]
    fn test_shortcut_rejects_extra_modifiers() {
        let shortcut = Shortcut::save();
        // Ctrl+Shift+S should not match Ctrl+S
        #[cfg(not(target_os = "macos"))]
        assert!(!shortcut.matches(Key::S, true, true, false, false));
        #[cfg(target_os = "macos")]
        assert!(!shortcut.matches(Key::S, false, true, false, true));
    }

    #[test]
    fn test_shortcut_rejects_missing_modifiers() {
        let shortcut = Shortcut::redo(); // Primary+Shift+Z
        // Missing Shift should not match
        #[cfg(not(target_os = "macos"))]
        assert!(!shortcut.matches(Key::Z, true, false, false, false));
        #[cfg(target_os = "macos")]
        assert!(!shortcut.matches(Key::Z, false, false, false, true));
    }

    #[test]
    fn test_shortcut_matches_redo() {
        let shortcut = Shortcut::redo();
        #[cfg(not(target_os = "macos"))]
        assert!(shortcut.matches(Key::Z, true, true, false, false));
        #[cfg(target_os = "macos")]
        assert!(shortcut.matches(Key::Z, false, true, false, true));
    }

    #[test]
    fn test_key_only_shortcut_matches() {
        let shortcut = Shortcut::refresh(); // F5 with no modifiers
        assert!(shortcut.matches(Key::F5, false, false, false, false));
        // With any modifier, should not match
        assert!(!shortcut.matches(Key::F5, true, false, false, false));
        assert!(!shortcut.matches(Key::F5, false, true, false, false));
    }

    #[test]
    fn test_explicit_ctrl_modifier() {
        let shortcut = Shortcut::new(Modifier::Ctrl, Key::C);
        // Should match Ctrl on all platforms
        assert!(shortcut.matches(Key::C, true, false, false, false));
    }

    #[test]
    fn test_explicit_cmd_modifier() {
        let shortcut = Shortcut::new(Modifier::Cmd, Key::C);
        // Should only match Cmd (macOS specific)
        assert!(shortcut.matches(Key::C, false, false, false, true));
        assert!(!shortcut.matches(Key::C, true, false, false, false));
    }

    // Display tests

    /// The labels `shortcuts` display under macOS conventions or not; the
    /// override is per thread, so tests cannot see each other's.
    fn labels(mac: bool, shortcuts: &[Shortcut]) -> Vec<String> {
        crate::platform::set_mac_keyboard_conventions(Some(mac));
        let labels = shortcuts.iter().map(Shortcut::display).collect();
        crate::platform::set_mac_keyboard_conventions(None);
        labels
    }

    /// Modifiers display in the platform's order however they were
    /// declared: macOS writes ⌃⌥⇧⌘, as its menus do, and Windows and Linux
    /// Ctrl, Alt, Shift.
    #[test]
    fn modifiers_display_in_the_platform_order() {
        let shortcuts = [
            Shortcut::save(),
            Shortcut::redo(),
            Shortcut::with_modifiers([Modifier::Primary, Modifier::Alt], Key::T),
            Shortcut::with_modifiers(
                [
                    Modifier::Shift,
                    Modifier::Primary,
                    Modifier::Alt,
                    Modifier::Ctrl,
                ],
                Key::K,
            ),
            Shortcut::with_modifiers([], Key::F5),
        ];
        assert_eq!(
            labels(true, &shortcuts),
            ["⌘S", "⇧⌘Z", "⌥⌘T", "⌃⌥⇧⌘K", "F5"]
        );
        assert_eq!(
            labels(false, &shortcuts),
            [
                "Ctrl+S",
                "Ctrl+Shift+Z",
                "Ctrl+Alt+T",
                "Ctrl+Alt+Shift+K",
                "F5"
            ]
        );
    }

    // Registry tests

    #[test]
    fn test_registry_new() {
        let registry: ShortcutRegistry<&str> = ShortcutRegistry::new();
        assert!(registry.is_empty());
        assert_eq!(registry.len(), 0);
    }

    #[test]
    fn test_registry_default() {
        let registry: ShortcutRegistry<&str> = ShortcutRegistry::default();
        assert!(registry.is_empty());
    }

    #[test]
    fn test_registry_register_and_check() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save_action");

        #[cfg(not(target_os = "macos"))]
        {
            let action = registry.check(Key::S, true, false, false, false);
            assert_eq!(action, Some("save_action"));
        }
        #[cfg(target_os = "macos")]
        {
            let action = registry.check(Key::S, false, false, false, true);
            assert_eq!(action, Some("save_action"));
        }
    }

    #[test]
    fn test_registry_unregister() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save_action");

        let removed = registry.unregister(&Shortcut::save());
        assert_eq!(removed, Some("save_action"));

        // Should no longer match
        let action = registry.check(Key::S, true, false, false, false);
        assert!(action.is_none());
    }

    #[test]
    fn test_registry_get() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save_action");

        assert_eq!(registry.get(&Shortcut::save()), Some(&"save_action"));
        assert_eq!(registry.get(&Shortcut::open()), None);
    }

    #[test]
    fn test_registry_contains() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save_action");

        assert!(registry.contains(&Shortcut::save()));
        assert!(!registry.contains(&Shortcut::open()));
    }

    #[test]
    fn test_registry_len() {
        let mut registry = ShortcutRegistry::new();
        assert_eq!(registry.len(), 0);

        registry.register(Shortcut::save(), "save");
        assert_eq!(registry.len(), 1);

        registry.register(Shortcut::open(), "open");
        assert_eq!(registry.len(), 2);

        registry.unregister(&Shortcut::save());
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn test_registry_clear() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save");
        registry.register(Shortcut::open(), "open");
        assert_eq!(registry.len(), 2);

        registry.clear();
        assert!(registry.is_empty());
    }

    #[test]
    fn test_registry_iter() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save");
        registry.register(Shortcut::open(), "open");

        let items: Vec<_> = registry.iter().collect();
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn test_registry_no_match_returns_none() {
        let registry: ShortcutRegistry<&str> = ShortcutRegistry::new();
        let action = registry.check(Key::S, true, false, false, false);
        assert!(action.is_none());
    }

    #[test]
    fn test_registry_with_enum_action() {
        #[derive(Clone, PartialEq, Debug)]
        enum Action {
            Save,
            Open,
        }

        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), Action::Save);
        registry.register(Shortcut::open(), Action::Open);

        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(
                registry.check(Key::S, true, false, false, false),
                Some(Action::Save)
            );
            assert_eq!(
                registry.check(Key::O, true, false, false, false),
                Some(Action::Open)
            );
        }
    }

    #[test]
    fn test_registry_replaces_on_duplicate() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "old_action");
        registry.register(Shortcut::save(), "new_action");

        assert_eq!(registry.get(&Shortcut::save()), Some(&"new_action"));
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn test_registry_iterates_in_registration_order() {
        let mut registry = ShortcutRegistry::new();
        registry.register(Shortcut::save(), "save");
        registry.register(Shortcut::open(), "open");
        registry.register(Shortcut::copy(), "copy");
        registry.register(Shortcut::paste(), "paste");

        // Re-registering must keep the original position.
        registry.register(Shortcut::open(), "open2");

        let actions: Vec<_> = registry.iter().map(|(_, a)| *a).collect();
        assert_eq!(actions, ["save", "open2", "copy", "paste"]);
    }

    #[test]
    fn test_shortcut_normalized_canonicalizes_modifier_order_and_dupes() {
        let a = Shortcut::with_modifiers(
            [Modifier::Shift, Modifier::Primary, Modifier::Shift],
            Key::G,
        );
        let b = Shortcut::with_modifiers([Modifier::Primary, Modifier::Shift], Key::G);
        assert_eq!(a.normalized(), b.normalized());
        assert_eq!(
            a.normalized().modifiers,
            vec![Modifier::Primary, Modifier::Shift]
        );
    }
}
