//! Scroll delivery along the hit path: chaining past a declining scroller,
//! latching a gesture onto the scroller that took it, containment, and the
//! armed pan that a declined drag belongs to.
//!
//! Every tree nests an inner scroller inside an outer one on the same axis,
//! because that is the shape where a scroll either chains or sticks.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::ScrollDelivery;
use crate::api::events::{EventResult, PointerEvent, PointerEventKind, ScrollEvent, ScrollPhase};
use crate::api::{PanAxis, PanGesture, Style, View};
use crate::layout::{InteractionContext, OverlayLayer, ViewTree};

/// Records which scroller received each event, in order.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<&'static str>>>);

impl Log {
    fn entries(&self) -> Vec<&'static str> {
        self.0.borrow().clone()
    }

    fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// A scroller that logs every event it sees and consumes while it has room.
fn scroller(name: &'static str, log: &Log, room: &Rc<Cell<bool>>) -> View {
    let log = log.clone();
    let room = room.clone();
    View::new().key(name).on_scroll(move |_| {
        log.0.borrow_mut().push(name);
        if room.get() {
            EventResult::Consume
        } else {
            EventResult::Propagate
        }
    })
}

fn sized(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

/// `outer` fills a 400×300 root; `inner` is a 200×100 box at its origin,
/// inside a 300×200 view between the two that `decorate` dresses.
struct Nest {
    tree: ViewTree,
    log: Log,
    inner_room: Rc<Cell<bool>>,
    outer_room: Rc<Cell<bool>>,
}

fn nest(decorate: impl FnOnce(View) -> View) -> Nest {
    let log = Log::default();
    let inner_room = Rc::new(Cell::new(true));
    let outer_room = Rc::new(Cell::new(true));
    let inner = scroller("inner", &log, &inner_room).style(sized(200.0, 100.0));
    let outer = scroller("outer", &log, &outer_room)
        .style(sized(400.0, 300.0))
        .child(decorate(View::new().key("between").style(sized(300.0, 200.0))).child(inner));
    let root = View::new().style(sized(400.0, 300.0)).child(outer);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    Nest {
        tree,
        log,
        inner_room,
        outer_room,
    }
}

impl Nest {
    fn scroll(&mut self, phase: ScrollPhase) -> ScrollDelivery {
        self.scroll_at(50.0, 50.0, phase, false)
    }

    fn momentum(&mut self, phase: ScrollPhase) -> ScrollDelivery {
        self.scroll_at(50.0, 50.0, phase, true)
    }

    fn scroll_at(&mut self, x: f32, y: f32, phase: ScrollPhase, momentum: bool) -> ScrollDelivery {
        let mut state = InteractionContext::new();
        let event = ScrollEvent::new(x, y, 0.0, -10.0)
            .with_precise(true)
            .with_phase(phase)
            .with_momentum(momentum);
        self.tree.deliver_scroll(&mut state, event)
    }
}

#[test]
fn an_inner_scroller_at_its_edge_hands_a_new_gesture_to_the_outer() {
    let mut n = nest(|v| v);
    n.inner_room.set(false);

    assert_eq!(n.scroll(ScrollPhase::Started), ScrollDelivery::Consumed);

    assert_eq!(n.log.entries(), ["inner", "outer"]);
    assert_eq!(n.tree.scroll_latch.as_deref(), Some("outer"));
}

#[test]
fn a_latched_gesture_stays_with_its_scroller_at_the_edge() {
    let mut n = nest(|v| v);
    assert_eq!(n.scroll(ScrollPhase::Started), ScrollDelivery::Consumed);

    // The list reaches its end mid-gesture.
    n.inner_room.set(false);
    assert_eq!(n.scroll(ScrollPhase::Moved), ScrollDelivery::Declined);
    n.scroll(ScrollPhase::Ended);

    assert_eq!(n.log.entries(), ["inner", "inner", "inner"]);
}

#[test]
fn momentum_follows_the_latch_and_its_end_releases_it() {
    let mut n = nest(|v| v);
    n.scroll(ScrollPhase::Started);
    n.scroll(ScrollPhase::Ended);
    n.inner_room.set(false);
    n.log.clear();

    // A fling that runs the list out never reaches the page.
    n.momentum(ScrollPhase::Started);
    n.momentum(ScrollPhase::Moved);
    assert_eq!(n.tree.scroll_latch.as_deref(), Some("inner"));
    n.momentum(ScrollPhase::Ended);

    assert_eq!(n.log.entries(), ["inner", "inner", "inner"]);
    assert_eq!(n.tree.scroll_latch, None);
}

#[test]
fn the_next_gesture_chains_where_the_last_one_stuck() {
    let mut n = nest(|v| v);
    n.scroll(ScrollPhase::Started);
    n.inner_room.set(false);
    n.scroll(ScrollPhase::Moved);
    n.scroll(ScrollPhase::Ended);
    n.log.clear();

    assert_eq!(n.scroll(ScrollPhase::Started), ScrollDelivery::Consumed);

    assert_eq!(n.log.entries(), ["inner", "outer"]);
}

#[test]
fn a_wheel_chains_on_every_event() {
    let mut n = nest(|v| v);
    n.inner_room.set(false);

    assert_eq!(n.scroll(ScrollPhase::Unknown), ScrollDelivery::Consumed);
    n.inner_room.set(true);
    assert_eq!(n.scroll(ScrollPhase::Unknown), ScrollDelivery::Consumed);

    assert_eq!(n.log.entries(), ["inner", "outer", "inner"]);
    assert_eq!(n.tree.scroll_latch, None, "a wheel has no gesture to latch");
}

#[test]
fn a_gesture_nothing_took_latches_on_the_first_move_that_is_taken() {
    let mut n = nest(|v| v);
    n.inner_room.set(false);
    n.outer_room.set(false);
    assert_eq!(n.scroll(ScrollPhase::Started), ScrollDelivery::Declined);
    assert_eq!(n.tree.scroll_latch, None);

    // The finger reverses into content the list can show.
    n.inner_room.set(true);
    assert_eq!(n.scroll(ScrollPhase::Moved), ScrollDelivery::Consumed);

    assert_eq!(n.tree.scroll_latch.as_deref(), Some("inner"));
}

#[test]
fn nothing_scrollable_under_the_pointer_is_no_target() {
    let mut n = nest(|v| v);

    assert_eq!(
        n.scroll_at(500.0, 500.0, ScrollPhase::Started, false),
        ScrollDelivery::NoTarget
    );
    assert!(n.log.entries().is_empty());
}

#[test]
fn a_contained_view_ends_the_walk() {
    let mut n = nest(|v| v.style(sized(300.0, 200.0).contain_scroll()));
    n.inner_room.set(false);

    assert_eq!(n.scroll(ScrollPhase::Started), ScrollDelivery::Declined);

    assert_eq!(n.log.entries(), ["inner"]);
}

#[test]
fn a_contained_scroller_keeps_its_own_declines() {
    let log = Log::default();
    let room = Rc::new(Cell::new(false));
    let inner = scroller("inner", &log, &room).style(sized(200.0, 100.0).contain_scroll());
    let outer = scroller("outer", &log, &Rc::new(Cell::new(true)))
        .style(sized(400.0, 300.0))
        .child(inner);
    let root = View::new().style(sized(400.0, 300.0)).child(outer);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    let delivery = tree.deliver_scroll(
        &mut state,
        ScrollEvent::new(50.0, 50.0, 0.0, -10.0).with_phase(ScrollPhase::Started),
    );

    assert_eq!(delivery, ScrollDelivery::Declined);
    assert_eq!(log.entries(), ["inner"]);
}

#[test]
fn a_declined_drag_stops_at_an_armed_pan_before_the_scroller_behind_it() {
    // A sheet: its body pans on the scroll axis, the list inside it scrolls,
    // and the page behind it scrolls too.
    let mut n = nest(|v| v.on_pan(PanGesture::new(PanAxis::Vertical), |_| EventResult::Consume));
    let mut state = InteractionContext::new();
    n.tree.handle_pointer_event(
        &mut state,
        PointerEvent::new(50.0, 50.0),
        PointerEventKind::Down,
    );
    n.inner_room.set(false);

    assert_eq!(n.scroll(ScrollPhase::Started), ScrollDelivery::Declined);

    assert_eq!(n.log.entries(), ["inner"]);
}

#[test]
fn a_latched_gesture_follows_its_scroller_under_an_overlay() {
    let mut n = nest(|v| v);
    n.scroll(ScrollPhase::Started);

    // A popover opens under the pointer mid-gesture, with a scroller of its own.
    let popover_log = Log::default();
    let popover_room = Rc::new(Cell::new(true));
    let content = scroller("popover", &popover_log, &popover_room).style(sized(400.0, 300.0));
    let mut overlay_tree = ViewTree::new(content).expect("overlay tree");
    overlay_tree
        .compute_layout(400.0, 300.0)
        .expect("overlay layout");
    n.tree
        .set_overlay(OverlayLayer::new("popover", overlay_tree));

    assert_eq!(n.scroll(ScrollPhase::Moved), ScrollDelivery::Consumed);
    assert!(popover_log.entries().is_empty());

    // A new gesture starts where the pointer is.
    n.scroll(ScrollPhase::Started);
    n.scroll(ScrollPhase::Moved);
    assert_eq!(n.log.entries(), ["inner", "inner"]);
    assert_eq!(popover_log.entries(), ["popover", "popover"]);
}

#[test]
fn the_latch_survives_a_rebuild() {
    let mut n = nest(|v| v);
    n.scroll(ScrollPhase::Started);
    n.inner_room.set(false);

    let inner = scroller("inner", &n.log, &n.inner_room).style(sized(200.0, 100.0));
    let outer = scroller("outer", &n.log, &n.outer_room)
        .style(sized(400.0, 300.0))
        .child(
            View::new()
                .key("between")
                .style(sized(300.0, 200.0))
                .child(inner),
        );
    let root = View::new().style(sized(400.0, 300.0)).child(outer);
    n.tree.set_root(root).expect("rebuild");
    n.tree.compute_layout(400.0, 300.0).expect("layout");

    assert_eq!(n.scroll(ScrollPhase::Moved), ScrollDelivery::Declined);
    assert_eq!(n.log.entries(), ["inner", "inner"]);
}

#[test]
fn a_new_gesture_forgets_a_latch_left_in_another_tree() {
    let mut n = nest(|v| v);
    // A 100×100 popover over the page's top-left corner, with its own scroller.
    let popover_log = Log::default();
    let content =
        scroller("popover", &popover_log, &Rc::new(Cell::new(true))).style(sized(100.0, 100.0));
    let mut overlay_tree = ViewTree::new(content).expect("overlay tree");
    overlay_tree
        .compute_layout(100.0, 100.0)
        .expect("overlay layout");
    n.tree
        .set_overlay(OverlayLayer::new("popover", overlay_tree));

    // A gesture in the popover lifts with no momentum after it.
    n.scroll_at(50.0, 50.0, ScrollPhase::Started, false);
    n.scroll_at(50.0, 50.0, ScrollPhase::Ended, false);

    // The next gesture starts on the page, outside the popover.
    n.scroll_at(250.0, 150.0, ScrollPhase::Started, false);
    n.scroll_at(250.0, 150.0, ScrollPhase::Moved, false);

    assert_eq!(popover_log.entries(), ["popover", "popover"]);
    assert_eq!(n.log.entries(), ["outer", "outer"]);
}

#[test]
fn winit_phaseless_moved_wheels_never_latch_across_panels() {
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, MouseScrollDelta, TouchPhase, WindowEvent};

    // Two side-by-side scrollable panels (left: 0..200, right: 200..400),
    // mirroring Builder's Layers and Inspector panes.
    let log = Log::default();
    let room = Rc::new(Cell::new(true));
    let left = scroller("left", &log, &room).style(sized(200.0, 300.0));
    let right = scroller("right", &log, &room).style(sized(200.0, 300.0));
    let root = View::new()
        .style(sized(400.0, 300.0).row())
        .children([left, right]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    let wheel = WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -40.0)),
        // Web, Windows, X11, and discrete Wayland mouse wheels all send
        // TouchPhase::Moved with no preceding TouchPhase::Started.
        phase: TouchPhase::Moved,
    };

    // Move over the left panel and scroll.
    tree.handle_window_event(
        &mut state,
        &WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(100.0, 150.0),
        },
    );
    tree.handle_window_event(&mut state, &wheel);
    assert_eq!(
        tree.scroll_latch, None,
        "phaseless TouchPhase::Moved must map to ScrollPhase::Unknown and not latch"
    );

    // Move over the right panel and scroll: must route to right, not stay stuck on left.
    tree.handle_window_event(
        &mut state,
        &WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(300.0, 150.0),
        },
    );
    tree.handle_window_event(&mut state, &wheel);

    assert_eq!(log.entries(), ["left", "right"]);
    assert_eq!(tree.scroll_latch, None);
}

