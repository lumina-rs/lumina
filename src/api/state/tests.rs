//! Unit tests for the reactive core.
//!
//! The first half ports the pre-rewrite suite (behavior unchanged unless a
//! comment says otherwise); the second half locks in the push-pull
//! semantics: glitch-free diamonds, laziness, transitive equality cuts,
//! edge removal on re-track, and the flush-queue corners.

use super::node::take_mark_visits;
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn signal_get_set() {
    let signal = Signal::new(42);
    assert_eq!(signal.get(), 42);

    signal.set(100);
    assert_eq!(signal.get(), 100);
}

#[test]
fn signal_update() {
    let signal = Signal::new(10);
    signal.update(|v| *v += 5);
    assert_eq!(signal.get(), 15);
}

#[test]
fn signal_clone_shares_state() {
    let a = Signal::new("hello".to_string());
    let b = a.clone();

    a.set("world".to_string());
    assert_eq!(b.get(), "world");
}

#[test]
fn effect_runs_immediately() {
    let ran = Rc::new(Cell::new(false));
    let _effect = Effect::new({
        let ran = ran.clone();
        move || {
            ran.set(true);
        }
    });
    assert!(ran.get());
}

#[test]
fn effect_runs_on_signal_change() {
    let signal = Signal::new(0);
    let values = Rc::new(RefCell::new(Vec::new()));

    let _effect = Effect::new({
        let signal = signal.clone();
        let values = values.clone();
        move || {
            values.borrow_mut().push(signal.get());
        }
    });

    signal.set(1);
    signal.set(2);
    signal.set(3);

    assert_eq!(*values.borrow(), vec![0, 1, 2, 3]);
}

#[test]
fn effect_does_not_run_on_same_value() {
    let signal = Signal::new(42);
    let run_count = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let signal = signal.clone();
        let run_count = run_count.clone();
        move || {
            let _ = signal.get();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1); // Initial run

    signal.set(42); // Same value
    assert_eq!(run_count.get(), 1); // Should not run again

    signal.set(100); // Different value
    assert_eq!(run_count.get(), 2);
}

#[test]
fn computed_derives_from_signals() {
    let a = Signal::new(2);
    let b = Signal::new(3);

    let sum = Computed::new({
        let a = a.clone();
        let b = b.clone();
        move || a.get() + b.get()
    });

    assert_eq!(sum.get(), 5);

    a.set(10);
    assert_eq!(sum.get(), 13);

    b.set(20);
    assert_eq!(sum.get(), 30);
}

#[test]
fn effect_stops_when_dropped() {
    let signal = Signal::new(0);
    let values = Rc::new(RefCell::new(Vec::new()));

    {
        let _effect = Effect::new({
            let signal = signal.clone();
            let values = values.clone();
            move || {
                values.borrow_mut().push(signal.get());
            }
        });

        signal.set(1);
        assert_eq!(values.borrow().len(), 2); // 0 and 1
    } // Effect dropped here

    signal.set(2);
    signal.set(3);
    assert_eq!(values.borrow().len(), 2); // Still 2, effect no longer running
}

#[test]
fn get_untracked_does_not_create_dependency() {
    let signal = Signal::new(0);
    let run_count = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let signal = signal.clone();
        let run_count = run_count.clone();
        move || {
            let _ = signal.get_untracked();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1); // Initial run

    signal.set(1);
    assert_eq!(run_count.get(), 1); // Should not re-run (untracked)
}

#[test]
fn with_untracked_borrows_without_tracking_and_version_advances_on_writes() {
    let signal = Signal::new(vec![1, 2, 3]);
    let initial_version = signal.version();
    let run_count = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let signal = signal.clone();
        let run_count = run_count.clone();
        move || {
            let len = signal.with_untracked(Vec::len);
            assert!(len >= 3);
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1);
    signal.set(vec![1, 2, 3]); // Equal write: version stays unchanged
    assert_eq!(signal.version(), initial_version);

    signal.set(vec![1, 2, 3, 4]);
    assert_eq!(signal.version(), initial_version + 1);
    assert_eq!(run_count.get(), 1); // Untracked borrow did not subscribe
    assert_eq!(signal.with_untracked(Vec::len), 4);
}

#[test]
fn nested_effects_work() {
    let outer_signal = Signal::new(0);
    let inner_signal = Signal::new(0);
    let outer_count = Rc::new(Cell::new(0));
    let inner_count = Rc::new(Cell::new(0));

    let _outer_effect = Effect::new({
        let outer_signal = outer_signal.clone();
        let outer_count = outer_count.clone();
        move || {
            let _ = outer_signal.get();
            outer_count.set(outer_count.get() + 1);
        }
    });

    let _inner_effect = Effect::new({
        let inner_signal = inner_signal.clone();
        let inner_count = inner_count.clone();
        move || {
            let _ = inner_signal.get();
            inner_count.set(inner_count.get() + 1);
        }
    });

    outer_signal.set(1);
    inner_signal.set(1);

    assert_eq!(outer_count.get(), 2);
    assert_eq!(inner_count.get(), 2);
}

#[test]
fn batch_defers_effect_execution() {
    let x = Signal::new(0);
    let y = Signal::new(0);
    let run_count = Rc::new(Cell::new(0));
    let observed_sum = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let x = x.clone();
        let y = y.clone();
        let run_count = run_count.clone();
        let observed_sum = observed_sum.clone();
        move || {
            observed_sum.set(x.get() + y.get());
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1); // Initial run
    assert_eq!(observed_sum.get(), 0);

    // Without batch: would run twice
    // With batch: runs once with final values
    batch(|| {
        x.set(10);
        y.set(20);
    });

    assert_eq!(run_count.get(), 2); // Only one additional run
    assert_eq!(observed_sum.get(), 30); // Sees final values
}

#[test]
fn batch_returns_value() {
    let result = batch(|| 42);
    assert_eq!(result, 42);

    let signal = Signal::new(0);
    let result = batch(|| {
        signal.set(5);
        signal.get_untracked() * 2
    });
    assert_eq!(result, 10);
}

#[test]
fn nested_batches_only_flush_at_outermost() {
    let signal = Signal::new(0);
    let run_count = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let signal = signal.clone();
        let run_count = run_count.clone();
        move || {
            let _ = signal.get();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1); // Initial run

    batch(|| {
        signal.set(1);
        // Effect still deferred

        batch(|| {
            signal.set(2);
            // Still deferred (inner batch)
        });
        // Inner batch ends, but we're still in outer batch - no flush yet

        signal.set(3);
        // Still deferred
    });
    // Outer batch ends, effects flush now

    assert_eq!(run_count.get(), 2); // Only one additional run total
    assert_eq!(signal.get_untracked(), 3); // Final value
}

#[test]
fn batch_deduplicates_effects() {
    let x = Signal::new(0);
    let run_count = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let x = x.clone();
        let run_count = run_count.clone();
        move || {
            let _ = x.get();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1); // Initial run

    // Multiple updates to same signal - effect should only run once
    batch(|| {
        x.set(1);
        x.set(2);
        x.set(3);
    });

    assert_eq!(run_count.get(), 2); // Only one additional run
}

