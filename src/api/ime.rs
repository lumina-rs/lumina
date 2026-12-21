//! IME (Input Method Editor) support for international text input.
//!
//! This module provides types for handling IME composition events, which are
//! essential for inputting text in languages like Japanese, Chinese, and Korean.
//!
//! # Overview
//!
//! IME input follows a composition workflow:
//! 1. User activates IME (e.g., switches to Japanese input)
//! 2. [`ImeEvent::Enabled`] fires
//! 3. User types phonetic input (e.g., "toukyou")
//! 4. [`ImeEvent::Preedit`] fires with preview text and cursor position
//! 5. User selects final text from candidates (e.g., "東京")
//! 6. [`ImeEvent::Commit`] fires with the final text
//! 7. IME deactivates or user starts new composition
//!
//! # Example
//!
//! ```ignore
//! use lumina::{View, ImeEvent, EventResult};
//!
//! View::new()
//!     .on_ime(|event| {
//!         match event {
//!             ImeEvent::Preedit { text, cursor } => {
//!                 // Show composition preview with underline
//!                 preedit_text.set(text.clone());
//!             }
//!             ImeEvent::Commit(text) => {
//!                 // Insert final text
//!                 buffer.insert(text);
//!             }
//!             _ => {}
//!         }
//!         EventResult::Consume
//!     })
//! ```
//!
//! # Platform Behavior
//!
//! - **Windows**: Uses TSF (Text Services Framework)
//! - **macOS**: Uses NSTextInputClient
//! - **Linux**: Uses IBus, Fcitx, or similar
//! - **Web**: Uses CompositionEvent API

use super::Color;

/// IME composition state tracker.
///
/// Tracks the current state of IME composition, including preedit text
/// and cursor position. Widget libraries can use this to manage their
/// internal IME state.
///
/// # Example
///
/// ```
/// use lumina::api::ime::ImeState;
///
/// let mut state = ImeState::new();
/// assert!(!state.is_composing());
///
/// state.set_preedit("とう".to_string(), Some((2, 2)));
/// assert!(state.is_composing());
/// assert_eq!(state.preedit(), Some("とう"));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImeState {
    /// Current preedit (composition) text, if any.
    preedit: Option<String>,
    /// Cursor position within preedit as (start, end) byte indices.
    /// When start == end, it's a simple cursor position.
    cursor: Option<(usize, usize)>,
    /// Whether IME is currently enabled and accepting input.
    composing: bool,
}

impl ImeState {
    /// Creates a new IME state with no active composition.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true if IME is currently composing text.
    ///
    /// When composing, keyboard input goes to the IME rather than
    /// directly to the application.
    #[inline]
    pub fn is_composing(&self) -> bool {
        self.composing
    }

    /// Returns the current preedit text, if any.
    ///
    /// Preedit text is the provisional text shown during composition,
    /// before the user commits their final selection.
    #[inline]
    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_deref()
    }

    /// Returns the cursor position within the preedit text.
    ///
    /// The tuple represents (start, end) byte indices. When start == end,
    /// it's a simple cursor position. When different, it represents a
    /// selection range.
    #[inline]
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.cursor
    }

    /// Marks IME as enabled and ready for composition.
    pub fn enable(&mut self) {
        self.composing = true;
    }

    /// Marks IME as disabled, clearing any preedit state.
    pub fn disable(&mut self) {
        self.composing = false;
        self.preedit = None;
        self.cursor = None;
    }

    /// Sets the current preedit text and cursor position.
    ///
    /// An empty preedit string clears the preedit state while keeping
    /// IME enabled.
    pub fn set_preedit(&mut self, text: String, cursor: Option<(usize, usize)>) {
        if text.is_empty() {
            self.preedit = None;
            self.cursor = None;
        } else {
            self.composing = true;
            self.preedit = Some(text);
            self.cursor = cursor;
        }
    }

    /// Commits text and clears the preedit state.
    ///
    /// After commit, the IME remains enabled for the next composition.
    /// Returns the committed text for convenience.
    pub fn commit(&mut self, _text: &str) {
        self.preedit = None;
        self.cursor = None;
        // IME stays enabled after commit for continued input
    }

    /// Clears the current preedit without committing.
    ///
    /// Used when composition is cancelled (e.g., user presses Escape).
    pub fn clear_preedit(&mut self) {
        self.preedit = None;
        self.cursor = None;
    }
}

