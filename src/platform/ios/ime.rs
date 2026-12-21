//! iOS soft-keyboard / IME driver built on `ios-text-input`.
//!
//! Mirrors [`AndroidIme`](crate::platform::android::ime::AndroidIme) and
//! [`WebIme`](crate::web::WebIme): owned by
//! [`Renderer`](crate::backend::Renderer) on `target_os = "ios"`, driven from
//! `dispatch_to_tree` and `apply_platform_output`. Widgets see only Lumina's
//! platform-neutral [`ImeEvent`] and [`KeyEvent`] stream.
//!
//! # Architecture
//!
//! `ios_text_input::EditorState` stores one combined string containing both
//! committed text and any active `compose_region`, whereas Lumina's
//! [`TextField`](crate::text::TextField) holds committed text in its buffer and
//! overlays `ImeEvent::Preedit` at the caret. [`IosImeTranslator`] bridges
//! those two models with the exact same `preedit_range` invariant as
//! `AndroidImeTranslator`:
//!
//! > At every point between events, `TextField.buffer` equals `mirror.text`
//! > with `preedit_range` (when `Some`) excised from `mirror.text`, shifted by
//! > `window_offset` into full-field byte coordinates.
//!
//! The translator is pure Rust with no UIKit dependency so every edit path
//! (typing, CJK marked text with clause selection, `unmarkText`, QuickType
//! `replaceRange`, grapheme `deleteBackward`, Return-key actions, keyboard
//! frame tracking, external focus loss, and surrounding-text sync) is
//! unit-tested on the host.

use std::ops::Range;

use ios_text_input::{
    ContentType, EditorConfig, EditorState, ImeAction as IosImeAction, InputEvent, Rect as IosRect,
};

use crate::api::events::{KeyEvent, Modifiers};
use crate::api::ime::{ImeAction, ImeContentKind, ImeContentType, ImeEvent, ImeSurroundingText};
use crate::api::ime_driver::TextInputEvent;
use crate::api::shortcuts::Key;
use crate::layout::Rect;

/// Maps Lumina's [`ImeContentType`] to `ios-text-input`'s [`EditorConfig`].
pub(crate) fn editor_config_for(content: ImeContentType) -> EditorConfig {
    let content_type = match content.kind {
        ImeContentKind::Text => ContentType::Text,
        ImeContentKind::Password => ContentType::Password,
        ImeContentKind::Number => ContentType::Number,
        ImeContentKind::Phone => ContentType::Phone,
        ImeContentKind::Email => ContentType::Email,
        ImeContentKind::Uri => ContentType::Uri,
    };
    let action = match content.action {
        ImeAction::None => {
            if content.multiline {
                IosImeAction::None
            } else {
                IosImeAction::Done
            }
        }
        ImeAction::Done => IosImeAction::Done,
        ImeAction::Go => IosImeAction::Go,
        ImeAction::Next => IosImeAction::Next,
        ImeAction::Previous => IosImeAction::Previous,
        ImeAction::Search => IosImeAction::Search,
        ImeAction::Send => IosImeAction::Send,
    };
    // Email/URI/Password disable autocorrect to match mobile conventions
    // (Password also forces `isSecureTextEntry = true` inside ios-text-input).
    let autocorrect = matches!(content.kind, ImeContentKind::Text);
    EditorConfig::new()
        .content_type(content_type)
        .action(action)
        .autocorrect(autocorrect)
        .multiline(content.multiline)
}

/// Converts a logical caret [`Rect`] to UIKit view-point coordinates for
/// `ios_text_input::TextInputSession::set_cursor_rect`.
pub(crate) fn logical_rect_to_ios(rect: &Rect) -> IosRect {
    IosRect::new(
        rect.x,
        rect.y,
        rect.x + rect.width.max(1.0),
        rect.y + rect.height.max(1.0),
    )
}