#[test]
fn batch_multiple_signals_same_effect() {
    let x = Signal::new(0);
    let y = Signal::new(0);
    let run_count = Rc::new(Cell::new(0));

    // One effect depending on both signals
    let _effect = Effect::new({
        let x = x.clone();
        let y = y.clone();
        let run_count = run_count.clone();
        move || {
            let _ = x.get() + y.get();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1); // Initial run

    // Update both signals - effect should still only run once
    batch(|| {
        x.set(1);
        y.set(2);
    });

    assert_eq!(run_count.get(), 2); // Only one additional run
}

#[test]
fn batch_with_no_changes() {
    let signal = Signal::new(42);
    let run_count = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let signal = signal.clone();
        let run_count = run_count.clone();
        move || {
            let _ = signal.get();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1);

    // Batch with no actual changes
    batch(|| {
        signal.set(42); // Same value, no change
    });

    assert_eq!(run_count.get(), 1); // No additional runs
}

/// Stands in for the bug that stops a batch between two of its writes.
fn value_that_panics(message: &'static str) -> i32 {
    panic!("{message}")
}

/// Runs `f`, which has to panic, and returns the message it panicked with.
fn panic_message_of(f: impl FnOnce()) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .expect_err("the closure was meant to panic");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// Every `(x, y)` an effect made by [`record_pairs`] has run against.
type SeenPairs = Rc<RefCell<Vec<(i32, i32)>>>;

/// An effect recording each `(x, y)` it runs against, with what it recorded.
fn record_pairs(x: &Signal<i32>, y: &Signal<i32>) -> (Effect, SeenPairs) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let effect = Effect::new({
        let (x, y, seen) = (x.clone(), y.clone(), seen.clone());
        move || seen.borrow_mut().push((x.get(), y.get()))
    });
    (effect, seen)
}

#[test]
fn batch_whose_closure_panics_runs_no_effect() {
    let x = Signal::new(0);
    let y = Signal::new(0);
    let (_effect, seen) = record_pairs(&x, &y);

    let message = panic_message_of(|| {
        batch(|| {
            x.set(1);
            y.set(value_that_panics("between the writes"));
        });
    });

    assert_eq!(message, "between the writes");
    // (1, 0) is the half-made pair, and nothing ran against it.
    assert_eq!(*seen.borrow(), [(0, 0)]);
}

#[test]
fn effects_marked_by_a_panicked_batch_run_with_the_next_transaction() {
    let x = Signal::new(0);
    let y = Signal::new(0);
    let (_effect, seen) = record_pairs(&x, &y);

    let _ = panic_message_of(|| {
        batch(|| {
            x.set(1);
            y.set(value_that_panics("between the writes"));
        });
    });
    assert_eq!(*seen.borrow(), [(0, 0)]);

    // The batch closed: a write is its own transaction again, and its flush
    // takes the effect the batch left queued. Were the depth still raised,
    // this write would be deferred for good.
    let unrelated = Signal::new(0);
    unrelated.set(1);
    assert_eq!(*seen.borrow(), [(0, 0), (1, 0)]);
}

#[test]
fn panic_in_an_inner_batch_leaves_the_outer_one_open() {
    let x = Signal::new(0);
    let y = Signal::new(0);
    let (_effect, seen) = record_pairs(&x, &y);

    batch(|| {
        let _ = panic_message_of(|| {
            batch(|| {
                x.set(1);
                y.set(value_that_panics("in the inner batch"));
            });
        });
        x.set(2);
        assert_eq!(*seen.borrow(), [(0, 0)], "the outer batch still defers");
    });

    assert_eq!(*seen.borrow(), [(0, 0), (2, 0)]);
}

#[test]
fn panic_in_a_batch_is_the_one_that_propagates() {
    // An effect that would itself panic on the half-made state: were it run
    // on the batch's way out, its panic would replace the closure's and the
    // report would name the wrong bug.
    let x = Signal::new(0);
    let _effect = Effect::new({
        let x = x.clone();
        move || assert_ne!(x.get(), 1, "the effect's panic")
    });

    let message = panic_message_of(|| {
        batch(|| {
            x.set(1);
            let _ = value_that_panics("the closure's panic");
        });
    });

    assert_eq!(message, "the closure's panic");
}

#[test]
fn effect_retracks_dynamic_dependencies() {
    // Simulates a UI where the build function conditionally reads different
    // signals depending on a "branch" signal (like an active tab).
    let branch = Signal::new(0usize);
    let sig_a = Signal::new(10);
    let sig_b = Signal::new(20);
    let output = Rc::new(Cell::new(0));

    let _effect = Effect::new({
        let branch = branch.clone();
        let sig_a = sig_a.clone();
        let sig_b = sig_b.clone();
        let output = output.clone();
        move || {
            let val = if branch.get() == 0 {
                sig_a.get()
            } else {
                sig_b.get()
            };
            output.set(val);
        }
    });

    // Initial: branch=0, reads sig_a
    assert_eq!(output.get(), 10);
    assert_eq!(sig_a.observer_count(), 1);
    assert_eq!(sig_b.observer_count(), 0);

    // sig_a change triggers re-run (tracked from initial run)
    sig_a.set(11);
    assert_eq!(output.get(), 11);

    // sig_b change does NOT trigger re-run (not tracked yet)
    sig_b.set(21);
    assert_eq!(output.get(), 11);

    // Switch branch — Effect re-runs, now reads sig_b instead of sig_a.
    // Re-tracking removes the stale sig_a edge entirely.
    branch.set(1);
    assert_eq!(output.get(), 21);
    assert_eq!(sig_a.observer_count(), 0);
    assert_eq!(sig_b.observer_count(), 1);

    // sig_b change NOW triggers re-run (tracked after branch switch)
    sig_b.set(22);
    assert_eq!(output.get(), 22);

    // The stale sig_a edge is gone: this wakes nothing
    sig_a.set(99);
    assert_eq!(output.get(), 22);
}

/// Wraps a compute closure so tests can count invocations.
fn counted<T: Clone>(
    count: &Rc<Cell<usize>>,
    f: impl Fn() -> T + 'static,
) -> impl Fn() -> T + 'static {
    let count = count.clone();
    move || {
        count.set(count.get() + 1);
        f()
    }
}

#[test]
fn computed_is_lazy_and_caches_between_reads() {
    let compute_count = Rc::new(Cell::new(0));
    let source = Signal::new(2);

    let doubled = Computed::new(counted(&compute_count, {
        let source = source.clone();
        move || source.get() * 2
    }));

    // Semantics change from the eager core: construction computes nothing.
    assert_eq!(compute_count.get(), 0);

    assert_eq!(doubled.get(), 4); // First read computes
    assert_eq!(compute_count.get(), 1);

    assert_eq!(doubled.get(), 4);
    assert_eq!(doubled.get(), 4);
    assert_eq!(compute_count.get(), 1); // Further reads hit the cache
}

#[test]
fn computed_recomputes_on_read_after_source_change() {
    let compute_count = Rc::new(Cell::new(0));
    let source = Signal::new(2);

    let doubled = Computed::new(counted(&compute_count, {
        let source = source.clone();
        move || source.get() * 2
    }));

    assert_eq!(doubled.get(), 4);
    assert_eq!(compute_count.get(), 1);

    // Semantics change from the eager core: the write alone computes
    // nothing — the next read does.
    source.set(5);
    assert_eq!(compute_count.get(), 1);
    assert_eq!(doubled.get(), 10);
    assert_eq!(compute_count.get(), 2);

    // Setting the source to the same value doesn't dirty anything
    source.set(5);
    assert_eq!(doubled.get(), 10);
    assert_eq!(compute_count.get(), 2);
}