/// IME composition events.
///
/// These events mirror the platform IME lifecycle and are used to communicate
/// composition state changes to the application. The event flow typically is:
///
/// 1. `Enabled` - IME activated
/// 2. `Preedit` (multiple) - Composition text updates
/// 3. `Commit` - Final text selected
/// 4. `Disabled` (optional) - IME deactivated
///
/// # Example
///
/// ```ignore
/// fn handle_ime(event: &ImeEvent, buffer: &mut String, preedit: &mut Option<String>) {
///     match event {
///         ImeEvent::Enabled => {
///             // Prepare for IME input (e.g., show composition indicator)
///         }
///         ImeEvent::Preedit { text, cursor } => {
///             // Update preedit display
///             *preedit = if text.is_empty() { None } else { Some(text.clone()) };
///         }
///         ImeEvent::Commit(text) => {
///             // Insert committed text into buffer
///             buffer.push_str(text);
///             *preedit = None;
///         }
///         ImeEvent::Disabled => {
///             // IME deactivated, clear any composition state
///             *preedit = None;
///         }
///     }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImeEvent {
    /// IME has been enabled and is ready for composition.
    ///
    /// Fired when the user activates an IME or focuses a text input
    /// field with IME already active.
    Enabled,

    /// Preedit (composition) text has been updated.
    ///
    /// The `text` field contains the current provisional text that
    /// should be displayed with special styling (typically underlined).
    ///
    /// The `cursor` field indicates the cursor position within the
    /// preedit text as (start, end) byte indices. When `None`, the
    /// cursor is at the end of the preedit text.
    Preedit {
        /// The current composition text to display.
        text: String,
        /// Cursor position as (start, end) byte indices, or None for end.
        cursor: Option<(usize, usize)>,
    },

    /// Text has been committed (finalized).
    ///
    /// This text should be inserted into the text buffer at the
    /// current cursor position. After commit, the preedit state
    /// should be cleared.
    Commit(String),

    /// A byte range of the committed text has been replaced.
    ///
    /// Produced by platform text services that edit already-committed text:
    /// browser autocorrect rewriting a finished word, Android IMEs replacing
    /// via `deleteSurroundingText`/`commitText`. The range is in byte offsets
    /// into the field's text as it was when the event was emitted.
    ///
    /// Widgets should replace the range, place the cursor after the
    /// replacement, and treat it as an atomic undo step. Events with ranges
    /// that are out of bounds or off UTF-8 character boundaries must be
    /// ignored, not clamped — a misaligned replacement corrupts text.
    ReplaceRange {
        /// Byte range `(start, end)` of the text being replaced.
        range: (usize, usize),
        /// The replacement text.
        text: String,
    },

    /// Selection (or bare caret, when `anchor == focus`) moved by assistive
    /// technology or a platform text service.
    ///
    /// Both offsets are byte offsets into the field's committed text. Events
    /// with offsets out of bounds or off UTF-8 character boundaries must be
    /// ignored, not clamped — a selection computed against stale text must not
    /// corrupt or panic the buffer.
    SetSelection {
        /// Byte offset where the selection starts.
        anchor: usize,
        /// Byte offset where the caret stands (active end).
        focus: usize,
    },

    /// IME has been disabled.
    ///
    /// Any preedit text should be cleared and the application
    /// should return to direct keyboard input mode.
    Disabled,
}

impl ImeEvent {
    /// Creates an Enabled event.
    pub fn enabled() -> Self {
        Self::Enabled
    }

