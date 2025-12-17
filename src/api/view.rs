//! The fundamental building block of UI composition.

#[cfg(feature = "a11y")]
use crate::a11y::{AccessibilityAttrs, Role};
use crate::api::events::{EventResult, KeyEvent, PointerEvent, ScrollEvent};
use crate::api::text_content::{TextAlign, TextContent, TextOverflow, TextValign, DEFAULT_LINE_HEIGHT_RATIO};
use crate::api::{Color, Style, TextureId};

/// Type alias for pointer event handlers.
pub type PointerHandler = Box<dyn Fn(&PointerEvent) -> EventResult>;

/// Type alias for scroll event handlers.
pub type ScrollHandler = Box<dyn Fn(&ScrollEvent) -> EventResult>;

/// Type alias for key event handlers.
pub type KeyHandler = Box<dyn Fn(&KeyEvent) -> EventResult>;

/// Type alias for focus event handlers.
pub type FocusHandler = Box<dyn Fn() -> EventResult>;

/// Event handlers for interactive views.
///
/// Handlers return [`EventResult`] to control propagation and capture.
/// This struct is boxed and optional in [`View`] to minimize memory overhead
/// for non-interactive views.
///
/// # Example
///
/// Most users won't create `EventHandlers` directly. Instead, use the builder
/// methods on [`View`]:
///
/// ```ignore
/// View::new()
///     .on_click(|e| { println!("Clicked!"); EventResult::Consume })
///     .on_mouse_enter(|_| { is_hovered.set(true); EventResult::Propagate })
/// ```
#[derive(Default)]
pub struct EventHandlers {
    // Pointer events
    /// Handler called when view is clicked (pointer down + up on same view).
    pub on_click: Option<PointerHandler>,
    /// Handler called on double-click (when click_count >= 2).
    pub on_double_click: Option<PointerHandler>,
    /// Handler called on right-click or Ctrl+click on macOS.
    pub on_context_menu: Option<PointerHandler>,
    /// Handler called when pointer button is pressed down.
    pub on_pointer_down: Option<PointerHandler>,
    /// Handler called when pointer button is released.
    pub on_pointer_up: Option<PointerHandler>,
    /// Handler called when pointer moves over this view.
    pub on_pointer_move: Option<PointerHandler>,

    // Hover events (include position for directional effects)
    /// Handler called when pointer enters this view's bounds.
    pub on_mouse_enter: Option<PointerHandler>,
    /// Handler called when pointer leaves this view's bounds.
    pub on_mouse_leave: Option<PointerHandler>,

    // Scroll
    /// Handler called when scroll/wheel event occurs over this view.
    pub on_scroll: Option<ScrollHandler>,

    // Focus
    /// Handler called when this view gains focus.
    pub on_focus: Option<FocusHandler>,
    /// Handler called when this view loses focus.
    pub on_blur: Option<FocusHandler>,

    // Keyboard
    /// Handler called when a key is pressed while this view is focused.
    pub on_key_down: Option<KeyHandler>,
    /// Handler called when a key is released while this view is focused.
    pub on_key_up: Option<KeyHandler>,
}


impl std::fmt::Debug for EventHandlers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventHandlers")
            .field("on_click", &self.on_click.as_ref().map(|_| "..."))
            .field("on_double_click", &self.on_double_click.as_ref().map(|_| "..."))
            .field("on_context_menu", &self.on_context_menu.as_ref().map(|_| "..."))
            .field("on_pointer_down", &self.on_pointer_down.as_ref().map(|_| "..."))
            .field("on_pointer_up", &self.on_pointer_up.as_ref().map(|_| "..."))
            .field("on_pointer_move", &self.on_pointer_move.as_ref().map(|_| "..."))
            .field("on_mouse_enter", &self.on_mouse_enter.as_ref().map(|_| "..."))
            .field("on_mouse_leave", &self.on_mouse_leave.as_ref().map(|_| "..."))
            .field("on_scroll", &self.on_scroll.as_ref().map(|_| "..."))
            .field("on_focus", &self.on_focus.as_ref().map(|_| "..."))
            .field("on_blur", &self.on_blur.as_ref().map(|_| "..."))
            .field("on_key_down", &self.on_key_down.as_ref().map(|_| "..."))
            .field("on_key_up", &self.on_key_up.as_ref().map(|_| "..."))
            .finish()
    }
}