#[test]
fn computed_notifies_observers_only_on_value_change() {
    let source = Signal::new(3);
    // Derived value collapses many source values into one: 0..=9 -> 0, 10..=19 -> 1, ...
    let decade = Computed::new({
        let source = source.clone();
        move || source.get() / 10
    });

    let run_count = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new(-1));
    let _effect = Effect::new({
        let decade = decade.clone();
        let run_count = run_count.clone();
        let observed = observed.clone();
        move || {
            observed.set(decade.get());
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!(run_count.get(), 1);
    assert_eq!(observed.get(), 0);

    // Source changes, derived value identical — observer must not re-run
    source.set(7);
    source.set(9);
    assert_eq!(run_count.get(), 1);

    // Derived value changes — observer re-runs once
    source.set(15);
    assert_eq!(run_count.get(), 2);
    assert_eq!(observed.get(), 1);
}

#[test]
fn computed_retracks_dynamic_dependencies() {
    let compute_count = Rc::new(Cell::new(0));
    let branch = Signal::new(0usize);
    let sig_a = Signal::new(10);
    let sig_b = Signal::new(20);

    let active = Computed::new(counted(&compute_count, {
        let branch = branch.clone();
        let sig_a = sig_a.clone();
        let sig_b = sig_b.clone();
        move || {
            if branch.get() == 0 {
                sig_a.get()
            } else {
                sig_b.get()
            }
        }
    }));

    assert_eq!(active.get(), 10);
    assert_eq!(compute_count.get(), 1);

    // sig_a is tracked from the first run
    sig_a.set(11);
    assert_eq!(active.get(), 11);
    assert_eq!(compute_count.get(), 2);

    // sig_b is not tracked yet — no recompute even on read
    sig_b.set(21);
    assert_eq!(active.get(), 11);
    assert_eq!(compute_count.get(), 2);

    // Switching the branch re-tracks: now sig_b drives recomputes
    branch.set(1);
    assert_eq!(active.get(), 21);

    sig_b.set(22);
    assert_eq!(active.get(), 22);
}

#[test]
fn computed_retracking_removes_stale_edges() {
    let compute_count = Rc::new(Cell::new(0));
    let branch = Signal::new(0usize);
    let sig_a = Signal::new(10);
    let sig_b = Signal::new(20);

    let active = Computed::new(counted(&compute_count, {
        let branch = branch.clone();
        let sig_a = sig_a.clone();
        let sig_b = sig_b.clone();
        move || {
            if branch.get() == 0 {
                sig_a.get()
            } else {
                sig_b.get()
            }
        }
    }));

    assert_eq!(active.get(), 10);
    assert_eq!(sig_a.observer_count(), 1);

    branch.set(1);
    assert_eq!(active.get(), 20);
    let computes_after_switch = compute_count.get();

    // The stale sig_a edge was removed on re-track: writing sig_a neither
    // marks nor recomputes anything, even on a subsequent read.
    assert_eq!(sig_a.observer_count(), 0);
    sig_a.set(99);
    assert_eq!(active.get(), 20);
    assert_eq!(compute_count.get(), computes_after_switch);
}

#[test]
fn computed_batches_source_updates() {
    let compute_count = Rc::new(Cell::new(0));
    let a = Signal::new(1);
    let b = Signal::new(2);

    let sum = Computed::new(counted(&compute_count, {
        let a = a.clone();
        let b = b.clone();
        move || a.get() + b.get()
    }));

    let run_count = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new(0));
    let _effect = Effect::new({
        let sum = sum.clone();
        let run_count = run_count.clone();
        let observed = observed.clone();
        move || {
            observed.set(sum.get());
            run_count.set(run_count.get() + 1);
        }
    });

    batch(|| {
        a.set(10);
        b.set(20);
    });

    // One recompute for both source updates, one observer run with the
    // final value — no intermediate states observed.
    assert_eq!(compute_count.get(), 2); // effect's first read + one batched recompute
    assert_eq!(run_count.get(), 2); // initial + one batched notification
    assert_eq!(observed.get(), 30);
}

#[test]
fn computed_created_inside_effect_tracks_privately() {
    // A Computed built inside a running effect (e.g. a build closure) must
    // subscribe its *own* node to the sources, not the enclosing effect.
    let source = Signal::new(1);
    let outer_runs = Rc::new(Cell::new(0));
    let created = Rc::new(RefCell::new(Vec::new()));

    let _outer = Effect::new({
        let source = source.clone();
        let outer_runs = outer_runs.clone();
        let created = created.clone();
        move || {
            outer_runs.set(outer_runs.get() + 1);
            let c = Computed::new({
                let source = source.clone();
                move || source.get() * 2
            });
            created.borrow_mut().push(c);
        }
    });

    assert_eq!(outer_runs.get(), 1);

    // The source change must not re-run the outer effect (which never read
    // the source directly).
    source.set(5);
    assert_eq!(outer_runs.get(), 1);
    assert_eq!(created.borrow()[0].get(), 10);
}

#[test]
fn computed_stops_and_unsubscribes_on_drop() {
    let compute_count = Rc::new(Cell::new(0));
    let source = Signal::new(1);

    {
        let derived = Computed::new(counted(&compute_count, {
            let source = source.clone();
            move || source.get() + 1
        }));
        assert_eq!(derived.get(), 2); // First read subscribes
        assert_eq!(source.observer_count(), 1);
    } // Computed dropped: the source's only observer dies

    source.set(2);
    assert_eq!(compute_count.get(), 1); // No recompute after drop

    // notify pruned the dead weak reference
    assert_eq!(source.observer_count(), 0);
}

#[test]
fn computed_clone_shares_state() {
    let source = Signal::new(1);
    let a = Computed::new({
        let source = source.clone();
        move || source.get() * 10
    });
    let b = a.clone();

    source.set(3);
    assert_eq!(a.get(), 30);
    assert_eq!(b.get(), 30);
}

// ─── Push-pull semantics: the tests below encode the rewrite's contract ───

#[test]
fn diamond_effect_runs_once_and_consistently() {
    // A → B, A → C, effect E reads both: the classic glitch shape. Under
    // push-only propagation E ran twice per change, once against stale C.
    let a = Signal::new(1);
    let b = memo({
        let a = a.clone();
        move || a.get() + 1
    });
    let c = memo({
        let a = a.clone();
        move || a.get() * 2
    });

    let runs = Rc::new(RefCell::new(Vec::new()));
    let _e = Effect::new({
        let b = b.clone();
        let c = c.clone();
        let runs = runs.clone();
        move || {
            runs.borrow_mut().push((b.get(), c.get()));
        }
    });

    a.set(5);
    a.set(7);

    // One run per transaction, and every observed pair is derived from the
    // same settled `a` — never new-B with stale-C.
    assert_eq!(*runs.borrow(), vec![(2, 2), (6, 10), (8, 14)]);
}

#[test]
fn diamond_raw_and_derived_runs_once() {
    // The same shape without a second Computed: an effect reading a signal
    // and something derived from it. This needs no Computed misuse to
    // build — one innocent line in a build closure creates it.
    let a = Signal::new(1);
    let tenfold = memo({
        let a = a.clone();
        move || a.get() * 10
    });

    let runs = Rc::new(RefCell::new(Vec::new()));
    let _e = Effect::new({
        let a = a.clone();
        let tenfold = tenfold.clone();
        let runs = runs.clone();
        move || {
            runs.borrow_mut().push((a.get(), tenfold.get()));
        }
    });

    a.set(3);

    assert_eq!(*runs.borrow(), vec![(1, 10), (3, 30)]);
}

#[test]
fn computed_of_computed_diamond_consistent() {
    // Depth-2 derivation: A → B → C with the effect reading A and C. This
    // is the case a two-tier flush (computeds before effects) cannot fix.
    let a = Signal::new(2);
    let b = memo({
        let a = a.clone();
        move || a.get() + 1
    });
    let c = memo({
        let b = b.clone();
        move || b.get() * 2
    });

    let runs = Rc::new(RefCell::new(Vec::new()));
    let _e = Effect::new({
        let a = a.clone();
        let c = c.clone();
        let runs = runs.clone();
        move || {
            runs.borrow_mut().push((a.get(), c.get()));
        }
    });

    a.set(5);

    assert_eq!(*runs.borrow(), vec![(2, 6), (5, 12)]);
}

#[test]
fn transitive_equality_cut_stops_wave() {
    // A → B → C → E where B recomputes to an equal value: C must not
    // recompute and E must not run. Equality cuts propagate, they don't
    // just gate one hop.
    let source = Signal::new(3);
    let b_count = Rc::new(Cell::new(0));
    let decade = Computed::new(counted(&b_count, {
        let source = source.clone();
        move || source.get() / 10
    }));
    let c_count = Rc::new(Cell::new(0));
    let label = Computed::new(counted(&c_count, {
        let decade = decade.clone();
        move || decade.get() + 1
    }));

    let run_count = Rc::new(Cell::new(0));
    let _e = Effect::new({
        let label = label.clone();
        let run_count = run_count.clone();
        move || {
            let _ = label.get();
            run_count.set(run_count.get() + 1);
        }
    });

    assert_eq!((b_count.get(), c_count.get(), run_count.get()), (1, 1, 1));

    // Same decade: B recomputes once, C and E are untouched.
    source.set(7);
    assert_eq!((b_count.get(), c_count.get(), run_count.get()), (2, 1, 1));

    // New decade: the whole chain advances exactly once.
    source.set(15);
    assert_eq!((b_count.get(), c_count.get(), run_count.get()), (3, 2, 2));
}

#[test]
fn unread_computed_never_recomputes() {
    let compute_count = Rc::new(Cell::new(0));
    let source = Signal::new(1);

    let derived = Computed::new(counted(&compute_count, {
        let source = source.clone();
        move || source.get() * 2
    }));

    // Nobody reads it: source churn costs zero recomputes.
    source.set(2);
    source.set(3);
    source.set(4);
    assert_eq!(compute_count.get(), 0);

    // The first read computes once, against the settled source.
    assert_eq!(derived.get(), 8);
    assert_eq!(compute_count.get(), 1);
}

#[test]
fn writes_inside_effect_cascade_settles_same_flush() {
    // An effect writing a signal mid-flush queues the dependents of that
    // write into the same flush: the cascade completes before the outermost
    // set() returns.
    let s = Signal::new(0);
    let t = Signal::new(0);

    let e1_runs = Rc::new(Cell::new(0));
    let _e1 = Effect::new({
        let s = s.clone();
        let t = t.clone();
        let e1_runs = e1_runs.clone();
        move || {
            e1_runs.set(e1_runs.get() + 1);
            t.set(s.get() * 2);
        }
    });

    let seen = Rc::new(Cell::new(-1));
    let e2_runs = Rc::new(Cell::new(0));
    let _e2 = Effect::new({
        let t = t.clone();
        let seen = seen.clone();
        let e2_runs = e2_runs.clone();
        move || {
            seen.set(t.get());
            e2_runs.set(e2_runs.get() + 1);
        }
    });

    s.set(3);

    assert_eq!(e1_runs.get(), 2);
    assert_eq!(e2_runs.get(), 2);
    assert_eq!(seen.get(), 6); // Settled by the time s.set() returned
}

#[test]
fn effect_writing_own_dependency_terminates() {
    // A self-normalizing effect (clamping a signal it reads) must not
    // reschedule itself — the Computing state absorbs the self-mark, same
    // contract as the old core's `running` flag.
    let s = Signal::new(20);
    let runs = Rc::new(Cell::new(0));

    let _e = Effect::new({
        let s = s.clone();
        let runs = runs.clone();
        move || {
            runs.set(runs.get() + 1);
            if s.get() > 10 {
                s.set(10);
            }
        }
    });

    assert_eq!(s.get_untracked(), 10);
    assert_eq!(runs.get(), 1);

    s.set(25);
    assert_eq!(s.get_untracked(), 10);
    assert_eq!(runs.get(), 2);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "failed to converge")]
fn oscillating_effect_pair_hits_wave_backstop() {
    // Two effects that keep rewriting each other's dependencies with
    // ever-new values can never settle: each flush wave re-marks the other
    // effect. (A pair writing *inverted* values converges — `b = !a` and
    // `a = !b` have a consistent fixed point — so this uses monotone
    // counters, which cannot.) The wave backstop cuts the flush off: debug
    // builds flag it here; release builds stop flushing and leave the
    // effects marked and queued for the next transaction, as documented on
    // `flush()`.
    let a = Signal::new(0_i64);
    let b = Signal::new(0_i64);

    let _ping = Effect::new({
        let a = a.clone();
        let b = b.clone();
        move || b.set(a.get() + 1)
    });
    let _pong = Effect::new({
        let a = a.clone();
        let b = b.clone();
        move || a.set(b.get() + 1)
    });

    a.set(10); // ping → pong → ping → … diverges until the backstop fires
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "reactive cycle")]
fn computed_cycle_hits_guard() {
    // Mutually recursive computeds, wired up after both have settled values
    // so the cycle is hit through the Check path rather than first-compute
    // recursion. Debug builds flag it; release builds fall back to the
    // cached value (no panic — asserted implicitly by the crate-wide ban).
    let flag = Signal::new(false);
    let s = Signal::new(1);
    let slot: Rc<RefCell<Option<Computed<i32>>>> = Rc::new(RefCell::new(None));

    let a = Computed::new({
        let flag = flag.clone();
        let s = s.clone();
        let slot = slot.clone();
        move || {
            if flag.get() {
                slot.borrow().as_ref().map_or(0, |b| b.get())
            } else {
                s.get()
            }
        }
    });
    let b = Computed::new({
        let a = a.clone();
        move || a.get() + 1
    });
    *slot.borrow_mut() = Some(b.clone());

    assert_eq!(a.get(), 1);
    assert_eq!(b.get(), 2);

    flag.set(true);
    let _ = a.get(); // a → b → a: the Computing guard fires
}

#[test]
fn effect_dropped_mid_flush_does_not_run() {
    let s = Signal::new(0);
    let slot: Rc<RefCell<Option<Effect>>> = Rc::new(RefCell::new(None));

    // e1 subscribes first, so it flushes first and drops e2 while e2 is
    // still queued.
    let _e1 = Effect::new({
        let s = s.clone();
        let slot = slot.clone();
        move || {
            let _ = s.get();
            drop(slot.borrow_mut().take());
        }
    });

    let e2_runs = Rc::new(Cell::new(0));
    let e2 = Effect::new({
        let s = s.clone();
        let e2_runs = e2_runs.clone();
        move || {
            let _ = s.get();
            e2_runs.set(e2_runs.get() + 1);
        }
    });
    *slot.borrow_mut() = Some(e2);
    assert_eq!(e2_runs.get(), 1);

    s.set(1);

    assert!(slot.borrow().is_none());
    assert_eq!(e2_runs.get(), 1); // Queued but dropped before its turn
}

