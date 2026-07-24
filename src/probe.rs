//! On-device gesture diagnostics: a ring buffer the input path writes short
//! lines into, readable from a reactive build so an app can render them.
//!
//! Input bugs that only reproduce on a real phone are otherwise near-blind:
//! there is no reachable console, and the failing state (which view a press hit,
//! what an edge filter compared) lives inside the engine. This exposes exactly
//! that, on screen, at the cost of a bool load per call site while disabled.
//!
//! Off by default. Turn it on with [`set_enabled`], read [`revision`] from a
//! build so new lines re-render it, and draw [`lines`].
//!
//! ```ignore
//! lumina::probe::set_enabled(true);
//! // …in the app's build closure:
//! let _ = lumina::probe::revision(); // subscribe
//! for line in lumina::probe::lines() { /* draw it */ }
//! ```

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use crate::Signal;

/// Lines kept before the oldest is dropped. Sized to what fits legibly across
/// the top of a phone screen.
const CAPACITY: usize = 16;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static LINES: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
    static REVISION: Signal<u32> = Signal::new(0);
}

/// Turns probing on or off. Off by default.
pub fn set_enabled(on: bool) {
    ENABLED.with(|e| e.set(on));
}

/// Whether probing is on. Guard every `push` call site with this so building
/// the message costs nothing when it is off.
pub fn is_enabled() -> bool {
    ENABLED.with(|e| e.get())
}

/// Appends `line`, dropping the oldest past [`CAPACITY`], and bumps
/// [`revision`]. Does nothing while disabled.
pub fn push(line: String) {
    if !is_enabled() {
        return;
    }
    LINES.with(|l| {
        let mut l = l.borrow_mut();
        if l.len() == CAPACITY {
            l.pop_front();
        }
        l.push_back(line);
    });
    REVISION.with(|r| r.update(|v| *v = v.wrapping_add(1)));
}

/// The buffered lines, oldest first.
pub fn lines() -> Vec<String> {
    LINES.with(|l| l.borrow().iter().cloned().collect())
}

/// Drops every buffered line (the revision still advances, so a reader
/// re-renders empty).
pub fn clear() {
    LINES.with(|l| l.borrow_mut().clear());
    REVISION.with(|r| r.update(|v| *v = v.wrapping_add(1)));
}

/// A counter that changes on every [`push`]. Read it inside a build to
/// subscribe that build to new lines.
pub fn revision() -> u32 {
    REVISION.with(|r| r.get())
}
