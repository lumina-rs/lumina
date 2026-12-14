//! evdev integration for ViewTree: the display-server-less counterpart of
//! the winit translation in `view_tree_winit.rs`.

use winit::event::TouchPhase;

use crate::api::events::{KeyEvent, PointerEventKind, ScrollEvent, ScrollPhase};
use crate::platform::input::keymap::{char_from_evdev, key_from_evdev};
use crate::platform::input::{InputEvent, TouchEventType, buttons};

use super::view_tree::ViewTree;
use super::view_tree_winit::EventResponse;

impl ViewTree {
    /// Dispatch one evdev [`InputEvent`] into the tree.
    ///
    /// The evdev counterpart of
    /// [`handle_window_event`](Self::handle_window_event): positions arrive in
    /// physical pixels and are divided by the tree's scale factor, touches
    /// run through [`handle_touch`](Self::handle_touch) (tap, slop, scroll
    /// steal, momentum), and keys type US-layout characters (see
    /// [`keymap`](crate::platform::input::keymap)).
    ///
    /// [`InputEvent::TouchGesture`] is ignored: the tree arbitrates gestures
    /// itself from the touch stream, and acting on both would double them.
    pub fn handle_evdev_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: &InputEvent,
    ) -> EventResponse {
        crate::api::batch(|| self.handle_evdev_event_batched(state, event))
    }

    fn handle_evdev_event_batched(
        &mut self,
        state: &mut super::InteractionContext,
        event: &InputEvent,
    ) -> EventResponse {
        match *event {
            InputEvent::PointerMotion { x, y, .. } | InputEvent::PointerAbsolute { x, y } => {
                self.cursor_position = (self.logical(x), self.logical(y));
                let event = self.mouse_pointer_event(0);
                let consumed = self.handle_pointer_event(state, event, PointerEventKind::Move);
                self.response(state, consumed)
            }

            InputEvent::ButtonPress { button } => self.evdev_button(state, button, true),
            InputEvent::ButtonRelease { button } => self.evdev_button(state, button, false),

            InputEvent::Scroll { dx, dy } => {
                let lines = self.line_delta_multiplier();
                let scroll = ScrollEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    // Wheel-right scrolls content left, as winit reports it;
                    // wheel-away already matches winit's positive-up.
                    delta_x: -(dx as f32) * lines,
                    delta_y: dy as f32 * lines,
                    precise: false,
                    phase: ScrollPhase::Moved,
                    momentum: false,
                    modifiers: self.modifiers,
                };
                let consumed = self.handle_scroll_event(state, scroll);
                self.response(state, consumed)
            }

            InputEvent::Touch {
                slot,
                state: touch,
                x,
                y,
            } => {
                let phase = match touch {
                    TouchEventType::Down => TouchPhase::Started,
                    TouchEventType::Move => TouchPhase::Moved,
                    TouchEventType::Up => TouchPhase::Ended,
                    TouchEventType::Cancel => TouchPhase::Cancelled,
                };
                let (x, y) = (self.logical(x), self.logical(y));
                self.handle_touch(state, u64::from(slot), phase, x, y);
                self.response(state, false)
            }

            InputEvent::KeyPress { key, .. } => {
                if self.evdev_modifiers.record(key, true) {
                    self.modifiers = self.evdev_modifiers.modifiers();
                    return self.response(state, false);
                }

                let mut consumed = false;
                if let Some(key) = key_from_evdev(key) {
                    consumed |= self.handle_key_event(state, KeyEvent::down(key, self.modifiers));
                }
                // A chord is a command, not text.
                let chord = self.modifiers.ctrl || self.modifiers.alt || self.modifiers.meta;
                if !chord && let Some(ch) = char_from_evdev(key, self.modifiers.shift) {
                    consumed |= self.handle_key_event(state, KeyEvent::char(ch, self.modifiers));
                }
                self.response(state, consumed)
            }

            InputEvent::KeyRelease { key } => {
                if self.evdev_modifiers.record(key, false) {
                    self.modifiers = self.evdev_modifiers.modifiers();
                    return self.response(state, false);
                }
                let consumed = key_from_evdev(key).is_some_and(|key| {
                    self.handle_key_event(state, KeyEvent::up(key, self.modifiers))
                });
                self.response(state, consumed)
            }

            InputEvent::TouchGesture(crate::platform::input::TouchGesture::LongPress {
                x,
                y,
                ..
            }) => {
                let (x, y) = (self.logical(x), self.logical(y));
                let consumed = self.fire_touch_long_press(state, x, y);
                self.response(state, consumed)
            }

            InputEvent::TouchGesture(_)
            | InputEvent::DeviceAdded { .. }
            | InputEvent::DeviceRemoved { .. } => EventResponse::default(),
        }
    }

    fn logical(&self, physical: f64) -> f32 {
        physical as f32 / self.scale_factor()
    }

    fn evdev_button(
        &mut self,
        state: &mut super::InteractionContext,
        button: u32,
        pressed: bool,
    ) -> EventResponse {
        // The tree numbers buttons left, right, middle; the kernel's block
        // runs left, right, middle, side, extra, which lines up.
        let Some(number) = button
            .checked_sub(buttons::BTN_LEFT)
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| *n < 8)
        else {
            return EventResponse::default();
        };

        let (kind, mask) = (
            if pressed {
                PointerEventKind::Down
            } else {
                PointerEventKind::Up
            },
            1 << number,
        );
        if pressed {
            self.buttons_down |= mask;
        } else {
            self.buttons_down &= !mask;
        }

        let event = self.mouse_pointer_event(number);
        let consumed = self.handle_pointer_event(state, event, kind);
        self.response(state, consumed)
    }
}