/// Builds a window-local [`EditorState`] from [`ImeSurroundingText`].
pub(crate) fn editor_state_from_surrounding(
    surrounding: Option<&ImeSurroundingText>,
) -> (usize, EditorState) {
    let Some(s) = surrounding else {
        return (0, EditorState::default());
    };
    let start = s.selection.0.saturating_sub(s.offset).min(s.text.len());
    let end = s.selection.1.saturating_sub(s.offset).min(s.text.len());
    let (start, end) = (start.min(end), start.max(end));
    (
        s.offset,
        EditorState {
            text: s.text.clone(),
            selection: start..end,
            compose_region: None,
        },
    )
}

/// Pure state-machine translator from `ios-text-input` [`InputEvent`]s into
/// Lumina [`TextInputEvent`]s, plus live keyboard-occlusion and focus-loss
/// tracking.
#[derive(Debug, Clone)]
pub(crate) struct IosImeTranslator {
    /// Byte offset of `mirror.text` within the focused widget's full text.
    window_offset: usize,
    /// Mirror of `ios-text-input`'s `EditorState`.
    mirror: EditorState,
    /// When `Some(r)`, `mirror.text[r]` currently lives in `TextField.ime.preedit`
    /// rather than in `TextField.buffer`.
    preedit_range: Option<Range<usize>>,
    /// Latest bottom occlusion in logical points reported by UIKit keyboard
    /// frame notifications (`0.0` when hidden).
    keyboard_bottom_inset: f32,
    /// Set when UIKit resigned first responder externally (`InputEvent::FocusLost`).
    external_focus_lost: bool,
}

impl IosImeTranslator {
    /// Creates a translator initialized to the given surrounding-text snapshot.
    pub(crate) fn new(window_offset: usize, initial: EditorState) -> Self {
        Self {
            window_offset,
            mirror: initial,
            preedit_range: None,
            keyboard_bottom_inset: 0.0,
            external_focus_lost: false,
        }
    }

    /// Returns the latest soft-keyboard bottom occlusion in logical points.
    pub(crate) fn keyboard_bottom_inset(&self) -> f32 {
        self.keyboard_bottom_inset
    }

    /// Consumes whether UIKit externally resigned first responder.
    pub(crate) fn take_external_focus_lost(&mut self) -> bool {
        std::mem::take(&mut self.external_focus_lost)
    }

    /// Translates one [`InputEvent`] into ordered Lumina [`TextInputEvent`]s
    /// while advancing the internal mirror.
    pub(crate) fn translate(&mut self, event: &InputEvent) -> Vec<TextInputEvent> {
        let mut out = Vec::new();
        self.translate_into(event, &mut out);
        out
    }

