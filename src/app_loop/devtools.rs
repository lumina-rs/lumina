//! The F12 inspector's share of window input.
//!
//! The runner offers each event here before the app sees it. The rules are
//! split from the winit decoding so they are testable without a window —
//! winit's `KeyEvent` cannot be constructed outside the platform layer, so a
//! test drives [`Input`] instead.

use winit::event::WindowEvent;
use winit::keyboard::PhysicalKey;

use crate::backend::Renderer;
use crate::layout::ViewTree;
use crate::tools::Inspector;

/// One input the inspector might act on, decoded from a window event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Input {
    /// A key went down (`pressed`) or up, already mapped to lumina's
    /// [`Key`](crate::Key).
    Key { key: crate::Key, pressed: bool },
    /// The cursor moved, in logical pixels.
    Hover { x: f32, y: f32 },
    /// The primary mouse button went down (`pressed`) or up.
    Pointer { pressed: bool },
}

/// Presses the inspector consumed whose releases have not come yet.
///
/// A consumed press owns its release, so the app never sees an `Up` for a
/// `Down` it was not given.
#[derive(Debug, Default)]
pub(super) struct HeldPresses {
    keys: Vec<crate::Key>,
    pointer: bool,
}

/// Applies one input to the inspector, returning whether it was consumed.
///
/// Consumed events do not reach the app: the toggle key is the runner's, a
/// click while inspecting selects an element instead of driving the app,
/// and the release of either goes with it. Hover never consumes — an app
/// keeps tracking the cursor while the inspector highlights what is under
/// it.
pub(super) fn apply(
    inspector: &mut Inspector,
    held: &mut HeldPresses,
    view_tree: Option<&ViewTree>,
    input: Input,
) -> bool {
    match input {
        // A press of a key already held is an auto-repeat: still the
        // inspector's, but it toggles once per press, not per repeat.
        Input::Key { key, pressed: true } if held.keys.contains(&key) => true,
        Input::Key { key, pressed: true } => {
            let consumed = inspector.handle_key(key);
            if consumed {
                held.keys.push(key);
            }
            consumed
        }
        Input::Key {
            key,
            pressed: false,
        } => {
            let before = held.keys.len();
            held.keys.retain(|&k| k != key);
            held.keys.len() != before
        }
        Input::Hover { x, y } => {
            if let Some(tree) = view_tree {
                inspector.update_hover(x, y, tree);
            }
            false
        }
        Input::Pointer { pressed: true } => match view_tree {
            Some(tree) if inspector.is_enabled() => {
                inspector.handle_click(tree);
                held.pointer = true;
                true
            }
            _ => false,
        },
        Input::Pointer { pressed: false } => std::mem::take(&mut held.pointer),
    }
}

