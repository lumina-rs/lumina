//! Interaction groups driven the way an app drives them: input through the
//! tree's dispatch, layout through [`InteractionContext::layout_frame`], and
//! the springs ticked every frame.
//!
//! Every control here is a row that takes the input with a smaller part
//! inside it that shows the state, because that is the shape a state style
//! on its own cannot serve: the part is never focused, and is hovered or
//! pressed only when the pointer is on it.

use std::time::Duration;

use crate::api::events::{KeyEvent, Modifiers, PointerEvent, PointerEventKind};
use crate::api::shortcuts::Key;
use crate::api::{
    Color, CursorStyle, InteractionState, Quad, Style, StyleOverride, Transition, View,
};
use crate::layout::{InteractionContext, TextMeasurer, ViewTree};

const DT: f32 = 1.0 / 120.0;
const RING_WIDTH: f32 = 2.0;

/// A point on the part, on the label beside it, and off the control.
const ON_PART: (f32, f32) = (10.0, 10.0);
const ON_LABEL: (f32, f32) = (60.0, 10.0);
const OFF_CONTROL: (f32, f32) = (300.0, 200.0);

/// Measures every run as nothing: these trees hold no text.
struct NoText;

impl TextMeasurer for NoText {
    fn measure_text(
        &mut self,
        _text: &str,
        _font_size: f32,
        _line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        (0.0, 0.0)
    }
}

