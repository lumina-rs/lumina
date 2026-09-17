//! Linux key codes as the tree's [`Key`]s and as typed characters.
//!
//! evdev reports which physical key moved, never what it types. Desktop
//! stacks hand that question to xkbcommon, a C library this crate does not
//! link, so characters here follow the US QWERTY layout and Caps Lock is not
//! applied.

use crate::api::events::Modifiers;
use crate::api::shortcuts::Key;

/// The [`Key`] for a Linux key code, if the tree has one for it.
pub fn key_from_evdev(code: u32) -> Option<Key> {
    Some(match code {
        1 => Key::Escape,
        2 => Key::Num1,
        3 => Key::Num2,
        4 => Key::Num3,
        5 => Key::Num4,
        6 => Key::Num5,
        7 => Key::Num6,
        8 => Key::Num7,
        9 => Key::Num8,
        10 => Key::Num9,
        11 => Key::Num0,
        12 | 74 => Key::Minus,
        13 => Key::Equal,
        14 => Key::Backspace,
        15 => Key::Tab,
        16 => Key::Q,
        17 => Key::W,
        18 => Key::E,
        19 => Key::R,
        20 => Key::T,
        21 => Key::Y,
        22 => Key::U,
        23 => Key::I,
        24 => Key::O,
        25 => Key::P,
        26 => Key::BracketLeft,
        27 => Key::BracketRight,
        28 | 96 => Key::Enter,
        30 => Key::A,
        31 => Key::S,
        32 => Key::D,
        33 => Key::F,
        34 => Key::G,
        35 => Key::H,
        36 => Key::J,
        37 => Key::K,
        38 => Key::L,
        39 => Key::Semicolon,
        40 => Key::Quote,
        41 => Key::Backtick,
        43 => Key::Backslash,
        44 => Key::Z,
        45 => Key::X,
        46 => Key::C,
        47 => Key::V,
        48 => Key::B,
        49 => Key::N,
        50 => Key::M,
        51 => Key::Comma,
        52 => Key::Period,
        53 => Key::Slash,
        57 => Key::Space,
        59 => Key::F1,
        60 => Key::F2,
        61 => Key::F3,
        62 => Key::F4,
        63 => Key::F5,
        64 => Key::F6,
        65 => Key::F7,
        66 => Key::F8,
        67 => Key::F9,
        68 => Key::F10,
        78 => Key::Plus,
        87 => Key::F11,
        88 => Key::F12,
        102 => Key::Home,
        103 => Key::Up,
        104 => Key::PageUp,
        105 => Key::Left,
        106 => Key::Right,
        107 => Key::End,
        108 => Key::Down,
        109 => Key::PageDown,
        111 => Key::Delete,
        _ => return None,
    })
}

/// The character a key types on a US layout, if it types one.
pub fn char_from_evdev(code: u32, shift: bool) -> Option<char> {
    let (plain, shifted) = match code {
        2 => ('1', '!'),
        3 => ('2', '@'),
        4 => ('3', '#'),
        5 => ('4', '$'),
        6 => ('5', '%'),
        7 => ('6', '^'),
        8 => ('7', '&'),
        9 => ('8', '*'),
        10 => ('9', '('),
        11 => ('0', ')'),
        12 => ('-', '_'),
        13 => ('=', '+'),
        26 => ('[', '{'),
        27 => (']', '}'),
        39 => (';', ':'),
        40 => ('\'', '"'),
        41 => ('`', '~'),
        43 => ('\\', '|'),
        51 => (',', '<'),
        52 => ('.', '>'),
        53 => ('/', '?'),
        57 => (' ', ' '),
        74 => ('-', '-'),
        78 => ('+', '+'),
        _ => {
            let letter = match key_from_evdev(code)? {
                Key::A => 'a',
                Key::B => 'b',
                Key::C => 'c',
                Key::D => 'd',
                Key::E => 'e',
                Key::F => 'f',
                Key::G => 'g',
                Key::H => 'h',
                Key::I => 'i',
                Key::J => 'j',
                Key::K => 'k',
                Key::L => 'l',
                Key::M => 'm',
                Key::N => 'n',
                Key::O => 'o',
                Key::P => 'p',
                Key::Q => 'q',
                Key::R => 'r',
                Key::S => 's',
                Key::T => 't',
                Key::U => 'u',
                Key::V => 'v',
                Key::W => 'w',
                Key::X => 'x',
                Key::Y => 'y',
                Key::Z => 'z',
                _ => return None,
            };
            (letter, letter.to_ascii_uppercase())
        }
    };
    Some(if shift { shifted } else { plain })
}

/// Which modifier keys are held, left and right tracked apart: releasing one
/// Shift while the other is still down leaves Shift held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeldModifiers(u8);

impl HeldModifiers {
    /// Record a key transition. Returns `false` if `code` is not a modifier.
    pub fn record(&mut self, code: u32, pressed: bool) -> bool {
        let bit = match code {
            42 => 1 << 0,  // KEY_LEFTSHIFT
            54 => 1 << 1,  // KEY_RIGHTSHIFT
            29 => 1 << 2,  // KEY_LEFTCTRL
            97 => 1 << 3,  // KEY_RIGHTCTRL
            56 => 1 << 4,  // KEY_LEFTALT
            100 => 1 << 5, // KEY_RIGHTALT
            125 => 1 << 6, // KEY_LEFTMETA
            126 => 1 << 7, // KEY_RIGHTMETA
            _ => return false,
        };
        if pressed {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
        true
    }

    /// The tree's view of the held modifiers.
    pub fn modifiers(self) -> Modifiers {
        Modifiers {
            shift: self.0 & 0b0000_0011 != 0,
            ctrl: self.0 & 0b0000_1100 != 0,
            alt: self.0 & 0b0011_0000 != 0,
            meta: self.0 & 0b1100_0000 != 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::input::keys;

    #[test]
    fn named_key_constants_map_to_their_keys() {
        assert_eq!(key_from_evdev(keys::KEY_ESC), Some(Key::Escape));
        assert_eq!(key_from_evdev(keys::KEY_A), Some(Key::A));
        assert_eq!(key_from_evdev(keys::KEY_ENTER), Some(Key::Enter));
        assert_eq!(key_from_evdev(keys::KEY_UP), Some(Key::Up));
        assert_eq!(key_from_evdev(keys::KEY_LEFTCTRL), None);
        assert_eq!(key_from_evdev(0x2ff), None);
    }

    #[test]
    fn every_character_key_types_a_character() {
        for code in 0..256 {
            if let Some(key) = key_from_evdev(code) {
                assert_eq!(
                    char_from_evdev(code, false).is_some(),
                    key.is_character(),
                    "code {code} ({key:?})"
                );
            }
        }
    }

    #[test]
    fn shift_selects_the_upper_legend() {
        assert_eq!(char_from_evdev(keys::KEY_A, false), Some('a'));
        assert_eq!(char_from_evdev(keys::KEY_A, true), Some('A'));
        assert_eq!(char_from_evdev(keys::KEY_1, true), Some('!'));
        assert_eq!(char_from_evdev(keys::KEY_ENTER, false), None);
    }

    #[test]
    fn a_modifier_stays_held_until_both_sides_release() {
        let mut held = HeldModifiers::default();
        assert!(held.record(42, true));
        assert!(held.record(54, true));
        assert!(held.record(42, false));
        assert!(held.modifiers().shift);
        assert!(held.record(54, false));
        assert_eq!(held.modifiers(), Modifiers::default());
        assert!(!held.record(keys::KEY_A, true));
    }
}
