//! Rich Text Editor Demo
//!
//! Showcases Lumina's native-quality text editing features:
//! - Hit-testing: Click to position cursor
//! - Selection: Drag to select, double-click for word, triple-click for line
//! - Platform-aware navigation: Uses native keyboard conventions per OS
//! - Rich text: Bold, italic, colored spans
//! - Middle truncation: File paths with "…" in the middle
//! - **ScrollView Integration**: Text clipping in scrollable containers
//!
//! Controls:
//!   Mouse:
//!     Click         - Position cursor
//!     Double-click  - Select word
//!     Triple-click  - Select line
//!     Drag          - Select range
//!     Scroll        - Scroll text in scrollable sample
//!
//!   Keyboard (platform-aware):
//!     Left/Right         - Move cursor by character
//!     Up/Down            - Move cursor by line (preserves X position)
//!     Home/End           - Move to line start/end
//!     Shift+Arrow        - Extend selection
//!     Cmd+A (macOS)      - Select all
//!     Ctrl+A (Linux/Win) - Select all
//!
//!   Clipboard (platform-aware):
//!     Cmd+C / Ctrl+C     - Copy selection
//!     Cmd+X / Ctrl+X     - Cut selection
//!     Cmd+V / Ctrl+V     - Paste from clipboard
//!
//!   Undo/Redo (platform-aware):
//!     Cmd+Z / Ctrl+Z           - Undo
//!     Cmd+Shift+Z / Ctrl+Y     - Redo
//!
//!   Word Movement (platform-specific):
//!     macOS:   Option+Left/Right
//!     Linux:   Ctrl+Left/Right
//!
//!   Line Movement (platform-specific):
//!     macOS:   Cmd+Left/Right (also Home/End)
//!     Linux:   Home/End
//!
//!   Document Start/End:
//!     macOS:   Cmd+Up/Down
//!     Linux:   Ctrl+Home/End
//!
//!   General:
//!     Tab / Shift+Tab         - Cycle through text samples
//!     Escape / Cmd+Q / Ctrl+Q - Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use web_time::Instant;

use lumina::api::AlignItems;
use lumina::api::shortcuts::Key;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::{RenderError, Renderer};
use lumina::layout::ViewTree;
use lumina::text::{
    DeleteText, InsertText, ReplaceSelection, SelectionGranularity, TextCursor, TextEditAction,
    TextSelection, UndoManager, expand_selection, match_text_edit_action, next_grapheme, next_word,
    prev_grapheme, prev_word,
};
// Platform key conversions (From<KeyCode> for Key, From<ModifiersState> for Modifiers)
// are implemented in lumina.
use lumina::api::events::Modifiers;
use lumina::{
    Clipboard, Color, ImeEvent, Quad, Radius, RichText, Space, SpanStyle, StyledSpan, TextOverflow,
    TextSpan, TextTier, View,
};

use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};

const WINDOW_WIDTH: u32 = 1000;
const WINDOW_HEIGHT: u32 = 700;

// Text area dimensions. Layout positions it: its card is the last view in
// `build_ui`'s column, so it sits below the header however tall that is.
const TEXT_AREA_WIDTH: f32 = 880.0;
const TEXT_AREA_HEIGHT: f32 = 300.0;
/// Space between the card's edge and the text area inside it.
const TEXT_AREA_INSET: f32 = 20.0;
const TEXT_AREA_KEY: &str = "text-area";

/// Where layout put the text area: the top-left of its text, in window
/// coordinates.
#[derive(Clone, Copy)]
struct TextArea {
    x: f32,
    y: f32,
}

// ============================================================================
// Sample Text Content
// ============================================================================

#[derive(Clone)]
enum TextSample {
    Plain(&'static str),
    Rich(RichText),
    Code(&'static str),
    FilePath(&'static str),
    /// Scrollable text that demonstrates clipping
    Scrollable(&'static str),
}

/// Lightweight live Rust syntax highlighter producing [`StyledSpan`] ranges
/// for the Code sample so editing preserves highlighting under the caret.
fn highlight_rust_code(source: &str) -> Vec<StyledSpan> {
    let keyword_color = Color::srgba(0.8, 0.5, 0.9, 1.0);
    let func_color = Color::srgba(0.4, 0.75, 1.0, 1.0);
    let string_color = Color::srgba(0.55, 0.9, 0.6, 1.0);
    let comment_color = Color::srgba(0.55, 0.6, 0.68, 1.0);
    let number_color = Color::srgba(1.0, 0.72, 0.42, 1.0);
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut spans = Vec::new();

    while i < len {
        // Line comment
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            spans.push(StyledSpan::new(
                start..i,
                SpanStyle::new().color(comment_color).italic(),
            ));
            continue;
        }
        // Double-quoted string literal
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                let ch = bytes[i];
                i += 1;
                if ch == b'"' {
                    break;
                }
            }
            spans.push(StyledSpan::color(start..i, string_color));
            continue;
        }
        // Number literal
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            spans.push(StyledSpan::color(start..i, number_color));
            continue;
        }
        // Identifier / keyword / macro
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &source[start..i];
            if i < len && bytes[i] == b'!' {
                i += 1;
                spans.push(StyledSpan::color(start..i, func_color));
            } else if matches!(
                ident,
                "fn" | "let"
                    | "mut"
                    | "pub"
                    | "struct"
                    | "enum"
                    | "impl"
                    | "if"
                    | "else"
                    | "for"
                    | "in"
                    | "while"
                    | "match"
                    | "return"
                    | "use"
                    | "const"
                    | "true"
                    | "false"
            ) {
                spans.push(StyledSpan::new(
                    start..i,
                    SpanStyle::new().color(keyword_color).bold(),
                ));
            } else if i < len && bytes[i] == b'(' {
                spans.push(StyledSpan::color(start..i, func_color));
            }
            continue;
        }
        i += 1;
    }

    spans
}

fn get_samples() -> Vec<(&'static str, TextSample)> {
    vec![
        (
            "Plain Text - Click to position cursor, drag to select",
            TextSample::Plain(
                "The quick brown fox jumps over the lazy dog. This sentence contains every letter \
                 of the alphabet and is commonly used for typography testing.\n\n\
                 Double-click to select a word. Triple-click to select the entire line. \
                 Use arrow keys to navigate, Option+Arrow (macOS) / Ctrl+Arrow (Linux/Win) \
                 for word-by-word movement, and Cmd+Arrow or Home/End for line start/end.",
            ),
        ),
        (
            "Rich Text - Mixed styles with bold, italic, and colors",
            TextSample::Rich(
                RichText::new()
                    .text("Welcome to ")
                    .bold("Lumina")
                    .text("! This is a ")
                    .italic("rich text")
                    .text(" demo with ")
                    .colored("colored", Color::srgba(0.4, 0.7, 1.0, 1.0))
                    .text(" spans.\n\n")
                    .text("You can combine ")
                    .push(TextSpan::new("bold and italic").style(SpanStyle::new().bold().italic()))
                    .text(" together, or use ")
                    .push(
                        TextSpan::new("custom colors")
                            .style(SpanStyle::new().color(Color::srgba(1.0, 0.5, 0.3, 1.0))),
                    )
                    .text(" for emphasis.\n\n")
                    .text("The text cursor and selection work across all styled spans."),
            ),
        ),
        (
            "File Paths - Edit path to see live middle truncation",
            TextSample::FilePath(
                "/Users/developer/Projects/lumina-ui-framework/src/components/text/rich_text_editor.rs",
            ),
        ),
        (
            "Code Sample - Syntax-highlighted code",
            TextSample::Code(
                "fn main() {\n    // Edit this code to see live syntax highlighting\n    let message = \"Hello, World!\";\n    let count = 42;\n    println!(\"{message} ({count})\");\n}",
            ),
        ),
        (
            "Scrollable Text - Tests clipping in scroll container",
            TextSample::Scrollable(
                "Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod \
                 tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, \
                 quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.\n\n\
                 Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore \
                 eu fugiat nulla pariatur. Excepteur sint occaecat cupidatat non proident, sunt \
                 in culpa qui officia deserunt mollit anim id est laborum.\n\n\
                 Curabitur pretium tincidunt lacus. Nulla gravida orci a odio. Nullam varius, \
                 turpis et commodo pharetra, est eros bibendum elit, nec luctus magna felis \
                 sollicitudin mauris. Integer in mauris eu nibh euismod gravida.\n\n\
                 Duis ac tellus et risus vulputate vehicula. Donec lobortis risus a elit. \
                 Etiam tempor. Ut ullamcorper, ligula eu tempor congue, eros est euismod turpis, \
                 id tincidunt sapien risus a quam. Maecenas fermentum consequat mi.\n\n\
                 Donec fermentum. Pellentesque malesuada nulla a mi. Duis sapien sem, aliquet \
                 sed, vulputate eget, feugiat non, justo. Sed in libero ut nibh placerat accumsan.\n\n\
                 Proin faucibus arcu quis ante. In consectetuer turpis ut velit. Nulla sit amet \
                 est. Praesent metus tellus, elementum eu, semper a, adipiscing nec, purus.\n\n\
                 Scroll with mouse wheel or trackpad to see text clipping in action. \
                 Selection and cursor should clip at the container boundaries.",
            ),
        ),
    ]
}

