//! Android soft-keyboard / IME driver built on `android-text-input`.
//!
//! Mirrors [`WebIme`](crate::web::WebIme): owned by
//! [`Renderer`](crate::backend::Renderer) on `target_os = "android"`, driven
//! from `dispatch_to_tree` and `apply_platform_output`. Widgets see only
//! Lumina's platform-neutral [`ImeEvent`] and [`KeyEvent`] stream.
//!
//! # Architecture
//!
//! `android_text_input::EditorState` stores one combined string containing both
//! committed text and any active `compose_region`, whereas Lumina's
//! [`TextField`](crate::text::TextField) holds committed text in its buffer and
//! overlays `ImeEvent::Preedit` at the caret. [`AndroidImeTranslator`] bridges
//! those two models with an explicit `preedit_range` invariant:
//!
//! > At every point between events, `TextField.buffer` equals `mirror.text`
//! > with `preedit_range` (when `Some`) excised from `mirror.text`, shifted by
//! > `window_offset` into full-field byte coordinates.
//!
//! The translator is pure Rust with no JNI dependency so every edit path
//! (typing, composing, `setComposingRegion` re-edit, `finishComposingText`,
//! autocorrect batches, `deleteSurroundingText`, actions, raw keys, and
//! surrounding-text sync) is unit-tested on the host.

use std::ops::Range;

use android_text_input::{
    ContentType, EditorConfig, EditorState, ImeAction as AndroidImeAction, InputEvent,
    Key as AndroidKey, Rect as AndroidRect,
};

use crate::api::events::{KeyEvent, Modifiers};
use crate::api::ime::{ImeAction, ImeContentKind, ImeContentType, ImeEvent, ImeSurroundingText};
use crate::api::ime_driver::TextInputEvent;
use crate::api::shortcuts::Key;
use crate::layout::Rect;

/// Maps Lumina's [`ImeContentType`] to `android-text-input`'s [`EditorConfig`].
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
                AndroidImeAction::None
            } else {
                AndroidImeAction::Done
            }
        }
        ImeAction::Done => AndroidImeAction::Done,
        ImeAction::Go => AndroidImeAction::Go,
        ImeAction::Next => AndroidImeAction::Next,
        ImeAction::Previous => AndroidImeAction::Previous,
        ImeAction::Search => AndroidImeAction::Search,
        ImeAction::Send => AndroidImeAction::Send,
    };
    // Email/URI/Password disable autocorrect to match mobile conventions
    // (password also forces NO_SUGGESTIONS inside android-text-input).
    let autocorrect = matches!(content.kind, ImeContentKind::Text);
    EditorConfig::new()
        .content_type(content_type)
        .action(action)
        .autocorrect(autocorrect)
        .multiline(content.multiline)
}