    fn translate_into(&mut self, event: &InputEvent, out: &mut Vec<TextInputEvent>) {
        match event {
            InputEvent::Compose {
                region,
                text,
                selection,
            } => {
                if self.preedit_range.as_ref() == Some(region) {
                    self.mirror.apply(event);
                    self.emit_preedit(region.start, text, selection, out);
                } else {
                    self.flush_preedit(out);
                    let start = self.window_offset + region.start;
                    let end = self.window_offset + region.end;
                    if !region.is_empty() {
                        out.push(TextInputEvent::Ime(ImeEvent::ReplaceRange {
                            range: (start, end),
                            text: String::new(),
                        }));
                    } else if self.mirror.selection.start != region.start
                        || self.mirror.selection.end != region.start
                    {
                        out.push(TextInputEvent::Ime(ImeEvent::SetSelection {
                            anchor: start,
                            focus: start,
                        }));
                    }
                    self.mirror.apply(event);
                    self.emit_preedit(region.start, text, selection, out);
                }
            }
            InputEvent::Commit {
                region,
                text,
                cursor,
            } => {
                if self.preedit_range.as_ref() == Some(region) {
                    self.mirror.apply(event);
                    self.preedit_range = None;
                    out.push(TextInputEvent::Ime(ImeEvent::Commit(text.clone())));
                    let expected_end = region.start + text.len();
                    if *cursor != expected_end {
                        let pos = self.window_offset + *cursor;
                        out.push(TextInputEvent::Ime(ImeEvent::SetSelection {
                            anchor: pos,
                            focus: pos,
                        }));
                    }
                } else {
                    self.flush_preedit(out);
                    let start = self.window_offset + region.start;
                    let end = self.window_offset + region.end;
                    self.mirror.apply(event);
                    if region.is_empty() && text.is_empty() {
                        let pos = self.window_offset + *cursor;
                        out.push(TextInputEvent::Ime(ImeEvent::SetSelection {
                            anchor: pos,
                            focus: pos,
                        }));
                    } else {
                        out.push(TextInputEvent::Ime(ImeEvent::ReplaceRange {
                            range: (start, end),
                            text: text.clone(),
                        }));
                        let expected_end = region.start + text.len();
                        if *cursor != expected_end {
                            let pos = self.window_offset + *cursor;
                            out.push(TextInputEvent::Ime(ImeEvent::SetSelection {
                                anchor: pos,
                                focus: pos,
                            }));
                        }
                    }
                }
            }
            InputEvent::ComposeRegion { region } => {
                if region.is_none() || self.preedit_range.as_ref() != region.as_ref() {
                    self.flush_preedit(out);
                }
                self.mirror.apply(event);
            }
            InputEvent::ReplaceRange { range, text } => {
                self.flush_preedit(out);
                let start = self.window_offset + range.start;
                let end = self.window_offset + range.end;
                self.mirror.apply(event);
                out.push(TextInputEvent::Ime(ImeEvent::ReplaceRange {
                    range: (start, end),
                    text: text.clone(),
                }));
                let after_replace = range.start + text.len();
                if self.mirror.selection.start != after_replace
                    || self.mirror.selection.end != after_replace
                {
                    out.push(TextInputEvent::Ime(ImeEvent::SetSelection {
                        anchor: self.window_offset + self.mirror.selection.start,
                        focus: self.window_offset + self.mirror.selection.end,
                    }));
                }
            }
            InputEvent::SetSelection { .. } => {
                self.flush_preedit(out);
                self.mirror.apply(event);
                out.push(TextInputEvent::Ime(ImeEvent::SetSelection {
                    anchor: self.window_offset + self.mirror.selection.start,
                    focus: self.window_offset + self.mirror.selection.end,
                }));
            }
            InputEvent::Action(action) => match action {
                IosImeAction::Done
                | IosImeAction::Go
                | IosImeAction::Search
                | IosImeAction::Send => {
                    push_key_press(Key::Enter, Modifiers::none(), out);
                }
                IosImeAction::Next => {
                    push_key_press(Key::Tab, Modifiers::none(), out);
                }
                IosImeAction::Previous => {
                    push_key_press(Key::Tab, Modifiers::shift(), out);
                }
                IosImeAction::None | _ => {}
            },
            InputEvent::KeyboardFrameChanged(frame) => {
                self.keyboard_bottom_inset = frame.occluded.map_or(0.0, |r| {
                    let h = r.height();
                    if h.is_finite() && h > 0.0 { h } else { 0.0 }
                });
            }
            InputEvent::FocusLost => {
                self.flush_preedit(out);
                self.keyboard_bottom_inset = 0.0;
                self.external_focus_lost = true;
            }
            _ => {}
        }
    }