fn sized(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

fn ring() -> StyleOverride {
    StyleOverride::new().outline(RING_WIDTH, Color::BLUE)
}

/// The 20×20 part of a control, keyed `part`.
fn part() -> View {
    View::new().key("part").style(sized(20.0, 20.0))
}

/// Lays `row` out as a 200×40 control keyed `key`: `part` at x 0..20, then a
/// 100×20 label at x 20..120.
fn control(key: &'static str, row: View, part: View) -> View {
    row.key(key)
        .style(Style::new().row().width(200.0).height(40.0))
        .child(part)
        .child(View::new().style(sized(100.0, 20.0)))
}

/// A tree and its interaction state, advanced a frame at a time.
struct App {
    tree: ViewTree,
    state: InteractionContext,
}

impl App {
    /// `content` at the origin of a 400×300 window, after its first frame.
    fn new(content: View) -> Self {
        let root = View::new().style(sized(400.0, 300.0)).child(content);
        let mut app = Self {
            tree: ViewTree::new(root).expect("tree"),
            state: InteractionContext::new(),
        };
        app.frame();
        app
    }

    fn frame(&mut self) {
        self.state
            .layout_frame(&mut self.tree, 400.0, 300.0, DT, &mut NoText)
            .expect("layout");
        self.state.update_animations(DT);
    }

    /// Runs frames until every spring is at rest.
    fn settle(&mut self) {
        for _ in 0..1200 {
            self.frame();
            if !self.state.is_animating() {
                return;
            }
        }
        panic!("the springs never came to rest");
    }

    fn tab(&mut self) {
        self.tree.handle_key_event(
            &mut self.state,
            KeyEvent::down(Key::Tab, Modifiers::default()),
        );
    }

    fn pointer(&mut self, kind: PointerEventKind, (x, y): (f32, f32)) {
        self.tree
            .handle_pointer_event(&mut self.state, PointerEvent::new(x, y), kind);
    }

    /// The quads that paint an outline, at the springs' current positions.
    fn rings(&self) -> Vec<Quad> {
        self.tree
            .generate_animated_quads(&self.state)
            .into_iter()
            .filter(|quad| quad.style.is_outline_only())
            .collect()
    }

    /// How far `key`'s style for `state` has come in, 0 to 1.
    fn progress(&self, key: &str, state: InteractionState) -> f32 {
        self.state
            .get_animation(key)
            .expect("springs")
            .spring(state)
            .position()
    }
}

/// A checkbox-shaped control: the row takes Tab, the part draws the ring.
fn ringed_control() -> View {
    control(
        "row",
        View::new().interaction_group().focusable(true),
        part()
            .focused_style(ring())
            .follow_group(InteractionState::Focused),
    )
}

#[test]
fn tab_onto_a_group_rings_the_part_that_follows_it() {
    let mut app = App::new(ringed_control());
    assert!(app.rings().is_empty(), "nothing is focused yet");

    app.tab();
    app.settle();

    assert_eq!(app.state.focused(), Some("row"), "Tab lands on the row");
    let rings = app.rings();
    assert_eq!(rings.len(), 1, "one ring, and the row draws none");
    assert_eq!(
        rings[0].size,
        [20.0, 20.0],
        "the ring is the part's outline"
    );
    assert_eq!(rings[0].style.outline_width_val(), RING_WIDTH);
}

#[test]
fn a_focused_style_alone_does_not_follow_the_row() {
    let mut app = App::new(control(
        "row",
        View::new().interaction_group().focusable(true),
        part().focused_style(ring()),
    ));

    app.tab();
    app.settle();

    assert_eq!(app.state.focused(), Some("row"));
    assert!(app.rings().is_empty(), "the part itself is never focused");
}

#[test]
fn a_follower_outside_any_group_never_takes_the_state() {
    let mut app = App::new(control(
        "row",
        View::new().focusable(true),
        part()
            .focused_style(ring())
            .follow_group(InteractionState::Focused),
    ));

    app.tab();
    app.settle();

    assert_eq!(app.state.focused(), Some("row"));
    assert!(app.rings().is_empty());
    assert!(!app.state.in_state("part", InteractionState::Focused));
}

#[test]
fn focus_that_arrives_by_click_draws_no_ring() {
    let mut app = App::new(ringed_control());

    app.pointer(PointerEventKind::Down, ON_LABEL);
    app.pointer(PointerEventKind::Up, ON_LABEL);
    app.settle();

    assert_eq!(
        app.state.focused(),
        Some("row"),
        "the click focuses the row"
    );
    assert!(app.rings().is_empty(), "only keyboard focus is ringed");
}

#[test]
fn the_ring_leaves_when_focus_moves_on() {
    let mut app = App::new(
        View::new()
            .style(Style::new().row())
            .child(ringed_control())
            .child(
                View::new()
                    .key("next")
                    .style(sized(40.0, 40.0))
                    .focusable(true),
            ),
    );

    app.tab();
    app.settle();
    assert_eq!(app.rings().len(), 1);

    app.tab();
    app.settle();
    assert_eq!(app.state.focused(), Some("next"));
    assert!(app.rings().is_empty());
}

#[test]
fn a_part_follows_the_nearest_group_not_one_further_out() {
    // A focusable list row holding a checkbox: focus on the list row is not
    // focus on the checkbox.
    let list_row = View::new()
        .key("list-row")
        .interaction_group()
        .focusable(true)
        .style(sized(300.0, 60.0))
        .child(control(
            "checkbox",
            View::new().interaction_group().focusable(true),
            part()
                .focused_style(ring())
                .follow_group(InteractionState::Focused),
        ));
    let mut app = App::new(list_row);

    app.tab();
    app.settle();
    assert_eq!(app.state.focused(), Some("list-row"));
    assert!(
        app.rings().is_empty(),
        "the list row is not the part's group"
    );

    app.tab();
    app.settle();
    assert_eq!(app.state.focused(), Some("checkbox"));
    assert_eq!(app.rings().len(), 1);
}

#[test]
fn the_followers_own_transition_times_the_ring() {
    let follower = |key: &'static str, transition: Transition| {
        View::new()
            .key(key)
            .style(sized(20.0, 20.0))
            .focused_style(ring())
            .focus_transition(transition)
            .follow_group(InteractionState::Focused)
    };
    let mut app = App::new(
        View::new()
            .key("row")
            .interaction_group()
            .focusable(true)
            .style(Style::new().row().width(200.0).height(40.0))
            .child(follower("instant", Transition::INSTANT))
            .child(follower(
                "slow",
                Transition::spring(Duration::from_secs(1), 0.0),
            )),
    );

    app.tab();
    app.frame();

    assert_eq!(app.progress("instant", InteractionState::Focused), 1.0);
    let slow = app.progress("slow", InteractionState::Focused);
    assert!(
        slow > 0.0 && slow < 0.5,
        "a one-second spring has barely started after one frame, at {slow}"
    );
}