/// Converts a logical caret [`Rect`] to physical surface pixel coordinates for
/// `android_text_input::TextInputSession::set_cursor_rect`.
pub(crate) fn logical_rect_to_android(rect: &Rect, scale_factor: f32) -> AndroidRect {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    AndroidRect {
        left: rect.x * scale,
        top: rect.y * scale,
        right: (rect.x + rect.width) * scale,
        bottom: (rect.y + rect.height) * scale,
    }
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

/// Pure state-machine translator from `android-text-input` [`InputEvent`]s into
/// Lumina [`TextInputEvent`]s.
#[derive(Debug, Clone)]
pub(crate) struct AndroidImeTranslator {
    /// Byte offset of `mirror.text` within the focused widget's full text.
    window_offset: usize,
    /// Mirror of `android-text-input`'s `EditorState`.
    mirror: EditorState,
    /// When `Some(r)`, `mirror.text[r]` currently lives in `TextField.ime.preedit`
    /// rather than in `TextField.buffer`.
    preedit_range: Option<Range<usize>>,
}

impl AndroidImeTranslator {
    /// Creates a translator initialized to the given surrounding-text snapshot.
    pub(crate) fn new(window_offset: usize, initial: EditorState) -> Self {
        Self {
            window_offset,
            mirror: initial,
            preedit_range: None,
        }
    }

    /// Translates one [`InputEvent`] (flattening batches) into ordered Lumina
    /// [`TextInputEvent`]s while advancing the internal mirror.
    pub(crate) fn translate(&mut self, event: &InputEvent) -> Vec<TextInputEvent> {
        let mut out = Vec::new();
        self.translate_into(event, &mut out);
        out
    }

    fn translate_into(&mut self, event: &InputEvent, out: &mut Vec<TextInputEvent>) {
        match event {
            InputEvent::Batch(events) => {
                for inner in events {
                    self.translate_into(inner, out);
                }
            }
            InputEvent::Compose {
                region,
                text,
                cursor,
            } => {
                if self.preedit_range.as_ref() == Some(region) {
                    // Updating the active preedit in place: committed buffer is unchanged.
                    self.mirror.apply(event);
                    if text.is_empty() {
                        self.preedit_range = None;
                        out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                            text: String::new(),
                            cursor: None,
                        }));
                    } else {
                        let new_range = region.start..region.start + text.len();
                        let rel = cursor.saturating_sub(region.start).min(text.len());
                        self.preedit_range = Some(new_range);
                        out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                            text: text.clone(),
                            cursor: Some((rel, rel)),
                        }));
                    }
                } else {
                    // Starting a new composition, replacing a selection, or
                    // replacing an existing committed word (e.g. after
                    // `setComposingRegion`). Flush any stale preedit so
                    // `region` is directly in committed-buffer coordinates.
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
                    if text.is_empty() {
                        self.preedit_range = None;
                        out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                            text: String::new(),
                            cursor: None,
                        }));
                    } else {
                        let new_range = region.start..region.start + text.len();
                        let rel = cursor.saturating_sub(region.start).min(text.len());
                        self.preedit_range = Some(new_range);
                        out.push(TextInputEvent::Ime(ImeEvent::Preedit {
                            text: text.clone(),
                            cursor: Some((rel, rel)),
                        }));
                    }
                }
            }
            InputEvent::Commit {
                region,
                text,
                cursor,
            } => {
                if self.preedit_range.as_ref() == Some(region) {
                    // Finalizing the active preedit: `Commit` inserts at the
                    // caret (which stands at `region.start`) and clears preedit.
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
                        // No-op commit, only move cursor if needed.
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
                    // `finishComposingText` (`None`) finalizes any active
                    // preedit into the committed buffer. Re-marking an already
                    // committed region leaves the text in the buffer until an
                    // actual edit arrives, so aborting/finishing is a zero-undo
                    // no-op.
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
                // `TextField::replace_range` places the caret at `start + text.len()`.
                // If the edit happened after the caret (e.g. `deleteSurroundingText(0, 1)`),
                // restore the mirror's selection explicitly.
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
            InputEvent::KeyEvent { key, pressed } => {
                if let Some(mapped) = map_android_key(*key) {
                    let key_ev = if *pressed {
                        KeyEvent::down(mapped, Modifiers::none())
                    } else {
                        KeyEvent::up(mapped, Modifiers::none())
                    };
                    out.push(TextInputEvent::Key(key_ev));
                }
            }
            InputEvent::Action(action) => match action {
                AndroidImeAction::Done
                | AndroidImeAction::Go
                | AndroidImeAction::Search
                | AndroidImeAction::Send => {
                    push_key_press(Key::Enter, Modifiers::none(), out);
                }
                AndroidImeAction::Next => {
                    push_key_press(Key::Tab, Modifiers::none(), out);
                }
                AndroidImeAction::Previous => {
                    push_key_press(Key::Tab, Modifiers::shift(), out);
                }
                AndroidImeAction::None | _ => {}
            },
            _ => {}
        }
    }

    /// Commits any active preedit into the widget's committed buffer so that
    /// `TextField.buffer == mirror.text` and `preedit_range == None`.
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
    /// diverged from the mirror (e.g. after a `KeyEvent::Backspace`, Reset
    /// button, touch-handle drag, or clipboard paste) and must be pushed back
    /// to `TextInputSession::set_state`. Returns `None` while composing (so we
    /// never stomp active composition) or when already in sync.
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

    /// Returns whether the translator currently has an active preedit overlay.
    #[cfg(test)]
    pub(crate) fn is_composing(&self) -> bool {
        self.preedit_range.is_some()
    }
}