// ============================================================================
// Editor State
// ============================================================================

struct EditorState {
    /// Current sample index
    sample_index: usize,
    /// The plain text content for hit-testing
    plain_text: String,
    /// Styled spans over `plain_text` for Rich samples (empty for plain samples;
    /// Code samples re-highlight dynamically from `plain_text`).
    static_spans: Vec<StyledSpan>,
    /// Current selection (anchor and active cursor position)
    selection: TextSelection,
    /// Whether we're currently dragging to select
    is_dragging: bool,
    /// Click count for double/triple click detection
    click_count: u32,
    /// Last click time for multi-click detection
    last_click_time: Instant,
    /// Last click position for multi-click detection
    last_click_pos: (f32, f32),
    /// Keyboard modifiers state
    modifiers: ModifiersState,
    /// Scroll offset for scrollable text samples
    scroll_offset: f32,
    /// Total content height for scrollable samples
    content_height: f32,
    /// Preferred X position for vertical cursor movement.
    /// This is the "remembered" X position when moving up/down through lines.
    preferred_x: Option<f32>,
    /// Undo manager for tracking text changes
    undo: UndoManager,
    /// Timestamp of last cursor/text activity — cursor stays solid for
    /// one blink cycle after this, then resumes blinking.
    last_activity: Instant,
    /// Active IME composition text inserted temporarily at `selection.active`.
    preedit: Option<String>,
    /// Caret byte range `(start, end)` within `preedit`.
    preedit_cursor: Option<(usize, usize)>,
}

impl EditorState {
    fn new() -> Self {
        let samples = get_samples();
        let (plain_text, static_spans) = match &samples[0].1 {
            TextSample::Plain(s)
            | TextSample::Code(s)
            | TextSample::FilePath(s)
            | TextSample::Scrollable(s) => (s.to_string(), Vec::new()),
            TextSample::Rich(r) => r.to_text_and_spans(),
        };

        Self {
            sample_index: 0,
            plain_text,
            static_spans,
            selection: TextSelection::cursor(0),
            is_dragging: false,
            click_count: 0,
            last_click_time: Instant::now(),
            last_click_pos: (0.0, 0.0),
            modifiers: ModifiersState::empty(),
            scroll_offset: 0.0,
            content_height: 0.0,
            preferred_x: None,
            undo: UndoManager::new(100),
            last_activity: Instant::now(),
            preedit: None,
            preedit_cursor: None,
        }
    }

    fn is_composing(&self) -> bool {
        self.preedit.is_some()
    }

    fn current_spans(&self) -> Vec<StyledSpan> {
        match self.current_sample() {
            TextSample::Rich(_) => self.static_spans.clone(),
            TextSample::Code(_) => highlight_rust_code(&self.plain_text),
            TextSample::Plain(_) | TextSample::FilePath(_) | TextSample::Scrollable(_) => {
                Vec::new()
            }
        }
    }

    fn current_sample(&self) -> TextSample {
        get_samples()[self.sample_index].1.clone()
    }

    fn current_title(&self) -> &'static str {
        get_samples()[self.sample_index].0
    }

    fn switch_sample(&mut self, index: usize) {
        let samples = get_samples();
        self.sample_index = index % samples.len();
        let (plain_text, static_spans) = match &samples[self.sample_index].1 {
            TextSample::Plain(s)
            | TextSample::Code(s)
            | TextSample::FilePath(s)
            | TextSample::Scrollable(s) => (s.to_string(), Vec::new()),
            TextSample::Rich(r) => r.to_text_and_spans(),
        };
        self.plain_text = plain_text;
        self.static_spans = static_spans;
        self.selection = TextSelection::cursor(0);
        self.is_dragging = false;
        self.scroll_offset = 0.0;
        self.preferred_x = None;
        self.undo.clear();
        self.last_activity = Instant::now();
    }

    fn next_sample(&mut self) {
        let len = get_samples().len();
        self.switch_sample((self.sample_index + 1) % len);
    }

    fn prev_sample(&mut self) {
        let len = get_samples().len();
        self.switch_sample((self.sample_index + len - 1) % len);
    }

    /// Shifts, clamps, or drops rich-text spans after replacing `start..end`
    /// with `inserted_len` bytes so formatting stays anchored to its text.
    fn adjust_spans(&mut self, start: usize, end: usize, inserted_len: usize) {
        if self.static_spans.is_empty() {
            return;
        }
        let deleted_len = end.saturating_sub(start);
        self.static_spans.retain_mut(|span| {
            if span.range.end <= start {
                return true;
            }
            if span.range.start >= end {
                span.range.start = span.range.start - deleted_len + inserted_len;
                span.range.end = span.range.end - deleted_len + inserted_len;
                return true;
            }
            let new_start = if span.range.start < start {
                span.range.start
            } else {
                start + inserted_len
            };
            let new_end = if span.range.end <= end {
                start
            } else {
                span.range.end - deleted_len + inserted_len
            };
            span.range = new_start..new_end;
            span.range.start < span.range.end
        });
    }

    /// Adjusts `static_spans` by inferring the single changed byte range
    /// between `before` and `after` (used after `UndoManager::undo`/`redo`).
    fn adjust_spans_from_diff(&mut self, before: &str, after: &str) {
        if self.static_spans.is_empty() || before == after {
            return;
        }
        let prefix = before
            .char_indices()
            .zip(after.char_indices())
            .take_while(|((_, a), (_, b))| a == b)
            .last()
            .map(|((i, c), _)| i + c.len_utf8())
            .unwrap_or(0);
        let before_tail = &before[prefix..];
        let after_tail = &after[prefix..];
        let suffix: usize = before_tail
            .chars()
            .rev()
            .zip(after_tail.chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        let end = before.len() - suffix;
        let inserted_len = after.len() - prefix - suffix;
        self.adjust_spans(prefix, end, inserted_len);
    }

    /// Returns true if current sample is scrollable
    fn is_scrollable(&self) -> bool {
        matches!(self.current_sample(), TextSample::Scrollable(_))
    }

    /// Handle scroll input, clamping to valid range
    fn handle_scroll(&mut self, delta_y: f32) {
        if !self.is_scrollable() {
            return;
        }
        let max_scroll = (self.content_height - TEXT_AREA_HEIGHT).max(0.0);
        self.scroll_offset = (self.scroll_offset - delta_y).clamp(0.0, max_scroll);
    }

    fn handle_click(&mut self, x: f32, y: f32, cursor: TextCursor) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time).as_millis();
        let distance =
            ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

        // Detect multi-click (within 500ms and 5 pixels)
        if elapsed < 500 && distance < 5.0 {
            self.click_count = (self.click_count % 3) + 1;
        } else {
            self.click_count = 1;
        }

        self.last_click_time = now;
        self.last_click_pos = (x, y);
        self.last_activity = now;

        // Clear preferred_x on click - user is explicitly positioning cursor
        self.preferred_x = None;

        let index = cursor.index;

        match self.click_count {
            1 => {
                // Single click - position cursor
                if self.modifiers.shift_key() {
                    // Shift+click extends selection
                    self.selection.active = index;
                } else {
                    self.selection = TextSelection::cursor(index);
                }
                self.is_dragging = true;
            }
            2 => {
                // Double click - select word
                let (start, end) =
                    expand_selection(&self.plain_text, index, SelectionGranularity::Word);
                self.selection = TextSelection::new(start, end);
            }
            3 => {
                // Triple click - select line
                let (start, end) =
                    expand_selection(&self.plain_text, index, SelectionGranularity::Line);
                self.selection = TextSelection::new(start, end);
            }
            _ => {}
        }
    }

    fn handle_drag(&mut self, cursor: Option<TextCursor>) {
        if self.is_dragging {
            let index = cursor.map(|c| c.index).unwrap_or(self.selection.active);
            self.selection.active = index;
        }
    }

    fn handle_release(&mut self) {
        self.is_dragging = false;
    }

    fn move_cursor(&mut self, direction: CursorMove, extend_selection: bool) {
        let new_pos = match direction {
            CursorMove::Left => prev_grapheme(&self.plain_text, self.selection.active),
            CursorMove::Right => next_grapheme(&self.plain_text, self.selection.active),
            CursorMove::WordLeft => prev_word(&self.plain_text, self.selection.active),
            CursorMove::WordRight => next_word(&self.plain_text, self.selection.active),
            CursorMove::LineStart => {
                let (start, _) = expand_selection(
                    &self.plain_text,
                    self.selection.active,
                    SelectionGranularity::Line,
                );
                start
            }
            CursorMove::LineEnd => {
                let (_, end) = expand_selection(
                    &self.plain_text,
                    self.selection.active,
                    SelectionGranularity::Line,
                );
                end
            }
            // Up/Down are handled separately in the keyboard handler
            // because they require TextRenderer access
            CursorMove::Up | CursorMove::Down => return,
        };

        // Clear preferred_x on horizontal movement - user is explicitly
        // changing their horizontal position
        self.preferred_x = None;

        if extend_selection {
            self.selection.active = new_pos;
        } else {
            self.selection = TextSelection::cursor(new_pos);
        }
        self.last_activity = Instant::now();
    }

    /// Moves the cursor vertically, maintaining horizontal position affinity.
    /// Returns the new cursor position, or None if movement not possible.
    fn move_cursor_vertical(&mut self, new_index: usize, extend_selection: bool) {
        if extend_selection {
            self.selection.active = new_index;
        } else {
            self.selection = TextSelection::cursor(new_index);
        }
        self.last_activity = Instant::now();
        // Note: preferred_x is NOT cleared here - it's preserved for subsequent
        // vertical movements and only cleared by horizontal movements or clicks
    }
}

