//! Turns one device's raw evdev stream into [`InputEvent`]s.
//!
//! The kernel reports a hardware state change as a run of axis and key events
//! closed by `SYN_REPORT`; nothing inside the run is meaningful alone (a touch
//! that moved diagonally arrives as an X event, then a Y event). The decoder
//! therefore accumulates a frame and emits only when it closes.
//!
//! It holds no file descriptor, so it is driven in tests with the same
//! `evdev::InputEvent` values a device produces.

use std::collections::BTreeMap;

use evdev::{AbsInfo, AbsoluteAxisCode, EventSummary, KeyCode, RelativeAxisCode};

use super::processor::{InputEvent, TouchEventType};

/// The reported range of one absolute axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AxisRange {
    min: i32,
    max: i32,
}

impl AxisRange {
    /// A range from the kernel's axis description. `None` if it is empty,
    /// which drivers report for an axis they do not really have.
    pub fn new(min: i32, max: i32) -> Option<Self> {
        (max > min).then_some(Self { min, max })
    }

    /// Map a raw value onto `0.0..=extent` pixels, clamping strays: panels
    /// report a little outside their stated range at the bezel.
    fn to_pixels(self, value: i32, extent: u32) -> f64 {
        // The range is inclusive, so it spans `max - min + 1` positions.
        let span = f64::from(self.max) - f64::from(self.min) + 1.0;
        let unit = (f64::from(value) - f64::from(self.min)) / span;
        unit.clamp(0.0, 1.0) * f64::from(extent)
    }
}

/// What a device's absolute axes mean. Decided once, when the device opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbsoluteRole {
    /// No absolute axes this crate positions with. Mice, keyboards, and
    /// touchpads: a touchpad's axes measure the pad, not the screen, and
    /// turning them into pointer motion is libinput's job, not evdev's.
    None,
    /// `ABS_X`/`ABS_Y` place a pointer that has ordinary buttons (a graphics
    /// tablet, a virtual machine's pointer).
    Pointer {
        /// Range of `ABS_X`.
        x: AxisRange,
        /// Range of `ABS_Y`.
        y: AxisRange,
    },
    /// A touchscreen reporting one contact through `ABS_X`/`ABS_Y` and
    /// `BTN_TOUCH`.
    SingleTouch {
        /// Range of `ABS_X`.
        x: AxisRange,
        /// Range of `ABS_Y`.
        y: AxisRange,
    },
    /// A touchscreen speaking multi-touch protocol B (slots).
    MultiTouch {
        /// Range of `ABS_MT_POSITION_X`.
        x: AxisRange,
        /// Range of `ABS_MT_POSITION_Y`.
        y: AxisRange,
    },
}

impl AbsoluteRole {
    /// Classify a device from its axis ranges, whether it has `BTN_TOUCH`,
    /// and whether it is `INPUT_PROP_DIRECT` (the surface is the screen).
    pub fn classify(
        axes: impl IntoIterator<Item = (AbsoluteAxisCode, AbsInfo)>,
        has_btn_touch: bool,
        direct: bool,
    ) -> Self {
        let (mut x, mut y, mut mt_x, mut mt_y) = (None, None, None, None);
        for (code, info) in axes {
            let range = AxisRange::new(info.minimum(), info.maximum());
            match code {
                AbsoluteAxisCode::ABS_X => x = range,
                AbsoluteAxisCode::ABS_Y => y = range,
                AbsoluteAxisCode::ABS_MT_POSITION_X => mt_x = range,
                AbsoluteAxisCode::ABS_MT_POSITION_Y => mt_y = range,
                _ => {}
            }
        }

        match (mt_x, mt_y, x, y) {
            (Some(x), Some(y), ..) if direct => Self::MultiTouch { x, y },
            (_, _, Some(x), Some(y)) if has_btn_touch && direct => Self::SingleTouch { x, y },
            (None, None, Some(x), Some(y)) if !has_btn_touch => Self::Pointer { x, y },
            _ => Self::None,
        }
    }
}

/// One protocol-B slot.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    x: i32,
    y: i32,
    /// In contact as of the events seen so far.
    touching: bool,
    /// In contact as of the last closed frame.
    reported: bool,
    moved: bool,
    /// The contact lifted and another landed in this slot within one frame.
    replaced: bool,
}