    fn emit_preedit(
        &mut self,
        region_start: usize,
        text: &str,
        selection: &Range<usize>,
        out: &mut Vec<TextInputEvent>,
    ) {
        if text.is_empty() {
            self.preedit_range = None;
            out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                text: String::new(),
                cursor: None,
            }));
        } else {
            let new_range = region_start..region_start + text.len();
            let rel_start = selection.start.saturating_sub(region_start).min(text.len());
            let rel_end = selection.end.saturating_sub(region_start).min(text.len());
            self.preedit_range = Some(new_range);
            out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                text: text.to_owned(),
                cursor: Some((rel_start.min(rel_end), rel_start.max(rel_end))),
            }));
        }
    }

    fn flush_preedit(&mut self, out: &mut Vec<TextInputEvent>) {
        if let Some(pr) = self.preedit_range.take() {
            if let Some(text) = self.mirror.text.get(pr) {
                out.push(TextInputEvent::Ime(ImeEvent::Commit(text.to_string())));
            } else {
                out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                    text: String::new(),
                    cursor: None,
                }));
            }
        }
    }

    /// Reconciles an app-side surrounding-text snapshot against the mirror.
    ///
    /// Returns `Some(new_state)` when the widget's committed text or selection
    /// diverged from the mirror (e.g. after programmatic reset, touch-handle
    /// drag, or paste) and must be pushed back to `TextInputSession::set_state`.
    pub(crate) fn sync_from_widget(
        &mut self,
        surrounding: &ImeSurroundingText,
    ) -> Option<EditorState> {
        if self.preedit_range.is_some() {
            return None;
        }
        let (offset, next) = editor_state_from_surrounding(Some(surrounding));
        if offset == self.window_offset
            && next.text == self.mirror.text
            && next.selection == self.mirror.selection
            && self.mirror.compose_region.is_none()
        {
            return None;
        }
        self.window_offset = offset;
        self.mirror = next.clone();
        Some(next)
    }

    #[cfg(test)]
    pub(crate) fn is_composing(&self) -> bool {
        self.preedit_range.is_some()
    }
}

fn push_key_press(key: Key, modifiers: Modifiers, out: &mut Vec<TextInputEvent>) {
    out.push(TextInputEvent::Key(KeyEvent::down(key, modifiers)));
    out.push(TextInputEvent::Key(KeyEvent::up(key, modifiers)));
}

/// Live iOS IME driver owned by [`Renderer`](crate::backend::Renderer).
#[cfg(target_os = "ios")]
pub(crate) struct IosIme {
    session: Option<ios_text_input::TextInputSession>,
    translator: IosImeTranslator,
    content_type: Option<ImeContentType>,
    last_caret: Option<IosRect>,
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

#[cfg(target_os = "ios")]
impl IosIme {
    /// Creates an idle iOS IME driver.
    pub(crate) fn new() -> Self {
        Self {
            session: None,
            translator: IosImeTranslator::new(0, EditorState::default()),
            content_type: None,
            last_caret: None,
            wake: None,
        }
    }

    /// Installs the wake callback invoked whenever UIKit enqueues events, so a
    /// sleeping event loop wakes immediately.
    pub(crate) fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let arc: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(wake);
        if let Some(session) = &self.session {
            let cb = std::sync::Arc::clone(&arc);
            session.set_on_event(move || cb());
        }
        self.wake = Some(arc);
    }

    /// Latest soft-keyboard bottom occlusion in logical points (`0.0` when hidden).
    pub(crate) fn keyboard_bottom_inset(&self) -> f32 {
        self.translator.keyboard_bottom_inset()
    }