#[derive(Clone, Copy)]
enum CursorMove {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
}

// ============================================================================
// UI Building
// ============================================================================

fn build_ui(state: &EditorState, w: f32, _h: f32) -> View {
    View::new()
        .with_style(|s| {
            s.width(w)
                .column()
                .align(AlignItems::Center)
                .padding(Space::Xl)
                .gap(Space::Lg)
        })
        // Header
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(Space::Sm))
                .child(
                    View::new()
                        .text("Rich Text Editor Demo")
                        .text_tier(TextTier::Title)
                        .text_color(Color::WHITE),
                )
                .child(
                    View::new()
                        .text("Native-quality text editing with hit-testing, selection, and rich text")
                        .text_tier(TextTier::Caption)
                        .text_color(Color::srgba(0.7, 0.7, 0.8, 1.0)),
                ),
        )
        // Sample title
        .child(
            View::new()
                .text(state.current_title())
                .text_tier(TextTier::Heading)
                .text_color(Color::srgba(0.5, 0.8, 1.0, 1.0)),
        )
        // Instructions
        .child(
            View::new()
                .with_style(|s| s.column().align(AlignItems::Center).gap(Space::Xs))
                .child(
                    View::new()
                        .text("Type to edit | Click/drag/double/triple-click to select | Arrows, Option/Ctrl+Arrows, Home/End")
                        .text_tier(TextTier::Caption)
                        .text_color(Color::srgba(0.55, 0.55, 0.65, 1.0)),
                )
                .child(
                    View::new()
                        .text("Cmd/Ctrl+C/X/V: Copy/Cut/Paste | Cmd/Ctrl+Z: Undo/Redo | Tab/Shift+Tab: Samples | Scroll (Sample 5) | Esc/Cmd+Q: Quit")
                        .text_tier(TextTier::Caption)
                        .text_color(Color::srgba(0.55, 0.55, 0.65, 1.0)),
                ),
        )
        // The editor's card; `draw` puts the text, selection and caret in it.
        .child(View::new().key(TEXT_AREA_KEY).with_style(|s| {
            s.width(TEXT_AREA_WIDTH + 2.0 * TEXT_AREA_INSET)
                .height(TEXT_AREA_HEIGHT + 2.0 * TEXT_AREA_INSET)
                .background(Color::srgba(0.12, 0.12, 0.16, 1.0))
                .corner_radius(Radius::Xl)
                .border(1.0, Color::srgba(0.25, 0.25, 0.3, 1.0))
        }))
}

fn build_selection_quads(selection_rects: &[(f32, f32, f32, f32)], area: TextArea) -> Vec<Quad> {
    selection_rects
        .iter()
        .map(|(x, y, w, h)| {
            Quad::new()
                .at(area.x + x, area.y + y)
                .size(*w, *h)
                .color(Color::srgba(0.3, 0.5, 0.8, 0.4))
        })
        .collect()
}

fn cursor_blink_alpha(last_activity: Instant) -> f32 {
    let elapsed_ms = last_activity.elapsed().as_millis() as u64;
    const BLINK_MS: u64 = 500;
    const IDLE_STOP_MS: u64 = 5000;
    // Blink cleanly for 5s after activity, then settle solid so idle drops to 0% GPU.
    if !(BLINK_MS..IDLE_STOP_MS).contains(&elapsed_ms)
        || ((elapsed_ms - BLINK_MS) / BLINK_MS).is_multiple_of(2)
    {
        1.0
    } else {
        0.0
    }
}

fn build_cursor_quad(
    cursor_pos: Option<(f32, f32, f32)>,
    last_activity: Instant,
    area: TextArea,
) -> Option<Quad> {
    const CARET_WIDTH: f32 = 2.0;
    const CARET_PADDING: f32 = 1.0;
    cursor_pos.map(|(x, y, height)| {
        let alpha = cursor_blink_alpha(last_activity);
        Quad::new()
            .at(area.x + x - CARET_WIDTH / 2.0, area.y + y - CARET_PADDING)
            .size(CARET_WIDTH, height + 2.0 * CARET_PADDING)
            .corner_radius(CARET_WIDTH / 2.0)
            .color(Color::srgba(0.4, 0.8, 1.0, alpha))
    })
}

// ============================================================================
// Clipping Helpers for ScrollView Integration
// ============================================================================

/// Clips a rectangle to visible bounds, returning None if fully clipped.
/// Input: (x, y, w, h) in local coordinates, scroll_offset, and clip_height.
/// Output: Option<(x, y, w, h)> in local coordinates after clipping.
fn clip_rect_to_bounds(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scroll_offset: f32,
    clip_height: f32,
) -> Option<(f32, f32, f32, f32)> {
    // Adjust y position by scroll offset
    let adjusted_y = y - scroll_offset;

    // Rect bounds
    let rect_top = adjusted_y;
    let rect_bottom = adjusted_y + h;

    // Clip bounds (0 to clip_height in local space)
    let clip_top = 0.0;
    let clip_bottom = clip_height;

    // Check if completely outside clip bounds
    if rect_bottom <= clip_top || rect_top >= clip_bottom {
        return None;
    }

    // Calculate clipped bounds
    let clipped_top = rect_top.max(clip_top);
    let clipped_bottom = rect_bottom.min(clip_bottom);
    let clipped_height = clipped_bottom - clipped_top;

    if clipped_height <= 0.0 {
        return None;
    }

    Some((x, clipped_top, w, clipped_height))
}

/// Build selection quads with scroll offset and clipping applied.
fn build_selection_quads_clipped(
    selection_rects: &[(f32, f32, f32, f32)],
    scroll_offset: f32,
    area: TextArea,
) -> Vec<Quad> {
    selection_rects
        .iter()
        .filter_map(|(x, y, w, h)| {
            clip_rect_to_bounds(*x, *y, *w, *h, scroll_offset, TEXT_AREA_HEIGHT).map(
                |(cx, cy, cw, ch)| {
                    Quad::new()
                        .at(area.x + cx, area.y + cy)
                        .size(cw, ch)
                        .color(Color::srgba(0.3, 0.5, 0.8, 0.4))
                },
            )
        })
        .collect()
}