/// Decoder for one device. See the module docs.
#[derive(Debug)]
pub struct EvdevDecoder {
    role: AbsoluteRole,
    screen: (u32, u32),
    slots: BTreeMap<u32, Slot>,
    current_slot: u32,
    rel: (f64, f64),
    wheel: (f64, f64),
    abs: (i32, i32),
    abs_moved: bool,
    /// Key and button transitions of the open frame, in arrival order.
    keys: Vec<(u16, i32)>,
}

/// The slot a single-touch panel's one contact is reported in.
const SINGLE_TOUCH_SLOT: u32 = 0;

impl EvdevDecoder {
    /// A decoder for a device with the given role, positioning onto a
    /// `screen` of physical pixels.
    pub fn new(role: AbsoluteRole, screen: (u32, u32)) -> Self {
        Self {
            role,
            screen,
            slots: BTreeMap::new(),
            current_slot: 0,
            rel: (0.0, 0.0),
            wheel: (0.0, 0.0),
            abs: (0, 0),
            abs_moved: false,
            keys: Vec::new(),
        }
    }

    /// Change the screen size positions are scaled to.
    pub fn set_screen_size(&mut self, width: u32, height: u32) {
        self.screen = (width, height);
    }

    /// Contacts currently down, in physical pixels, ordered by slot.
    pub fn contacts(&self) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.slots
            .values()
            .filter(|slot| slot.reported)
            .map(|slot| self.touch_position(slot))
    }

    /// Feed one raw event. Events are appended to `out` only when `event`
    /// closes a frame. `cursor` is the pointer shared by every relative
    /// device, in physical pixels.
    pub fn push(
        &mut self,
        event: evdev::InputEvent,
        cursor: &mut (f64, f64),
        out: &mut Vec<InputEvent>,
    ) {
        match event.destructure() {
            EventSummary::RelativeAxis(_, axis, value) => {
                let value = f64::from(value);
                match axis {
                    RelativeAxisCode::REL_X => self.rel.0 += value,
                    RelativeAxisCode::REL_Y => self.rel.1 += value,
                    RelativeAxisCode::REL_WHEEL => self.wheel.1 += value,
                    RelativeAxisCode::REL_HWHEEL => self.wheel.0 += value,
                    _ => {}
                }
            }
            EventSummary::AbsoluteAxis(_, axis, value) => self.push_abs(axis, value),
            EventSummary::Key(_, key, value) => self.push_key(key, value),
            EventSummary::Synchronization(_, evdev::SynchronizationCode::SYN_REPORT, _) => {
                self.close_frame(cursor, out);
            }
            _ => {}
        }
    }

    fn push_abs(&mut self, axis: AbsoluteAxisCode, value: i32) {
        match (self.role, axis) {
            (AbsoluteRole::MultiTouch { .. }, AbsoluteAxisCode::ABS_MT_SLOT) => {
                self.current_slot = u32::try_from(value).unwrap_or(0);
            }
            (AbsoluteRole::MultiTouch { .. }, AbsoluteAxisCode::ABS_MT_TRACKING_ID) => {
                let slot = self.slots.entry(self.current_slot).or_default();
                let landing = value >= 0;
                // A fresh id on a slot that never reported its lift.
                slot.replaced |= landing && slot.touching && slot.reported;
                slot.touching = landing;
            }
            (AbsoluteRole::MultiTouch { .. }, AbsoluteAxisCode::ABS_MT_POSITION_X) => {
                let slot = self.slots.entry(self.current_slot).or_default();
                slot.x = value;
                slot.moved = true;
            }
            (AbsoluteRole::MultiTouch { .. }, AbsoluteAxisCode::ABS_MT_POSITION_Y) => {
                let slot = self.slots.entry(self.current_slot).or_default();
                slot.y = value;
                slot.moved = true;
            }
            // A multi-touch panel mirrors its first contact onto ABS_X/ABS_Y
            // for legacy readers; only the single-touch and pointer roles
            // position with them.
            (AbsoluteRole::SingleTouch { .. }, AbsoluteAxisCode::ABS_X) => {
                let slot = self.slots.entry(SINGLE_TOUCH_SLOT).or_default();
                slot.x = value;
                slot.moved = true;
            }
            (AbsoluteRole::SingleTouch { .. }, AbsoluteAxisCode::ABS_Y) => {
                let slot = self.slots.entry(SINGLE_TOUCH_SLOT).or_default();
                slot.y = value;
                slot.moved = true;
            }
            (AbsoluteRole::Pointer { .. }, AbsoluteAxisCode::ABS_X) => {
                self.abs.0 = value;
                self.abs_moved = true;
            }
            (AbsoluteRole::Pointer { .. }, AbsoluteAxisCode::ABS_Y) => {
                self.abs.1 = value;
                self.abs_moved = true;
            }
            _ => {}
        }
    }

    fn push_key(&mut self, key: KeyCode, value: i32) {
        if key == KeyCode::BTN_TOUCH {
            // On a multi-touch panel BTN_TOUCH only restates the slots.
            if matches!(self.role, AbsoluteRole::SingleTouch { .. }) {
                self.slots.entry(SINGLE_TOUCH_SLOT).or_default().touching = value != 0;
            }
            return;
        }
        self.keys.push((key.code(), value));
    }

    fn touch_position(&self, slot: &Slot) -> (f64, f64) {
        match self.role {
            AbsoluteRole::MultiTouch { x, y } | AbsoluteRole::SingleTouch { x, y } => (
                x.to_pixels(slot.x, self.screen.0),
                y.to_pixels(slot.y, self.screen.1),
            ),
            AbsoluteRole::Pointer { .. } | AbsoluteRole::None => (0.0, 0.0),
        }
    }

    /// Emit the closed frame: motion first, so a button that changed in the
    /// same frame lands where the pointer now is, then keys, then touches.
    fn close_frame(&mut self, cursor: &mut (f64, f64), out: &mut Vec<InputEvent>) {
        let (dx, dy) = std::mem::take(&mut self.rel);
        if dx != 0.0 || dy != 0.0 {
            cursor.0 = (cursor.0 + dx).clamp(0.0, f64::from(self.screen.0));
            cursor.1 = (cursor.1 + dy).clamp(0.0, f64::from(self.screen.1));
            out.push(InputEvent::PointerMotion {
                x: cursor.0,
                y: cursor.1,
                dx,
                dy,
            });
        }

        if std::mem::take(&mut self.abs_moved)
            && let AbsoluteRole::Pointer { x, y } = self.role
        {
            *cursor = (
                x.to_pixels(self.abs.0, self.screen.0),
                y.to_pixels(self.abs.1, self.screen.1),
            );
            out.push(InputEvent::PointerAbsolute {
                x: cursor.0,
                y: cursor.1,
            });
        }

        let (wheel_x, wheel_y) = std::mem::take(&mut self.wheel);
        if wheel_x != 0.0 || wheel_y != 0.0 {
            out.push(InputEvent::Scroll {
                dx: wheel_x,
                dy: wheel_y,
            });
        }

        for (code, value) in self.keys.drain(..) {
            let code = u32::from(code);
            // The kernel's BTN_MOUSE..BTN_TASK block.
            let is_button = (0x110..=0x117).contains(&code);
            out.push(match (is_button, value) {
                (true, 0) => InputEvent::ButtonRelease { button: code },
                (true, _) => InputEvent::ButtonPress { button: code },
                (false, 0) => InputEvent::KeyRelease { key: code },
                (false, 2) => InputEvent::KeyPress {
                    key: code,
                    repeat: true,
                },
                (false, _) => InputEvent::KeyPress {
                    key: code,
                    repeat: false,
                },
            });
        }

        let ids: Vec<u32> = self.slots.keys().copied().collect();
        for id in ids {
            let Some(slot) = self.slots.get(&id).copied() else {
                continue;
            };
            let (x, y) = self.touch_position(&slot);
            let mut emit = |state| {
                out.push(InputEvent::Touch {
                    slot: id,
                    state,
                    x,
                    y,
                });
            };
            match (slot.reported, slot.touching) {
                (false, true) => emit(TouchEventType::Down),
                (true, false) => emit(TouchEventType::Up),
                (true, true) if slot.replaced => {
                    emit(TouchEventType::Up);
                    emit(TouchEventType::Down);
                }
                (true, true) if slot.moved => emit(TouchEventType::Move),
                _ => {}
            }
            if let Some(slot) = self.slots.get_mut(&id) {
                slot.reported = slot.touching;
                slot.moved = false;
                slot.replaced = false;
            }
        }
    }
}
