//! Platform-specific keyboard event conversions.
//!
//! This module provides conversions from platform-specific key types to Lumina's
//! unified `Key` and `Modifiers` types.
//!
//! # Desktop (winit)
//!
//! ```ignore
//! use lumina::api::shortcuts::Key;
//! use lumina::api::events::Modifiers;
//! use winit::keyboard::KeyCode;
//! use winit::event::ModifiersState;
//!
//! let key: Option<Key> = Key::from_winit(KeyCode::KeyA);
//! let mods: Modifiers = modifiers_state.into();
//! ```
//!
//! # Web (wasm32)
//!
//! ```ignore
//! use lumina::api::shortcuts::Key;
//! use lumina::api::events::Modifiers;
//!
//! // From JavaScript KeyboardEvent.code string
//! let key = Key::from_web_code("KeyA");
//!
//! // From web_sys::KeyboardEvent
//! let mods = Modifiers::from_keyboard_event(&event);
//! ```

use super::events::Modifiers;
use super::shortcuts::Key;

// =============================================================================
// Desktop (winit) conversions
// =============================================================================

impl TryFrom<winit::keyboard::KeyCode> for Key {
    type Error = ();

    fn try_from(keycode: winit::keyboard::KeyCode) -> Result<Self, Self::Error> {
        Key::from_winit(keycode).ok_or(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<winit::keyboard::ModifiersState> for Modifiers {
    fn from(state: winit::keyboard::ModifiersState) -> Self {
        Modifiers {
            shift: state.shift_key(),
            ctrl: state.control_key(),
            alt: state.alt_key(),
            meta: state.super_key(),
        }
    }
}

// =============================================================================
// Web (wasm32) conversions
// =============================================================================

impl Key {
    /// Convert a web KeyboardEvent.code string to a Key.
    ///
    /// The code string follows the UI Events KeyboardEvent code specification:
    /// <https://www.w3.org/TR/uievents-code/>
    ///
    /// # Example
    ///
    /// ```ignore
    /// // In JavaScript: event.code
    /// let key = Key::from_web_code("KeyA"); // Some(Key::A)
    /// let key = Key::from_web_code("ArrowLeft"); // Some(Key::Left)
    /// let key = Key::from_web_code("Unknown"); // None
    /// ```
    pub fn from_web_code(code: &str) -> Option<Self> {
        match code {
            // Letters
            "KeyA" => Some(Key::A),
            "KeyB" => Some(Key::B),
            "KeyC" => Some(Key::C),
            "KeyD" => Some(Key::D),
            "KeyE" => Some(Key::E),
            "KeyF" => Some(Key::F),
            "KeyG" => Some(Key::G),
            "KeyH" => Some(Key::H),
            "KeyI" => Some(Key::I),
            "KeyJ" => Some(Key::J),
            "KeyK" => Some(Key::K),
            "KeyL" => Some(Key::L),
            "KeyM" => Some(Key::M),
            "KeyN" => Some(Key::N),
            "KeyO" => Some(Key::O),
            "KeyP" => Some(Key::P),
            "KeyQ" => Some(Key::Q),
            "KeyR" => Some(Key::R),
            "KeyS" => Some(Key::S),
            "KeyT" => Some(Key::T),
            "KeyU" => Some(Key::U),
            "KeyV" => Some(Key::V),
            "KeyW" => Some(Key::W),
            "KeyX" => Some(Key::X),
            "KeyY" => Some(Key::Y),
            "KeyZ" => Some(Key::Z),

            // Numbers (main keyboard)
            "Digit0" => Some(Key::Num0),
            "Digit1" => Some(Key::Num1),
            "Digit2" => Some(Key::Num2),
            "Digit3" => Some(Key::Num3),
            "Digit4" => Some(Key::Num4),
            "Digit5" => Some(Key::Num5),
            "Digit6" => Some(Key::Num6),
            "Digit7" => Some(Key::Num7),
            "Digit8" => Some(Key::Num8),
            "Digit9" => Some(Key::Num9),

            // Function keys
            "F1" => Some(Key::F1),
            "F2" => Some(Key::F2),
            "F3" => Some(Key::F3),
            "F4" => Some(Key::F4),
            "F5" => Some(Key::F5),
            "F6" => Some(Key::F6),
            "F7" => Some(Key::F7),
            "F8" => Some(Key::F8),
            "F9" => Some(Key::F9),
            "F10" => Some(Key::F10),
            "F11" => Some(Key::F11),
            "F12" => Some(Key::F12),

            // Special keys
            "Escape" => Some(Key::Escape),
            "Tab" => Some(Key::Tab),
            "Space" => Some(Key::Space),
            "Enter" => Some(Key::Enter),
            "Backspace" => Some(Key::Backspace),
            "Delete" => Some(Key::Delete),

            // Arrow keys
            "ArrowUp" => Some(Key::Up),
            "ArrowDown" => Some(Key::Down),
            "ArrowLeft" => Some(Key::Left),
            "ArrowRight" => Some(Key::Right),

            // Navigation
            "Home" => Some(Key::Home),
            "End" => Some(Key::End),
            "PageUp" => Some(Key::PageUp),
            "PageDown" => Some(Key::PageDown),

            // Punctuation
            "Equal" => Some(Key::Equal),
            "Minus" => Some(Key::Minus),
            "BracketLeft" => Some(Key::BracketLeft),
            "BracketRight" => Some(Key::BracketRight),
            "Backslash" => Some(Key::Backslash),
            "Semicolon" => Some(Key::Semicolon),
            "Quote" => Some(Key::Quote),
            "Backquote" => Some(Key::Backtick),
            "Comma" => Some(Key::Comma),
            "Period" => Some(Key::Period),
            "Slash" => Some(Key::Slash),

            // Numpad
            "Numpad0" => Some(Key::Num0),
            "Numpad1" => Some(Key::Num1),
            "Numpad2" => Some(Key::Num2),
            "Numpad3" => Some(Key::Num3),
            "Numpad4" => Some(Key::Num4),
            "Numpad5" => Some(Key::Num5),
            "Numpad6" => Some(Key::Num6),
            "Numpad7" => Some(Key::Num7),
            "Numpad8" => Some(Key::Num8),
            "Numpad9" => Some(Key::Num9),
            "NumpadAdd" => Some(Key::Plus),
            "NumpadSubtract" => Some(Key::Minus),
            "NumpadEnter" => Some(Key::Enter),

            _ => None,
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Modifiers {
    /// Create Modifiers from a web_sys::KeyboardEvent.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::api::events::Modifiers;
    ///
    /// fn handle_keydown(event: web_sys::KeyboardEvent) {
    ///     let mods = Modifiers::from_keyboard_event(&event);
    ///     if mods.primary() {
    ///         // Handle Cmd (macOS) or Ctrl (other platforms)
    ///     }
    /// }
    /// ```
    pub fn from_keyboard_event(event: &web_sys::KeyboardEvent) -> Self {
        Modifiers {
            shift: event.shift_key(),
            ctrl: event.ctrl_key(),
            alt: event.alt_key(),
            meta: event.meta_key(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ==========================================================================
    // Web code conversion tests (run on all platforms)
    // ==========================================================================

    #[test]
    fn web_code_letters() {
        assert_eq!(Key::from_web_code("KeyA"), Some(Key::A));
        assert_eq!(Key::from_web_code("KeyZ"), Some(Key::Z));
    }

    #[test]
    fn web_code_numbers() {
        assert_eq!(Key::from_web_code("Digit0"), Some(Key::Num0));
        assert_eq!(Key::from_web_code("Digit9"), Some(Key::Num9));
    }

    #[test]
    fn web_code_arrows() {
        assert_eq!(Key::from_web_code("ArrowUp"), Some(Key::Up));
        assert_eq!(Key::from_web_code("ArrowDown"), Some(Key::Down));
        assert_eq!(Key::from_web_code("ArrowLeft"), Some(Key::Left));
        assert_eq!(Key::from_web_code("ArrowRight"), Some(Key::Right));
    }

    #[test]
    fn web_code_special_keys() {
        assert_eq!(Key::from_web_code("Escape"), Some(Key::Escape));
        assert_eq!(Key::from_web_code("Enter"), Some(Key::Enter));
        assert_eq!(Key::from_web_code("Backspace"), Some(Key::Backspace));
        assert_eq!(Key::from_web_code("Tab"), Some(Key::Tab));
        assert_eq!(Key::from_web_code("Space"), Some(Key::Space));
    }

    #[test]
    fn web_code_navigation() {
        assert_eq!(Key::from_web_code("Home"), Some(Key::Home));
        assert_eq!(Key::from_web_code("End"), Some(Key::End));
        assert_eq!(Key::from_web_code("PageUp"), Some(Key::PageUp));
        assert_eq!(Key::from_web_code("PageDown"), Some(Key::PageDown));
    }

    #[test]
    fn web_code_function_keys() {
        assert_eq!(Key::from_web_code("F1"), Some(Key::F1));
        assert_eq!(Key::from_web_code("F12"), Some(Key::F12));
    }

    #[test]
    fn web_code_unknown_returns_none() {
        assert_eq!(Key::from_web_code("Unknown"), None);
        assert_eq!(Key::from_web_code(""), None);
        assert_eq!(Key::from_web_code("InvalidKey"), None);
    }

    // ==========================================================================
    // Winit conversion tests (desktop only)
    // ==========================================================================

    #[test]
    fn winit_keycode_letters() {
        use winit::keyboard::KeyCode;
        assert_eq!(Key::from_winit(KeyCode::KeyA), Some(Key::A));
        assert_eq!(Key::from_winit(KeyCode::KeyZ), Some(Key::Z));
        assert_eq!(Key::try_from(KeyCode::KeyA), Ok(Key::A));
    }

    #[test]
    fn winit_keycode_arrows() {
        use winit::keyboard::KeyCode;
        assert_eq!(Key::from_winit(KeyCode::ArrowUp), Some(Key::Up));
        assert_eq!(Key::from_winit(KeyCode::ArrowDown), Some(Key::Down));
        assert_eq!(Key::from_winit(KeyCode::ArrowLeft), Some(Key::Left));
        assert_eq!(Key::from_winit(KeyCode::ArrowRight), Some(Key::Right));
    }

    #[test]
    fn winit_keycode_numpad_and_equal() {
        use winit::keyboard::KeyCode;
        assert_eq!(Key::from_winit(KeyCode::Numpad0), Some(Key::Num0));
        assert_eq!(Key::from_winit(KeyCode::Numpad5), Some(Key::Num5));
        assert_eq!(Key::from_winit(KeyCode::Numpad9), Some(Key::Num9));
        assert_eq!(Key::from_winit(KeyCode::NumpadEnter), Some(Key::Enter));
        assert_eq!(Key::from_winit(KeyCode::NumpadAdd), Some(Key::Plus));
        assert_eq!(Key::from_winit(KeyCode::NumpadSubtract), Some(Key::Minus));
        assert_eq!(Key::from_winit(KeyCode::Equal), Some(Key::Equal));
    }

    #[test]
    fn winit_keycode_unrecognized_returns_none() {
        use winit::keyboard::KeyCode;
        assert_eq!(Key::from_winit(KeyCode::MediaPlayPause), None);
        assert_eq!(Key::try_from(KeyCode::MediaPlayPause), Err(()));
        assert_eq!(Key::from_winit(KeyCode::AudioVolumeUp), None);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn winit_modifiers_state() {
        use winit::keyboard::ModifiersState;

        let empty = ModifiersState::empty();
        let mods: Modifiers = empty.into();
        assert!(!mods.shift);
        assert!(!mods.ctrl);
        assert!(!mods.alt);
        assert!(!mods.meta);
    }
}