#[test]
fn winit_phased_gesture_still_latches_and_unknown_wheel_clears_stale_latch() {
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, MouseScrollDelta, TouchPhase, WindowEvent};

    let log = Log::default();
    let room = Rc::new(Cell::new(true));
    let left = scroller("left", &log, &room).style(sized(200.0, 300.0));
    let right = scroller("right", &log, &room).style(sized(200.0, 300.0));
    let root = View::new()
        .style(sized(400.0, 300.0).row())
        .children([left, right]);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(400.0, 300.0).expect("layout");
    let mut state = InteractionContext::new();

    let wheel = |phase| WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -24.0)),
        phase,
    };

    // Start a phased trackpad gesture over the left panel.
    tree.handle_window_event(
        &mut state,
        &WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(100.0, 150.0),
        },
    );
    tree.handle_window_event(&mut state, &wheel(TouchPhase::Started));
    assert_eq!(tree.scroll_latch.as_deref(), Some("left"));

    // Mid-gesture move after pointer drifts right stays latched to left.
    tree.handle_window_event(
        &mut state,
        &WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(300.0, 150.0),
        },
    );
    tree.handle_window_event(&mut state, &wheel(TouchPhase::Moved));
    tree.handle_window_event(&mut state, &wheel(TouchPhase::Ended));

    // A subsequent phaseless wheel (Moved after Ended, no Started) over the
    // right panel clears the leftover latch and scrolls right.
    tree.handle_window_event(&mut state, &wheel(TouchPhase::Moved));

    assert_eq!(log.entries(), ["left", "left", "left", "right"]);
    assert_eq!(tree.scroll_latch, None);
}