/// Build cursor quad with scroll offset and clipping applied.
fn build_cursor_quad_clipped(
    cursor_pos: Option<(f32, f32, f32)>,
    last_activity: Instant,
    scroll_offset: f32,
    area: TextArea,
) -> Option<Quad> {
    const CARET_WIDTH: f32 = 2.0;
    const CARET_PADDING: f32 = 1.0;
    cursor_pos.and_then(|(x, y, height)| {
        let padded_h = height + 2.0 * CARET_PADDING;
        clip_rect_to_bounds(
            x - CARET_WIDTH / 2.0,
            y - CARET_PADDING,
            CARET_WIDTH,
            padded_h,
            scroll_offset,
            TEXT_AREA_HEIGHT,
        )
        .map(|(cx, cy, cw, ch)| {
            let alpha = cursor_blink_alpha(last_activity);
            Quad::new()
                .at(area.x + cx, area.y + cy)
                .size(cw, ch)
                .corner_radius(CARET_WIDTH / 2.0)
                .color(Color::srgba(0.4, 0.8, 1.0, alpha))
        })
    })
}

/// Build scroll indicator showing current scroll position.
fn build_scroll_indicator(scroll_offset: f32, content_height: f32, area: TextArea) -> Option<Quad> {
    if content_height <= TEXT_AREA_HEIGHT {
        return None; // No scrollbar needed
    }

    let scrollbar_width = 6.0;
    let margin = 4.0;

    // Calculate thumb position and size
    let visible_ratio = TEXT_AREA_HEIGHT / content_height;
    let thumb_height = (TEXT_AREA_HEIGHT * visible_ratio).max(30.0);
    let scroll_ratio = scroll_offset / (content_height - TEXT_AREA_HEIGHT);
    let thumb_y = scroll_ratio * (TEXT_AREA_HEIGHT - thumb_height);

    Some(
        Quad::new()
            .at(
                area.x + TEXT_AREA_WIDTH - scrollbar_width - margin,
                area.y + thumb_y,
            )
            .size(scrollbar_width, thumb_height)
            .color(Color::srgba(0.4, 0.4, 0.5, 0.6))
            .corner_radius(scrollbar_width / 2.0),
    )
}

fn build_file_path_preview(path: &str, max_width: f32) -> View {
    View::new()
        .with_style(|s| s.width(max_width).column().gap(Space::Md))
        .child(
            View::new()
                .text("Middle-truncated preview (fits in 400px — edit path above to test):")
                .text_tier(TextTier::Caption)
                .text_color(Color::srgba(0.55, 0.55, 0.65, 1.0)),
        )
        .child(
            View::new()
                .with_style(|s| s.width(400.0))
                .text(path)
                .text_tier(TextTier::Body)
                .text_color(Color::srgba(0.6, 0.9, 0.6, 1.0))
                .text_overflow(TextOverflow::MiddleEllipsis),
        )
}

fn build_stats_view(state: &EditorState) -> View {
    let selection_info = if state.selection.is_cursor() {
        format!("Cursor at byte {}", state.selection.active)
    } else {
        let selected_chars = state
            .plain_text
            .get(state.selection.start()..state.selection.end())
            .map(|s| s.chars().count())
            .unwrap_or(0);
        format!(
            "Selected bytes {}..{} ({} chars)",
            state.selection.start(),
            state.selection.end(),
            selected_chars
        )
    };

    // Undo/redo status indicator
    let undo_status = format!(
        "Undo: {} | Redo: {}",
        if state.undo.can_undo() {
            format!("{}", state.undo.undo_count())
        } else {
            "—".to_string()
        },
        if state.undo.can_redo() {
            format!("{}", state.undo.redo_count())
        } else {
            "—".to_string()
        }
    );

    View::new()
        .with_style(|s| s.row().gap(Space::Xxl).margin_top(20.0))
        .child(
            View::new()
                .text(&selection_info)
                .text_tier(TextTier::Caption)
                .text_color(Color::srgba(0.5, 0.5, 0.6, 1.0)),
        )
        .child(
            View::new()
                .text(format!("Text length: {} bytes", state.plain_text.len()))
                .text_tier(TextTier::Caption)
                .text_color(Color::srgba(0.5, 0.5, 0.6, 1.0)),
        )
        .child(
            View::new()
                .text(&undo_status)
                .text_tier(TextTier::Caption)
                .text_color(Color::srgba(0.6, 0.7, 0.9, 1.0)),
        )
}

// ============================================================================
// Application
// ============================================================================

struct RichTextEditorApp {
    state: EditorState,
    cursor_pos: (f32, f32),
    /// System clipboard for copy/paste operations
    clipboard: Option<Clipboard>,
    /// Feedback message to show (e.g., "Copied!")
    feedback_message: Option<(String, Instant)>,
    /// Persistent root ViewTree for `App::view_tree()`.
    tree: Option<ViewTree>,
    /// Persistent ViewTree for the bottom stats bar.
    stats_tree: Option<ViewTree>,
    /// Persistent ViewTree for the middle-truncated path preview.
    path_tree: Option<ViewTree>,
    /// Where the last layout pass put the text area.
    text_area: Option<TextArea>,
    /// Tracks whether `window.set_ime_allowed(true)` has been called.
    ime_enabled: bool,
}

impl RichTextEditorApp {
    fn new() -> Self {
        // Try to create clipboard, but continue if it fails (e.g., headless mode)
        let clipboard = Clipboard::new().ok();
        if clipboard.is_none() {
            eprintln!("Warning: Could not initialize clipboard");
        }

        Self {
            state: EditorState::new(),
            cursor_pos: (0.0, 0.0),
            clipboard,
            feedback_message: None,
            tree: None,
            stats_tree: None,
            path_tree: None,
            text_area: None,
            ime_enabled: false,
        }
    }

    fn sync_ui_layout(&mut self, renderer: &mut Renderer, width: f32, height: f32) {
        let ui = build_ui(&self.state, width, height);
        let tree = self.tree.get_or_insert_with(|| {
            ViewTree::new(build_ui(&self.state, width, height)).expect("failed to create view tree")
        });
        let _ = tree.set_root(ui);
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("compositor should have text support");
        tree.compute_layout_with_text(width, height, text_renderer)
            .expect("layout computation failed");
        let (_, card) = tree
            .view_by_key(TEXT_AREA_KEY)
            .expect("build_ui lays out the text area");
        self.text_area = Some(TextArea {
            x: card.x + TEXT_AREA_INSET,
            y: card.y + TEXT_AREA_INSET,
        });
    }

    fn update_ime_cursor_area(&self, renderer: &mut Renderer, window: &winit::window::Window) {
        let Some(area) = self.text_area else {
            return;
        };
        let max_width = if self.state.is_scrollable() {
            TEXT_AREA_WIDTH - 20.0
        } else {
            TEXT_AREA_WIDTH
        };
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");

        let cursor_pos = if let Some(ref preedit) = self.state.preedit {
            let (buffer, preedit_start, _end) = text_renderer.create_buffer_with_preedit_and_width(
                &self.state.plain_text,
                self.state.selection.active,
                preedit,
                16.0,
                24.0,
                max_width,
            );
            let preedit_cursor = self
                .state
                .preedit_cursor
                .unwrap_or((preedit.len(), preedit.len()));
            text_renderer.get_preedit_cursor_pos(&buffer, preedit_start, preedit_cursor)
        } else {
            let spans = self.state.current_spans();
            let buffer = text_renderer.create_buffer_with_spans(
                &self.state.plain_text,
                &spans,
                16.0,
                24.0,
                Some(max_width),
            );
            text_renderer.get_cursor_pos(&buffer, self.state.selection.active)
        };

        if let Some((cx, cy, h)) = cursor_pos {
            let scroll_y = if self.state.is_scrollable() {
                self.state.scroll_offset
            } else {
                0.0
            };
            let wx = area.x + cx;
            let wy = (area.y + cy - scroll_y).clamp(area.y, area.y + TEXT_AREA_HEIGHT - h);
            window.set_ime_cursor_area(
                LogicalPosition::new(wx, wy),
                LogicalSize::new(1.0, h.max(1.0)),
            );
        }
    }

