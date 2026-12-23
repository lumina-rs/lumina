//! Event handlers, interactive styles, transitions, focus, drag/drop, and pan gestures on [`View`](super::View).

use super::*;

impl View {
    // === Event Handlers ===

    /// Registers a click handler.
    ///
    /// The handler takes no arguments and the event is always consumed.
    /// For access to the [`PointerEvent`], use [`on_click_event`](Self::on_click_event).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_click(|| println!("Clicked!"))
    /// ```
    #[inline]
    pub fn on_click<F: Fn() + 'static>(self, handler: F) -> Self {
        self.on_click_event(move |_| {
            handler();
            EventResult::Consume
        })
    }

    /// Registers a click handler with access to the [`PointerEvent`].
    ///
    /// Click events fire when a primary-button press this view owns is released
    /// inside it, and when a descendant's click propagates to it. The handler
    /// receives position, button, click count, and modifier information.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .on_click_event(|e| {
    ///         println!("Clicked at ({}, {})", e.x, e.y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_click_event<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_click = Some(Box::new(handler));
        self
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

    /// Registers a long-press handler for touch input.
    ///
    /// Fires when a touch contact stays within touch slop for
    /// [`LONG_PRESS_DURATION`](crate::layout::LONG_PRESS_DURATION) (500 ms) on
    /// winit/web/Android or when the evdev recognizer emits
    /// `TouchGesture::LongPress`. Returning [`EventResult::Consume`] suppresses
    /// click synthesis on finger release; returning
    /// [`EventResult::ConsumeAndCapture`] additionally captures subsequent
    /// touch moves on this view (e.g. for touch caret-loupe dragging).
    #[inline]
    pub fn on_long_press<F: Fn(&PointerEvent) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_handlers().on_long_press = Some(Box::new(handler));
        self
    }

    /// Registers a pointer down handler.
    ///
    /// Returning anything but `Propagate` makes this view the press's owner, so
    /// the release and the click stay with it — a text field consumes its
    /// press so a click never reaches the row around it. Return
    /// `EventResult::ConsumeAndCapture` to capture all future pointer events to
    /// this view (for drag operations).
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
    /// Fires when the pointer enters this view or any descendant from outside
    /// it; moving between its children does not fire it again. Position is the
    /// entry point, useful for directional effects.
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
    /// Fires when the pointer leaves this view and all of its descendants.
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

    /// Registers a magnify (pinch-to-zoom) handler.
    ///
    /// Receives trackpad pinch gesture events with incremental scale deltas.
    /// The handler bubbles up to the nearest ancestor, similar to scroll events.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let zoom = Signal::new(1.0_f32);
    ///
    /// View::new()
    ///     .on_magnify({
    ///         let z = zoom.clone();
    ///         move |e| {
    ///             z.update(|v| *v = (*v * (1.0 + e.delta)).clamp(0.1, 10.0));
    ///             EventResult::Consume
    ///         }
    ///     })
    /// ```
    #[inline]
    pub fn on_magnify<F: Fn(&MagnifyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_magnify = Some(Box::new(handler));
        self
    }

    /// Registers an event filter that runs before any handler on this view.
    ///
    /// The filter receives every event dispatched to this view. If it returns
    /// [`FilterResult::Consume`], the corresponding handler is skipped entirely.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Intercept Cmd+scroll for zoom, let other scroll events through
    /// View::new()
    ///     .event_filter(|event| {
    ///         if let Event::Scroll(e) = event {
    ///             if e.modifiers.meta {
    ///                 return FilterResult::Consume;
    ///             }
    ///         }
    ///         FilterResult::Pass
    ///     })
    ///     .on_scroll(|e| { /* only fires for non-Cmd scroll */ })
    /// ```
    #[inline]
    pub fn event_filter<F: for<'a> Fn(&Event<'a>) -> FilterResult + 'static>(
        mut self,
        filter: F,
    ) -> Self {
        self.ensure_handlers().event_filter = Some(Box::new(filter));
        self
    }

    /// Registers a focus gained handler.
    ///
    /// If the view already carries an `on_focus` handler (for example from a
    /// built widget), both handlers run in registration order so chaining an
    /// observer onto a widget never clobbers its internal focus bookkeeping.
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
        let slot = &mut self.ensure_handlers().on_focus;
        *slot = Some(match slot.take() {
            Some(prev) => Box::new(move || {
                let prev_res = prev();
                let next_res = handler();
                if next_res == EventResult::Propagate {
                    prev_res
                } else {
                    next_res
                }
            }),
            None => Box::new(handler),
        });
        self
    }

    /// Registers a focus lost handler.
    ///
    /// If the view already carries an `on_blur` handler (for example from a
    /// built widget), both handlers run in registration order so chaining an
    /// observer onto a widget never clobbers its internal blur bookkeeping.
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
        let slot = &mut self.ensure_handlers().on_blur;
        *slot = Some(match slot.take() {
            Some(prev) => Box::new(move || {
                let prev_res = prev();
                let next_res = handler();
                if next_res == EventResult::Propagate {
                    prev_res
                } else {
                    next_res
                }
            }),
            None => Box::new(handler),
        });
        self
    }

    /// Registers a key down handler.
    ///
    /// Receives keys, and typed characters, while this view or a descendant is
    /// focused and nothing nearer the focus consumed them. Return `Propagate`
    /// for a key this view gives no meaning, so its ancestors and the app get
    /// it.
    ///
    /// If the view already carries an `on_key_down` handler (for example from a
    /// built widget such as a text input or scroll view), the newly registered
    /// handler runs first and falls through to the existing handler whenever it
    /// returns [`EventResult::Propagate`].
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
        let slot = &mut self.ensure_handlers().on_key_down;
        *slot = Some(match slot.take() {
            Some(prev) => Box::new(move |e| {
                let res = handler(e);
                if res == EventResult::Propagate {
                    prev(e)
                } else {
                    res
                }
            }),
            None => Box::new(handler),
        });
        self
    }

    /// Registers a key up handler.
    ///
    /// Receives releases while this view or a descendant is focused and nothing
    /// nearer the focus consumed them. If an `on_key_up` handler is already
    /// registered on this view, the newly registered handler runs first and
    /// falls through to the existing handler on [`EventResult::Propagate`].
    #[inline]
    pub fn on_key_up<F: Fn(&KeyEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        let slot = &mut self.ensure_handlers().on_key_up;
        *slot = Some(match slot.take() {
            Some(prev) => Box::new(move |e| {
                let res = handler(e);
                if res == EventResult::Propagate {
                    prev(e)
                } else {
                    res
                }
            }),
            None => Box::new(handler),
        });
        self
    }

    /// Registers a standard command handler on the focus responder chain.
    ///
    /// Receives [`StandardCommand`] values dispatched through
    /// [`ViewTree::handle_command`](crate::ViewTree::handle_command) while this
    /// view or one of its descendants has focus and no closer view consumed the
    /// command. Return [`EventResult::Propagate`] for commands this view does
    /// not handle so they bubble to ancestors and the app-level fallback.
    ///
    /// If this view already carries an `on_command` handler, the newly
    /// registered handler runs first and falls through to the existing handler
    /// whenever it returns [`EventResult::Propagate`].
    #[inline]
    pub fn on_command<F: Fn(StandardCommand) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        let next: CommandHandler = match self.command_handler.take() {
            Some(prev) => Box::new(move |cmd| {
                let res = handler(cmd);
                if res == EventResult::Propagate {
                    prev(cmd)
                } else {
                    res
                }
            }),
            None => Box::new(handler),
        };
        self.command_handler = Some(Box::new(next));
        self
    }

    /// Registers an IME event handler.
    ///
    /// IME (Input Method Editor) events are used for international text input,
    /// particularly for languages like Japanese, Chinese, and Korean that
    /// require composition before final text is committed.
    ///
    /// Only receives events when this view is focused. The handler receives
    /// [`ImeEvent`] variants for the different stages of IME composition.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, ImeEvent, EventResult};
    ///
    /// View::new()
    ///     .on_ime(|event| {
    ///         match event {
    ///             ImeEvent::Enabled => {
    ///                 println!("IME activated");
    ///             }
    ///             ImeEvent::Preedit { text, cursor } => {
    ///                 // Display composition preview with underline
    ///                 preedit.set(text.clone());
    ///             }
    ///             ImeEvent::Commit(text) => {
    ///                 // Insert final text into buffer
    ///                 buffer.push_str(text);
    ///             }
    ///             ImeEvent::Disabled => {
    ///                 // Clear any composition state
    ///                 preedit.set(String::new());
    ///             }
    ///         }
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn on_ime<F: Fn(&ImeEvent) -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_handlers().on_ime = Some(Box::new(handler));
        // The handler is the channel platform text edits and a screen
        // reader's SetValue arrive on, so having one is what makes the view
        // editable — there is no second way to say it, and no way for the two
        // to disagree.
        self.a11y_mut().editable = true;
        self
    }

    /// Returns a reference to the event handlers, if any.
    #[inline]
    pub fn handlers(&self) -> Option<&EventHandlers> {
        self.handlers.as_deref()
    }

    /// Returns a mutable reference to the event handlers, if any.
    ///
    /// Pairs with [`handlers()`](Self::handlers) to enable higher-level
    /// widget wrappers (e.g. gesture primitives that compose on top of an
    /// already-configured view) to capture, chain, or replace the existing
    /// pointer / key / focus handlers instead of only being able to set
    /// new ones.
    #[inline]
    pub fn handlers_mut(&mut self) -> Option<&mut EventHandlers> {
        self.handlers.as_deref_mut()
    }

    /// Ensures the handlers struct exists and returns a mutable reference.
    fn ensure_handlers(&mut self) -> &mut EventHandlers {
        self.handlers.get_or_insert_with(Box::default)
    }

    // === Interactive Styles ===

    /// Sets the style to apply when the view is hovered.
    ///
    /// The hover style is interpolated based on the current animation progress.
    /// ViewTree tracks hover state automatically based on pointer position.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .style(Style::new().background(Color::hex(0x3B82F6)))
    ///     .hover_style(StyleOverride::new()
    ///         .background(Color::hex(0x60A5FA)))
    ///     .transition(Transition::SNAPPY)
    /// ```
    #[inline]
    pub fn hover_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive()
            .set_style(InteractionState::Hover, style);
        self
    }

    /// Sets the style to apply when the view has keyboard focus.
    ///
    /// Focus styles typically include an outline (focus ring) for accessibility.
    /// ViewTree tracks focus state, and the style applies only to focus that
    /// arrived by keyboard, as CSS `:focus-visible` does: a click focuses a
    /// view without ringing it.
    ///
    /// The style follows the view's own focus. A part of a larger control (a
    /// checkbox's box, when the whole row takes Tab) never has focus itself:
    /// have it [`follow_group`](Self::follow_group) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .focused_style(StyleOverride::new()
    ///         .outline(2.0, Color::hex(0x93C5FD)))
    /// ```
    #[inline]
    pub fn focused_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive()
            .set_style(InteractionState::Focused, style);
        self
    }

    /// Sets the style to apply when the view is selected.
    ///
    /// Selection state is managed via `ViewTree::set_selected()`.
    /// Common for list items, toggles, and other selectable elements.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .selected_style(StyleOverride::new()
    ///         .background(Color::hex(0xDBEAFE)))
    /// ```
    #[inline]
    pub fn selected_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive()
            .set_style(InteractionState::Selected, style);
        self
    }

    /// Sets the style to apply when the view is being pressed.
    ///
    /// Pressed state is tracked automatically from pointer down to pointer up.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .pressed_style(StyleOverride::new()
    ///         .background(Color::hex(0x2563EB))
    ///         .scale(0.98))
    ///     .pressed_transition(Transition::INSTANT)  // Immediate feedback
    /// ```
    #[inline]
    pub fn pressed_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive()
            .set_style(InteractionState::Pressed, style);
        self
    }

    /// Sets the style to apply when the view is disabled.
    ///
    /// Disabled state is managed via `ViewTree::set_disabled()`.
    /// When disabled, hover/focus/pressed visuals are suppressed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .disabled_style(StyleOverride::new()
    ///         .opacity(0.5))
    /// ```
    #[inline]
    pub fn disabled_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive()
            .set_style(InteractionState::Disabled, style);
        self
    }

    // === Interaction Groups ===

    /// Marks this view as an interaction group: a control whose hover, focus,
    /// press, selection and disabled state its parts can follow.
    ///
    /// A control is often one view that takes the input and other views that
    /// show it: a checkbox row takes Tab and the click, and the box inside it
    /// draws the focus ring. A state style reads the state of the view it is
    /// set on, so the box's `focused_style` alone would never apply. Marking
    /// the row a group lets any descendant take a state from the row with
    /// [`follow_group`](Self::follow_group), which is what CSS writes as
    /// `.row:focus-visible .box`.
    ///
    /// A group is tracked for hover like any interactive view, so its
    /// followers have a hover to read; the mark changes nothing else about
    /// the view, and which view takes Tab or a click is decided as before.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Color, InteractionState, Style, StyleOverride, View};
    ///
    /// let checkbox_box = View::new()
    ///     .style(Style::new().size(18.0, 18.0))
    ///     .focused_style(StyleOverride::new().outline(2.0, Color::hex(0x93C5FD)))
    ///     .follow_group(InteractionState::Focused);
    ///
    /// // Tab lands on the row; the ring draws on the box.
    /// View::new()
    ///     .interaction_group()
    ///     .focusable(true)
    ///     .child(checkbox_box)
    ///     .child(View::new().text("Remember me"))
    /// ```
    #[inline]
    pub fn interaction_group(mut self) -> Self {
        self.interaction_group = true;
        self
    }

    /// Takes `state` from this view's interaction group instead of from the
    /// view itself.
    ///
    /// The group is the nearest ancestor marked
    /// [`interaction_group`](Self::interaction_group). This view's style for
    /// `state` ([`hover_style`](Self::hover_style),
    /// [`focused_style`](Self::focused_style),
    /// [`selected_style`](Self::selected_style),
    /// [`pressed_style`](Self::pressed_style) or
    /// [`disabled_style`](Self::disabled_style)) then applies while the group
    /// is in that state, on this view's own transition, and the view's own
    /// state no longer drives it. States not followed stay the view's own, so
    /// a part can keep its own hover and still ring with its group's focus.
    /// Call once per state to follow several.
    ///
    /// With no group among its ancestors the followed state never applies,
    /// and a warning is logged.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // A caption that brightens while its row is selected or hovered.
    /// View::new()
    ///     .text("Edited yesterday")
    ///     .selected_style(StyleOverride::new().text_color(Color::WHITE))
    ///     .hover_style(StyleOverride::new().text_color(Color::WHITE))
    ///     .follow_group(InteractionState::Selected)
    ///     .follow_group(InteractionState::Hover)
    ///
    /// // A slider's thumb: the container takes the press and the capture
    /// // wherever on the slider it lands, and the thumb shows it.
    /// View::new()
    ///     .style(Style::new().pointer_events(false))
    ///     .pressed_style(StyleOverride::new().scale(1.2))
    ///     .follow_group(InteractionState::Pressed)
    /// ```
    #[inline]
    pub fn follow_group(mut self, state: InteractionState) -> Self {
        let interactive = self.ensure_interactive();
        interactive.group_states = interactive.group_states.with(state);
        self
    }

    // === Transitions ===

    /// Sets this view's transition for every state without its own override.
    ///
    /// Views that don't call this animate with the renderer's ambient default,
    /// the motion profile of its
    /// [`DesignTokens`](crate::Renderer::set_design_tokens), which is how a
    /// design language sets motion once for the whole app.
    /// Call this only where a view deliberately departs from that default.
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .hover_style(hover_override)
    ///     .pressed_style(pressed_override)
    ///     .transition(Transition::SNAPPY)  // Both states use SNAPPY
    /// ```
    #[inline]
    pub fn transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().transition = Some(transition);
        self
    }

    /// Sets the transition for hover state (overrides default).
    ///
    /// # Example
    ///
    /// ```ignore
    /// View::new()
    ///     .hover_style(hover_override)
    ///     .hover_transition(Transition::SMOOTH)  // Slow hover fade
    ///     .pressed_style(pressed_override)
    ///     .pressed_transition(Transition::INSTANT)  // Immediate press
    /// ```
    #[inline]
    pub fn hover_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive()
            .set_transition_override(InteractionState::Hover, Some(transition));
        self
    }

    /// Sets the transition for focus state (overrides default).
    #[inline]
    pub fn focus_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive()
            .set_transition_override(InteractionState::Focused, Some(transition));
        self
    }

    /// Sets the transition for selected state (overrides default).
    #[inline]
    pub fn selected_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive()
            .set_transition_override(InteractionState::Selected, Some(transition));
        self
    }

    /// Sets the transition for pressed state (overrides default).
    #[inline]
    pub fn pressed_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive()
            .set_transition_override(InteractionState::Pressed, Some(transition));
        self
    }

    /// Sets the transition for disabled state (overrides default).
    #[inline]
    pub fn disabled_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive()
            .set_transition_override(InteractionState::Disabled, Some(transition));
        self
    }

    /// Sets the style override driven by an animated value (0.0–1.0).
    ///
    /// The value spring target is set via
    /// [`InteractionContext::set_value()`](crate::layout::InteractionContext::set_value).
    /// The override is interpolated at `t = value_spring.position()`. It is
    /// visual and never reaches layout; a laid-out size that should move on a
    /// spring is [`animate_size`](Self::animate_size)'s job.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // A meter's fill: full-width in layout, scaled by value spring.
    /// // scaleX=0 at spring=0, scaleX=1 at spring=1. transform_origin at
    /// // the left edge so the fill grows left-to-right.
    /// View::new()
    ///     .key("progress-fill")
    ///     .style(Style::new()
    ///         .width_percent(100.0).height_percent(100.0)
    ///         .scale_3d(0.0, 1.0, 1.0)
    ///         .transform_origin(0.0, 0.5))
    ///     .value_style(StyleOverride::new().scale_3d(1.0, 1.0, 1.0))
    ///     .value_transition(Transition::SMOOTH)
    /// ```
    #[inline]
    pub fn value_style(mut self, style: StyleOverride) -> Self {
        self.ensure_interactive().value = Some(style);
        self
    }

    /// Sets the transition for the value spring (overrides default).
    #[inline]
    pub fn value_transition(mut self, transition: Transition) -> Self {
        self.ensure_interactive().value_transition = Some(transition);
        self
    }

    /// Returns a reference to the interactive styles, if any.
    #[inline]
    pub fn interactive_styles(&self) -> Option<&InteractiveStyles> {
        self.interactive.as_deref()
    }

    /// Ensures the interactive styles struct exists and returns a mutable reference.
    fn ensure_interactive(&mut self) -> &mut InteractiveStyles {
        self.interactive.get_or_insert_with(Box::default)
    }

    // === Focus Navigation ===

    /// Sets where Tab and Shift+Tab reach this view, with the meaning of the
    /// web's `tabindex`.
    ///
    /// - Positive: ahead of every view without a positive index, lowest
    ///   first; views that share an index keep their tree order.
    /// - Zero: in tree order, where a view with no index sits. This is the
    ///   default, so zero only undoes another index.
    /// - Negative: out of the Tab order. The view can still be focused by a
    ///   click or from code.
    ///
    /// The index orders views and does not make one focusable: that is
    /// [`focusable`](Self::focusable).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Tab reaches the search field before anything else in the window.
    /// View::new()
    ///     .tab_index(1)
    ///     .on_click(|| {})
    /// ```
    #[inline]
    pub fn tab_index(mut self, index: i32) -> Self {
        self.tab_index = Some(index);
        self
    }

    /// Assigns this view to a focus group for spatial navigation.
    ///
    /// Within a focus group, arrow keys move focus based on visual position
    /// rather than tab order. Use path syntax for nested groups.
    ///
    /// # Path Syntax
    ///
    /// - `"toolbar"` - Flat group
    /// - `"toolbar/formatting"` - Nested group (formatting is inside toolbar)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Horizontal toolbar with arrow key navigation
    /// View::new()
    ///     .focus_group("toolbar")
    ///     .children(vec![
    ///         button("Bold"),    // ← → moves between these
    ///         button("Italic"),
    ///         button("Underline"),
    ///     ])
    /// ```
    #[inline]
    pub fn focus_group(mut self, group: impl Into<String>) -> Self {
        self.focus_group = Some(group.into());
        self
    }

    /// Sets explicit focusability for this view.
    ///
    /// By default, focusability is inferred from handlers and role:
    /// - Views with `on_click`, `on_focus`, or `on_key_down` are focusable
    /// - Views with interactive roles (Button, TextField, etc.) are focusable
    ///
    /// Use this to override the default behavior:
    /// - `true`: Force focusable even without handlers
    /// - `false`: Never focusable (for decorative elements)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Make a decorative view non-focusable
    /// View::new()
    ///     .focusable(false)
    ///     .on_click(|| {})  // Still clickable, but not via Tab
    ///
    /// // Make a container focusable for keyboard navigation
    /// View::new()
    ///     .focusable(true)  // Can receive focus without handlers
    /// ```
    #[inline]
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = Some(focusable);
        self
    }

    /// Declares the content type of this editable view for platform text
    /// input.
    ///
    /// Platform drivers use the declaration to configure the on-screen
    /// keyboard (numeric, email, …), assistive typing (autocorrect,
    /// autocapitalize), the enter key's label, and password isolation.
    /// Only meaningful on views that also have an [`on_ime`](Self::on_ime)
    /// handler.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::View;
    /// use lumina::api::ime::{ImeAction, ImeContentKind, ImeContentType};
    ///
    /// let view = View::new()
    ///     .ime_content(ImeContentType::new(ImeContentKind::Email).with_action(ImeAction::Next));
    /// ```
    #[inline]
    pub fn ime_content(mut self, content: crate::api::ime::ImeContentType) -> Self {
        // What the field accepts is also how it reads: one that takes line
        // breaks is announced as multiline, and a password is announced as
        // obscured and never publishes its text.
        let password = content.kind == crate::api::ime::ImeContentKind::Password;
        if content.multiline || password || self.a11y.is_some() {
            let a11y = self.a11y_mut();
            a11y.multiline = content.multiline;
            a11y.password = password;
        }
        self.ime_content = Some(content);
        self
    }

    // === User Data Extension ===

    /// Attaches arbitrary typed data to this view.
    ///
    /// The data can be retrieved via [`ViewTree::query_user_data`](crate::ViewTree::query_user_data) during
    /// rendering. Entries are keyed by type: attaching a value of a type
    /// already present replaces that entry, while values of different types
    /// coexist — independent subsystems can each attach their own
    /// registration to the same view.
    ///
    /// This accepts any `'static` type, including `Signal<T>` and other
    /// non-thread-safe types (View itself is not thread-safe due to closures).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // In lumina-ui
    /// struct TooltipRegistration {
    ///     content: String,
    ///     placement: Placement,
    /// }
    ///
    /// button("Hover me")
    ///     .user_data(TooltipRegistration {
    ///         content: "Help text".into(),
    ///         placement: Placement::Top,
    ///     })
    /// ```
    #[inline]
    pub fn user_data<T: Any + 'static>(mut self, data: T) -> Self {
        let entries = self.user_data.get_or_insert_with(Default::default);
        match entries.iter_mut().find(|e| e.as_ref().is::<T>()) {
            Some(entry) => *entry = Box::new(data),
            None => entries.push(Box::new(data)),
        }
        self
    }

    /// Returns a reference to the attached user data entry of type T, if any.
    #[inline]
    pub fn get_user_data<T: 'static>(&self) -> Option<&T> {
        self.user_data
            .as_ref()?
            .iter()
            .find_map(|e| e.downcast_ref())
    }

    // === Drag and Drop ===

    /// Lazily initializes and returns a mutable reference to the drag config.
    fn ensure_drag_config(&mut self) -> &mut crate::api::drag::DragConfig {
        self.drag
            .get_or_insert_with(|| Box::new(crate::api::drag::DragConfig::new()))
    }

    /// Marks this view as a drag source with the given payload.
    ///
    /// When the user presses and drags on this view (past a 5px threshold),
    /// a drag operation starts carrying the provided [`DragData`](crate::api::drag::DragData).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, DragData};
    ///
    /// View::new()
    ///     .text("Drag me")
    ///     .draggable(DragData::new(WidgetId(42)))
    /// ```
    #[inline]
    pub fn draggable(mut self, data: crate::api::drag::DragData) -> Self {
        self.ensure_drag_config().source = Some(crate::api::drag::DragSource {
            data,
            threshold: crate::api::drag::DEFAULT_DRAG_THRESHOLD,
        });
        self
    }

    /// Sets a custom drag threshold in logical pixels (default: 5.0).
    ///
    /// The pointer must move at least this far from the press point before
    /// the drag activates. Higher values prevent accidental drags; lower
    /// values make drags more responsive.
    ///
    /// Only meaningful on views that also have [`draggable()`](Self::draggable).
    #[inline]
    pub fn drag_threshold(mut self, pixels: f32) -> Self {
        if let Some(source) = self.ensure_drag_config().source.as_mut() {
            source.threshold = pixels;
        }
        self
    }

    /// Marks this view as a drop target that accepts drags matching the predicate.
    ///
    /// Use [`accepts::<T>()`](crate::api::drag::accepts) for simple type-based filtering,
    /// or provide a custom closure for advanced acceptance logic.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, EventResult};
    /// use lumina::drag::accepts;
    ///
    /// View::new()
    ///     .text("Drop here")
    ///     .drop_target(accepts::<WidgetId>())
    ///     .on_drop(|data, x, y| {
    ///         println!("Dropped at ({}, {})", x, y);
    ///         EventResult::Consume
    ///     })
    /// ```
    #[inline]
    pub fn drop_target<F: Fn(&crate::api::drag::DragData) -> bool + 'static>(
        mut self,
        accepts: F,
    ) -> Self {
        self.ensure_drag_config().target = Some(crate::api::drag::DropTarget {
            accepts: Box::new(accepts),
        });
        self
    }

    /// Sets the style override applied when a valid drag hovers over this drop target.
    ///
    /// Works like [`hover_style()`](Self::hover_style) but only activates during
    /// a drag-and-drop operation when the cursor is over this drop target and
    /// the payload passes the acceptance predicate.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{View, StyleOverride, Color};
    /// use lumina::drag::accepts;
    ///
    /// View::new()
    ///     .drop_target(accepts::<WidgetId>())
    ///     .drag_over_style(StyleOverride::new()
    ///         .border_color(Color::hex(0x3B82F6))
    ///         .background(Color::hex(0x3B82F6).with_alpha(0.1)))
    /// ```
    #[inline]
    pub fn drag_over_style(mut self, style: StyleOverride) -> Self {
        self.ensure_drag_config().drag_over_style = Some(style);
        self
    }

    /// Callback invoked when a drag operation starts from this source.
    ///
    /// Called after the pointer moves past the drag threshold.
    /// Return [`EventResult::Consume`] to proceed or
    /// [`EventResult::Propagate`] to cancel the drag.
    #[inline]
    pub fn on_drag_start<F: Fn(&crate::api::drag::DragData) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_drag_config().on_drag_start = Some(Box::new(handler));
        self
    }

    /// Callback invoked when a payload is dropped on this target.
    ///
    /// Receives the [`DragData`](crate::api::drag::DragData) payload and the drop position in window coordinates.
    /// Return [`EventResult::Consume`] to accept the drop.
    #[inline]
    pub fn on_drop<F: Fn(crate::api::drag::DragData, f32, f32) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_drag_config().on_drop = Some(Box::new(handler));
        self
    }

    /// Callback invoked when a drag enters this drop target's bounds.
    ///
    /// Use this for custom enter effects beyond what
    /// [`drag_over_style()`](Self::drag_over_style) provides.
    #[inline]
    pub fn on_drag_enter<F: Fn(&crate::api::drag::DragData) -> EventResult + 'static>(
        mut self,
        handler: F,
    ) -> Self {
        self.ensure_drag_config().on_drag_enter = Some(Box::new(handler));
        self
    }

    /// Callback invoked when a drag leaves this drop target's bounds.
    ///
    /// Pair with [`on_drag_enter()`](Self::on_drag_enter) to clean up
    /// custom enter effects.
    #[inline]
    pub fn on_drag_leave<F: Fn() -> EventResult + 'static>(mut self, handler: F) -> Self {
        self.ensure_drag_config().on_drag_leave = Some(Box::new(handler));
        self
    }

    /// Returns the drag configuration, if any.
    #[inline]
    pub(crate) fn drag_config(&self) -> Option<&crate::api::drag::DragConfig> {
        self.drag.as_deref()
    }

    // === Pan Gesture ===

    /// Recognizes a pan on this view, delivering [`PanPhase`]s to `handler`.
    ///
    /// The engine owns arming, capture, and velocity estimation; the handler
    /// only drives a transition or overlay. A press anywhere in this view's
    /// subtree can start the pan — interactive children keep working, because
    /// the gesture begins only after movement on the pan axis crosses the
    /// threshold, and only then steals the sequence (cancelling the child's
    /// in-flight press so no click fires). Return
    /// [`EventResult::Propagate`] from [`PanPhase::Begin`] to decline the
    /// gesture — the recognizer disarms and the child press continues
    /// undisturbed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{PanAxis, PanEdge, PanGesture, PanPhase, View};
    ///
    /// // Edge back-swipe strip on a screen container.
    /// View::new().on_pan(
    ///     PanGesture::new(PanAxis::Horizontal).from_edge(PanEdge::Leading),
    ///     |phase| match phase {
    ///         PanPhase::Begin { .. } => EventResult::Consume,
    ///         PanPhase::Update { translation_x, .. } => {
    ///             // drive transition progress from translation_x
    ///             EventResult::Consume
    ///         }
    ///         PanPhase::End { velocity_x, .. } => {
    ///             // release with velocity_x
    ///             EventResult::Release
    ///         }
    ///         PanPhase::Cancel => EventResult::Release,
    ///     },
    /// )
    /// ```
    pub fn on_pan<F: Fn(PanPhase) -> EventResult + 'static>(
        mut self,
        gesture: PanGesture,
        handler: F,
    ) -> Self {
        self.pan = Some(Box::new(crate::api::gesture::PanConfig {
            gesture,
            handler: Box::new(handler),
        }));
        self
    }

    /// Returns the pan configuration, if any.
    #[inline]
    pub(crate) fn pan_config(&self) -> Option<&crate::api::gesture::PanConfig> {
        self.pan.as_deref()
    }
}