    /// Creates a Preedit event with the given text.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::ime::ImeEvent;
    ///
    /// let event = ImeEvent::preedit("とうきょう", Some((6, 6)));
    /// if let ImeEvent::Preedit { text, cursor } = event {
    ///     assert_eq!(text, "とうきょう");
    ///     assert_eq!(cursor, Some((6, 6)));
    /// }
    /// ```
    pub fn preedit(text: impl Into<String>, cursor: Option<(usize, usize)>) -> Self {
        Self::Preedit {
            text: text.into(),
            cursor,
        }
    }

    /// Creates a Commit event with the given text.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::ime::ImeEvent;
    ///
    /// let event = ImeEvent::commit("東京");
    /// assert!(matches!(event, ImeEvent::Commit(s) if s == "東京"));
    /// ```
    pub fn commit(text: impl Into<String>) -> Self {
        Self::Commit(text.into())
    }

    /// Creates a Disabled event.
    pub fn disabled() -> Self {
        Self::Disabled
    }

    /// Returns true if this is a Preedit event with non-empty text.
    pub fn is_composing(&self) -> bool {
        matches!(self, Self::Preedit { text, .. } if !text.is_empty())
    }

    /// Converts a winit IME event to a Lumina ImeEvent.
    ///
    /// This method is only available on non-WASM targets where winit
    /// provides native IME support. On web, use `crate::web::WebIme`
    /// which handles browser CompositionEvent.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::ImeEvent;
    /// use winit::event::Ime;
    ///
    /// fn handle_window_event(event: &WindowEvent) {
    ///     if let WindowEvent::Ime(ime) = event {
    ///         let lumina_event = ImeEvent::from_winit(ime);
    ///         // Dispatch to focused view
    ///     }
    /// }
    /// ```
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_winit(ime: &winit::event::Ime) -> Self {
        match ime {
            winit::event::Ime::Enabled => Self::Enabled,
            winit::event::Ime::Preedit(text, cursor) => Self::Preedit {
                text: text.clone(),
                cursor: *cursor,
            },
            winit::event::Ime::Commit(text) => Self::Commit(text.clone()),
            winit::event::Ime::Disabled => Self::Disabled,
        }
    }
}

/// Content type of an editable field, declared by widgets via
/// [`View::ime_content`](crate::api::View::ime_content).
///
/// Platform drivers use this to configure the text-input machinery: on-screen
/// keyboard layout, autocorrect/autocapitalize behavior, the enter key's
/// label, and password isolation. The vocabulary is deliberately aligned with
/// Android's `EditorInfo.inputType` mapping so native drivers consume the
/// same declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ImeContentType {
    /// What kind of content the field holds.
    pub kind: ImeContentKind,
    /// The action the enter key performs.
    pub action: ImeAction,
    /// Whether the field accepts line breaks. Drivers label the enter key
    /// "return" for multiline fields when no explicit action is set.
    pub multiline: bool,
}

impl ImeContentType {
    /// Creates a content type of the given kind with default action.
    pub fn new(kind: ImeContentKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }

    /// Sets the enter-key action.
    pub fn with_action(mut self, action: ImeAction) -> Self {
        self.action = action;
        self
    }

    /// Marks the field as accepting line breaks.
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }
}

/// What kind of content an editable field holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ImeContentKind {
    /// Free-form text (sentence capitalization on where the platform does it).
    #[default]
    Text,
    /// Password: no autocorrect, no suggestions, no IME learning, and the
    /// field's text is never mirrored to platform text services.
    Password,
    /// Numeric input.
    Number,
    /// Phone-number input.
    Phone,
    /// Email address (no auto-capitalization or correction).
    Email,
    /// URI (no auto-capitalization or correction).
    Uri,
}

/// The action the enter key advertises on platform keyboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ImeAction {
    /// No specific action; platforms show their default enter key.
    #[default]
    None,
    /// "Done" — typically closes the keyboard.
    Done,
    /// "Go".
    Go,
    /// Focus the next field.
    Next,
    /// Focus the previous field.
    Previous,
    /// "Search".
    Search,
    /// "Send".
    Send,
}

