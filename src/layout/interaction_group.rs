//! Interaction groups: the parts of a control take hover, focus, press,
//! selection and disabled state from the view that owns the control.
//!
//! A state style reads the state of the view it is set on. A view marked
//! [`View::interaction_group`](crate::api::View::interaction_group) lends its
//! state to any descendant that asks with
//! [`View::follow_group`](crate::api::View::follow_group), per state: the
//! follower's spring for that state is aimed by the group's state and still
//! runs on the follower's own transition. Everything that draws a state
//! style reads those springs, so no render path knows a group exists.

use std::borrow::Cow;

use crate::api::{InteractionState, InteractionStateSet};

use super::InteractionContext;

/// A view that takes some of its states from an interaction group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupFollower {
    /// The group's key. `None` when no ancestor is a group: the followed
    /// states are then never active.
    group: Option<Cow<'static, str>>,
    /// The states taken from the group.
    states: InteractionStateSet,
}

impl GroupFollower {
    /// Returns the interaction group key this view follows, if any.
    #[inline]
    pub(super) fn group_key(&self) -> Option<&str> {
        self.group.as_deref()
    }
}

impl InteractionContext {
    /// Records that the view keyed `key` takes `states` from `group`, the
    /// nearest interaction group above it. An empty `states` forgets the view.
    pub(super) fn set_group_follower(
        &mut self,
        key: &str,
        group: Option<&str>,
        states: InteractionStateSet,
    ) {
        if states.is_empty() {
            self.group_followers.remove(key);
            return;
        }
        let unchanged = self
            .group_followers
            .get(key)
            .is_some_and(|f| f.states == states && f.group.as_deref() == group);
        if unchanged {
            return;
        }
        if group.is_none() {
            tracing::warn!(
                "view `{key}` follows an interaction group for {states:?}, but no ancestor \
                 is marked `interaction_group()`: its styles for those states never apply"
            );
        }
        self.group_followers.insert(
            Cow::Owned(key.to_owned()),
            GroupFollower {
                group: group.map(|group| Cow::Owned(group.to_owned())),
                states,
            },
        );
    }

    /// Whether the style the view keyed `key` declares for `state` is active.
    ///
    /// This is the state of the view's interaction group where the view
    /// [follows](crate::api::View::follow_group) it for `state`, and the
    /// view's own state otherwise. Focus counts only while it is visible:
    /// it arrived by keyboard.
    #[must_use]
    pub fn in_state(&self, key: &str, state: InteractionState) -> bool {
        self.in_state_as(self.group_followers.get(key), key, state)
    }

    /// [`in_state`](Self::in_state) for a view whose follower record, if it
    /// has one, the caller has already looked up.
    pub(super) fn in_state_as(
        &self,
        follower: Option<&GroupFollower>,
        key: &str,
        state: InteractionState,
    ) -> bool {
        let source = match follower {
            Some(follower) if follower.states.contains(state) => match follower.group.as_deref() {
                Some(group) => group,
                None => return false,
            },
            _ => key,
        };
        match state {
            InteractionState::Hover => self.is_hovered(source),
            InteractionState::Focused => self.is_focused(source) && self.is_focus_visible(),
            InteractionState::Selected => self.is_selected(source),
            InteractionState::Pressed => self.is_pressed(source),
            InteractionState::Disabled => self.is_disabled(source),
        }
    }
}

#[cfg(test)]
#[path = "interaction_group_tests.rs"]
mod tests;