/// A view in the UI hierarchy.
///
/// Views are the fundamental building blocks for composing user interfaces.
/// Each view can have styling, children, and event handlers.
///
/// # Stylized Effects Example
/// ```ignore
/// // Slanted menu item (dynamic UI style)
/// View::new()
///     .style(Style::new()
///         .background(Color::from_rgb(0.9, 0.1, 0.1))
///         .skew(0.3)
///         .corner_radius(4.0))
///
/// // Aged parchment panel (ornate/weathered style)
/// View::new()
///     .style(Style::new()
///         .background(Color::from_rgb(0.95, 0.9, 0.8))
///         .grunge_texture(TextureId(1), 0.4)
///         .wobbly_edges(1.5))
/// ```
///
/// # Event Handling
/// ```ignore
/// View::new()
///     .on_click(|e| {
///         println!("Clicked at ({}, {})", e.x, e.y);
///         EventResult::Consume
///     })
///     .on_pointer_down(|_| EventResult::ConsumeAndCapture)
///     .on_pointer_up(|_| EventResult::Release)
/// ```
pub struct View {
    /// Unique identifier for this view
    pub(crate) id: ViewId,
    /// Style properties
    pub(crate) style: Style,
    /// Child views
    pub(crate) children: Vec<View>,
    /// Text content for this view (used for layout intrinsic sizing and rendering)
    pub(crate) text_content: Option<TextContent>,
    /// Accessibility attributes for screen readers (requires `a11y` feature)
    #[cfg(feature = "a11y")]
    pub(crate) a11y: AccessibilityAttrs,
    /// Optional event handlers (None for most views to save memory)
    pub(crate) handlers: Option<Box<EventHandlers>>,
}

/// Unique identifier for a view in the view graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(pub(crate) u64);