#[test]
fn drop_releases_edges_both_directions() {
    let source = Signal::new(1);

    let derived = Computed::new({
        let source = source.clone();
        move || source.get() + 1
    });
    assert_eq!(derived.get(), 2);
    assert_eq!(source.observer_count(), 1);

    {
        let _e = Effect::new({
            let derived = derived.clone();
            move || {
                let _ = derived.get();
            }
        });
        assert_eq!(derived.observer_count(), 1);
    }
    // Dropping the effect kills its upward edge immediately (weak) and its
    // downward strong refs with it.
    assert_eq!(derived.observer_count(), 0);

    drop(derived);
    source.set(2); // notify prunes the dead weak edge
    assert_eq!(source.observer_count(), 0);
}

#[test]
fn set_quiet_is_invisible_to_resolve() {
    let s = Signal::new(1);
    let runs = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new(0));

    let _e = Effect::new({
        let s = s.clone();
        let runs = runs.clone();
        let observed = observed.clone();
        move || {
            observed.set(s.get());
            runs.set(runs.get() + 1);
        }
    });
    assert_eq!((runs.get(), observed.get()), (1, 1));

    // Quiet write: visible to reads, invisible to the graph.
    s.set_quiet(5);
    assert_eq!(s.get_untracked(), 5);
    assert_eq!(runs.get(), 1);

    // Documented contract: a later set() compares against the quietly
    // written value, so set(5) is a no-op...
    s.set(5);
    assert_eq!(runs.get(), 1);

    // ...while a genuinely new value propagates normally.
    s.set(6);
    assert_eq!((runs.get(), observed.get()), (2, 6));
}

#[test]
fn set_unchecked_always_notifies() {
    let s = Signal::new(1);
    let runs = Rc::new(Cell::new(0));

    let _e = Effect::new({
        let s = s.clone();
        let runs = runs.clone();
        move || {
            let _ = s.get();
            runs.set(runs.get() + 1);
        }
    });
    assert_eq!(runs.get(), 1);

    s.set_unchecked(1); // Same value — still a change notification
    assert_eq!(runs.get(), 2);
}

#[test]
fn get_untracked_on_computed_resolves_without_subscribing() {
    let compute_count = Rc::new(Cell::new(0));
    let source = Signal::new(1);
    let derived = Computed::new(counted(&compute_count, {
        let source = source.clone();
        move || source.get() * 2
    }));

    // Untracked never means stale: the read resolves first.
    assert_eq!(derived.get_untracked(), 2);
    source.set(5);
    assert_eq!(derived.get_untracked(), 10);

    // But it adds no edge: an effect using get_untracked doesn't re-run.
    let runs = Rc::new(Cell::new(0));
    let other = Signal::new(0);
    let _e = Effect::new({
        let other = other.clone();
        let derived = derived.clone();
        let runs = runs.clone();
        move || {
            let _ = other.get();
            let _ = derived.get_untracked();
            runs.set(runs.get() + 1);
        }
    });
    assert_eq!(runs.get(), 1);
    assert_eq!(derived.observer_count(), 0);

    source.set(9);
    assert_eq!(runs.get(), 1);
    assert_eq!(derived.get_untracked(), 18);
}

#[test]
fn effect_created_inside_batch_runs_immediately() {
    let ran_during_batch = Rc::new(Cell::new(false));
    batch({
        let ran_during_batch = ran_during_batch.clone();
        move || {
            let _e = Effect::new({
                let ran_during_batch = ran_during_batch.clone();
                move || ran_during_batch.set(true)
            });
            // Construction is not a signal write: the first run is not
            // deferred by an open batch.
            assert!(ran_during_batch.get());
        }
    });
}

#[test]
fn computed_debug_does_not_compute() {
    let compute_count = Rc::new(Cell::new(0));
    let derived = Computed::new(counted(&compute_count, || 42));

    // Debug must never run user code.
    let shown = format!("{derived:?}");
    assert!(shown.contains("not yet computed"), "got: {shown}");
    assert_eq!(compute_count.get(), 0);

    assert_eq!(derived.get(), 42);
    let shown = format!("{derived:?}");
    assert!(shown.contains("42"), "got: {shown}");
}

#[test]
fn mark_phase_touches_each_edge_at_most_once() {
    // Graph: a → b (memo), a → e, b → e. Three edges; a single set must
    // visit each at most once — O(edges) flag flips, no re-walks.
    let a = Signal::new(0);
    let b = memo({
        let a = a.clone();
        move || a.get() + 1
    });
    let _e = Effect::new({
        let a = a.clone();
        let b = b.clone();
        move || {
            let _ = a.get() + b.get();
        }
    });

    let _ = take_mark_visits(); // discard construction-time visits
    a.set(1);
    assert_eq!(take_mark_visits(), 3);
}

#[test]
fn effect_writing_computed_dependency_keeps_receiving_future_updates() {
    // Regression: reading a `Computed` and then writing one of its upstream
    // `Signal`s inside the same `Effect` run (e.g. `virtual_list` reading its
    // window `Computed` before `scroll_view` seeds `content_height` on the
    // scroll signal) used to leave the `Computed` stuck in `Dirty` after
    // `retrack`, silently dropping every subsequent write to any upstream input.
    let scroll = Signal::new((0_i32, 0_i32)); // (offset, content_height)
    let viewport = Signal::new(100_i32);
    let runs = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new((0_i32, 0_i32)));

    let _e = Effect::new({
        let scroll = scroll.clone();
        let viewport = viewport.clone();
        let runs = runs.clone();
        let observed = observed.clone();
        move || {
            let window = Computed::new({
                let scroll = scroll.clone();
                let viewport = viewport.clone();
                move || (scroll.get().0 / 10, viewport.get() / 10)
            });
            let w = window.get();
            observed.set(w);
            runs.set(runs.get() + 1);

            // Seed content height on first run (and again on a later run),
            // leaving `offset` unchanged.
            let (off, h) = scroll.get_untracked();
            if h < 1000 {
                scroll.set((off, 1000));
            }
        }
    });

    assert_eq!(runs.get(), 1);
    assert_eq!(observed.get(), (0, 10));

    // A write to the secondary dependency must still notify the effect.
    viewport.set(200);
    assert_eq!(runs.get(), 2);
    assert_eq!(observed.get(), (0, 20));

    // A write to the primary dependency must still notify the effect.
    scroll.set((50, 1000));
    assert_eq!(runs.get(), 3);
    assert_eq!(observed.get(), (5, 20));

    // Also verify a 2-hop Computed chain when an already-subscribed effect
    // writes an upstream signal during a re-run.
    let s = Signal::new(0_i32);
    let c1 = Computed::new({
        let s = s.clone();
        move || s.get() / 10
    });
    let c2 = Computed::new({
        let c1 = c1.clone();
        move || c1.get() + 1
    });
    let chain_runs = Rc::new(Cell::new(0));
    let _e2 = Effect::new({
        let s = s.clone();
        let c2 = c2.clone();
        let chain_runs = chain_runs.clone();
        move || {
            let _ = c2.get();
            chain_runs.set(chain_runs.get() + 1);
            // Self-write inside the same decade on re-run.
            let v = s.get_untracked();
            if v % 10 == 0 && v > 0 {
                s.set(v + 1);
            }
        }
    });
    assert_eq!(chain_runs.get(), 1);
    s.set(10); // triggers re-run, which writes s = 11 while Computing
    assert_eq!(chain_runs.get(), 2);
    assert_eq!(s.get_untracked(), 11);
    s.set(20); // must NOT be stranded!
    assert_eq!(chain_runs.get(), 3);
}

// =========================================================================
// Rung 0 & Rung 1: untrack, zero-clone mutation, Computed::with
// =========================================================================

#[test]
fn untrack_suspends_caller_tracking_while_preserving_nested_computed_tracking() {
    let tracked = Signal::new(1_i32);
    let hidden = Signal::new(10_i32);
    let memo_runs = Rc::new(Cell::new(0));
    let derived = Computed::new({
        let hidden = hidden.clone();
        let memo_runs = memo_runs.clone();
        move || {
            memo_runs.set(memo_runs.get() + 1);
            hidden.get() * 2
        }
    });

    let effect_runs = Rc::new(Cell::new(0));
    let observed = Rc::new(Cell::new((0, 0)));
    let _e = Effect::new({
        let tracked = tracked.clone();
        let derived = derived.clone();
        let effect_runs = effect_runs.clone();
        let observed = observed.clone();
        move || {
            let t = tracked.get();
            let d = untrack(|| derived.get());
            observed.set((t, d));
            effect_runs.set(effect_runs.get() + 1);
        }
    });

    assert_eq!(effect_runs.get(), 1);
    assert_eq!(memo_runs.get(), 1);
    assert_eq!(observed.get(), (1, 20));

    // Changing `hidden` must NOT re-run the effect, because `derived.get()`
    // ran inside `untrack`.
    hidden.set(25);
    assert_eq!(effect_runs.get(), 1);
    // `derived` itself MUST have tracked `hidden`, so reading it resolves 50.
    assert_eq!(derived.get_untracked(), 50);
    assert_eq!(memo_runs.get(), 2);

    // Changing `tracked` re-runs the effect and sees the fresh derived value.
    tracked.set(2);
    assert_eq!(effect_runs.get(), 2);
    assert_eq!(observed.get(), (2, 50));
}

