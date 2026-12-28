//! Text content, text styling, and accessibility builder methods on [`View`](super::View).

use super::*;

impl View {
    // === Text Content Methods ===

    #[inline]
    fn text_content_mut(&mut self) -> &mut TextContent {
        self.text_content
            .get_or_insert_with(|| Box::new(TextContent::default()))
    }

    #[inline]
    pub(crate) fn a11y_mut(&mut self) -> &mut AccessibilityAttrs {
        self.a11y
            .get_or_insert_with(|| Box::new(AccessibilityAttrs::new()))
    }

    /// Sets text content for this View.
    ///
    /// The View's intrinsic size will be computed based on text
    /// dimensions during layout when using [`ViewTree::compute_layout_with_text`](crate::ViewTree::compute_layout_with_text).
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
        self.text_content = Some(Box::new(TextContent::new(text)));
        self
    }

    /// Sets rich text content composed of styled spans on this View.
    ///
    /// Flattens `rich` into [`TextContent::text`] and [`TextContent::spans`],
    /// preserving any text metrics, alignment, overflow, or edit state already
    /// set on the View.
    #[inline]
    pub fn rich_text(mut self, rich: RichText) -> Self {
        let (text, spans) = rich.into_text_and_spans();
        let tc = self.text_content_mut();
        tc.text = text;
        tc.spans = spans;
        self
    }

    /// Sets per-range style overrides over UTF-8 byte ranges of this View's
    /// text.
    ///
    /// Use this for syntax highlighting, mentions, search highlights, or inline
    /// rich formatting in both static labels and editable text fields (alongside
    /// [`text_edit_info`](Self::text_edit_info)).
    #[inline]
    pub fn text_spans(mut self, spans: impl IntoIterator<Item = StyledSpan>) -> Self {
        let tc = self.text_content_mut();
        tc.spans = spans.into_iter().collect();
        self
    }

    /// Sets the text's role in the type ramp.
    ///
    /// Size, line height, weight and letter spacing come from the tier,
    /// resolved against the view tree's [`DesignTokens`](crate::DesignTokens)
    /// at layout, so a theme or density change restyles the text without a
    /// rebuild. Text without a tier is [`TextTier::Body`](crate::TextTier::Body).
    /// Metrics set before this call are dropped; set them after it to
    /// override the tier.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Settings")
    ///     .text_tier(TextTier::Title)
    /// ```
    #[inline]
    pub fn text_tier(mut self, tier: crate::api::design::TextTier) -> Self {
        self.text_content_mut().set_tier(tier);
        self
    }

    /// Sets the font size in logical pixels, keeping the tier.
    ///
    /// Line height follows at the tier's leading ratio; a line height set
    /// before this call is dropped. Prefer [`text_tier`](Self::text_tier):
    /// a size is the override, for the value the ramp has no tier for.
    /// If no text content exists, creates one with an empty string.
    ///
    /// A size below zero, an infinite one, or one that is not a number
    /// counts as zero, and text of no size draws nothing and takes no width.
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
        self.text_content_mut().set_font_size(size);
        self
    }

    /// Sets the line height in logical pixels.
    ///
    /// Use this to override the tier's leading.
    /// If no text content exists, creates one with an empty string.
    ///
    /// A height below zero, an infinite one, or one that is not a number
    /// counts as zero: the text draws about its line and takes no height.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        self.text_content_mut().set_line_height(height);
        self
    }

    /// Sets the font family name.
    ///
    /// Accepts either a concrete installed/loaded family name (such as
    /// `"Inter"` or `"Menlo"`) or a CSS generic family (`"monospace"`,
    /// `"serif"`, `"sans-serif"`, `"cursive"`, `"fantasy"`, matched
    /// case-insensitively). Generic families resolve to the platform's
    /// configured face, and unknown or unavailable names fall back to the
    /// default sans-serif family.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Hello")
    ///     .font_family("Inter")
    /// ```
    #[inline]
    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        let tc = self.text_content_mut();
        tc.font_family = Some(family.into());
        self
    }

    /// Sets the letter spacing (tracking) in logical pixels.
    ///
    /// Positive values spread characters apart, negative values tighten them.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("HEADING")
    ///     .font_size(24.0)
    ///     .letter_spacing(1.5)  // Loose tracking for headings
    /// ```
    #[inline]
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.text_content_mut().set_letter_spacing(spacing);
        self
    }

    /// Sets the font weight for this view's text content.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Bold heading")
    ///     .text_weight(FontWeight::Bold)
    /// ```
    #[inline]
    pub fn text_weight(mut self, weight: FontWeight) -> Self {
        self.text_content_mut().set_weight(weight);
        self
    }

    /// Sets the font weight to bold (700).
    ///
    /// Shorthand for `.text_weight(FontWeight::Bold)`.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Important")
    ///     .text_bold()
    /// ```
    #[inline]
    pub fn text_bold(self) -> Self {
        self.text_weight(FontWeight::Bold)
    }

    /// Sets the font style for this view's text content.
    ///
    /// Resolves the actual italic/oblique typeface from
    /// the font family, providing true italic letterforms (not geometric skew).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Emphasized text")
    ///     .text_style(FontStyle::Italic)
    /// ```
    #[inline]
    pub fn text_style(mut self, style: FontStyle) -> Self {
        let tc = self.text_content_mut();
        tc.style = Some(style);
        self
    }

    /// Sets the font style to italic.
    ///
    /// Shorthand for `.text_style(FontStyle::Italic)`.
    /// Resolves the actual italic typeface from the font family,
    /// providing true italic letterforms (e.g., different 'a', 'g' shapes).
    ///
    /// For geometric skew (faux italic), use the `TextTransform::italic()` API instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Italic text")
    ///     .text_italic()
    /// ```
    #[inline]
    pub fn text_italic(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.style = Some(FontStyle::Italic);
        self
    }

    /// Enables resolution-independent SDF rendering for this view's text.
    ///
    /// When enabled, glyphs are rendered from a Multi-channel Signed Distance
    /// Field (MTSDF) atlas and stay sharp at any size. Each glyph is cached
    /// once regardless of size, so this is the right choice for:
    ///
    /// - **Animated font sizes** — a pulsing label rasterizes a fresh bitmap
    ///   set per unique size without this flag, eventually churning the
    ///   raster atlas; with it, every size reuses the same distance field
    /// - **Zoom features** for accessibility
    /// - **Headlines** that appear at many sizes across the app
    ///
    /// Leave it off (the default) for static body text: the raster atlas is
    /// more memory-efficient (~1 MB vs ~16 MB for the SDF atlas) and slightly
    /// crisper at small fixed sizes it was rasterized for.
    ///
    /// # Interactions
    ///
    /// - **Vibrant text wins.** Backdrop-adaptive (vibrant) text has no SDF
    ///   variant; text that is both vibrant and scalable renders through the
    ///   vibrant raster pipeline and this flag is ignored.
    /// - **Shadows and outlines stay scalable.** A styled scalable label
    ///   draws its shadow (hard or blurred) and outline from the same
    ///   distance field as its fill, so they stay sharp as it scales.
    ///
    /// # Feature Requirement
    ///
    /// Requires the `text-sdf` feature. Without it (or when SDF resources are
    /// unavailable at runtime) this method still compiles and the text
    /// gracefully falls back to raster rendering.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Pulsing headline")
    ///     .text_size(animated_size.get())
    ///     .text_scalable()
    /// ```
    #[inline]
    pub fn text_scalable(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.scalable = true;
        self
    }

    /// Sets OpenType font features for this view's text content.
    ///
    /// Features are applied during text shaping. The font must support
    /// the requested features for them to have any visible effect.
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::FontFeatures;
    ///
    /// View::new()
    ///     .text("0123456789")
    ///     .font_features(FontFeatures::new().tabular_figures().slashed_zero())
    /// ```
    #[inline]
    pub fn font_features(mut self, features: FontFeatures) -> Self {
        let tc = self.text_content_mut();
        tc.font_features = Some(features);
        self
    }

    /// Sets OpenType variable-font axis settings for this view's text content.
    ///
    /// Axes (`wght`, `opsz`, `wdth`, `GRAD`, or custom 4-byte tags) are
    /// applied during shaping and rasterization.
    #[inline]
    pub fn font_variations(mut self, variations: FontVariations) -> Self {
        let tc = self.text_content_mut();
        tc.font_variations = Some(variations);
        self
    }

    /// Sets text editing decorations (caret, selection).
    ///
    /// The compositor computes geometry from the shaped text buffer.
    /// Requires `.text()` to have been called first.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, TextEditInfo, CaretInfo, Color};
    ///
    /// View::new()
    ///     .text("hello world")
    ///     .text_edit_info(Some(TextEditInfo {
    ///         caret: Some(CaretInfo {
    ///             byte_offset: 5,
    ///             color: Color::WHITE,
    ///             width: 2.0,
    ///             corner_radius: 1.0,
    ///             height_padding: 2.0,
    ///         }),
    ///         selection: None,
    ///     }))
    /// ```
    #[inline]
    pub fn text_edit_info(mut self, info: Option<crate::api::text_content::TextEditInfo>) -> Self {
        let tc = self.text_content_mut();
        tc.edit_info = info;
        self
    }

    /// Sets the inherited text color on this view's [`Style`].
    ///
    /// Follows CSS `color` inheritance: colors this view's own text (if any)
    /// and is inherited by descendant views that do not set their own
    /// `text_color`, without allocating a [`TextContent`] on container views.
    ///
    /// Calling `.style(...)` afterwards with a `Style` whose `text_color` is
    /// `None` preserves this color; setting an explicit `Style::text_color`
    /// overrides it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Warning!")
    ///     .text_color(Color::linear_rgb(1.0, 0.0, 0.0))
    /// ```
    #[inline]
    pub fn text_color(mut self, color: Color) -> Self {
        self.style.text_color = Some(color);
        self
    }

    /// Sets horizontal text alignment within the View.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn text_align(mut self, align: TextAlign) -> Self {
        let tc = self.text_content_mut();
        tc.align = Some(align);
        self
    }

    /// Sets vertical text alignment within the View.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn text_valign(mut self, valign: TextValign) -> Self {
        let tc = self.text_content_mut();
        tc.valign = Some(valign);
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
        let tc = self.text_content_mut();
        tc.align = Some(TextAlign::Center);
        tc.valign = Some(TextValign::Center);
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
        let tc = self.text_content_mut();
        tc.overflow = overflow;
        self
    }

    /// Wraps the text onto as many lines as its width needs — the default,
    /// restated after a [`truncate`](Self::truncate).
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn wrap(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = TextOverflow::Wrap { max_lines: None };
        self
    }

    /// Wraps the text onto at most `lines` lines, truncating the last with
    /// an ellipsis.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("This is a long paragraph that will wrap to multiple lines...")
    ///     .max_lines(3)
    /// ```
    #[inline]
    pub fn max_lines(mut self, lines: u32) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = TextOverflow::Wrap {
            max_lines: Some(lines),
        };
        self
    }

    /// Keeps the text on one line, truncated with an ellipsis where it
    /// overflows its width: the mode for chrome in a constrained row — a
    /// tab, a table cell, a menu item. Shorthand for
    /// `.text_overflow(TextOverflow::Ellipsis)`.
    ///
    /// If no text content exists, creates one with an empty string.
    #[inline]
    pub fn truncate(mut self) -> Self {
        let tc = self.text_content_mut();
        tc.overflow = TextOverflow::Ellipsis;
        self
    }

    /// Returns a reference to the text content, if any.
    #[inline]
    pub fn text_content(&self) -> Option<&TextContent> {
        self.text_content.as_deref()
    }

    // === Text Styling Methods ===

    /// Adds a hard drop shadow to the text.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Shadowed Text")
    ///     .text_shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0])
    /// ```
    #[inline]
    pub fn text_shadow(mut self, color: Color, offset: [f32; 2]) -> Self {
        let tc = self.text_content_mut();
        tc.shadow = Some(TextShadow::new(color, offset));
        self
    }

    /// Adds a blurred drop shadow to the text.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Soft Shadow")
    ///     .text_blur_shadow(Color::BLACK.with_alpha(0.4), [3.0, 3.0], 4.0)
    /// ```
    #[inline]
    pub fn text_blur_shadow(mut self, color: Color, offset: [f32; 2], blur: f32) -> Self {
        let tc = self.text_content_mut();
        tc.shadow = Some(TextShadow::new(color, offset).blur(blur));
        self
    }

    /// Adds an outline/stroke to the text.
    ///
    /// The outline grows outward from the glyph edge and renders under the
    /// fill; to match CSS `-webkit-text-stroke` (a centered stroke), use half
    /// the CSS width.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Outlined Text")
    ///     .text_outline(Color::BLACK, 1.5)
    /// ```
    #[inline]
    pub fn text_outline(mut self, color: Color, width: f32) -> Self {
        let tc = self.text_content_mut();
        tc.outline = Some(TextOutline::new(color, width));
        self
    }

    /// Makes the text backdrop-adaptive with a custom [`VibrantTextConfig`]:
    /// its color is chosen per pixel from the luminance behind it.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Overlay")
    ///     .text_vibrant(VibrantTextConfig::with_colors(
    ///         [0.9, 0.95, 1.0, 1.0],
    ///         [0.05, 0.1, 0.15, 1.0],
    ///     ))
    /// ```
    #[inline]
    pub fn text_vibrant(mut self, config: VibrantTextConfig) -> Self {
        let tc = self.text_content_mut();
        tc.vibrant = Some(config);
        self
    }

    /// Makes the text backdrop-adaptive with the default palette: white over
    /// dark backdrops, near-black over light ones.
    ///
    /// If no text content exists, creates one with an empty string.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .text("Menu Item")
    ///     .text_vibrant_auto()
    /// ```
    #[inline]
    pub fn text_vibrant_auto(self) -> Self {
        self.text_vibrant(VibrantTextConfig::default())
    }

    // === Accessibility Methods ===
    //
    // Declaring semantics is plain data and always available; the `a11y`
    // feature gates only the AccessKit backend that consumes it.

    /// Sets full accessibility attributes for this view.
    #[inline]
    pub fn accessibility(mut self, attrs: AccessibilityAttrs) -> Self {
        self.a11y = Some(Box::new(attrs));
        self
    }

    /// Sets the accessible label (name) for screen readers.
    ///
    /// This is the primary text that assistive technologies will announce.
    #[inline]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.a11y_mut().label = Some(label.into());
        self
    }

    /// Sets the accessible description for additional context.
    #[inline]
    pub fn a11y_description(mut self, desc: impl Into<String>) -> Self {
        self.a11y_mut().description = Some(desc.into());
        self
    }

    /// Sets the semantic role for accessibility.
    #[inline]
    pub fn role(mut self, role: Role) -> Self {
        self.a11y_mut().role = role;
        self
    }

    /// Marks this view as disabled for accessibility.
    #[inline]
    pub fn a11y_disabled(mut self, disabled: bool) -> Self {
        self.a11y_mut().disabled = disabled;
        self
    }

    /// Hides this view from the accessibility tree.
    ///
    /// Use for decorative elements that don't convey meaningful information.
    #[inline]
    pub fn a11y_hidden(mut self, hidden: bool) -> Self {
        self.a11y_mut().hidden = hidden;
        self
    }

    /// Reports whether this view's controlled section is currently shown
    /// (maps to AccessKit's expanded property and `aria-expanded` on web).
    ///
    /// Use on disclosure triangles, collapsible group headers, and menu
    /// triggers so assistive technologies announce "expanded" or
    /// "collapsed" alongside the label.
    #[inline]
    pub fn a11y_expanded(mut self, expanded: bool) -> Self {
        self.a11y_mut().expanded = Some(expanded);
        self
    }

    /// Reports whether this control is checked (maps to AccessKit's toggled
    /// property and `aria-checked` on web).
    ///
    /// Use on checkboxes, toggles and checkable menu items, so assistive
    /// technologies announce the state alongside the label.
    #[inline]
    pub fn a11y_checked(mut self, checked: bool) -> Self {
        self.a11y_mut().checked = Some(checked);
        self
    }

    /// Reports whether this control is selected (maps to AccessKit's selected
    /// property and `aria-selected` on web).
    ///
    /// Use on tabs, list rows, tree items and option rows — the one of a set
    /// that is current, as distinct from a checkbox's independent state.
    #[inline]
    pub fn a11y_selected(mut self, selected: bool) -> Self {
        self.a11y_mut().selected = Some(selected);
        self
    }

    /// Reports the value this control holds: a field's text, a slider's
    /// position, a select's chosen option.
    ///
    /// A screen reader reads it after the label, so it is what tells the
    /// reader what the control currently says. An editable view — one with an
    /// [`on_ime`](Self::on_ime) handler — also has this value replaced when
    /// assistive technology sets a new one.
    #[inline]
    pub fn a11y_value(mut self, value: impl Into<String>) -> Self {
        self.a11y_mut().value = Some(value.into());
        self
    }

    /// Reports where a numeric control stands and the range it moves in: a
    /// slider's position, a progress bar's completion, a spin button's number.
    ///
    /// Both travel together — a position without its range cannot be
    /// announced as a proportion, and a range without a position reads as
    /// indeterminate. This is what platforms read from a slider or a progress
    /// bar; [`a11y_value`](Self::a11y_value) is for controls whose value is
    /// text.
    #[inline]
    pub fn a11y_number(mut self, value: f64, range: std::ops::RangeInclusive<f64>) -> Self {
        let a11y = self.a11y_mut();
        a11y.numeric_value = Some(value);
        a11y.value_min = Some(*range.start());
        a11y.value_max = Some(*range.end());
        self
    }

    /// Reports how many items a list holds, so a screen reader can announce
    /// a row as "3 of 40" rather than merely "3".
    ///
    /// Belongs on the list, and on each of its items through
    /// [`a11y_in_set`](Self::a11y_in_set): AccessKit reads the total from the
    /// nearest ancestor that declares one, ARIA reads it from the item.
    #[inline]
    pub fn a11y_set_size(mut self, size: usize) -> Self {
        self.a11y_mut().set_size = Some(size);
        self
    }

    /// Reports where an item stands within a set of `total`, counted from
    /// zero and announced from one.
    ///
    /// Both travel together for the same reason a number carries its range.
    /// State it rather than leaving it to be counted: a virtual list publishes
    /// only the rows on screen, and the first of those is rarely the first of
    /// the set.
    #[inline]
    pub fn a11y_in_set(mut self, position: usize, total: usize) -> Self {
        let a11y = self.a11y_mut();
        a11y.position_in_set = Some(position);
        a11y.set_size = Some(total);
        self
    }

    /// Reports the scroll position of the view keyed `key`, along `axis` — a
    /// scrollbar saying where its container stands.
    ///
    /// Resolved when the tree is published, against the live scroll offsets,
    /// so the number is where the content is now and not where it was when the
    /// bar was last built. Pair it with
    /// [`a11y_number`](Self::a11y_number) or the range alone: the position
    /// comes from here, the range from the content and viewport sizes.
    #[inline]
    pub fn a11y_scroll_position(
        mut self,
        key: impl Into<String>,
        axis: crate::a11y::ScrollAxis,
    ) -> Self {
        self.a11y_mut().scroll_position = Some(crate::a11y::ScrollPositionSource {
            key: key.into(),
            axis,
        });
        self
    }

    /// Reports which way a sortable column is currently sorted.
    ///
    /// A column that can be sorted but is not carries no direction — the
    /// absence is what says "sortable, unsorted".
    #[inline]
    pub fn a11y_sort_direction(mut self, direction: crate::a11y::SortDirection) -> Self {
        self.a11y_mut().sort_direction = Some(direction);
        self
    }

    /// Reports that an editable view takes line breaks, so a screen reader
    /// navigates it by line.
    ///
    /// Derived from an [`ime_content`](Self::ime_content) declaration that
    /// accepts them; set it directly on a view that takes no IME declaration,
    /// such as a disabled field that still reads as multiline.
    #[inline]
    pub fn a11y_multiline(mut self, multiline: bool) -> Self {
        self.a11y_mut().multiline = multiline;
        self
    }

    /// Sets the placeholder a screen reader announces while an editable view
    /// is empty.
    #[inline]
    pub fn a11y_placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.a11y_mut().placeholder = Some(placeholder.into());
        self
    }

    /// Declares what opens when this control is activated — a menu button or
    /// a select trigger opens a [`Menu`](crate::a11y::HasPopup::Menu).
    ///
    /// Maps to AccessKit's has-popup property and `aria-haspopup` on web.
    /// Without it a screen reader announces a menu button as a plain button,
    /// so a reader cannot tell an action from a list of choices.
    #[inline]
    pub fn a11y_has_popup(mut self, popup: crate::a11y::HasPopup) -> Self {
        self.a11y_mut().has_popup = Some(popup);
        self
    }

    /// Reports the keyboard shortcut that performs this control's action, so
    /// assistive technologies can announce it with the label.
    #[inline]
    pub fn a11y_keyboard_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.a11y_mut().keyboard_shortcut = Some(shortcut.into());
        self
    }

    /// Names this control by the text of the view keyed `caption_key` — the
    /// caption of a form field naming the input beneath it.
    ///
    /// The caption keeps its text and the control keeps none: assistive
    /// technology follows the relation, so editing the caption renames the
    /// control with it. Use it wherever the name a reader needs is already on
    /// screen; [`label`](Self::label) is for a name that is not.
    ///
    /// The relation lands on whichever view carries the accessible role —
    /// this one if it has a role of its own, otherwise the first view within
    /// it that does. A composed widget is often a plain container around its
    /// control (a text input packed with its validation message), and a name
    /// on the container is a name the control does not have.
    ///
    /// The caption replaces whatever name the control gave itself, in either
    /// order of declaration: assistive technology takes a node's own label
    /// first and never follows the relation, so the bridge drops the label
    /// when it publishes the relation. A [`label`](Self::label) is still worth
    /// setting as the fallback.
    ///
    /// The key must belong to the same tree; an overlay layer names its own
    /// captions. A key that resolves to nothing is dropped when publishing,
    /// and the control keeps the name it gave itself.
    #[inline]
    pub fn a11y_labelled_by(mut self, caption_key: impl Into<String>) -> Self {
        let key = caption_key.into();
        if !self.name_role_bearing(&key) {
            self.a11y_mut().labelled_by = Some(key);
        }
        self
    }

    /// Records `caption_key` on the first view carrying a role — depth first,
    /// this view before its children, skipping what is hidden from the
    /// accessibility tree since nothing there is published. Reports whether
    /// one was found.
    fn name_role_bearing(&mut self, caption_key: &str) -> bool {
        if let Some(a11y) = self.a11y.as_deref_mut() {
            if a11y.hidden {
                return false;
            }
            if a11y.role != Role::GenericContainer {
                a11y.labelled_by = Some(caption_key.to_owned());
                return true;
            }
        }
        self.children
            .iter_mut()
            .any(|child| child.name_role_bearing(caption_key))
    }

    /// Sets live-region behavior, so assistive technologies announce changes
    /// to this view's content (maps to AccessKit's live property and
    /// `aria-live` on web).
    ///
    /// Use [`Live::Polite`] for status updates that can wait for a pause
    /// (toasts, progress) and [`Live::Assertive`] for updates the user must
    /// hear immediately (errors).
    #[inline]
    pub fn live(mut self, live: Live) -> Self {
        self.a11y_mut().live = live;
        self
    }

    /// Returns a reference to the accessibility attributes.
    #[inline]
    pub fn a11y(&self) -> &AccessibilityAttrs {
        static DEFAULT_A11Y: AccessibilityAttrs = AccessibilityAttrs::new();
        self.a11y.as_deref().unwrap_or(&DEFAULT_A11Y)
    }
}