    /// Deletes byte range `start..end` with undo support and span adjustment.
    fn delete_range(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        let mut cursor = start;
        let old = self.state.plain_text[start..end].to_string();
        let cmd = DeleteText::new(start, end, &old);
        self.state
            .undo
            .execute(cmd, &mut self.state.plain_text, &mut cursor);
        self.state.adjust_spans(start, end, 0);
        self.state.selection = TextSelection::cursor(start);
        self.state.preferred_x = None;
        self.state.last_activity = Instant::now();
    }

    /// Copy selected text to clipboard.
    fn copy_selection(&mut self) {
        if !self.state.selection.is_selection() {
            return;
        }

        let Some(clipboard) = &mut self.clipboard else {
            return;
        };

        let selected =
            &self.state.plain_text[self.state.selection.start()..self.state.selection.end()];
        if let Err(e) = clipboard.set_text(selected) {
            eprintln!("Copy failed: {}", e);
        } else {
            self.feedback_message = Some(("Copied!".to_string(), Instant::now()));
            println!("Copied: {:?}", selected);
        }
    }

    /// Cut selected text to clipboard.
    fn cut_selection(&mut self) {
        if !self.state.selection.is_selection() {
            return;
        }

        let Some(clipboard) = &mut self.clipboard else {
            return;
        };

        let start = self.state.selection.start();
        let end = self.state.selection.end();
        let selected = self.state.plain_text[start..end].to_string();

        if let Err(e) = clipboard.set_text(&selected) {
            eprintln!("Cut failed: {}", e);
        } else {
            // Delete the selected text with undo support
            self.delete_range(start, end);
            self.feedback_message = Some(("Cut!".to_string(), Instant::now()));
            println!("Cut: {:?}", selected);
        }
    }

    /// Undo the last edit.
    fn undo(&mut self) {
        let before = self.state.plain_text.clone();
        let mut cursor = self.state.selection.active;
        if self
            .state
            .undo
            .undo(&mut self.state.plain_text, &mut cursor)
        {
            let after = self.state.plain_text.clone();
            self.state.adjust_spans_from_diff(&before, &after);
            self.state.selection = TextSelection::cursor(cursor);
            self.state.preferred_x = None;
            self.feedback_message = Some(("Undo".to_string(), Instant::now()));
            println!("Undo");
        }
    }

    /// Redo the last undone edit.
    fn redo(&mut self) {
        let before = self.state.plain_text.clone();
        let mut cursor = self.state.selection.active;
        if self
            .state
            .undo
            .redo(&mut self.state.plain_text, &mut cursor)
        {
            let after = self.state.plain_text.clone();
            self.state.adjust_spans_from_diff(&before, &after);
            self.state.selection = TextSelection::cursor(cursor);
            self.state.preferred_x = None;
            self.feedback_message = Some(("Redo".to_string(), Instant::now()));
            println!("Redo");
        }
    }

    /// Paste text from clipboard at cursor position.
    fn paste_from_clipboard(&mut self) {
        let Some(clipboard) = &mut self.clipboard else {
            return;
        };

        match clipboard.get_text() {
            Ok(text) => {
                let char_count = text.chars().count();
                self.insert_text(&text);
                self.feedback_message = Some(("Pasted!".to_string(), Instant::now()));
                println!("Pasted {} chars", char_count);
            }
            Err(e) => {
                eprintln!("Paste failed: {}", e);
            }
        }
    }

    fn insert_text(&mut self, text: &str) {
        let mut cursor = self.state.selection.active;
        if self.state.selection.is_selection() {
            let start = self.state.selection.start();
            let end = self.state.selection.end();
            let old = self.state.plain_text[start..end].to_string();
            let cmd = ReplaceSelection::new(start, end, old, text);
            self.state
                .undo
                .execute(cmd, &mut self.state.plain_text, &mut cursor);
            self.state.adjust_spans(start, end, text.len());
        } else {
            let insert_at = cursor;
            let cmd = InsertText::new(insert_at, text);
            self.state
                .undo
                .execute(cmd, &mut self.state.plain_text, &mut cursor);
            self.state.adjust_spans(insert_at, insert_at, text.len());
        }
        self.state.selection = TextSelection::cursor(cursor);
        self.state.preferred_x = None;
        self.state.last_activity = Instant::now();
    }