#[test]
fn signal_mutate_and_update_unchecked_avoid_value_clones() {
    #[derive(Debug, PartialEq)]
    struct CountClones {
        value: i32,
        clones: Rc<Cell<usize>>,
    }

    impl Clone for CountClones {
        fn clone(&self) -> Self {
            self.clones.set(self.clones.get() + 1);
            Self {
                value: self.value,
                clones: Rc::clone(&self.clones),
            }
        }
    }

    let clones = Rc::new(Cell::new(0));
    let sig = Signal::new(CountClones {
        value: 1,
        clones: Rc::clone(&clones),
    });

    let runs = Rc::new(Cell::new(0));
    let _e = Effect::new({
        let sig = sig.clone();
        let runs = runs.clone();
        move || {
            sig.with(|v| {
                let _ = v.value;
            });
            runs.set(runs.get() + 1);
        }
    });
    assert_eq!(runs.get(), 1);
    assert_eq!(clones.get(), 0);

    // `mutate` returning false notifies nobody and clones nothing.
    let changed = sig.mutate(|v| {
        let _ = v.value;
        false
    });
    assert!(!changed);
    assert_eq!(runs.get(), 1);
    assert_eq!(clones.get(), 0);

    // `mutate` returning true notifies without cloning `T`.
    let changed = sig.mutate(|v| {
        v.value = 42;
        true
    });
    assert!(changed);
    assert_eq!(runs.get(), 2);
    assert_eq!(clones.get(), 0);
    assert_eq!(sig.with_untracked(|v| v.value), 42);

    // `update_unchecked` notifies without cloning `T`.
    sig.update_unchecked(|v| v.value = 99);
    assert_eq!(runs.get(), 3);
    assert_eq!(clones.get(), 0);
    assert_eq!(sig.with_untracked(|v| v.value), 99);
}

#[test]
fn computed_with_and_with_untracked_borrow_without_cloning() {
    let source = Signal::new(3_i32);
    let derived = Computed::new({
        let source = source.clone();
        move || vec![source.get(); 4]
    });

    assert_eq!(derived.version(), 0);
    assert_eq!(derived.with_untracked(|v| v.iter().sum::<i32>()), 12);
    let v1 = derived.version();
    assert!(v1 > 0);

    let runs = Rc::new(Cell::new(0));
    let sum = Rc::new(Cell::new(0));
    let _e = Effect::new({
        let derived = derived.clone();
        let runs = runs.clone();
        let sum = sum.clone();
        move || {
            sum.set(derived.with(|v| v.iter().sum()));
            runs.set(runs.get() + 1);
        }
    });

    assert_eq!(runs.get(), 1);
    assert_eq!(sum.get(), 12);

    source.set(5);
    assert_eq!(runs.get(), 2);
    assert_eq!(sum.get(), 20);
    assert!(derived.version() > v1);
}

// =========================================================================
// Rung 5: LinkedSignal
// =========================================================================

#[test]
fn linked_signal_follows_derivation_overrides_locally_and_resets_on_source_change() {
    let items = Signal::new(vec!["a", "b", "c"]);
    let selected = linked_signal({
        let items = items.clone();
        move || items.with(|list| list.first().copied())
    });

    assert_eq!(selected.get(), Some("a"));
    assert!(!selected.is_overridden());

    let runs = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new(None));
    let _e = Effect::new({
        let selected = selected.clone();
        let runs = runs.clone();
        let seen = seen.clone();
        move || {
            seen.set(selected.get());
            runs.set(runs.get() + 1);
        }
    });
    assert_eq!(runs.get(), 1);
    assert_eq!(seen.get(), Some("a"));

    // Local override sticks and notifies observers.
    selected.set(Some("b"));
    assert!(selected.is_overridden());
    assert_eq!(selected.get(), Some("b"));
    assert_eq!(runs.get(), 2);
    assert_eq!(seen.get(), Some("b"));

    // Upstream change whose derivation stays `Some("a")` (equality cut) MUST
    // preserve the local override.
    items.set(vec!["a", "b", "c", "d"]);
    assert!(selected.is_overridden());
    assert_eq!(selected.get(), Some("b"));
    assert_eq!(runs.get(), 2);

    // Upstream change whose derivation becomes `Some("b")` (matches override):
    // override clears, and output equality cut avoids redundant effect runs.
    items.set(vec!["b", "c"]);
    assert!(!selected.is_overridden());
    assert_eq!(selected.get(), Some("b"));
    assert_eq!(runs.get(), 2);

    // Upstream change whose derivation becomes `Some("x")` resets and notifies.
    selected.set(Some("c"));
    assert_eq!(runs.get(), 3);
    items.set(vec!["x", "y"]);
    assert!(!selected.is_overridden());
    assert_eq!(selected.get(), Some("x"));
    assert_eq!(runs.get(), 4);
    assert_eq!(seen.get(), Some("x"));

    // Explicit `reset()` returns to the derived value.
    selected.set(Some("y"));
    assert_eq!(selected.get(), Some("y"));
    selected.reset();
    assert!(!selected.is_overridden());
    assert_eq!(selected.get(), Some("x"));
}

#[test]
fn linked_signal_set_before_first_get_works() {
    let base = Signal::new(10_i32);
    let linked = linked_signal({
        let base = base.clone();
        move || base.get() * 2
    });

    // Write before any read.
    linked.set(99);
    assert!(linked.is_overridden());
    assert_eq!(linked.get(), 99);

    // Changing `base` resets the override.
    base.set(20);
    assert!(!linked.is_overridden());
    assert_eq!(linked.get(), 40);
}

#[test]
fn linked_signal_from_source_preserves_valid_selection_and_falls_back_when_removed() {
    let items = Signal::new(vec!["alpha", "beta", "gamma"]);
    let selected = LinkedSignal::from_source(
        {
            let items = items.clone();
            move || items.get()
        },
        |list, prev: Option<&Option<&'static str>>| {
            if let Some(Some(prev_item)) = prev
                && list.contains(prev_item)
            {
                return Some(*prev_item);
            }
            list.first().copied()
        },
    );

    let runs = Rc::new(Cell::new(0));
    let _e = Effect::new({
        let selected = selected.clone();
        let runs = runs.clone();
        move || {
            let _ = selected.get();
            runs.set(runs.get() + 1);
        }
    });

    assert_eq!(selected.get(), Some("alpha"));
    assert_eq!(runs.get(), 1);

    // User selects "beta".
    selected.set(Some("beta"));
    assert_eq!(selected.get(), Some("beta"));
    assert_eq!(runs.get(), 2);

    // List refreshes, still containing "beta" — previous selection is preserved
    // and downstream effects do not needlessly re-run.
    items.set(vec!["delta", "beta", "epsilon"]);
    assert_eq!(selected.get(), Some("beta"));
    assert!(!selected.is_overridden());
    assert_eq!(runs.get(), 2);

    // List refreshes without "beta" — falls back to the new first item.
    items.set(vec!["delta", "epsilon"]);
    assert_eq!(selected.get(), Some("delta"));
    assert_eq!(runs.get(), 3);
}

// =========================================================================
// Rung 2: Ownership scopes + on_cleanup
// =========================================================================

#[test]
fn child_effects_inside_parent_effect_auto_dispose_on_rerun_and_drop() {
    let outer_sig = Signal::new(1_i32);
    let inner_sig = Signal::new(10_i32);
    let inner_runs = Rc::new(Cell::new(0));
    let cleanups = Rc::new(RefCell::new(Vec::new()));

    let parent = Effect::new({
        let outer_sig = outer_sig.clone();
        let inner_sig = inner_sig.clone();
        let inner_runs = inner_runs.clone();
        let cleanups = cleanups.clone();
        move || {
            let epoch = outer_sig.get();
            // Intentionally drop the returned `Effect` handle: the parent
            // owner must keep it alive until the parent re-runs or drops.
            let _ = Effect::new({
                let inner_sig = inner_sig.clone();
                let inner_runs = inner_runs.clone();
                let cleanups = cleanups.clone();
                move || {
                    let _ = inner_sig.get();
                    inner_runs.set(inner_runs.get() + 1);
                    on_cleanup({
                        let cleanups = cleanups.clone();
                        move || cleanups.borrow_mut().push(format!("inner-{epoch}"))
                    });
                }
            });
            on_cleanup({
                let cleanups = cleanups.clone();
                move || cleanups.borrow_mut().push(format!("outer-{epoch}"))
            });
        }
    });

    assert_eq!(inner_runs.get(), 1);
    assert_eq!(inner_sig.observer_count(), 1);

    // Inner effect is alive and responds to `inner_sig`.
    inner_sig.set(11);
    assert_eq!(inner_runs.get(), 2);
    assert_eq!(*cleanups.borrow(), vec!["inner-1"]);

    // Parent re-runs: old inner effect is disposed FIRST, then old outer
    // cleanup runs, then a single new inner effect is created.
    outer_sig.set(2);
    assert_eq!(inner_runs.get(), 3);
    assert_eq!(inner_sig.observer_count(), 1); // No leak!
    assert_eq!(*cleanups.borrow(), vec!["inner-1", "inner-1", "outer-1"]);

    // Updating inner_sig only fires the new (gen=2) inner effect once.
    inner_sig.set(12);
    assert_eq!(inner_runs.get(), 4);

    // Dropping parent disposes child depth-first, then parent cleanup.
    drop(parent);
    assert_eq!(inner_sig.observer_count(), 0);
    assert_eq!(outer_sig.observer_count(), 0);
    assert_eq!(
        *cleanups.borrow(),
        vec![
            "inner-1", "inner-1", "outer-1", "inner-2", "inner-2", "outer-2"
        ]
    );

    // Further signal writes do nothing and never panic.
    inner_sig.set(13);
    assert_eq!(inner_runs.get(), 4);
}

#[test]
fn cleanup_runs_depth_first_and_in_reverse_registration_order() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let ((), root) = create_root({
        let log = log.clone();
        move || {
            on_cleanup({
                let log = log.clone();
                move || log.borrow_mut().push("root-1")
            });
            on_cleanup({
                let log = log.clone();
                move || log.borrow_mut().push("root-2")
            });
            let _ = Effect::new({
                let log = log.clone();
                move || {
                    on_cleanup({
                        let log = log.clone();
                        move || log.borrow_mut().push("child-1")
                    });
                    on_cleanup({
                        let log = log.clone();
                        move || log.borrow_mut().push("child-2")
                    });
                    let _ = Effect::new({
                        let log = log.clone();
                        move || {
                            on_cleanup({
                                let log = log.clone();
                                move || log.borrow_mut().push("grandchild-1")
                            });
                        }
                    });
                }
            });
        }
    });

    assert!(log.borrow().is_empty());
    root.dispose();
    assert_eq!(
        *log.borrow(),
        vec!["grandchild-1", "child-2", "child-1", "root-2", "root-1"]
    );
}

