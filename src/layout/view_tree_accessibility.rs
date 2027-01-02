//! What assistive technology can reach of a [`ViewTree`] and its overlay
//! layers, and performing the actions it requests there.
//!
//! A screen reader stands in for the keyboard, so it reaches what the keyboard
//! reaches: every key goes to the topmost focus-trapping layer, and everything
//! beneath that layer is inert — not published, and not acted on.

use crate::a11y::AccessibilityAction;
use crate::api::ViewId;

use super::InteractionContext;
use super::view_tree::ViewTree;
use super::view_tree_events::handled;

/// A tree assistive technology can reach: the main tree or one overlay layer.
pub(crate) struct AccessibleTree<'a> {
    /// The overlay layer's key; `None` for the main tree. View keys are scoped
    /// to their tree, so a layer can repeat one of the main tree's.
    #[cfg_attr(not(any(feature = "a11y", target_arch = "wasm32")), allow(dead_code))]
    pub(crate) layer: Option<&'a str>,
    /// The tree itself.
    pub(crate) tree: &'a ViewTree,
}

impl ViewTree {
    /// The trees assistive technology can reach, back to front: the main tree
    /// and every overlay layer, unless a layer traps focus — then that layer
    /// and those above it.
    ///
    /// Layers are top-level: a resolver hoists a layer opened inside another
    /// into this tree's own list.
    pub(crate) fn accessible_trees(&self) -> impl DoubleEndedIterator<Item = AccessibleTree<'_>> {
        let trap = self.focus_trap_layer();
        let main = trap.is_none().then_some(AccessibleTree {
            layer: None,
            tree: self,
        });
        let layers = self.overlays[trap.unwrap_or(0)..]
            .iter()
            .map(|layer| AccessibleTree {
                layer: Some(layer.key.as_str()),
                tree: &layer.tree,
            });
        main.into_iter().chain(layers)
    }

    /// The focused view as assistive technology should report it.
    ///
    /// Focus is held by key, and each tree scopes its own keys, so the key is
    /// looked up first where keys go — the topmost focus-trapping layer, or the
    /// main tree — and then in the other reachable layers from the front, where
    /// a press can also have put focus.
    pub fn accessibility_focus(&self, state: &InteractionContext) -> Option<ViewId> {
        let key = state.focused()?;
        let keyboard = match self.focus_trap_layer() {
            Some(i) => &self.overlays[i].tree,
            None => self,
        };
        keyboard.find_view_by_key(key).or_else(|| {
            self.accessible_trees()
                .rev()
                .find_map(|reachable| reachable.tree.find_view_by_key(key))
        })
    }

    /// Performs an action an assistive technology requested, resolved to a
    /// view by the platform bridge's `drain_actions`, in whichever reachable
    /// tree holds that view. Returns whether it did
    /// anything; a view beneath a focus trap is out of reach and is left alone.
    ///
    /// - **Click** activates the view as Space or Enter would: a click that
    ///   bubbles from it ([`dispatch_click`](Self::dispatch_click)).
    /// - **Focus** moves keyboard focus to the view, with the focus ring shown,
    ///   if the view takes focus.
    /// - **SetValue** replaces the text of an editable view through its IME
    ///   handler, as an [`ImeEvent::ReplaceRange`](crate::api::ImeEvent::ReplaceRange)
    ///   over the whole value its accessibility attributes report — the same
    ///   channel platform text edits use.
    /// - **SetTextSelection** moves the caret or selection of an editable view
    ///   through its IME handler, as an
    ///   [`ImeEvent::SetSelection`](crate::api::ImeEvent::SetSelection) carrying
    ///   byte offsets into the field's text.
    /// - **Increment** and **Decrement** press the arrow key the control
    ///   already answers ([`dispatch_key`](Self::dispatch_key)): a screen
    ///   reader's step is a keyboard user's step, so a control operable from
    ///   the keyboard needs nothing more to be operable from a screen reader.
    /// - **Reveal** records a request for the frame loop
    ///   ([`take_reveal_request`](Self::take_reveal_request)) rather than
    ///   scrolling: scroll position belongs to whoever drives it.
    pub fn perform_accessibility_action(
        &mut self,
        state: &mut InteractionContext,
        action: AccessibilityAction,
    ) -> bool {
        crate::api::batch(|| match self.accessible_tree_holding_mut(action.target()) {
            Some(tree) => tree.perform_in_tree(state, action),
            None => false,
        })
    }

    /// The reachable tree holding `view`, mutably — the lookup
    /// [`accessible_trees`](Self::accessible_trees) makes, for acting there.
    fn accessible_tree_holding_mut(&mut self, view: ViewId) -> Option<&mut ViewTree> {
        let trap = self.focus_trap_layer();
        let in_main = trap.is_none() && self.view_at(view).is_some();
        if in_main {
            return Some(self);
        }
        self.overlays[trap.unwrap_or(0)..]
            .iter_mut()
            .map(|layer| &mut layer.tree)
            .find(|tree| tree.view_at(view).is_some())
    }

    fn perform_in_tree(
        &mut self,
        state: &mut InteractionContext,
        action: AccessibilityAction,
    ) -> bool {
        use crate::api::shortcuts::Key;

        match action {
            AccessibilityAction::Click(view) => {
                let clicked = self.dispatch_click(view);
                // Activating an editable, focusable field (e.g. VoiceOver
                // double-tap `accessibilityActivate`) focuses it and summons
                // the soft keyboard even when the field's `on_click` handler
                // only handles pointer-tap caret placement.
                let focused_editable = self
                    .view_at(view)
                    .filter(|v| v.a11y().editable && self.is_view_focusable(v))
                    .and_then(|v| v.get_key())
                    .map(|key| std::borrow::Cow::Owned(key.to_owned()));
                if let Some(key) = focused_editable {
                    self.change_focus(state, Some(key));
                    state.set_focus_visible(true);
                    state.request_ime_summon();
                    true
                } else {
                    clicked
                }
            }
            // The vertical arrow first, then the horizontal one, so a control
            // laid out along either axis is stepped by the key it answers.
            // Vertical leads because a control that also edits text — a spin
            // button — answers the horizontal arrows with its caret, and
            // would consume the step without taking it.
            AccessibilityAction::Increment(view) => {
                self.dispatch_key(view, Key::Up) || self.dispatch_key(view, Key::Right)
            }
            AccessibilityAction::Decrement(view) => {
                self.dispatch_key(view, Key::Down) || self.dispatch_key(view, Key::Left)
            }
            AccessibilityAction::Reveal(view) => {
                let Some(key) = self.view_at(view).and_then(|v| v.get_key()) else {
                    return false;
                };
                self.reveal_request = Some(std::borrow::Cow::Owned(key.to_owned()));
                true
            }
            AccessibilityAction::Scroll {
                view,
                delta_x,
                delta_y,
            } => self.dispatch_scroll(view, delta_x, delta_y),
            AccessibilityAction::Focus(view) => {
                let Some(key) = self
                    .view_at(view)
                    .filter(|v| self.is_view_focusable(v))
                    .and_then(|v| v.get_key())
                    .map(|key| std::borrow::Cow::Owned(key.to_owned()))
                else {
                    return false;
                };
                self.change_focus(state, Some(key));
                state.set_focus_visible(true);
                true
            }
            AccessibilityAction::SetValue { view, value } => {
                let Some(target) = self.view_at(view).filter(|v| v.a11y().editable) else {
                    return false;
                };
                let Some(on_ime) = target.handlers().and_then(|h| h.on_ime.as_ref()) else {
                    return false;
                };
                let current = target.a11y().value.as_deref().unwrap_or_default().len();
                let event = crate::api::ImeEvent::ReplaceRange {
                    range: (0, current),
                    text: value,
                };
                handled(on_ime(&event))
            }
            AccessibilityAction::SetTextSelection {
                view,
                anchor,
                focus,
            } => {
                let Some(target) = self.view_at(view).filter(|v| v.a11y().editable) else {
                    return false;
                };
                let Some(on_ime) = target.handlers().and_then(|h| h.on_ime.as_ref()) else {
                    return false;
                };
                let event = crate::api::ImeEvent::SetSelection { anchor, focus };
                handled(on_ime(&event))
            }
        }
    }
}

#[cfg(test)]
#[path = "a11y_action_tests.rs"]
mod a11y_action_tests;