#[test]
fn hovering_anywhere_on_the_group_hovers_a_part_that_follows_hover() {
    let mut app = App::new(control(
        "row",
        View::new().interaction_group(),
        part()
            .hover_style(StyleOverride::new().background(Color::RED))
            .follow_group(InteractionState::Hover),
    ));

    app.pointer(PointerEventKind::Move, ON_LABEL);
    app.settle();
    assert_eq!(app.progress("part", InteractionState::Hover), 1.0);

    app.pointer(PointerEventKind::Move, OFF_CONTROL);
    app.settle();
    assert_eq!(app.progress("part", InteractionState::Hover), 0.0);
}

#[test]
fn a_state_that_is_not_followed_stays_the_parts_own() {
    let mut app = App::new(control(
        "row",
        View::new().interaction_group().focusable(true),
        part()
            .hover_style(StyleOverride::new().background(Color::RED))
            .focused_style(ring())
            .follow_group(InteractionState::Focused),
    ));

    app.pointer(PointerEventKind::Move, ON_LABEL);
    app.settle();
    assert_eq!(
        app.progress("part", InteractionState::Hover),
        0.0,
        "the pointer is on the row, not on the part"
    );

    app.pointer(PointerEventKind::Move, ON_PART);
    app.tab();
    app.settle();
    assert_eq!(app.progress("part", InteractionState::Hover), 1.0);
    assert_eq!(app.progress("part", InteractionState::Focused), 1.0);
}

#[test]
fn pressing_anywhere_on_the_group_depresses_a_part_that_follows_press() {
    let mut app = App::new(control(
        "row",
        View::new().interaction_group().on_click(|| {}),
        part()
            .pressed_style(StyleOverride::new().scale(0.9))
            .follow_group(InteractionState::Pressed),
    ));

    app.pointer(PointerEventKind::Down, ON_LABEL);
    app.settle();
    assert_eq!(app.progress("part", InteractionState::Pressed), 1.0);

    app.pointer(PointerEventKind::Up, ON_LABEL);
    app.settle();
    assert_eq!(app.progress("part", InteractionState::Pressed), 0.0);
}

#[test]
fn selecting_or_disabling_the_group_reaches_its_followers() {
    let mut app = App::new(control(
        "row",
        View::new().interaction_group(),
        part()
            .selected_style(StyleOverride::new().background(Color::BLUE))
            .disabled_style(StyleOverride::new().opacity(0.5))
            .follow_group(InteractionState::Selected)
            .follow_group(InteractionState::Disabled),
    ));

    app.state.set_selected("row", true);
    app.state.set_disabled("row", true);
    app.settle();
    assert_eq!(app.progress("part", InteractionState::Selected), 1.0);
    assert_eq!(app.progress("part", InteractionState::Disabled), 1.0);

    app.state.set_selected("part", true);
    app.state.set_selected("row", false);
    app.settle();
    assert_eq!(
        app.progress("part", InteractionState::Selected),
        0.0,
        "the part's own selection no longer drives a followed state"
    );
}

#[test]
fn a_followed_state_decides_the_cursor_of_the_part_under_the_pointer() {
    let mut app = App::new(control(
        "row",
        View::new().interaction_group(),
        part()
            .disabled_style(StyleOverride::new().cursor(CursorStyle::NotAllowed))
            .follow_group(InteractionState::Disabled),
    ));
    app.pointer(PointerEventKind::Move, ON_PART);
    assert_eq!(app.tree.hovered_cursor(&app.state), CursorStyle::Default);

    app.state.set_disabled("row", true);
    assert_eq!(app.tree.hovered_cursor(&app.state), CursorStyle::NotAllowed);
}