#[test]
fn create_root_detaches_from_enclosing_owner_and_signals_stay_valid_after_dispose() {
    let trigger = Signal::new(0_i32);
    let detached_sig = Signal::new(100_i32);
    let detached_runs = Rc::new(Cell::new(0));
    let saved_root: Rc<RefCell<Option<Owner>>> = Rc::new(RefCell::new(None));

    let parent = Effect::new({
        let trigger = trigger.clone();
        let detached_sig = detached_sig.clone();
        let detached_runs = detached_runs.clone();
        let saved_root = saved_root.clone();
        move || {
            let v = trigger.get();
            if v == 0 {
                let ((), root) = create_root({
                    let detached_sig = detached_sig.clone();
                    let detached_runs = detached_runs.clone();
                    move || {
                        let _ = Effect::new(move || {
                            let _ = detached_sig.get();
                            detached_runs.set(detached_runs.get() + 1);
                        });
                    }
                });
                *saved_root.borrow_mut() = Some(root);
            }
        }
    });

    assert_eq!(detached_runs.get(), 1);

    // Re-running and dropping parent does NOT dispose the detached root.
    trigger.set(1);
    drop(parent);
    detached_sig.set(101);
    assert_eq!(detached_runs.get(), 2);

    // Disposing the detached root stops its effect, while `detached_sig`
    // remains completely usable (Rc-owned, never stale).
    saved_root.borrow_mut().take();
    detached_sig.set(102);
    assert_eq!(detached_runs.get(), 2);
    assert_eq!(detached_sig.get(), 102);
}

#[test]
fn early_effect_dispose_and_computed_cleanup_work() {
    let sig = Signal::new(1_i32);
    let runs = Rc::new(Cell::new(0));
    let cleaned = Rc::new(Cell::new(0));

    let (eff, root) = create_root({
        let sig = sig.clone();
        let runs = runs.clone();
        let cleaned = cleaned.clone();
        move || {
            Effect::new(move || {
                let _ = sig.get();
                runs.set(runs.get() + 1);
                on_cleanup({
                    let cleaned = cleaned.clone();
                    move || cleaned.set(cleaned.get() + 1)
                });
            })
        }
    });

    assert_eq!(runs.get(), 1);
    eff.dispose();
    assert!(eff.is_disposed());
    assert_eq!(cleaned.get(), 1);

    sig.set(2);
    assert_eq!(runs.get(), 1);
    // Disposing root afterward is an idempotent no-op for the already-disposed effect.
    root.dispose();
    assert_eq!(cleaned.get(), 1);

    // Computed runs `on_cleanup` before recomputing and on drop.
    let comp_cleanups = Rc::new(Cell::new(0));
    {
        let comp = Computed::new({
            let sig = sig.clone();
            let comp_cleanups = comp_cleanups.clone();
            move || {
                let v = sig.get();
                on_cleanup({
                    let comp_cleanups = comp_cleanups.clone();
                    move || comp_cleanups.set(comp_cleanups.get() + 1)
                });
                v * 2
            }
        });
        assert_eq!(comp.get(), 4);
        assert_eq!(comp_cleanups.get(), 0);
        sig.set(3);
        assert_eq!(comp.get(), 6);
        assert_eq!(comp_cleanups.get(), 1);
    }
    assert_eq!(comp_cleanups.get(), 2);
}

#[test]
fn cleanup_writing_signal_does_not_requeue_running_effect_or_panic() {
    let a = Signal::new(1_i32);
    let b = Signal::new(0_i32);
    let runs = Rc::new(Cell::new(0));

    let _e = Effect::new({
        let a = a.clone();
        let b = b.clone();
        let runs = runs.clone();
        move || {
            let v = a.get();
            runs.set(runs.get() + 1);
            on_cleanup({
                let b = b.clone();
                move || {
                    // Reading and writing signals inside cleanup must be untracked
                    // and safe against borrow conflicts.
                    let cur = b.get();
                    b.set(cur + v);
                }
            });
        }
    });

    assert_eq!(runs.get(), 1);
    a.set(5);
    assert_eq!(runs.get(), 2);
    assert_eq!(b.get(), 1);

    // Changing `b` must NOT trigger `_e` because `b.get()` ran inside cleanup (untracked).
    b.set(99);
    assert_eq!(runs.get(), 2);
}

// =========================================================================
// Rung 3: Store<T> + #[derive(Store)]
// =========================================================================

#[cfg(feature = "macros")]
#[test]
fn store_derive_per_field_and_vec_granularity() {
    #[derive(crate::Store, Clone, PartialEq, Debug)]
    #[store(crate = crate)]
    struct Todo {
        done: bool,
        title: String,
    }

    #[derive(crate::Store, Clone, PartialEq, Debug)]
    #[store(crate = crate)]
    struct AppState {
        filter: String,
        todos: Vec<Todo>,
        selected: Option<Todo>,
        #[store(skip)]
        _internal_tag: u32,
    }

    let state = Store::new(AppState {
        filter: "all".into(),
        todos: vec![
            Todo {
                done: false,
                title: "first".into(),
            },
            Todo {
                done: false,
                title: "second".into(),
            },
            Todo {
                done: true,
                title: "third".into(),
            },
        ],
        selected: None,
        _internal_tag: 7,
    });

    let filter_runs = Rc::new(Cell::new(0));
    let len_runs = Rc::new(Cell::new(0));
    let row0_done_runs = Rc::new(Cell::new(0));
    let row1_done_runs = Rc::new(Cell::new(0));
    let row1_title_runs = Rc::new(Cell::new(0));
    let row2_done_runs = Rc::new(Cell::new(0));
    let selected_title_runs = Rc::new(Cell::new(0));

    let _e_filter = Effect::new({
        let state = state.clone();
        let filter_runs = filter_runs.clone();
        move || {
            state.filter().with(|_| ());
            filter_runs.set(filter_runs.get() + 1);
        }
    });
    let _e_len = Effect::new({
        let state = state.clone();
        let len_runs = len_runs.clone();
        move || {
            let _ = state.todos().len();
            len_runs.set(len_runs.get() + 1);
        }
    });
    let _e_row0 = Effect::new({
        let state = state.clone();
        let row0_done_runs = row0_done_runs.clone();
        move || {
            let _ = state.todos().at(0).done().get();
            row0_done_runs.set(row0_done_runs.get() + 1);
        }
    });
    let _e_row1_done = Effect::new({
        let state = state.clone();
        let row1_done_runs = row1_done_runs.clone();
        move || {
            let _ = state.todos().at(1).done().get();
            row1_done_runs.set(row1_done_runs.get() + 1);
        }
    });
    let _e_row1_title = Effect::new({
        let state = state.clone();
        let row1_title_runs = row1_title_runs.clone();
        move || {
            let _ = state.todos().at(1).title().with(|s| s.len());
            row1_title_runs.set(row1_title_runs.get() + 1);
        }
    });
    let _e_row2 = Effect::new({
        let state = state.clone();
        let row2_done_runs = row2_done_runs.clone();
        move || {
            let _ = state.todos().at(2).done().get();
            row2_done_runs.set(row2_done_runs.get() + 1);
        }
    });
    let _e_selected = Effect::new({
        let state = state.clone();
        let selected_title_runs = selected_title_runs.clone();
        move || {
            let _ = state.selected().as_some().title().get();
            selected_title_runs.set(selected_title_runs.get() + 1);
        }
    });

    // Toggle row 1 `done` -> ONLY row1_done wakes!
    assert!(state.todos().at(1).done().set(true));
    assert_eq!(row1_done_runs.get(), 2);
    assert_eq!(row1_title_runs.get(), 1);
    assert_eq!(row0_done_runs.get(), 1);
    assert_eq!(row2_done_runs.get(), 1);
    assert_eq!(len_runs.get(), 1);
    assert_eq!(filter_runs.get(), 1);
    assert_eq!(selected_title_runs.get(), 1);

    // Setting same value again is a no-op.
    assert!(!state.todos().at(1).done().set(true));
    assert_eq!(row1_done_runs.get(), 2);

    // Pushing a new row wakes ONLY `len`, not existing rows 0..3 or `filter`.
    state.todos().push(Todo {
        done: false,
        title: "fourth".into(),
    });
    assert_eq!(len_runs.get(), 2);
    assert_eq!(row0_done_runs.get(), 1);
    assert_eq!(row1_done_runs.get(), 2);
    assert_eq!(row2_done_runs.get(), 1);
    assert_eq!(filter_runs.get(), 1);

    // Removing row 1 wakes `len` and rows >= 1, leaving row 0 untouched.
    let removed = state.todos().remove(1);
    assert_eq!(removed.map(|t| t.title), Some("second".into()));
    assert_eq!(len_runs.get(), 3);
    assert_eq!(row0_done_runs.get(), 1);
    assert_eq!(row1_done_runs.get(), 3);
    assert_eq!(row2_done_runs.get(), 2);

    // Out-of-bounds lens reads/writes never panic.
    let oob = state.todos().at(99).done();
    assert_eq!(oob.get(), None);
    assert!(!oob.set(true));
    assert_eq!(state.todos().remove(99), None);

    // Option<Todo> lens wakes when populated and when edited inside `Some`.
    state.selected().set(Some(Todo {
        done: false,
        title: "picked".into(),
    }));
    assert_eq!(selected_title_runs.get(), 2);
    assert_eq!(
        state.selected().as_some().title().get(),
        Some("picked".into())
    );
    assert!(state.selected().as_some().title().mutate(|s| {
        s.push('!');
        true
    }));
    assert_eq!(selected_title_runs.get(), 3);
    assert_eq!(
        state.selected().as_some().title().get(),
        Some("picked!".into())
    );
}