impl View {
    /// Creates a new empty view.
    pub fn new() -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            id: ViewId(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
            style: Style::new(),
            children: Vec::new(),
            text_content: None,
            #[cfg(feature = "a11y")]
            a11y: AccessibilityAttrs::default(),
            handlers: None,
        }
    }

    /// Sets the style for this view.
    #[inline]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Modifies the style using a closure (fluent pattern).
    ///
    /// # Example
    /// ```ignore
    /// View::new()
    ///     .with_style(|s| s
    ///         .background(Color::RED)
    ///         .skew(0.2)
    ///         .grunge_texture(TextureId(1), 0.3))
    /// ```
    #[inline]
    pub fn with_style<F>(mut self, f: F) -> Self
    where
        F: FnOnce(Style) -> Style,
    {
        self.style = f(self.style);
        self
    }

    // === Direct Style Shortcuts ===

    /// Sets the background color directly.
    #[inline]
    pub fn background(mut self, color: Color) -> Self {
        self.style.background = color;
        self
    }

    /// Sets horizontal skew for slanted geometry.
    #[inline]
    pub fn skew(mut self, skew_x: f32) -> Self {
        self.style.skew_x = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub fn rotate(mut self, radians: f32) -> Self {
        self.style.rotation = radians;
        self
    }

    /// Sets a grunge/overlay texture.
    #[inline]
    pub fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        self.style.texture = texture;
        self.style.texture_mix = intensity;
        self
    }

    /// Sets SDF distortion for wobbly edges.
    #[inline]
    pub fn distortion(mut self, strength: f32) -> Self {
        self.style.distortion = strength;
        self
    }

    /// Adds a child view.
    #[inline]
    pub fn child(mut self, child: View) -> Self {
        self.children.push(child);
        self
    }

    /// Adds multiple child views.
    #[inline]
    pub fn children(mut self, children: impl IntoIterator<Item = View>) -> Self {
        self.children.extend(children);
        self
    }

    /// Returns the view's unique ID.
    #[inline]
    pub fn id(&self) -> ViewId {
        self.id
    }

    // === Text Content Methods ===

    /// Sets text content for this View.
    ///
    /// The View's intrinsic size will be computed based on text
    /// dimensions during layout when using [`ViewTree::compute_layout_with_text`].
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Click me")
    ///     .font_size(16.0)
    ///     .text_color(Color::WHITE)
    /// ```
    #[inline]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text_content = Some(TextContent::new(text));
        self
    }

    /// Sets the font size in logical pixels.
    ///
    /// Also updates line height proportionally (font_size × 1.2).
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Large text")
    ///     .font_size(24.0)
    /// ```
    #[inline]
    pub fn font_size(mut self, size: f32) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.font_size = size;
        tc.line_height = size * DEFAULT_LINE_HEIGHT_RATIO;
        self
    }

    /// Sets the line height in logical pixels.
    ///
    /// Use this to override the automatic line height calculation.
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.line_height = height;
        self
    }

    /// Sets the text color.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Warning!")
    ///     .text_color(Color::from_rgb(1.0, 0.0, 0.0))
    /// ```
    #[inline]
    pub fn text_color(mut self, color: Color) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.color = color;
        self
    }

    /// Sets horizontal text alignment within the View.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn text_align(mut self, align: TextAlign) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.align = align;
        self
    }

    /// Sets vertical text alignment within the View.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn text_valign(mut self, valign: TextValign) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.valign = valign;
        self
    }

    /// Centers text horizontally and vertically within the View.
    ///
    /// Shorthand for `.text_align(TextAlign::Center).text_valign(TextValign::Center)`.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Centered")
    ///     .text_centered()
    /// ```
    #[inline]
    pub fn text_centered(mut self) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.align = TextAlign::Center;
        tc.valign = TextValign::Center;
        self
    }

    /// Sets the text overflow behavior.
    ///
    /// Controls what happens when text is wider than the View's bounds.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("This text might be truncated...")
    ///     .text_overflow(TextOverflow::Ellipsis)
    /// ```
    #[inline]
    pub fn text_overflow(mut self, overflow: TextOverflow) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.overflow = overflow;
        self
    }

    /// Enables text wrapping with an optional line limit.
    ///
    /// Shorthand for `.text_overflow(TextOverflow::Wrap { max_lines })`.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Arguments
    ///
    /// * `max_lines` - Maximum number of lines, or `None` for unlimited.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("This is a long paragraph that will wrap to multiple lines...")
    ///     .text_wrap(Some(3))  // Max 3 lines, truncate with ellipsis
    /// ```
    #[inline]
    pub fn text_wrap(mut self, max_lines: Option<u32>) -> Self {
        let tc = self.text_content.get_or_insert_with(TextContent::default);
        tc.overflow = TextOverflow::Wrap { max_lines };
        self
    }

    /// Returns a reference to the text content, if any.
    #[inline]
    pub fn text_content(&self) -> Option<&TextContent> {
        self.text_content.as_ref()
    }

    // === Accessibility Methods (requires `a11y` feature) ===
    //
    // NOTE: When the `a11y` feature is disabled, these methods are completely
    // removed from the API (not stubbed). This is by design - see Phase 13 docs.
    // Cross-platform code should use `#[cfg(feature = "a11y")]` blocks.

    /// Sets full accessibility attributes for this view.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn accessibility(mut self, attrs: AccessibilityAttrs) -> Self {
        self.a11y = attrs;
        self
    }

    /// Sets the accessible label (name) for screen readers.
    ///
    /// This is the primary text that assistive technologies will announce.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.a11y.label = Some(label.into());
        self
    }

    /// Sets the accessible description for additional context.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn a11y_description(mut self, desc: impl Into<String>) -> Self {
        self.a11y.description = Some(desc.into());
        self
    }

    /// Sets the semantic role for accessibility.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn role(mut self, role: Role) -> Self {
        self.a11y.role = role;
        self
    }

    /// Marks this view as disabled for accessibility.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn a11y_disabled(mut self, disabled: bool) -> Self {
        self.a11y.disabled = disabled;
        self
    }

    /// Hides this view from the accessibility tree.
    ///
    /// Use for decorative elements that don't convey meaningful information.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn a11y_hidden(mut self, hidden: bool) -> Self {
        self.a11y.hidden = hidden;
        self
    }

    /// Returns a reference to the accessibility attributes.
    #[cfg(feature = "a11y")]
    #[inline]
    pub fn a11y(&self) -> &AccessibilityAttrs {
        &self.a11y
    }

    // === Event Handlers ===

    /// Registers a click handler.
    ///
    /// Click events fire when a pointer down and up occur on the same view.
    /// The handler receives position, button, click count, and modifier information.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_click(|e| {
    ///         println!("Clicked at ({}, {})", e.x, e.y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_click<F: Fn(&PointerEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_click = Some(Box::new(handler));
        self
    }

    /// Convenience: click handler that always consumes the event.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_click_consume(|e| {
    ///         println!("Clicked!");
    ///     })
    /// ```
    #[inline]
    pub fn on_click_consume<F: Fn(&PointerEvent) + 'static>(self, handler: F) -> Self {
        self.on_click(move |e| {
            handler(e);
            EventResult::Consume
        })
    }

    /// Registers a double-click handler.
    ///
    /// Fires when `click_count >= 2`. Useful for resetting values to defaults
    /// or selecting entire words/lines.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_double_click(|e| {
    ///         knob_value.set(default_value);  // Reset to default
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_double_click<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_double_click = Some(Box::new(handler));
        self
    }

    /// Registers a context menu handler.
    ///
    /// Fires on right-click or Ctrl+click on macOS. Position is included
    /// for menu placement.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_context_menu(|e| {
    ///         show_context_menu(e.x, e.y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_context_menu<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_context_menu = Some(Box::new(handler));
        self
    }

    /// Registers a pointer down handler.
    ///
    /// Return `EventResult::ConsumeAndCapture` to capture all future pointer
    /// events to this view (for drag operations).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_pointer_down(|_| {
    ///         dragging.set(true);
    ///         EventResult::ConsumeAndCapture
    ///     })
    /// ```
    #[inline]
    pub fn on_pointer_down<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_pointer_down = Some(Box::new(handler));
        self
    }

    /// Registers a pointer up handler.
    ///
    /// Return `EventResult::Release` to release pointer capture.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_pointer_up(|_| {
    ///         dragging.set(false);
    ///         EventResult::Release
    ///     })
    /// ```
    #[inline]
    pub fn on_pointer_up<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_pointer_up = Some(Box::new(handler));
        self
    }

    /// Registers a pointer move handler.
    ///
    /// When pointer is captured, this handler receives events even when
    /// the pointer is outside the view's bounds.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_pointer_move(|e| {
    ///         if dragging.get() {
    ///             value.update(|v| *v += e.y * 0.01);
    ///         }
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_pointer_move<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_pointer_move = Some(Box::new(handler));
        self
    }

    /// Registers a mouse enter handler.
    ///
    /// Position is the entry point, useful for directional effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_mouse_enter(|e| {
    ///         hovered.set(true);
    ///         light_direction.set((e.x, e.y));
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_mouse_enter<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_mouse_enter = Some(Box::new(handler));
        self
    }

    /// Registers a mouse leave handler.
    ///
    /// Position is the exit point.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_mouse_leave(|_| {
    ///         hovered.set(false);
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_mouse_leave<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_mouse_leave = Some(Box::new(handler));
        self
    }

    /// Registers a scroll handler.
    ///
    /// Receives scroll/wheel events with delta information.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_scroll(|e| {
    ///         scroll_offset.update(|v| *v = (*v + e.delta_y).max(0.0));
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_scroll<F: Fn(&ScrollEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_scroll = Some(Box::new(handler));
        self
    }

    /// Registers a focus gained handler.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_focus(|| {
    ///         focused.set(true);
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_focus<F: Fn() -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_focus = Some(Box::new(handler));
        self
    }

    /// Registers a focus lost handler.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_blur(|| {
    ///         focused.set(false);
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_blur<F: Fn() -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_blur = Some(Box::new(handler));
        self
    }

    /// Registers a key down handler.
    ///
    /// Only receives events when this view is focused.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::Key;
    ///
    /// View::new()
    ///     .on_key_down(|e| {
    ///         if let Some(Key::Escape) = e.key() {
    ///             close_dialog();
    ///             return EventResult::Consume;
    ///         }
    ///         EventResult::Propagate
    ///     })
    /// ```
    #[inline]
    pub fn on_key_down<F: Fn(&KeyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_key_down = Some(Box::new(handler));
        self
    }

    /// Registers a key up handler.
    ///
    /// Only receives events when this view is focused.
    #[inline]
    pub fn on_key_up<F: Fn(&KeyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_key_up = Some(Box::new(handler));
        self
    }

    /// Returns a reference to the event handlers, if any.
    #[inline]
    pub fn handlers(&self) -> Option<&EventHandlers> {
        self.handlers.as_deref()
    }

    /// Ensures the handlers struct exists and returns a mutable reference.
    fn ensure_handlers(&mut self) -> &mut EventHandlers {
        if self.handlers.is_none() {
            self.handlers = Some(Box::default());
        }
        self.handlers.as_mut().unwrap()
    }
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}