    /// Updates the live `TextInputSession` from the latest [`PlatformOutput`].
    pub(crate) fn apply(
        &mut self,
        window: &winit::window::Window,
        output: &crate::api::PlatformOutput,
    ) {
        if !output.ime_allowed {
            if self.session.is_some() {
                tracing::debug!("iOS IME: ime_allowed=false -> ending session");
            }
            self.end_session();
            return;
        }

        let content_type = output.ime_content_type.unwrap_or_default();
        let needs_restart =
            self.session.is_none() || self.content_type != Some(content_type) || output.ime_summon;

        if needs_restart {
            tracing::debug!(
                ?content_type,
                ime_summon = output.ime_summon,
                had_session = self.session.is_some(),
                "iOS IME: starting/restarting TextInputSession"
            );
            self.end_session();
            let config = editor_config_for(content_type);
            let surrounding = if content_type.kind == ImeContentKind::Password {
                None
            } else {
                output.ime_surrounding_text.as_ref()
            };
            let (offset, initial) = editor_state_from_surrounding(surrounding);
            match ios_text_input::TextInputSession::begin(window, config, initial.clone()) {
                Ok(session) => {
                    if let Some(wake) = &self.wake {
                        let cb = std::sync::Arc::clone(wake);
                        session.set_on_event(move || cb());
                    }
                    self.translator = IosImeTranslator::new(offset, initial);
                    self.content_type = Some(content_type);
                    self.last_caret = None;
                    if let Some(rect) = &output.ime_cursor_rect {
                        let ios_rect = logical_rect_to_ios(rect);
                        session.set_cursor_rect(ios_rect);
                        self.last_caret = Some(ios_rect);
                    }
                    self.session = Some(session);
                }
                Err(err) => {
                    tracing::warn!("failed to start iOS text-input session: {err}");
                }
            }
            return;
        }

        if let Some(session) = &self.session {
            if let Some(rect) = &output.ime_cursor_rect {
                let ios_rect = logical_rect_to_ios(rect);
                if self.last_caret != Some(ios_rect) {
                    session.set_cursor_rect(ios_rect);
                    self.last_caret = Some(ios_rect);
                }
            }
            if content_type.kind != ImeContentKind::Password
                && let Some(surrounding) = &output.ime_surrounding_text
                && let Some(next_state) = self.translator.sync_from_widget(surrounding)
            {
                session.set_state(next_state);
            }
        }
    }

    /// Drains pending events from the active session and translates them into
    /// Lumina [`TextInputEvent`]s.
    pub(crate) fn drain_events(&mut self) -> Vec<TextInputEvent> {
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for event in session.events() {
            tracing::debug!(?event, "iOS IME: drained InputEvent");
            out.extend(self.translator.translate(&event));
        }
        if self.translator.take_external_focus_lost() {
            tracing::debug!("iOS IME: external FocusLost -> ending session");
            self.end_session();
        }
        out
    }

    /// Tears down the active text-input session (e.g. on blur, suspend, or
    /// external keyboard dismiss).
    pub(crate) fn end_session(&mut self) {
        if let Some(session) = self.session.take() {
            session.end();
        }
        self.content_type = None;
        self.last_caret = None;
        self.translator = IosImeTranslator::new(0, EditorState::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "text")]
    use crate::text::TextField;
    use ios_text_input::KeyboardFrame;

    #[cfg(feature = "text")]
    fn apply_all(field: &mut TextField, events: &[TextInputEvent]) {
        for ev in events {
            match ev {
                TextInputEvent::Ime(ime) => field.handle_ime(ime),
                TextInputEvent::Key(_) => {}
            }
        }
    }

    #[cfg(feature = "text")]
    #[test]
    fn compose_and_unmark_stream_matches_text_field() {
        let mut field = TextField::new("前");
        field.set_cursor(3);
        let mut tr = IosImeTranslator::new(
            0,
            EditorState {
                text: "前".into(),
                selection: 3..3,
                compose_region: None,
            },
        );

        let e1 = tr.translate(&InputEvent::Compose {
            region: 3..3,
            text: "にほんご".into(),
            selection: 3..9,
        });
        apply_all(&mut field, &e1);
        assert_eq!(field.display_text(), "前にほんご");
        assert_eq!(field.text(), "前");
        assert!(tr.is_composing());

        let e2 = tr.translate(&InputEvent::Compose {
            region: 3..15,
            text: "日本語".into(),
            selection: 12..12,
        });
        apply_all(&mut field, &e2);
        assert_eq!(field.display_text(), "前日本語");

        let e3 = tr.translate(&InputEvent::ComposeRegion { region: None });
        apply_all(&mut field, &e3);
        assert_eq!(field.text(), "前日本語");
        assert!(!field.is_composing());
        assert!(!tr.is_composing());
    }