#[cfg(feature = "macros")]
#[test]
fn store_participates_in_glitch_free_diamonds_and_batching() {
    #[derive(crate::Store, Clone, PartialEq)]
    #[store(crate = crate)]
    struct Boxed<T: Clone + PartialEq> {
        a: T,
        b: T,
    }

    let store = Store::new(Boxed {
        a: 1_i32,
        b: 10_i32,
    });
    let sum = Computed::new({
        let store = store.clone();
        move || store.a().get() + store.b().get()
    });

    let runs = Rc::new(Cell::new(0));
    let seen = Rc::new(Cell::new((0, 0)));
    let _e = Effect::new({
        let store = store.clone();
        let sum = sum.clone();
        let runs = runs.clone();
        let seen = seen.clone();
        move || {
            seen.set((store.a().get(), sum.get()));
            runs.set(runs.get() + 1);
        }
    });

    assert_eq!(runs.get(), 1);
    assert_eq!(seen.get(), (1, 11));

    // Single write with diamond (effect reads both `store.a()` and `sum`).
    store.a().set(5);
    assert_eq!(runs.get(), 2);
    assert_eq!(seen.get(), (5, 15));

    // Batched writes across multiple fields coalesce into one effect run.
    batch(|| {
        store.a().set(20);
        store.b().set(30);
    });
    assert_eq!(runs.get(), 3);
    assert_eq!(seen.get(), (20, 50));
}