    fn draw(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let time = frame.time;
        let (w, h) = (frame.width, frame.height);

        let renderer = &mut *frame.renderer;
        self.sync_ui_layout(renderer, w, h);
        let area = self.text_area.expect("sync_ui_layout populates text_area");
        let tree = self.tree.as_ref().expect("sync_ui_layout populates tree");

        let ui_quads = tree.generate_quads();
        let positioned_text = tree.generate_positioned_text(None);

        renderer
            .compositor_mut()
            .queue_positioned_text(positioned_text.to_vec());

        // Build background
        let mut all_quads = vec![
            // Main background gradient
            Quad::new()
                .at(0.0, 0.0)
                .size(w, h)
                .gradient(
                    Color::srgba(0.06, 0.06, 0.1, 1.0),
                    Color::srgba(0.1, 0.08, 0.12, 1.0),
                )
                .gradient_angle_degrees(135.0),
        ];

        // Add UI quads
        all_quads.extend(ui_quads);

        // Now handle sample-specific rendering
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("compositor should have text support");

        if let Some(ref preedit) = self.state.preedit {
            let max_width = if self.state.is_scrollable() {
                TEXT_AREA_WIDTH - 20.0
            } else {
                TEXT_AREA_WIDTH
            };
            let cursor = self.state.selection.active.min(self.state.plain_text.len());
            let mut composed = String::with_capacity(self.state.plain_text.len() + preedit.len());
            composed.push_str(&self.state.plain_text[..cursor]);
            composed.push_str(preedit);
            composed.push_str(&self.state.plain_text[cursor..]);

            let (buffer, preedit_start, preedit_end) = text_renderer
                .create_buffer_with_preedit_and_width(
                    &self.state.plain_text,
                    cursor,
                    preedit,
                    16.0,
                    24.0,
                    max_width,
                );
            if self.state.is_scrollable() {
                let visual_lines = buffer.layout_runs().count().max(1);
                self.state.content_height = visual_lines as f32 * 24.0;
                let max_scroll = (self.state.content_height - TEXT_AREA_HEIGHT).max(0.0);
                self.state.scroll_offset = self.state.scroll_offset.clamp(0.0, max_scroll);
            }
            let scroll_y = if self.state.is_scrollable() {
                self.state.scroll_offset
            } else {
                0.0
            };

            let underlines = text_renderer.get_preedit_underline_rects(
                &buffer,
                preedit_start,
                preedit_end,
                2.0,
                1.5,
            );
            for (ux, uy, uw, uh) in underlines {
                if let Some((cx, cy, cw, ch)) =
                    clip_rect_to_bounds(ux, uy, uw, uh, scroll_y, TEXT_AREA_HEIGHT)
                {
                    all_quads.push(
                        Quad::new()
                            .at(area.x + cx, area.y + cy)
                            .size(cw, ch)
                            .color(Color::srgba(0.4, 0.7, 1.0, 0.9)),
                    );
                }
            }

            let preedit_cursor = self
                .state
                .preedit_cursor
                .unwrap_or((preedit.len(), preedit.len()));
            let cursor_pos =
                text_renderer.get_preedit_cursor_pos(&buffer, preedit_start, preedit_cursor);
            if let Some(cursor_quad) =
                build_cursor_quad_clipped(cursor_pos, self.state.last_activity, scroll_y, area)
            {
                all_quads.push(cursor_quad);
            }

            let clip_h = if matches!(self.state.current_sample(), TextSample::FilePath(_)) {
                115.0
            } else {
                TEXT_AREA_HEIGHT
            };
            renderer
                .compositor_mut()
                .text(&composed)
                .at(area.x, area.y - scroll_y)
                .size(16.0)
                .line_height(24.0)
                .max_width(max_width)
                .color(Color::srgba(0.95, 0.95, 1.0, 1.0))
                .clip_bounds(area.x, area.y, TEXT_AREA_WIDTH, clip_h)
                .queue();
        } else {
            match self.state.current_sample() {
                TextSample::Plain(_) | TextSample::Rich(_) | TextSample::Code(_) => {
                    let spans = self.state.current_spans();
                    // Create buffer for the text - MUST match the displayed text's max_width & spans
                    let buffer = text_renderer.create_buffer_with_spans(
                        &self.state.plain_text,
                        &spans,
                        16.0,
                        24.0,
                        Some(TEXT_AREA_WIDTH),
                    );

                    // Get selection rectangles
                    if self.state.selection.is_selection() {
                        let rects = text_renderer.get_selection_rects(
                            &buffer,
                            self.state.selection.start(),
                            self.state.selection.end(),
                        );
                        all_quads.extend(build_selection_quads(&rects, area));
                    }

                    // Get cursor position
                    let cursor_pos =
                        text_renderer.get_cursor_pos(&buffer, self.state.selection.active);
                    if let Some(cursor_quad) =
                        build_cursor_quad(cursor_pos, self.state.last_activity, area)
                    {
                        all_quads.push(cursor_quad);
                    }

                    // Queue the text with its styled spans
                    renderer
                        .compositor_mut()
                        .text(&self.state.plain_text)
                        .spans(spans)
                        .at(area.x, area.y)
                        .size(16.0)
                        .line_height(24.0)
                        .max_width(TEXT_AREA_WIDTH)
                        .color(Color::srgba(0.9, 0.9, 0.95, 1.0))
                        .queue();
                }
                TextSample::FilePath(_) => {
                    // Editable path in the top half of the card, with a live
                    // middle-truncated 400px preview underneath.
                    let buffer = text_renderer.create_buffer_with_width(
                        &self.state.plain_text,
                        16.0,
                        24.0,
                        TEXT_AREA_WIDTH,
                    );

                    if self.state.selection.is_selection() {
                        let rects = text_renderer.get_selection_rects(
                            &buffer,
                            self.state.selection.start(),
                            self.state.selection.end(),
                        );
                        all_quads.extend(build_selection_quads(&rects, area));
                    }

                    let cursor_pos =
                        text_renderer.get_cursor_pos(&buffer, self.state.selection.active);
                    if let Some(cursor_quad) =
                        build_cursor_quad(cursor_pos, self.state.last_activity, area)
                    {
                        all_quads.push(cursor_quad);
                    }

                    renderer
                        .compositor_mut()
                        .text(&self.state.plain_text)
                        .at(area.x, area.y)
                        .size(16.0)
                        .line_height(24.0)
                        .max_width(TEXT_AREA_WIDTH)
                        .color(Color::srgba(0.9, 0.9, 0.95, 1.0))
                        .clip_bounds(area.x, area.y, TEXT_AREA_WIDTH, 115.0)
                        .queue();

                    // Divider between editable path and live middle-truncated preview
                    all_quads.push(
                        Quad::new()
                            .at(area.x, area.y + 128.0)
                            .size(TEXT_AREA_WIDTH, 1.0)
                            .color(Color::srgba(0.25, 0.25, 0.32, 1.0)),
                    );

                    let preview_y = area.y + 148.0;
                    let path_ui = build_file_path_preview(&self.state.plain_text, TEXT_AREA_WIDTH);
                    let path_tree = self.path_tree.get_or_insert_with(|| {
                        ViewTree::new(build_file_path_preview(
                            &self.state.plain_text,
                            TEXT_AREA_WIDTH,
                        ))
                        .expect("failed to create path view tree")
                    });
                    let _ = path_tree.set_root(path_ui);

                    let text_renderer = renderer
                        .compositor_mut()
                        .text_renderer_mut()
                        .expect("text renderer");
                    path_tree
                        .compute_layout_with_text(
                            TEXT_AREA_WIDTH,
                            TEXT_AREA_HEIGHT - 148.0,
                            text_renderer,
                        )
                        .expect("path layout failed");

                    let path_quads = path_tree.generate_quads();
                    let path_text = path_tree.generate_positioned_text(None);

                    for quad in path_quads {
                        let (x, y) = (quad.position[0], quad.position[1]);
                        all_quads.push(quad.at(area.x + x, preview_y + y));
                    }

                    renderer.compositor_mut().queue_positioned_text_offset(
                        path_text.to_vec(),
                        area.x,
                        preview_y,
                    );
                }
                TextSample::Scrollable(_) => {
                    // ScrollView Integration - Text with clipping
                    let text_renderer = renderer
                        .compositor_mut()
                        .text_renderer_mut()
                        .expect("text renderer");

                    // Create buffer to measure content height
                    let buffer = text_renderer.create_buffer_with_width(
                        &self.state.plain_text,
                        16.0,
                        24.0,
                        TEXT_AREA_WIDTH - 20.0, // Leave room for scrollbar
                    );

                    // Count wrapped visual lines rather than logical paragraphs so
                    // the scroll range and scrollbar thumb match rendered height.
                    let visual_lines = buffer.layout_runs().count().max(1);
                    self.state.content_height = visual_lines as f32 * 24.0;
                    let max_scroll = (self.state.content_height - TEXT_AREA_HEIGHT).max(0.0);
                    self.state.scroll_offset = self.state.scroll_offset.clamp(0.0, max_scroll);

                    // Get selection rectangles (in content space, before scroll)
                    if self.state.selection.is_selection() {
                        let rects = text_renderer.get_selection_rects(
                            &buffer,
                            self.state.selection.start(),
                            self.state.selection.end(),
                        );
                        // Apply scroll offset and clipping
                        all_quads.extend(build_selection_quads_clipped(
                            &rects,
                            self.state.scroll_offset,
                            area,
                        ));
                    }

                    // Get cursor position (in content space, before scroll)
                    let cursor_pos =
                        text_renderer.get_cursor_pos(&buffer, self.state.selection.active);
                    // Apply scroll offset and clipping
                    if let Some(cursor_quad) = build_cursor_quad_clipped(
                        cursor_pos,
                        self.state.last_activity,
                        self.state.scroll_offset,
                        area,
                    ) {
                        all_quads.push(cursor_quad);
                    }

                    // Add scroll indicator
                    if let Some(scrollbar) = build_scroll_indicator(
                        self.state.scroll_offset,
                        self.state.content_height,
                        area,
                    ) {
                        all_quads.push(scrollbar);
                    }

                    // Queue text with scroll offset and clip bounds for proper clipping
                    renderer
                        .compositor_mut()
                        .text(&self.state.plain_text)
                        .at(area.x, area.y - self.state.scroll_offset)
                        .size(16.0)
                        .line_height(24.0)
                        .max_width(TEXT_AREA_WIDTH - 20.0)
                        .color(Color::srgba(0.9, 0.9, 0.95, 1.0))
                        .clip_bounds(area.x, area.y, TEXT_AREA_WIDTH, TEXT_AREA_HEIGHT)
                        .queue();
                }
            }
        }

        // Build and render stats
        let stats_ui = build_stats_view(&self.state);
        let stats_tree = self.stats_tree.get_or_insert_with(|| {
            ViewTree::new(build_stats_view(&self.state)).expect("failed to create stats view tree")
        });
        let _ = stats_tree.set_root(stats_ui);

        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        stats_tree
            .compute_layout_with_text(w, 100.0, text_renderer)
            .expect("stats layout failed");

        let stats_quads = stats_tree.generate_quads();
        let stats_text = stats_tree.generate_positioned_text(None);

        // Offset stats to bottom of text area
        for quad in stats_quads {
            let (x, y) = (quad.position[0], quad.position[1]);
            all_quads.push(quad.at(area.x + x, area.y + TEXT_AREA_HEIGHT + y));
        }

        renderer.compositor_mut().queue_positioned_text_offset(
            stats_text.to_vec(),
            area.x,
            area.y + TEXT_AREA_HEIGHT,
        );

        // Show clipboard feedback message (fades out after 1 second)
        if let Some((ref message, ref start)) = self.feedback_message {
            let elapsed = start.elapsed().as_secs_f32();
            if elapsed < 1.0 {
                let alpha = (1.0 - elapsed).clamp(0.0, 1.0);

                // Feedback pill background
                let pill_width = 100.0;
                let pill_height = 36.0;
                let pill_x = w / 2.0 - pill_width / 2.0;
                let pill_y = area.y - 60.0;

                all_quads.push(
                    Quad::new()
                        .at(pill_x, pill_y)
                        .size(pill_width, pill_height)
                        .color(Color::srgba(0.2, 0.6, 0.4, alpha * 0.9))
                        .corner_radius(pill_height / 2.0),
                );

                // Queue feedback text
                renderer
                    .compositor_mut()
                    .text(message)
                    .at(pill_x + pill_width / 2.0 - 25.0, pill_y + 10.0)
                    .size(14.0)
                    .line_height(18.0)
                    .color(Color::srgba(1.0, 1.0, 1.0, alpha))
                    .queue();
            } else {
                // Clear the message after it's faded out
                self.feedback_message = None;
            }
        }

        // Render frame
        renderer
            .frame(
                wgpu::Color {
                    r: 0.06,
                    g: 0.06,
                    b: 0.1,
                    a: 1.0,
                },
                time,
            )?
            .quads(&all_quads)
            .present()?;
        Ok(())
    }