#[test]
fn a_rebuild_keeps_a_ring_that_is_showing() {
    let mut app = App::new(ringed_control());
    app.tab();
    app.settle();

    let root = View::new()
        .style(sized(400.0, 300.0))
        .child(ringed_control());
    app.tree.set_root(root).expect("rebuild");
    app.frame();

    assert_eq!(app.progress("part", InteractionState::Focused), 1.0);
    assert_eq!(app.rings().len(), 1);
}

#[test]
fn a_part_that_stops_following_takes_its_own_state_back() {
    let mut app = App::new(ringed_control());
    app.tab();
    app.settle();
    assert!(app.state.in_state("part", InteractionState::Focused));

    let root = View::new().style(sized(400.0, 300.0)).child(control(
        "row",
        View::new().interaction_group().focusable(true),
        part().focused_style(ring()),
    ));
    app.tree.set_root(root).expect("rebuild");
    app.settle();

    assert!(!app.state.in_state("part", InteractionState::Focused));
    assert!(app.rings().is_empty());
}

#[test]
fn pressing_group_label_spawns_and_releases_follower_ripple() {
    let part = View::new()
        .key("box")
        .style(
            Style::new()
                .width(20.0)
                .height(20.0)
                .ripple(Color::WHITE.with_alpha(0.25)),
        )
        .follow_group(InteractionState::Pressed);
    let label = View::new()
        .key("label")
        .style(Style::new().width(100.0).height(20.0));
    let row = View::new()
        .key("row")
        .style(Style::new().row().width(120.0).height(20.0))
        .interaction_group()
        .on_click(|| {})
        .children(vec![part, label]);
    let mut app = App::new(row);

    // Press on the label (x = 70 is outside the 0..20 box, inside the 0..120 row).
    app.tree.handle_pointer_event(
        &mut app.state,
        crate::api::PointerEvent::new(70.0, 10.0),
        crate::api::PointerEventKind::Down,
    );
    assert!(
        app.state.has_ripples("box"),
        "pressing the group's label must spawn a ripple on its Pressed follower"
    );
    let ripple = &app.state.get_ripples("box").expect("ripple").ripples[0];
    assert_eq!(
        ripple.origin,
        [0.5, 0.5],
        "off-part group press should center the follower ripple"
    );

    app.tree.handle_pointer_event(
        &mut app.state,
        crate::api::PointerEvent::new(70.0, 10.0),
        crate::api::PointerEventKind::Up,
    );
    assert!(
        app.state.get_ripples("box").expect("ripple").ripples[0].released,
        "pointer release must release the follower ripple"
    );
}

#[test]
fn hovering_and_leaving_group_label_drives_follower_reveal() {
    let part = View::new()
        .key("box")
        .style(
            Style::new()
                .width(20.0)
                .height(20.0)
                .reveal_highlight(Color::WHITE.with_alpha(0.2)),
        )
        .follow_group(InteractionState::Hover);
    let label = View::new()
        .key("label")
        .style(Style::new().width(100.0).height(20.0));
    let row = View::new()
        .key("row")
        .style(Style::new().row().width(120.0).height(20.0))
        .interaction_group()
        .children(vec![part, label]);
    let mut app = App::new(row);

    // Move onto the label (x = 70, y = 10): activates reveal on the Hover follower.
    app.tree.handle_pointer_event(
        &mut app.state,
        crate::api::PointerEvent::new(70.0, 10.0),
        crate::api::PointerEventKind::Move,
    );
    let reveal = app
        .state
        .get_reveal("box")
        .expect("hovering group label must activate follower reveal");
    assert!(reveal.active);
    assert_eq!(reveal.position, [1.0, 0.5]);

    // Move off the row entirely: deactivates the follower reveal.
    app.tree.handle_pointer_event(
        &mut app.state,
        crate::api::PointerEvent::new(300.0, 200.0),
        crate::api::PointerEventKind::Move,
    );
    assert!(
        !app.state
            .get_reveal("box")
            .expect("reveal still fading")
            .active,
        "leaving the interaction group must deactivate follower reveal"
    );
}