    #[cfg(feature = "text")]
    #[test]
    fn quicktype_replace_and_delete_backward_match_text_field() {
        let mut field = TextField::new("teh");
        field.set_cursor(3);
        let mut tr = IosImeTranslator::new(
            0,
            EditorState {
                text: "teh".into(),
                selection: 3..3,
                compose_region: None,
            },
        );

        let e1 = tr.translate(&InputEvent::ReplaceRange {
            range: 0..3,
            text: "the".into(),
        });
        apply_all(&mut field, &e1);
        assert_eq!(field.text(), "the");
        assert_eq!(field.cursor(), 3);

        let e2 = tr.translate(&InputEvent::ReplaceRange {
            range: 2..3,
            text: String::new(),
        });
        apply_all(&mut field, &e2);
        assert_eq!(field.text(), "th");
        assert_eq!(field.cursor(), 2);
    }

    #[test]
    fn keyboard_frame_and_focus_lost_update_inset_and_flag() {
        let mut tr = IosImeTranslator::new(0, EditorState::default());
        assert_eq!(tr.keyboard_bottom_inset(), 0.0);

        let _ = tr.translate(&InputEvent::KeyboardFrameChanged(KeyboardFrame {
            occluded: Some(IosRect::new(0.0, 546.0, 402.0, 874.0)),
            animation_duration_secs: 0.25,
        }));
        assert!((tr.keyboard_bottom_inset() - 328.0).abs() < 0.01);

        let _ = tr.translate(&InputEvent::FocusLost);
        assert_eq!(tr.keyboard_bottom_inset(), 0.0);
        assert!(tr.take_external_focus_lost());
        assert!(!tr.take_external_focus_lost());
    }

    #[test]
    fn action_events_translate_to_enter_and_tab_keys() {
        let mut tr = IosImeTranslator::new(0, EditorState::default());
        let search = tr.translate(&InputEvent::Action(IosImeAction::Search));
        assert_eq!(search.len(), 2);
        assert!(matches!(
            search[0],
            TextInputEvent::Key(KeyEvent::Down {
                key: Key::Enter,
                ..
            })
        ));

        let next = tr.translate(&InputEvent::Action(IosImeAction::Next));
        assert_eq!(next.len(), 2);
        assert!(matches!(
            next[0],
            TextInputEvent::Key(KeyEvent::Down {
                key: Key::Tab,
                modifiers,
            }) if modifiers == Modifiers::none()
        ));
    }

    #[test]
    fn editor_config_maps_content_types_and_multiline_actions() {
        let pw = editor_config_for(ImeContentType::new(ImeContentKind::Password));
        assert_eq!(pw.content_type, ContentType::Password);
        assert!(!pw.autocorrect);
        assert!(!pw.multiline);

        let notes = editor_config_for(ImeContentType::new(ImeContentKind::Text).multiline());
        assert_eq!(notes.content_type, ContentType::Text);
        assert!(notes.autocorrect);
        assert!(notes.multiline);
        assert_eq!(notes.action, IosImeAction::None);
    }

    #[test]
    fn logical_rect_to_ios_preserves_logical_points() {
        let rect = Rect::new(10.0, 20.0, 2.0, 18.0);
        assert_eq!(
            logical_rect_to_ios(&rect),
            IosRect::new(10.0, 20.0, 12.0, 38.0)
        );
    }

    #[test]
    fn surrounding_text_window_and_sync_from_widget_round_trip() {
        let surrounding = ImeSurroundingText {
            offset: 10,
            text: "hello".into(),
            selection: (15, 15),
        };
        let (offset, initial) = editor_state_from_surrounding(Some(&surrounding));
        assert_eq!(offset, 10);
        assert_eq!(initial.selection, 5..5);

        let mut tr = IosImeTranslator::new(offset, initial);
        assert!(tr.sync_from_widget(&surrounding).is_none());

        let updated = ImeSurroundingText {
            offset: 10,
            text: "world".into(),
            selection: (12, 15),
        };
        let pushed = tr
            .sync_from_widget(&updated)
            .expect("diverged widget state should sync back to iOS IME");
        assert_eq!(pushed.text, "world");
        assert_eq!(pushed.selection, 2..5);
        assert!(tr.sync_from_widget(&updated).is_none());
    }
}