    /// Handles vertical cursor movement (Up/Down arrows).
    /// Uses the ergonomic convenience methods that handle buffer creation internally.
    fn handle_vertical_cursor_move(
        &mut self,
        direction: CursorMove,
        extend_selection: bool,
        renderer: &mut Renderer,
    ) {
        // Use narrower width for scrollable text
        let max_width = if self.state.is_scrollable() {
            TEXT_AREA_WIDTH - 20.0
        } else {
            TEXT_AREA_WIDTH
        };

        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");

        let spans = self.state.current_spans();
        let buffer = text_renderer.create_buffer_with_spans(
            &self.state.plain_text,
            &spans,
            16.0,
            24.0,
            Some(max_width),
        );
        // Get or calculate preferred_x
        let preferred_x = self.state.preferred_x.unwrap_or_else(|| {
            text_renderer
                .get_cursor_pos(&buffer, self.state.selection.active)
                .map(|(x, _, _)| x)
                .unwrap_or(0.0)
        });

        // Calculate new position
        let new_index = match direction {
            CursorMove::Up => {
                text_renderer.cursor_up(&buffer, self.state.selection.active, preferred_x)
            }
            CursorMove::Down => {
                text_renderer.cursor_down(&buffer, self.state.selection.active, preferred_x)
            }
            _ => return,
        };

        if let Some(new_idx) = new_index {
            // Store preferred_x if not already set (first vertical movement)
            if self.state.preferred_x.is_none() {
                self.state.preferred_x = Some(preferred_x);
            }

            // Update cursor position
            self.state.move_cursor_vertical(new_idx, extend_selection);
        }
    }

    fn handle_mouse_at(&self, x: f32, y: f32, renderer: &mut Renderer) -> Option<TextCursor> {
        let area = self.text_area?;
        let hit_height = if matches!(self.state.current_sample(), TextSample::FilePath(_)) {
            115.0
        } else {
            TEXT_AREA_HEIGHT
        };
        // Check if inside text area
        if !(area.x..=area.x + TEXT_AREA_WIDTH).contains(&x)
            || !(area.y..=area.y + hit_height).contains(&y)
        {
            return None;
        }

        let local_x = x - area.x;
        // For scrollable samples, add scroll offset to get content-space y coordinate
        let local_y = if self.state.is_scrollable() {
            (y - area.y) + self.state.scroll_offset
        } else {
            y - area.y
        };

        // Hit test using text renderer - buffer MUST match displayed text's max_width
        let text_renderer = renderer
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");

        // Use narrower width for scrollable text (leave room for scrollbar)
        let max_width = if self.state.is_scrollable() {
            TEXT_AREA_WIDTH - 20.0
        } else {
            TEXT_AREA_WIDTH
        };

        let spans = self.state.current_spans();
        let buffer = text_renderer.create_buffer_with_spans(
            &self.state.plain_text,
            &spans,
            16.0,
            24.0,
            Some(max_width),
        );
        text_renderer.hit_test(&buffer, local_x, local_y)
    }
}

impl App for RichTextEditorApp {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        let (w, h) = renderer.size();
        self.sync_ui_layout(renderer, w, h);

        println!("\n==========================================");
        println!("   Lumina Rich Text Editor Demo");
        println!("==========================================\n");
        println!("Features demonstrated:");
        println!("  - Hit-testing (click to position cursor)");
        println!("  - Selection (drag, double-click word, triple-click line)");
        println!(
            "  - Keyboard navigation (arrows, Option/Ctrl+arrows for words, Cmd+arrows or Home/End for lines)"
        );
        println!("  - Vertical cursor movement with X position affinity");
        println!("  - Clipboard operations (Cmd/Ctrl+C/X/V for copy/cut/paste)");
        println!("  - Undo/Redo (Cmd/Ctrl+Z for undo, Cmd+Shift+Z/Ctrl+Y for redo)");
        println!("  - Rich text with styled spans");
        println!("  - Middle truncation for file paths");
        println!("  - ScrollView integration - text/cursor/selection clipping\n");
        println!("Press Tab / Shift+Tab to cycle through samples (last sample is scrollable)");
        println!("Use mouse wheel/trackpad to scroll in the scrollable sample");
        println!("Press Escape or Cmd/Ctrl+Q to quit\n");
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.feedback_message.is_some()
            || self.state.is_dragging
            || self.state.last_activity.elapsed().as_millis() < 5000
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if !self.ime_enabled {
            cx.window.set_ime_allowed(true);
            self.ime_enabled = true;
            self.update_ime_cursor_area(cx.renderer, cx.window);
        }

        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.state.modifiers = modifiers.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = cx.renderer.to_logical(position.x as f32, position.y as f32);