fn map_android_key(key: AndroidKey) -> Option<Key> {
    match key {
        AndroidKey::Backspace => Some(Key::Backspace),
        AndroidKey::Delete => Some(Key::Delete),
        AndroidKey::Enter => Some(Key::Enter),
        AndroidKey::Tab => Some(Key::Tab),
        AndroidKey::Left => Some(Key::Left),
        AndroidKey::Right => Some(Key::Right),
        AndroidKey::Up => Some(Key::Up),
        AndroidKey::Down => Some(Key::Down),
        AndroidKey::Other(_) | _ => None,
    }
}

fn push_key_press(key: Key, modifiers: Modifiers, out: &mut Vec<TextInputEvent>) {
    out.push(TextInputEvent::Key(KeyEvent::down(key, modifiers)));
    out.push(TextInputEvent::Key(KeyEvent::up(key, modifiers)));
}

/// Live Android IME driver owned by [`Renderer`](crate::backend::Renderer).
#[cfg(target_os = "android")]
pub(crate) struct AndroidIme {
    app: winit::platform::android::activity::AndroidApp,
    session: Option<android_text_input::TextInputSession>,
    translator: AndroidImeTranslator,
    content_type: Option<ImeContentType>,
    last_caret: Option<AndroidRect>,
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

#[cfg(target_os = "android")]
impl AndroidIme {
    /// Creates an idle Android IME driver bound to the activity's `AndroidApp`.
    pub(crate) fn new(app: winit::platform::android::activity::AndroidApp) -> Self {
        Self {
            app,
            session: None,
            translator: AndroidImeTranslator::new(0, EditorState::default()),
            content_type: None,
            last_caret: None,
            wake: None,
        }
    }

    /// Installs the wake callback invoked whenever Android's IME enqueues
    /// events, so a sleeping event loop wakes immediately.
    pub(crate) fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let arc: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(wake);
        if let Some(session) = &self.session {
            let cb = std::sync::Arc::clone(&arc);
            session.set_on_event(move || cb());
        }
        self.wake = Some(arc);
    }