/// A window of the focused field's text around the caret, published through
/// [`PlatformOutput`](crate::api::PlatformOutput) for platform text services.
///
/// An empty platform mirror gives autocorrect nothing to correct and
/// autocapitalize no sentence position; drivers feed this window to the
/// platform (the hidden input's value on web, `getTextBeforeCursor` on
/// Android) and translate the platform's edits back through
/// [`ImeEvent::ReplaceRange`].
///
/// The window is the field's *display* text; drivers must not sync it while a
/// composition is in progress (it would contain the preedit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImeSurroundingText {
    /// Byte offset of `text`'s first byte within the full field text.
    /// Non-zero when the field is large and the window is clipped.
    pub offset: usize,
    /// The text window itself.
    pub text: String,
    /// Selection `(start, end)` byte offsets into the *full* field text
    /// (collapsed to the caret when nothing is selected). Always within the
    /// window.
    pub selection: (usize, usize),
}

/// Accessibility identity and states of the focused editable field, published
/// through [`PlatformOutput::ime_field_identity`](crate::api::PlatformOutput::ime_field_identity).
///
/// While a text field is being edited on the web, the text-input driver's
/// `<input>` or `<textarea>` holds DOM focus so the browser can drive IME
/// composition, soft keyboards, and native caret/selection announcements, while
/// the accessibility bridge hides its own twin (`aria-hidden="true"`). Passing
/// the field's name and states through `PlatformOutput` gives the focused
/// control a single source of truth from the [`ViewTree`](crate::layout::ViewTree)
/// without reading back from the bridge's DOM.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImeFieldIdentity {
    /// Accessible name (`aria-label`), resolved from
    /// [`AccessibilityAttrs::label`](crate::a11y::AccessibilityAttrs::label) or,
    /// when unset, the text/label of the view named by
    /// [`AccessibilityAttrs::labelled_by`](crate::a11y::AccessibilityAttrs::labelled_by).
    pub label: Option<String>,
    /// Extended description (`aria-description`).
    pub description: Option<String>,
    /// Placeholder text (`placeholder`).
    pub placeholder: Option<String>,
    /// Whether the field is read-only (`aria-readonly="true"`).
    pub read_only: bool,
    /// Whether input is required (`aria-required="true"`).
    pub required: bool,
    /// Whether the field is disabled (`aria-disabled="true"`).
    pub disabled: bool,
    /// Semantic role when distinct from a plain text box (e.g.
    /// [`Role::ComboBox`](crate::a11y::Role::ComboBox)).
    pub role: Option<crate::a11y::Role>,
    /// Popup type opened by the control (`aria-haspopup`), e.g. a combobox's
    /// listbox.
    pub has_popup: Option<crate::a11y::HasPopup>,
    /// Expansion state (`aria-expanded`), e.g. whether a combobox's popup is
    /// open.
    pub expanded: Option<bool>,
    /// Resolved inline/reading direction (`dir="ltr"` / `dir="rtl"`).
    pub direction: Option<crate::api::ResolvedDirection>,
}

/// Style configuration for preedit text rendering.
///
/// Preedit text (the provisional text during IME composition) is typically
/// displayed with an underline to distinguish it from committed text.
/// This struct configures the visual appearance of that underline.
///
/// # Example
///
/// ```
/// use lumina::api::ime::PreeditStyle;
/// use lumina::Color;
///
/// // Default style: thin black underline
/// let default_style = PreeditStyle::default();
/// assert!(default_style.underline);
///
/// // Custom style: thick blue underline
/// let custom_style = PreeditStyle::new()
///     .with_color(Color::linear_rgb(0.0, 0.0, 1.0))
///     .with_thickness(2.0);
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PreeditStyle {
    /// Whether to show an underline under preedit text.
    pub underline: bool,
    /// Color for the underline. If None, uses the text color.
    pub underline_color: Option<Color>,
    /// Thickness of the underline in logical pixels.
    pub underline_thickness: f32,
    /// Vertical offset from the baseline in logical pixels.
    /// Positive values move the underline down.
    pub underline_offset: f32,
    /// Background color for the cursor region within preedit.
    /// Used when showing which segment is being converted.
    pub cursor_background: Option<Color>,
}