// =========================================================================
// Rung 4: Async Resource<T, E>
// =========================================================================

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn resource_lifecycle_reloading_out_of_order_cancellation_and_owner_disposal() {
    // Deterministic manual spawner: stores spawned futures so the test can
    // resolve them in any order (including reverse order for stale checks).
    struct SpawnerGuard;
    impl Drop for SpawnerGuard {
        fn drop(&mut self) {
            set_task_spawner(None);
            drain_async_tasks();
        }
    }

    let pending: Rc<RefCell<Vec<BoxFuture>>> = Rc::new(RefCell::new(Vec::new()));
    set_task_spawner(Some(Rc::new({
        let pending = Rc::clone(&pending);
        move |fut| pending.borrow_mut().push(fut)
    })));
    let _guard = SpawnerGuard;

    let query = Signal::new("alpha".to_string());
    let res: Resource<String, String> = Resource::new(
        {
            let query = query.clone();
            move || query.get()
        },
        |q| async move {
            if q == "boom" {
                Err("network error".to_string())
            } else {
                Ok(format!("result:{q}"))
            }
        },
    );

    // Initial state is Loading with one spawned future queued.
    assert_eq!(res.state(), ResourceState::Loading);
    assert!(res.is_loading());
    assert_eq!(res.value(), None);
    assert_eq!(pending.borrow().len(), 1);

    // Complete initial fetch.
    let f1 = pending.borrow_mut().remove(0);
    pollster::block_on(f1);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(res.state(), ResourceState::Ready("result:alpha".into()));
    assert!(!res.is_loading());
    assert_eq!(res.value(), Some("result:alpha".into()));

    // Change source twice before either completes:
    // - State immediately transitions Ready -> Reloading(prev) (no blank flash!)
    // - Resolve the NEWER fetch first, then the STALE fetch — stale MUST be discarded.
    query.set("beta".into());
    assert_eq!(res.state(), ResourceState::Reloading("result:alpha".into()));
    assert!(res.is_loading());
    assert_eq!(res.value(), Some("result:alpha".into()));

    query.set("gamma".into());
    assert_eq!(pending.borrow().len(), 2);
    let stale_beta = pending.borrow_mut().remove(0);
    let fresh_gamma = pending.borrow_mut().remove(0);

    // Resolve fresh first.
    pollster::block_on(fresh_gamma);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(res.state(), ResourceState::Ready("result:gamma".into()));

    // Resolve stale afterward — must NOT overwrite "result:gamma".
    pollster::block_on(stale_beta);
    let _ = drain_async_tasks();
    assert_eq!(res.state(), ResourceState::Ready("result:gamma".into()));

    // Error state + manual refetch recovery.
    query.set("boom".into());
    let f_err = pending.borrow_mut().remove(0);
    pollster::block_on(f_err);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(res.state(), ResourceState::Error("network error".into()));
    assert_eq!(res.error(), Some("network error".into()));
    assert_eq!(res.value(), None);

    // Refetch re-runs with current source.
    res.refetch();
    assert_eq!(res.state(), ResourceState::Loading);
    assert_eq!(pending.borrow().len(), 1);
    drop(pending.borrow_mut().remove(0));

    // Owner disposal cancels in-flight fetch cleanly.
    let src2 = Signal::new(1_i32);
    let (owned_res, root) = create_root({
        let src2 = src2.clone();
        move || {
            Resource::new(
                move || src2.get(),
                |n| async move { Ok::<i32, String>(n * 10) },
            )
        }
    });
    assert_eq!(pending.borrow().len(), 1);
    let in_flight = pending.borrow_mut().remove(0);

    // Dispose owner BEFORE future resolves.
    root.dispose();
    assert!(owned_res.is_disposed());
    pollster::block_on(in_flight);
    let _ = drain_async_tasks();
    // Stale completion discarded; state stays Loading and reading never panics.
    assert_eq!(owned_res.state(), ResourceState::Loading);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn resource_default_background_thread_spawner_and_waker_deliver_result() {
    use std::sync::{Arc, Condvar, Mutex};

    struct WakerGuard;
    impl Drop for WakerGuard {
        fn drop(&mut self) {
            set_task_waker(None);
            drain_async_tasks();
        }
    }

    let woken = Arc::new((Mutex::new(false), Condvar::new()));
    set_task_waker(Some(Arc::new({
        let woken = Arc::clone(&woken);
        move || {
            let (lock, cv) = &*woken;
            if let Ok(mut done) = lock.lock() {
                *done = true;
                cv.notify_all();
            }
        }
    })));
    let _guard = WakerGuard;

    let input = Signal::new(21_i32);
    let res: Resource<i32, String> =
        Resource::new(move || input.get(), |n| async move { Ok(n * 2) });

    // Wait for background thread to fire the waker.
    let (lock, cv) = &*woken;
    let guard = lock.lock().unwrap();
    let _ = cv
        .wait_timeout_while(guard, std::time::Duration::from_secs(5), |done| !*done)
        .unwrap();

    assert!(drain_async_tasks() >= 1);
    assert_eq!(res.state(), ResourceState::Ready(42));
}

// =========================================================================
// Hardening: Edge cases, unwind recovery, leak pruning, and composition seams
// =========================================================================

#[cfg(feature = "macros")]
#[test]
fn store_swap_remove_pop_clear_deep_nesting_and_trigger_pruning() {
    #[derive(crate::Store, Clone, PartialEq, Debug)]
    #[store(crate = crate)]
    struct Leaf {
        val: i32,
    }

    #[derive(crate::Store, Clone, PartialEq, Debug)]
    #[store(crate = crate)]
    struct Middle {
        leaf: Leaf,
        tags: Vec<String>,
    }

    #[derive(crate::Store, Clone, PartialEq, Debug)]
    #[store(crate = crate)]
    struct Root {
        nested: Middle,
        rows: Vec<Leaf>,
    }

    let store = Store::new(Root {
        nested: Middle {
            leaf: Leaf { val: 1 },
            tags: vec!["a".into()],
        },
        rows: vec![
            Leaf { val: 10 },
            Leaf { val: 20 },
            Leaf { val: 30 },
            Leaf { val: 40 },
        ],
    });

    // 3-level deep nested field lens.
    let deep_runs = Rc::new(Cell::new(0));
    let _e_deep = Effect::new({
        let store = store.clone();
        let deep_runs = deep_runs.clone();
        move || {
            let _ = store.nested().leaf().val().get();
            deep_runs.set(deep_runs.get() + 1);
        }
    });
    assert_eq!(deep_runs.get(), 1);
    store.nested().leaf().val().set(2);
    assert_eq!(deep_runs.get(), 2);

    // Whole-store replacement notifies deep nested observers.
    store.set(Root {
        nested: Middle {
            leaf: Leaf { val: 99 },
            tags: vec!["x".into()],
        },
        rows: vec![
            Leaf { val: 10 },
            Leaf { val: 20 },
            Leaf { val: 30 },
            Leaf { val: 40 },
        ],
    });
    assert_eq!(deep_runs.get(), 3);
    assert_eq!(store.nested().leaf().val().get_untracked(), 99);

    // `swap_remove(0)` wakes len, row 0, and last row (3) ONLY — rows 1 and 2 stay asleep!
    let r0 = Rc::new(Cell::new(0));
    let r1 = Rc::new(Cell::new(0));
    let r2 = Rc::new(Cell::new(0));
    let r3 = Rc::new(Cell::new(0));
    let rlen = Rc::new(Cell::new(0));
    let e0 = Effect::new({
        let store = store.clone();
        let r0 = r0.clone();
        move || {
            let _ = store.rows().at(0).val().get();
            r0.set(r0.get() + 1);
        }
    });
    let e1 = Effect::new({
        let store = store.clone();
        let r1 = r1.clone();
        move || {
            let _ = store.rows().at(1).val().get();
            r1.set(r1.get() + 1);
        }
    });
    let e2 = Effect::new({
        let store = store.clone();
        let r2 = r2.clone();
        move || {
            let _ = store.rows().at(2).val().get();
            r2.set(r2.get() + 1);
        }
    });
    let e3 = Effect::new({
        let store = store.clone();
        let r3 = r3.clone();
        move || {
            let _ = store.rows().at(3).val().get();
            r3.set(r3.get() + 1);
        }
    });
    let elen = Effect::new({
        let store = store.clone();
        let rlen = rlen.clone();
        move || {
            let _ = store.rows().len();
            rlen.set(rlen.get() + 1);
        }
    });

    assert_eq!(store.rows().swap_remove(0), Some(Leaf { val: 10 }));
    assert_eq!(r0.get(), 2);
    assert_eq!(r1.get(), 1); // Untouched!
    assert_eq!(r2.get(), 1); // Untouched!
    assert_eq!(r3.get(), 2); // Was last index!
    assert_eq!(rlen.get(), 2);

    // `pop()` wakes len and the popped slot (2), leaving rows 0 and 1 asleep.
    assert_eq!(store.rows().pop(), Some(Leaf { val: 30 }));
    assert_eq!(r0.get(), 2);
    assert_eq!(r1.get(), 1);
    assert_eq!(r2.get(), 2);
    assert_eq!(rlen.get(), 3);

    // `clear()` empties and notifies remaining live row observers + len.
    store.rows().clear();
    assert!(store.rows().is_empty());
    assert_eq!(r0.get(), 3);
    assert_eq!(r1.get(), 2);
    assert_eq!(rlen.get(), 4);

    // Trigger-registry leak test: drop all row effects + churn 200 ephemeral
    // effects, then trigger a write and verify dead paths are pruned to 0.
    drop((_e_deep, e0, e1, e2, e3, elen));
    for i in 0..200 {
        let e = Effect::new({
            let store = store.clone();
            move || {
                let _ = store.rows().at(i).val().get();
            }
        });
        drop(e);
    }
    store.nested().leaf().val().set(100);
    assert_eq!(store.trigger_counts(), (0, 0));
}

#[cfg(feature = "macros")]
#[test]
fn store_reentrant_effect_writing_sibling_field_settles_without_borrow_conflict() {
    #[derive(crate::Store, Clone, PartialEq)]
    #[store(crate = crate)]
    struct Pair {
        a: i32,
        b: i32,
    }

    let store = Store::new(Pair { a: 1, b: 0 });
    let observed_b = Rc::new(Cell::new(0));

    let _sync_b = Effect::new({
        let store = store.clone();
        move || {
            let a = store.a().get();
            store.b().set(a * 10);
        }
    });
    let _watch_b = Effect::new({
        let store = store.clone();
        let observed_b = observed_b.clone();
        move || {
            observed_b.set(store.b().get());
        }
    });

    assert_eq!(observed_b.get(), 10);
    store.a().set(7);
    assert_eq!(observed_b.get(), 70);
}

#[test]
fn caught_panic_inside_effect_or_computed_does_not_wedge_node_in_computing() {
    let should_panic = Signal::new(false);
    let value = Signal::new(1_i32);

    // Computed panic recovery (simulates error_boundary catch_unwind).
    let derived = Computed::new({
        let should_panic = should_panic.clone();
        let value = value.clone();
        move || {
            if should_panic.get() {
                panic!("simulated computed panic");
            }
            value.get() * 2
        }
    });
    assert_eq!(derived.get(), 2);

    should_panic.set(true);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| derived.get()));
    assert!(res.is_err());

    // Clear panic flag: Computed MUST recover cleanly, not stay wedged or stale.
    should_panic.set(false);
    value.set(5);
    assert_eq!(derived.get(), 10);

    // Effect panic recovery.
    let eff_panic = Signal::new(false);
    let eff_val = Signal::new(1_i32);
    let eff_seen = Rc::new(Cell::new(0));
    let _e = Effect::new({
        let eff_panic = eff_panic.clone();
        let eff_val = eff_val.clone();
        let eff_seen = eff_seen.clone();
        move || {
            let p = eff_panic.get();
            let v = eff_val.get();
            if p {
                panic!("simulated effect panic");
            }
            eff_seen.set(v);
        }
    });
    assert_eq!(eff_seen.get(), 1);

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eff_panic.set(true);
    }));
    assert!(res.is_err());

    // Recover: clearing flag and updating `eff_val` must run the effect again.
    eff_panic.set(false);
    eff_val.set(42);
    assert_eq!(eff_seen.get(), 42);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn resource_superseded_and_abandoned_futures_do_not_leak_appliers() {
    struct SpawnerGuard;
    impl Drop for SpawnerGuard {
        fn drop(&mut self) {
            set_task_spawner(None);
            drain_async_tasks();
        }
    }

    // Spawner that intentionally drops/abandons every future without running it.
    set_task_spawner(Some(Rc::new(|_abandoned_fut| {})));
    let _guard = SpawnerGuard;

    let src = Signal::new(0_i32);
    let (res, root) = create_root({
        let src = src.clone();
        move || Resource::new(move || src.get(), |n| async move { Ok::<i32, String>(n) })
    });

    // Trigger 100 rapid updates; each superseded task's applier must be evicted
    // immediately by `on_cleanup` so at most 1 applier is ever live.
    for i in 1..=100 {
        src.set(i);
        assert_eq!(super::resource::pending_applier_count(), 1);
    }

    // Disposing the owner evicts the final pending applier as well.
    root.dispose();
    assert!(res.is_disposed());
    assert_eq!(super::resource::pending_applier_count(), 0);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn resource_created_inside_parent_effect_cancels_when_parent_reruns() {
    struct SpawnerGuard;
    impl Drop for SpawnerGuard {
        fn drop(&mut self) {
            set_task_spawner(None);
            drain_async_tasks();
        }
    }

    let pending: Rc<RefCell<Vec<BoxFuture>>> = Rc::new(RefCell::new(Vec::new()));
    set_task_spawner(Some(Rc::new({
        let pending = Rc::clone(&pending);
        move |fut| pending.borrow_mut().push(fut)
    })));
    let _guard = SpawnerGuard;

    let screen = Signal::new(1_i32);
    let captured: Rc<RefCell<Vec<Resource<i32, String>>>> = Rc::new(RefCell::new(Vec::new()));
    let _parent = Effect::new({
        let screen = screen.clone();
        let captured = Rc::clone(&captured);
        move || {
            let s = screen.get();
            let res = Resource::new(move || s, |n| async move { Ok::<i32, String>(n * 100) });
            captured.borrow_mut().push(res);
        }
    });

    assert_eq!(pending.borrow().len(), 1);
    let f1 = pending.borrow_mut().remove(0);

    // Parent re-runs: old Resource's inner effect is disposed and its future invalidated.
    screen.set(2);
    assert!(captured.borrow()[0].is_disposed());
    assert!(!captured.borrow()[1].is_disposed());

    // Resolving the old screen's future does nothing.
    pollster::block_on(f1);
    assert_eq!(drain_async_tasks(), 0);
    assert_eq!(captured.borrow()[0].state(), ResourceState::Loading);

    // Resolving the new screen's future populates it cleanly.
    let f2 = pending.borrow_mut().remove(0);
    pollster::block_on(f2);
    assert_eq!(drain_async_tasks(), 1);
    assert_eq!(captured.borrow()[1].state(), ResourceState::Ready(200));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reactive_handles_in_thread_local_drop_cleanly_at_thread_exit() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct HeldHandles {
        _owner: Owner,
        _effect: Effect,
        _computed: Computed<i32>,
        _resource: Resource<i32, String>,
    }

    // Because `HOLDER` is touched *before* any reactive primitive on the spawned
    // thread, Rust registers its TLS destructor first and runs it *last* (LIFO)
    // — after `CURRENT_OWNER`, `ACTIVE_SOURCES`, `FLUSH_QUEUE`, `TASK_QUEUE`,
    // and `SIGNALS_DIRTY` have already been destroyed. Dropping live handles
    // with `on_cleanup` callbacks that write signals must not panic with TLS
    // `AccessError` (which would abort the process).
    thread_local! {
        static HOLDER: RefCell<Option<HeldHandles>> = const { RefCell::new(None) };
    }

    let cleanup_runs = Arc::new(AtomicUsize::new(0));
    let cleanup_runs_thread = Arc::clone(&cleanup_runs);

    let handle = std::thread::spawn(move || {
        // Touch `HOLDER` first so its TLS destructor runs after reactive TLS keys.
        HOLDER.with(|slot| {
            assert!(slot.borrow().is_none());
        });

        set_task_spawner(Some(Rc::new(|_abandoned| {})));
        let sig = Signal::new(1_i32);

        let computed = Computed::new({
            let sig = sig.clone();
            let runs = Arc::clone(&cleanup_runs_thread);
            move || {
                let s = sig.clone();
                let r = Arc::clone(&runs);
                on_cleanup(move || {
                    r.fetch_add(1, Ordering::SeqCst);
                    s.set(99);
                });
                sig.get() * 2
            }
        });
        assert_eq!(computed.get(), 2);

        let ((), owner) = create_root({
            let sig = sig.clone();
            let runs = Arc::clone(&cleanup_runs_thread);
            move || {
                let s = sig.clone();
                let r = Arc::clone(&runs);
                on_cleanup(move || {
                    r.fetch_add(1, Ordering::SeqCst);
                    s.set(100);
                });
            }
        });

        let effect = Effect::new({
            let sig = sig.clone();
            let runs = Arc::clone(&cleanup_runs_thread);
            move || {
                let _ = sig.get();
                let r = Arc::clone(&runs);
                on_cleanup(move || {
                    r.fetch_add(1, Ordering::SeqCst);
                });
            }
        });

        let resource = Resource::new(
            {
                let sig = sig.clone();
                move || sig.get()
            },
            |n| async move { Ok::<i32, String>(n) },
        );

        HOLDER.with(|slot| {
            *slot.borrow_mut() = Some(HeldHandles {
                _owner: owner,
                _effect: effect,
                _computed: computed,
                _resource: resource,
            });
        });
    });

    handle
        .join()
        .expect("thread holding reactive handles in TLS must exit cleanly");
    assert_eq!(
        cleanup_runs.load(Ordering::SeqCst),
        3,
        "all registered on_cleanup callbacks must still execute during TLS drop"
    );
}