/// Decodes a window event into the one input the inspector cares about, if
/// any. Cursor positions become logical pixels here, the space the view tree
/// was laid out in.
pub(super) fn decode(event: &WindowEvent, renderer: &Renderer) -> Option<Input> {
    match event {
        WindowEvent::KeyboardInput { event, .. } => match event.physical_key {
            PhysicalKey::Code(code) => crate::Key::from_winit(code).map(|key| Input::Key {
                key,
                pressed: event.state.is_pressed(),
            }),
            PhysicalKey::Unidentified(_) => None,
        },
        WindowEvent::CursorMoved { position, .. } => {
            let (x, y) = renderer.to_logical(position.x as f32, position.y as f32);
            Some(Input::Hover { x, y })
        }
        WindowEvent::MouseInput {
            state,
            button: winit::event::MouseButton::Left,
            ..
        } => Some(Input::Pointer {
            pressed: state.is_pressed(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{HeldPresses, Input, apply};
    use crate::api::{Color, View};
    use crate::layout::ViewTree;
    use crate::tools::Inspector;
    use crate::{Key, api::shortcuts};

    /// A one-view tree, laid out, so hit-testing has something to hit.
    fn tree() -> ViewTree {
        let root = View::new().with_style(|s| {
            s.width(200.0)
                .height(100.0)
                .background(Color::srgb(0.2, 0.4, 0.8))
        });
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");
        tree
    }

    fn down(key: Key) -> Input {
        Input::Key { key, pressed: true }
    }

    fn up(key: Key) -> Input {
        Input::Key {
            key,
            pressed: false,
        }
    }

    const PRESS: Input = Input::Pointer { pressed: true };
    const RELEASE: Input = Input::Pointer { pressed: false };

    /// The inspector, its held presses, and the tree it inspects, fed
    /// one input at a time as the runner feeds them.
    struct Rig {
        inspector: Inspector,
        held: HeldPresses,
        tree: Option<ViewTree>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                inspector: Inspector::new(),
                held: HeldPresses::default(),
                tree: Some(tree()),
            }
        }

        fn without_tree() -> Self {
            Self {
                tree: None,
                ..Self::new()
            }
        }

        /// Applies `input`, returning whether the inspector consumed it.
        fn apply(&mut self, input: Input) -> bool {
            apply(
                &mut self.inspector,
                &mut self.held,
                self.tree.as_ref(),
                input,
            )
        }

        /// A full press and release of the toggle key.
        fn toggle(&mut self) {
            assert!(self.apply(down(Key::F12)));
            assert!(self.apply(up(Key::F12)));
        }
    }

    #[test]
    fn the_toggle_key_is_consumed_and_flips_the_inspector() {
        let mut rig = Rig::new();
        assert!(!rig.inspector.is_enabled());
        rig.toggle();
        assert!(rig.inspector.is_enabled());
        rig.toggle();
        assert!(!rig.inspector.is_enabled());
    }

    #[test]
    fn the_toggle_works_without_a_tree() {
        // Nothing to inspect yet is not a reason to swallow the toggle:
        // an app builds its tree in on_ready, after the first events.
        let mut rig = Rig::without_tree();
        rig.toggle();
        assert!(rig.inspector.is_enabled());
    }

    #[test]
    fn a_held_toggle_key_toggles_once() {
        let mut rig = Rig::new();
        assert!(rig.apply(down(Key::F12)));
        for _ in 0..3 {
            assert!(rig.apply(down(Key::F12)), "auto-repeat is consumed too");
        }
        assert!(rig.inspector.is_enabled(), "repeats must not toggle");
        assert!(rig.apply(up(Key::F12)));
    }

    #[test]
    fn other_keys_pass_through_to_the_app() {
        let mut rig = Rig::new();
        for key in [Key::Escape, Key::Space, shortcuts::Key::Q] {
            assert!(!rig.apply(down(key)), "{key:?} must reach the app");
            assert!(!rig.apply(up(key)), "{key:?}'s release must reach the app");
        }
        assert!(!rig.inspector.is_enabled());
    }

    #[test]
    fn a_release_without_a_consumed_press_reaches_the_app() {
        let mut rig = Rig::new();
        assert!(!rig.apply(up(Key::F12)));
        assert!(!rig.apply(RELEASE));
    }

    #[test]
    fn hover_never_consumes() {
        let mut rig = Rig::new();
        let hover = Input::Hover { x: 10.0, y: 10.0 };
        // Disabled and enabled alike: the app keeps tracking the cursor.
        assert!(!rig.apply(hover));
        rig.toggle();
        assert!(!rig.apply(hover));
        rig.tree = None;
        assert!(!rig.apply(hover));
    }

    #[test]
    fn clicks_reach_the_app_until_the_inspector_is_enabled() {
        let mut rig = Rig::new();
        assert!(!rig.apply(PRESS));
        assert!(!rig.apply(RELEASE));

        rig.toggle();
        assert!(
            rig.apply(PRESS),
            "a click while inspecting selects an element instead"
        );
        assert!(rig.apply(RELEASE), "and its release goes with it");
    }

    #[test]
    fn a_click_keeps_its_owner_across_a_toggle() {
        // Pressed for the app, released while inspecting: the app was
        // given the press, so it is owed the release.
        let mut rig = Rig::new();
        assert!(!rig.apply(PRESS));
        rig.toggle();
        assert!(!rig.apply(RELEASE));

        // Pressed while inspecting, released after: the inspector took
        // the press, so the app must not see a release without one.
        assert!(rig.apply(PRESS));
        rig.toggle();
        assert!(rig.apply(RELEASE));
        assert!(!rig.apply(RELEASE), "one release per press");
    }

    #[test]
    fn an_enabled_inspector_with_no_tree_still_passes_clicks() {
        let mut rig = Rig::without_tree();
        rig.toggle();
        assert!(rig.inspector.is_enabled());
        assert!(!rig.apply(PRESS));
        assert!(!rig.apply(RELEASE));
    }

    #[test]
    fn hovering_an_element_selects_it_on_click() {
        let mut rig = Rig::new();
        rig.toggle();
        rig.apply(Input::Hover { x: 100.0, y: 50.0 });
        rig.apply(PRESS);
        let tree = rig.tree.as_ref().expect("tree");
        assert!(
            rig.inspector.inspect_selected(tree).is_some(),
            "the click should have selected the hovered view"
        );
    }
}