    /// Updates the live `TextInputSession` from the latest [`PlatformOutput`].
    pub(crate) fn apply(&mut self, output: &crate::api::PlatformOutput, scale_factor: f32) {
        if !output.ime_allowed {
            self.end_session();
            return;
        }

        let content_type = output.ime_content_type.unwrap_or_default();
        let needs_restart =
            self.session.is_none() || self.content_type != Some(content_type) || output.ime_summon;

        if needs_restart {
            self.end_session();
            let config = editor_config_for(content_type);
            let surrounding = if content_type.kind == ImeContentKind::Password {
                None
            } else {
                output.ime_surrounding_text.as_ref()
            };
            let (offset, initial) = editor_state_from_surrounding(surrounding);
            match android_text_input::TextInputSession::begin(&self.app, config, initial.clone()) {
                Ok(session) => {
                    if let Some(wake) = &self.wake {
                        let cb = std::sync::Arc::clone(wake);
                        session.set_on_event(move || cb());
                    }
                    self.translator = AndroidImeTranslator::new(offset, initial);
                    self.content_type = Some(content_type);
                    self.last_caret = None;
                    if let Some(rect) = &output.ime_cursor_rect {
                        let physical = logical_rect_to_android(rect, scale_factor);
                        session.set_cursor_rect(physical);
                        self.last_caret = Some(physical);
                    }
                    self.session = Some(session);
                }
                Err(err) => {
                    tracing::warn!("failed to start Android text-input session: {err}");
                }
            }
            return;
        }

        if let Some(session) = &self.session {
            if let Some(rect) = &output.ime_cursor_rect {
                let physical = logical_rect_to_android(rect, scale_factor);
                if self.last_caret != Some(physical) {
                    session.set_cursor_rect(physical);
                    self.last_caret = Some(physical);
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
            out.extend(self.translator.translate(&event));
        }
        out
    }

    /// Tears down the active text-input session (e.g. on blur or suspend).
    pub(crate) fn end_session(&mut self) {
        if let Some(session) = self.session.take() {
            session.end();
        }
        self.content_type = None;
        self.last_caret = None;
        self.translator = AndroidImeTranslator::new(0, EditorState::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "text")]
    use crate::text::TextField;

    #[cfg(feature = "text")]
    fn apply_all(field: &mut TextField, events: &[TextInputEvent]) {
        for ev in events {
            match ev {
                TextInputEvent::Ime(ime) => field.handle_ime(ime),
                TextInputEvent::Key(KeyEvent::Down { key, .. }) => match key {
                    Key::Backspace => {
                        field.delete_backward();
                    }
                    Key::Delete => {
                        field.delete_forward();
                    }
                    _ => {}
                },
                TextInputEvent::Key(_) => {}
            }
        }
    }

    #[cfg(feature = "text")]
    #[test]
    fn compose_and_commit_stream_matches_text_field() {
        let mut field = TextField::new("Ada ");
        field.set_cursor(4);
        let mut tr = AndroidImeTranslator::new(
            0,
            EditorState {
                text: "Ada ".into(),
                selection: 4..4,
                compose_region: None,
            },
        );

        let e1 = tr.translate(&InputEvent::Compose {
            region: 4..4,
            text: "L".into(),
            cursor: 5,
        });
        apply_all(&mut field, &e1);
        assert_eq!(field.display_text(), "Ada L");
        assert_eq!(field.text(), "Ada ");
        assert!(tr.is_composing());

        let e2 = tr.translate(&InputEvent::Compose {
            region: 4..5,
            text: "Love".into(),
            cursor: 8,
        });
        apply_all(&mut field, &e2);
        assert_eq!(field.display_text(), "Ada Love");
        assert_eq!(field.text(), "Ada ");

        let e3 = tr.translate(&InputEvent::Commit {
            region: 4..8,
            text: "Lovelace ".into(),
            cursor: 13,
        });
        apply_all(&mut field, &e3);
        assert_eq!(field.text(), "Ada Lovelace ");
        assert_eq!(field.display_text(), "Ada Lovelace ");
        assert!(!field.is_composing());
        assert!(!tr.is_composing());
    }

    #[cfg(feature = "text")]
    #[test]
    fn compose_region_reedit_replaces_existing_committed_word_without_duplicating() {
        let mut field = TextField::new("Ada Lovelace");
        field.set_cursor(12);
        let mut tr = AndroidImeTranslator::new(
            0,
            EditorState {
                text: "Ada Lovelace".into(),
                selection: 12..12,
                compose_region: None,
            },
        );

        // Gboard marks existing word "Lovelace" (4..12) as composing.
        let e1 = tr.translate(&InputEvent::ComposeRegion {
            region: Some(4..12),
        });
        apply_all(&mut field, &e1);
        assert_eq!(field.text(), "Ada Lovelace");

        // Gboard edits it to "Loveless" as composing text.
        let e2 = tr.translate(&InputEvent::Compose {
            region: 4..12,
            text: "Loveless".into(),
            cursor: 12,
        });
        apply_all(&mut field, &e2);
        assert_eq!(field.text(), "Ada ");
        assert_eq!(field.display_text(), "Ada Loveless");

        // Gboard finishes composing without calling commitText.
        let e3 = tr.translate(&InputEvent::ComposeRegion { region: None });
        apply_all(&mut field, &e3);
        assert_eq!(field.text(), "Ada Loveless");
        assert!(!field.is_composing());
    }

    #[cfg(feature = "text")]
    #[test]
    fn autocorrect_batch_replaces_word_and_inserts_space() {
        let mut field = TextField::new("teh");
        field.set_cursor(3);
        let mut tr = AndroidImeTranslator::new(
            0,
            EditorState {
                text: "teh".into(),
                selection: 3..3,
                compose_region: None,
            },
        );

        let batch = InputEvent::Batch(vec![
            InputEvent::ReplaceRange {
                range: 0..3,
                text: String::new(),
            },
            InputEvent::Commit {
                region: 0..0,
                text: "the ".into(),
                cursor: 4,
            },
        ]);
        let events = tr.translate(&batch);
        apply_all(&mut field, &events);
        assert_eq!(field.text(), "the ");
        assert_eq!(field.cursor(), 4);
    }

    #[cfg(feature = "text")]
    #[test]
    fn delete_surrounding_after_cursor_preserves_cursor_position() {
        let mut field = TextField::new("abcd");
        field.set_cursor(1);
        let mut tr = AndroidImeTranslator::new(
            0,
            EditorState {
                text: "abcd".into(),
                selection: 1..1,
                compose_region: None,
            },
        );

        // Delete "bc" (1..3) after cursor at 1.
        let events = tr.translate(&InputEvent::ReplaceRange {
            range: 1..3,
            text: String::new(),
        });
        apply_all(&mut field, &events);
        assert_eq!(field.text(), "ad");
        assert_eq!(field.cursor(), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn windowed_surrounding_text_offsets_round_trip() {
        let mut field = TextField::new("0123456789hello");
        field.set_cursor(15);
        // Window starts at byte 10 ("hello").
        let surrounding = ImeSurroundingText {
            offset: 10,
            text: "hello".into(),
            selection: (15, 15),
        };
        let (offset, initial) = editor_state_from_surrounding(Some(&surrounding));
        assert_eq!(offset, 10);
        assert_eq!(initial.selection, 5..5);

        let mut tr = AndroidImeTranslator::new(offset, initial);
        let events = tr.translate(&InputEvent::Commit {
            region: 0..5,
            text: "world".into(),
            cursor: 5,
        });
        apply_all(&mut field, &events);
        assert_eq!(field.text(), "0123456789world");
    }

    #[cfg(feature = "text")]
    #[test]
    fn sync_from_widget_skips_unchanged_and_pushes_after_backspace() {
        let mut field = TextField::new("abc");
        field.set_cursor(3);
        let mut tr = AndroidImeTranslator::new(
            0,
            EditorState {
                text: "abc".into(),
                selection: 3..3,
                compose_region: None,
            },
        );

        let unchanged = ImeSurroundingText {
            offset: 0,
            text: "abc".into(),
            selection: (3, 3),
        };
        assert!(tr.sync_from_widget(&unchanged).is_none());

        // Raw Backspace key event edits TextField without changing mirror.
        let events = tr.translate(&InputEvent::KeyEvent {
            key: AndroidKey::Backspace,
            pressed: true,
        });
        apply_all(&mut field, &events);
        assert_eq!(field.text(), "ab");

        let updated = ImeSurroundingText {
            offset: 0,
            text: "ab".into(),
            selection: (2, 2),
        };
        let pushed = tr
            .sync_from_widget(&updated)
            .expect("diverged widget state should push back to IME");
        assert_eq!(pushed.text, "ab");
        assert_eq!(pushed.selection, 2..2);
    }

    #[test]
    fn action_events_translate_to_enter_and_tab_keys() {
        let mut tr = AndroidImeTranslator::new(0, EditorState::default());
        let done = tr.translate(&InputEvent::Action(AndroidImeAction::Done));
        assert_eq!(done.len(), 2);
        assert!(matches!(
            done[0],
            TextInputEvent::Key(KeyEvent::Down {
                key: Key::Enter,
                ..
            })
        ));

        let prev = tr.translate(&InputEvent::Action(AndroidImeAction::Previous));
        assert_eq!(prev.len(), 2);
        assert!(matches!(
            prev[0],
            TextInputEvent::Key(KeyEvent::Down {
                key: Key::Tab,
                modifiers,
            }) if modifiers == Modifiers::shift()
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
        assert_eq!(notes.action, AndroidImeAction::None);

        let email = editor_config_for(
            ImeContentType::new(ImeContentKind::Email).with_action(ImeAction::Next),
        );
        assert_eq!(email.content_type, ContentType::Email);
        assert!(!email.autocorrect);
        assert_eq!(email.action, AndroidImeAction::Next);
    }

    #[test]
    fn logical_rect_to_android_scales_into_physical_pixels() {
        let rect = Rect::new(10.0, 20.0, 2.0, 18.0);
        let physical = logical_rect_to_android(&rect, 3.0);
        assert_eq!(
            physical,
            AndroidRect {
                left: 30.0,
                top: 60.0,
                right: 36.0,
                bottom: 114.0,
            }
        );
        // Invalid scale falls back to 1.0 instead of NaN/zeroing.
        let fallback = logical_rect_to_android(&rect, 0.0);
        assert_eq!(fallback.left, 10.0);
        assert_eq!(fallback.bottom, 38.0);
    }
}