                // Handle drag selection
                if self.state.is_dragging {
                    let cursor =
                        self.handle_mouse_at(self.cursor_pos.0, self.cursor_pos.1, cx.renderer);
                    self.state.handle_drag(cursor);
                    self.update_ime_cursor_area(cx.renderer, cx.window);
                    cx.request_frame();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match (state, button) {
                (ElementState::Pressed, MouseButton::Left) => {
                    if let Some(cursor) =
                        self.handle_mouse_at(self.cursor_pos.0, self.cursor_pos.1, cx.renderer)
                    {
                        self.state
                            .handle_click(self.cursor_pos.0, self.cursor_pos.1, cursor);
                        self.update_ime_cursor_area(cx.renderer, cx.window);
                        cx.request_frame();
                    }
                }
                (ElementState::Released, MouseButton::Left) => {
                    self.state.handle_release();
                }
                _ => {}
            },
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                let primary_mod =
                    self.state.modifiers.super_key() || self.state.modifiers.control_key();
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) if !self.state.is_composing() => {
                        cx.exit();
                        return;
                    }
                    PhysicalKey::Code(KeyCode::KeyQ) if primary_mod => {
                        cx.exit();
                        return;
                    }
                    PhysicalKey::Code(KeyCode::Tab) if !self.state.is_composing() => {
                        if self.state.modifiers.shift_key() {
                            self.state.prev_sample();
                        } else {
                            self.state.next_sample();
                        }
                        self.state.preedit = None;
                        self.state.preedit_cursor = None;
                        let (w, h) = cx.renderer.size();
                        self.sync_ui_layout(cx.renderer, w, h);
                        self.update_ime_cursor_area(cx.renderer, cx.window);
                        cx.request_frame();
                        println!("Sample: {}", self.state.current_title());
                        return;
                    }
                    _ => {}
                }

                if self.state.is_composing() {
                    return;
                }

                // Convert winit key event to Lumina key and handle text editing shortcuts
                if let PhysicalKey::Code(keycode) = event.physical_key
                    && let Some(key) = Key::from_winit(keycode)
                {
                    let mods: Modifiers = self.state.modifiers.into();

                    // Use platform-aware shortcut matching
                    if let Some(action) =
                        match_text_edit_action(key, mods.shift, mods.ctrl, mods.alt, mods.meta)
                    {
                        match action {
                            // === Cursor Movement ===
                            TextEditAction::Left => {
                                self.state.move_cursor(CursorMove::Left, false);
                            }
                            TextEditAction::Right => {
                                self.state.move_cursor(CursorMove::Right, false);
                            }
                            TextEditAction::Up => {
                                self.handle_vertical_cursor_move(
                                    CursorMove::Up,
                                    false,
                                    cx.renderer,
                                );
                            }
                            TextEditAction::Down => {
                                self.handle_vertical_cursor_move(
                                    CursorMove::Down,
                                    false,
                                    cx.renderer,
                                );
                            }
                            TextEditAction::WordLeft => {
                                self.state.move_cursor(CursorMove::WordLeft, false);
                            }
                            TextEditAction::WordRight => {
                                self.state.move_cursor(CursorMove::WordRight, false);
                            }
                            TextEditAction::LineStart => {
                                self.state.move_cursor(CursorMove::LineStart, false);
                            }
                            TextEditAction::LineEnd => {
                                self.state.move_cursor(CursorMove::LineEnd, false);
                            }
                            TextEditAction::DocumentStart => {
                                self.state.selection = TextSelection::cursor(0);
                                self.state.preferred_x = None;
                            }
                            TextEditAction::DocumentEnd => {
                                self.state.selection =
                                    TextSelection::cursor(self.state.plain_text.len());
                                self.state.preferred_x = None;
                            }

                            // === Selection Extension ===
                            TextEditAction::SelectLeft => {
                                self.state.move_cursor(CursorMove::Left, true);
                            }
                            TextEditAction::SelectRight => {
                                self.state.move_cursor(CursorMove::Right, true);
                            }
                            TextEditAction::SelectUp => {
                                self.handle_vertical_cursor_move(CursorMove::Up, true, cx.renderer);
                            }
                            TextEditAction::SelectDown => {
                                self.handle_vertical_cursor_move(
                                    CursorMove::Down,
                                    true,
                                    cx.renderer,
                                );
                            }
                            TextEditAction::SelectWordLeft => {
                                self.state.move_cursor(CursorMove::WordLeft, true);
                            }
                            TextEditAction::SelectWordRight => {
                                self.state.move_cursor(CursorMove::WordRight, true);
                            }
                            TextEditAction::SelectToLineStart => {
                                self.state.move_cursor(CursorMove::LineStart, true);
                            }
                            TextEditAction::SelectToLineEnd => {
                                self.state.move_cursor(CursorMove::LineEnd, true);
                            }
                            TextEditAction::SelectToDocumentStart => {
                                self.state.selection.active = 0;
                                self.state.preferred_x = None;
                            }
                            TextEditAction::SelectToDocumentEnd => {
                                self.state.selection.active = self.state.plain_text.len();
                                self.state.preferred_x = None;
                            }
                            TextEditAction::SelectAll => {
                                self.state.selection =
                                    TextSelection::new(0, self.state.plain_text.len());
                                self.state.preferred_x = None;
                            }

                            // === Clipboard Operations ===
                            TextEditAction::Copy => {
                                self.copy_selection();
                            }
                            TextEditAction::Cut => {
                                self.cut_selection();
                            }
                            TextEditAction::Paste => {
                                self.paste_from_clipboard();
                            }

                            // === Undo/Redo ===
                            TextEditAction::Undo => {
                                self.undo();
                            }
                            TextEditAction::Redo => {
                                self.redo();
                            }

                            // === Delete Operations ===
                            TextEditAction::DeleteBackward => {
                                if self.state.selection.is_selection() {
                                    self.delete_range(
                                        self.state.selection.start(),
                                        self.state.selection.end(),
                                    );
                                } else {
                                    let cursor = self.state.selection.active;
                                    let prev = prev_grapheme(&self.state.plain_text, cursor);
                                    self.delete_range(prev, cursor);
                                }
                            }
                            TextEditAction::DeleteForward => {
                                if self.state.selection.is_selection() {
                                    self.delete_range(
                                        self.state.selection.start(),
                                        self.state.selection.end(),
                                    );
                                } else {
                                    let cursor = self.state.selection.active;
                                    let next = next_grapheme(&self.state.plain_text, cursor);
                                    self.delete_range(cursor, next);
                                }
                            }
                            TextEditAction::DeleteWordBackward => {
                                if self.state.selection.is_selection() {
                                    self.delete_range(
                                        self.state.selection.start(),
                                        self.state.selection.end(),
                                    );
                                } else {
                                    let cursor = self.state.selection.active;
                                    let target = prev_word(&self.state.plain_text, cursor);
                                    self.delete_range(target, cursor);
                                }
                            }
                            TextEditAction::DeleteWordForward => {
                                if self.state.selection.is_selection() {
                                    self.delete_range(
                                        self.state.selection.start(),
                                        self.state.selection.end(),
                                    );
                                } else {
                                    let cursor = self.state.selection.active;
                                    let target = next_word(&self.state.plain_text, cursor);
                                    self.delete_range(cursor, target);
                                }
                            }
                            TextEditAction::DeleteToLineStart => {
                                if self.state.selection.is_selection() {
                                    self.delete_range(
                                        self.state.selection.start(),
                                        self.state.selection.end(),
                                    );
                                } else {
                                    let cursor = self.state.selection.active;
                                    let (line_start, _) = expand_selection(
                                        &self.state.plain_text,
                                        cursor,
                                        SelectionGranularity::Line,
                                    );
                                    self.delete_range(line_start, cursor);
                                }
                            }
                            TextEditAction::DeleteToLineEnd => {
                                if self.state.selection.is_selection() {
                                    self.delete_range(
                                        self.state.selection.start(),
                                        self.state.selection.end(),
                                    );
                                } else {
                                    let cursor = self.state.selection.active;
                                    let (_, line_end) = expand_selection(
                                        &self.state.plain_text,
                                        cursor,
                                        SelectionGranularity::Line,
                                    );
                                    let target = if line_end > cursor {
                                        line_end
                                    } else {
                                        next_grapheme(&self.state.plain_text, cursor)
                                    };
                                    self.delete_range(cursor, target);
                                }
                            }
                            TextEditAction::InsertNewline => {
                                self.insert_text("\n");
                            }
                            // Tab / Shift+Tab are intercepted above to cycle samples.
                            TextEditAction::InsertTab => {}
                            _ => {}
                        }
                        self.state.last_activity = Instant::now();
                        self.update_ime_cursor_area(cx.renderer, cx.window);
                        cx.request_frame();
                        return;
                    }
                }

                // Character input: insert typed text (skip modifier shortcuts)
                if !primary_mod && let Some(text) = &event.text {
                    let s: String = text.chars().filter(|c| !c.is_control()).collect();
                    if !s.is_empty() {
                        self.insert_text(&s);
                        self.update_ime_cursor_area(cx.renderer, cx.window);
                        cx.request_frame();
                    }
                }
            }
            WindowEvent::Ime(ime) => {
                let event = ImeEvent::from_winit(ime);
                match event {
                    ImeEvent::Preedit { text, cursor } => {
                        if text.is_empty() {
                            self.state.preedit = None;
                            self.state.preedit_cursor = None;
                        } else {
                            self.state.preedit = Some(text);
                            self.state.preedit_cursor = cursor;
                        }
                        self.state.last_activity = Instant::now();
                        self.update_ime_cursor_area(cx.renderer, cx.window);
                        cx.request_frame();
                    }
                    ImeEvent::Commit(text) => {
                        self.state.preedit = None;
                        self.state.preedit_cursor = None;
                        self.insert_text(&text);
                        self.update_ime_cursor_area(cx.renderer, cx.window);
                        cx.request_frame();
                    }
                    ImeEvent::Disabled => {
                        self.state.preedit = None;
                        self.state.preedit_cursor = None;
                        cx.request_frame();
                    }
                    ImeEvent::Enabled | _ => {}
                }
            }
            WindowEvent::Resized(_) => {
                let (w, h) = cx.renderer.size();
                self.sync_ui_layout(cx.renderer, w, h);
                self.update_ime_cursor_area(cx.renderer, cx.window);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Handle scroll for scrollable text samples
                let scroll_amount = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => *y * 24.0, // Line-based scroll
                    winit::event::MouseScrollDelta::PixelDelta(pos) => pos.y as f32, // Pixel-based (trackpad)
                };
                self.state.handle_scroll(scroll_amount);
                self.update_ime_cursor_area(cx.renderer, cx.window);
                cx.request_frame();
            }
            _ => {}
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        self.draw(frame)
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    AppLoop::new("Lumina - Rich Text Editor Demo")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .run(RichTextEditorApp::new())
        .expect("event loop failed");
}