impl Default for PreeditStyle {
    fn default() -> Self {
        Self {
            underline: true,
            underline_color: None,
            underline_thickness: 1.0,
            underline_offset: 2.0,
            cursor_background: None,
        }
    }
}

impl PreeditStyle {
    /// Creates a new preedit style with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the underline color.
    pub fn with_color(mut self, color: Color) -> Self {
        self.underline_color = Some(color);
        self
    }

    /// Sets the underline thickness in logical pixels.
    pub fn with_thickness(mut self, thickness: f32) -> Self {
        self.underline_thickness = thickness;
        self
    }

    /// Sets the underline offset from baseline in logical pixels.
    pub fn with_offset(mut self, offset: f32) -> Self {
        self.underline_offset = offset;
        self
    }

    /// Sets the cursor region background color.
    pub fn with_cursor_background(mut self, color: Color) -> Self {
        self.cursor_background = Some(color);
        self
    }

    /// Disables the underline.
    pub fn without_underline(mut self) -> Self {
        self.underline = false;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // === ImeState Tests ===

    #[test]
    fn ime_state_new() {
        let state = ImeState::new();
        assert!(!state.is_composing());
        assert!(state.preedit().is_none());
        assert!(state.cursor().is_none());
    }

    #[test]
    fn ime_state_default() {
        let state = ImeState::default();
        assert!(!state.is_composing());
        assert!(state.preedit().is_none());
        assert!(state.cursor().is_none());
    }

    #[test]
    fn ime_state_enable() {
        let mut state = ImeState::new();
        state.enable();
        assert!(state.is_composing());
    }

    #[test]
    fn ime_state_disable() {
        let mut state = ImeState::new();
        state.enable();
        state.set_preedit("test".to_string(), Some((0, 0)));
        state.disable();

        assert!(!state.is_composing());
        assert!(state.preedit().is_none());
        assert!(state.cursor().is_none());
    }

    #[test]
    fn ime_state_set_preedit() {
        let mut state = ImeState::new();
        state.set_preedit("とうきょう".to_string(), Some((6, 6)));

        assert!(state.is_composing());
        assert_eq!(state.preedit(), Some("とうきょう"));
        assert_eq!(state.cursor(), Some((6, 6)));
    }

    #[test]
    fn ime_state_set_preedit_empty_clears() {
        let mut state = ImeState::new();
        state.set_preedit("test".to_string(), Some((0, 0)));
        state.set_preedit("".to_string(), None);

        // Empty preedit clears state but composing can still be true
        assert!(state.preedit().is_none());
        assert!(state.cursor().is_none());
    }

    #[test]
    fn ime_state_commit() {
        let mut state = ImeState::new();
        state.enable();
        state.set_preedit("とうきょう".to_string(), Some((6, 6)));
        state.commit("東京");

        // After commit, preedit is cleared but IME stays enabled
        assert!(state.is_composing());
        assert!(state.preedit().is_none());
        assert!(state.cursor().is_none());
    }

    #[test]
    fn ime_state_clear_preedit() {
        let mut state = ImeState::new();
        state.set_preedit("test".to_string(), Some((2, 2)));
        state.clear_preedit();

        assert!(state.preedit().is_none());
        assert!(state.cursor().is_none());
    }

    #[test]
    fn ime_state_clone() {
        let mut state = ImeState::new();
        state.set_preedit("test".to_string(), Some((0, 4)));
        let cloned = state.clone();

        assert_eq!(state.preedit(), cloned.preedit());
        assert_eq!(state.cursor(), cloned.cursor());
        assert_eq!(state.is_composing(), cloned.is_composing());
    }

    #[test]
    fn ime_state_equality() {
        let mut state1 = ImeState::new();
        let mut state2 = ImeState::new();

        assert_eq!(state1, state2);

        state1.set_preedit("test".to_string(), None);
        assert_ne!(state1, state2);

        state2.set_preedit("test".to_string(), None);
        assert_eq!(state1, state2);
    }

    #[test]
    fn ime_state_debug() {
        let state = ImeState::new();
        let debug = format!("{:?}", state);
        assert!(debug.contains("ImeState"));
    }

    // === ImeEvent Tests ===

    #[test]
    fn ime_event_enabled() {
        let event = ImeEvent::enabled();
        assert!(matches!(event, ImeEvent::Enabled));
    }

    #[test]
    fn ime_event_preedit() {
        let event = ImeEvent::preedit("test", Some((0, 4)));
        if let ImeEvent::Preedit { text, cursor } = event {
            assert_eq!(text, "test");
            assert_eq!(cursor, Some((0, 4)));
        } else {
            panic!("Expected Preedit variant");
        }
    }

    #[test]
    fn ime_event_preedit_from_string() {
        let event = ImeEvent::preedit(String::from("test"), None);
        assert!(matches!(event, ImeEvent::Preedit { text, cursor: None } if text == "test"));
    }

    #[test]
    fn ime_event_commit() {
        let event = ImeEvent::commit("東京");
        if let ImeEvent::Commit(text) = event {
            assert_eq!(text, "東京");
        } else {
            panic!("Expected Commit variant");
        }
    }

    #[test]
    fn ime_event_commit_from_string() {
        let event = ImeEvent::commit(String::from("東京"));
        assert!(matches!(event, ImeEvent::Commit(s) if s == "東京"));
    }

    #[test]
    fn ime_event_disabled() {
        let event = ImeEvent::disabled();
        assert!(matches!(event, ImeEvent::Disabled));
    }

    #[test]
    fn ime_event_is_composing() {
        assert!(!ImeEvent::Enabled.is_composing());
        assert!(ImeEvent::preedit("test", None).is_composing());
        assert!(!ImeEvent::preedit("", None).is_composing());
        assert!(!ImeEvent::commit("test").is_composing());
        assert!(!ImeEvent::Disabled.is_composing());
    }

    #[test]
    fn ime_event_clone() {
        let event = ImeEvent::preedit("test", Some((0, 4)));
        let cloned = event.clone();
        assert_eq!(event, cloned);
    }

    #[test]
    fn ime_event_equality() {
        assert_eq!(ImeEvent::Enabled, ImeEvent::Enabled);
        assert_eq!(ImeEvent::Disabled, ImeEvent::Disabled);
        assert_eq!(
            ImeEvent::preedit("test", None),
            ImeEvent::preedit("test", None)
        );
        assert_ne!(
            ImeEvent::preedit("test", None),
            ImeEvent::preedit("other", None)
        );
        assert_eq!(ImeEvent::commit("test"), ImeEvent::commit("test"));
        assert_ne!(ImeEvent::Enabled, ImeEvent::Disabled);
    }

    #[test]
    fn ime_event_debug() {
        let event = ImeEvent::preedit("とう", Some((3, 3)));
        let debug = format!("{:?}", event);
        assert!(debug.contains("Preedit"));
        assert!(debug.contains("とう"));
    }

    // === PreeditStyle Tests ===

    #[test]
    fn preedit_style_default() {
        let style = PreeditStyle::default();
        assert!(style.underline);
        assert!(style.underline_color.is_none());
        assert!((style.underline_thickness - 1.0).abs() < f32::EPSILON);
        assert!((style.underline_offset - 2.0).abs() < f32::EPSILON);
        assert!(style.cursor_background.is_none());
    }

    #[test]
    fn preedit_style_new() {
        let style = PreeditStyle::new();
        assert!(style.underline);
        assert!((style.underline_thickness - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn preedit_style_with_color() {
        let blue = Color::linear_rgb(0.0, 0.0, 1.0);
        let style = PreeditStyle::new().with_color(blue);
        assert_eq!(style.underline_color, Some(blue));
    }

    #[test]
    fn preedit_style_with_thickness() {
        let style = PreeditStyle::new().with_thickness(2.5);
        assert!((style.underline_thickness - 2.5).abs() < f32::EPSILON);
    }

    #[test]
    fn preedit_style_with_offset() {
        let style = PreeditStyle::new().with_offset(3.0);
        assert!((style.underline_offset - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn preedit_style_with_cursor_background() {
        let highlight = Color::linear(1.0, 1.0, 0.0, 0.3);
        let style = PreeditStyle::new().with_cursor_background(highlight);
        assert_eq!(style.cursor_background, Some(highlight));
    }

    #[test]
    fn preedit_style_without_underline() {
        let style = PreeditStyle::new().without_underline();
        assert!(!style.underline);
    }

    #[test]
    fn preedit_style_builder_chain() {
        let red = Color::linear_rgb(1.0, 0.0, 0.0);
        let yellow = Color::linear(1.0, 1.0, 0.0, 0.5);
        let style = PreeditStyle::new()
            .with_color(red)
            .with_thickness(2.0)
            .with_offset(4.0)
            .with_cursor_background(yellow);

        assert!(style.underline);
        assert_eq!(style.underline_color, Some(red));
        assert!((style.underline_thickness - 2.0).abs() < f32::EPSILON);
        assert!((style.underline_offset - 4.0).abs() < f32::EPSILON);
        assert_eq!(style.cursor_background, Some(yellow));
    }

    #[test]
    fn preedit_style_clone() {
        let style = PreeditStyle::new().with_thickness(3.0);
        let cloned = style.clone();
        assert_eq!(style, cloned);
    }

    #[test]
    fn preedit_style_equality() {
        let style1 = PreeditStyle::new().with_thickness(2.0);
        let style2 = PreeditStyle::new().with_thickness(2.0);
        let style3 = PreeditStyle::new().with_thickness(3.0);

        assert_eq!(style1, style2);
        assert_ne!(style1, style3);
    }

    #[test]
    fn preedit_style_debug() {
        let style = PreeditStyle::new();
        let debug = format!("{:?}", style);
        assert!(debug.contains("PreeditStyle"));
        assert!(debug.contains("underline: true"));
    }

    // === from_winit Tests (desktop only) ===

    #[cfg(not(target_arch = "wasm32"))]
    mod winit_tests {
        use super::*;
        use winit::event::Ime;

        #[test]
        fn from_winit_enabled() {
            let winit_ime = Ime::Enabled;
            let event = ImeEvent::from_winit(&winit_ime);
            assert!(matches!(event, ImeEvent::Enabled));
        }

        #[test]
        fn from_winit_disabled() {
            let winit_ime = Ime::Disabled;
            let event = ImeEvent::from_winit(&winit_ime);
            assert!(matches!(event, ImeEvent::Disabled));
        }

        #[test]
        fn from_winit_preedit_with_cursor() {
            let winit_ime = Ime::Preedit("とうきょう".to_string(), Some((6, 6)));
            let event = ImeEvent::from_winit(&winit_ime);
            if let ImeEvent::Preedit { text, cursor } = event {
                assert_eq!(text, "とうきょう");
                assert_eq!(cursor, Some((6, 6)));
            } else {
                panic!("Expected Preedit variant");
            }
        }

        #[test]
        fn from_winit_preedit_without_cursor() {
            let winit_ime = Ime::Preedit("test".to_string(), None);
            let event = ImeEvent::from_winit(&winit_ime);
            if let ImeEvent::Preedit { text, cursor } = event {
                assert_eq!(text, "test");
                assert_eq!(cursor, None);
            } else {
                panic!("Expected Preedit variant");
            }
        }

        #[test]
        fn from_winit_commit() {
            let winit_ime = Ime::Commit("東京".to_string());
            let event = ImeEvent::from_winit(&winit_ime);
            if let ImeEvent::Commit(text) = event {
                assert_eq!(text, "東京");
            } else {
                panic!("Expected Commit variant");
            }
        }

        #[test]
        fn from_winit_empty_preedit() {
            let winit_ime = Ime::Preedit(String::new(), None);
            let event = ImeEvent::from_winit(&winit_ime);
            if let ImeEvent::Preedit { text, cursor } = event {
                assert!(text.is_empty());
                assert!(cursor.is_none());
            } else {
                panic!("Expected Preedit variant");
            }
        }
    }
}
