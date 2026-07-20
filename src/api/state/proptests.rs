//! Randomized-DAG property tests for the reactive core.
//!
//! Generates random signal → computed → effect graphs (random fan-in/out,
//! quantizing computeds for equality plateaus, branch computeds for dynamic
//! dependencies) and random update sequences, some batched, then checks the
//! transaction invariants against a pure model of the same graph:
//!
//! - every effect runs at most once per transaction, and exactly when a
//!   value it reads settled to something new;
//! - every value an effect reads equals the settled post-transaction value;
//! - every computed recomputes at most once per transaction, and computeds
//!   unreachable from any effect never recompute at all;
//! - dropped effects never run again;
//! - the mark phase stays O(edges) per transaction.

use proptest::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::node::take_mark_visits;
use super::{Computed, Effect, Signal, batch};

/// A reference to a node in the generated graph. Computeds may only
/// reference earlier computeds, so the graph is a DAG by construction.
#[derive(Clone, Copy, Debug, PartialEq)]
enum NodeRef {
    Sig(usize),
    Comp(usize),
}

#[derive(Clone, Debug)]
enum CompSpec {
    /// Sum of sources, integer-divided so distinct inputs collapse onto
    /// plateaus — this is what exercises equality cuts.
    Quantize { srcs: Vec<NodeRef>, div: i64 },
    /// Reads `cond` first, then only the taken branch — this is what
    /// exercises dynamic re-tracking.
    Branch {
        cond: NodeRef,
        then_: NodeRef,
        else_: NodeRef,
    },
}

/// Pure model evaluation from the model's signal values.
fn eval(node: NodeRef, sigs: &[i64], specs: &[CompSpec]) -> i64 {
    match node {
        NodeRef::Sig(i) => sigs[i],
        NodeRef::Comp(i) => match &specs[i] {
            CompSpec::Quantize { srcs, div } => {
                srcs.iter().map(|s| eval(*s, sigs, specs)).sum::<i64>() / div
            }
            CompSpec::Branch { cond, then_, else_ } => {
                if eval(*cond, sigs, specs) % 2 == 0 {
                    eval(*then_, sigs, specs)
                } else {
                    eval(*else_, sigs, specs)
                }
            }
        },
    }
}

/// Live-graph read mirroring `eval`'s structure exactly.
fn live_read(node: NodeRef, signals: &[Signal<i64>], computeds: &[Computed<i64>]) -> i64 {
    match node {
        NodeRef::Sig(i) => signals[i].get(),
        NodeRef::Comp(i) => computeds[i].get(),
    }
}

/// All computeds a node can transitively reach under *any* branch choice —
/// the static over-approximation used for the laziness assertion.
fn possible_comps(node: NodeRef, specs: &[CompSpec], out: &mut Vec<bool>) {
    if let NodeRef::Comp(i) = node {
        if out[i] {
            return;
        }
        out[i] = true;
        match &specs[i] {
            CompSpec::Quantize { srcs, .. } => {
                for s in srcs {
                    possible_comps(*s, specs, out);
                }
            }
            CompSpec::Branch { cond, then_, else_ } => {
                possible_comps(*cond, specs, out);
                possible_comps(*then_, specs, out);
                possible_comps(*else_, specs, out);
            }
        }
    }
}

/// Number of downward edges in the static over-approximated graph — the
/// upper bound for live dependency edges.
fn static_edge_count(specs: &[CompSpec], effect_reads: &[Vec<NodeRef>]) -> usize {
    let comp_edges: usize = specs
        .iter()
        .map(|s| match s {
            CompSpec::Quantize { srcs, .. } => srcs.len(),
            CompSpec::Branch { .. } => 3,
        })
        .sum();
    let effect_edges: usize = effect_reads.iter().map(Vec::len).sum();
    comp_edges + effect_edges
}

/// Raw generation shapes: indices are arbitrary and resolved modulo the
/// number of available nodes at build time, which keeps the strategies flat
/// while guaranteeing a well-formed DAG.
type RawRef = (bool, u8);

#[derive(Clone, Debug)]
enum RawSpec {
    Quantize {
        srcs: Vec<RawRef>,
        div: i64,
    },
    Branch {
        cond: RawRef,
        then_: RawRef,
        else_: RawRef,
    },
}

#[derive(Clone, Debug)]
enum RawOp {
    Set { sig: u8, value: i64 },
    BatchSet { writes: Vec<(u8, i64)> },
    DropEffect { effect: u8 },
}

fn raw_ref() -> impl Strategy<Value = RawRef> {
    (any::<bool>(), any::<u8>())
}

fn raw_spec() -> impl Strategy<Value = RawSpec> {
    prop_oneof![
        (prop::collection::vec(raw_ref(), 1..=3), 1..=3i64)
            .prop_map(|(srcs, div)| RawSpec::Quantize { srcs, div }),
        (raw_ref(), raw_ref(), raw_ref()).prop_map(|(cond, then_, else_)| RawSpec::Branch {
            cond,
            then_,
            else_
        }),
    ]
}

fn raw_op() -> impl Strategy<Value = RawOp> {
    prop_oneof![
        6 => (any::<u8>(), -20..=20i64).prop_map(|(sig, value)| RawOp::Set { sig, value }),
        3 => prop::collection::vec((any::<u8>(), -20..=20i64), 1..=3)
            .prop_map(|writes| RawOp::BatchSet { writes }),
        1 => any::<u8>().prop_map(|effect| RawOp::DropEffect { effect }),
    ]
}

fn resolve_ref(raw: RawRef, sig_count: usize, comps_before: usize) -> NodeRef {
    let (want_comp, idx) = raw;
    if want_comp && comps_before > 0 {
        NodeRef::Comp(idx as usize % comps_before)
    } else {
        NodeRef::Sig(idx as usize % sig_count)
    }
}

/// Per-effect probe: run count plus the values the last run actually read.
struct EffectProbe {
    runs: Cell<usize>,
    seen: RefCell<Vec<i64>>,
}

proptest! {
    #[test]
    fn random_dags_satisfy_transaction_invariants(
        sig_init in prop::collection::vec(-10..=10i64, 2..=4),
        raw_specs in prop::collection::vec(raw_spec(), 0..=6),
        raw_effect_reads in prop::collection::vec(
            prop::collection::vec(raw_ref(), 1..=4), 1..=3),
        raw_ops in prop::collection::vec(raw_op(), 1..=25),
    ) {
        let sig_count = sig_init.len();

        // Resolve raw indices into a well-formed DAG.
        let specs: Vec<CompSpec> = raw_specs
            .iter()
            .enumerate()
            .map(|(i, raw)| match raw {
                RawSpec::Quantize { srcs, div } => CompSpec::Quantize {
                    srcs: srcs.iter().map(|r| resolve_ref(*r, sig_count, i)).collect(),
                    div: *div,
                },
                RawSpec::Branch { cond, then_, else_ } => CompSpec::Branch {
                    cond: resolve_ref(*cond, sig_count, i),
                    then_: resolve_ref(*then_, sig_count, i),
                    else_: resolve_ref(*else_, sig_count, i),
                },
            })
            .collect();
        let effect_reads: Vec<Vec<NodeRef>> = raw_effect_reads
            .iter()
            .map(|reads| {
                reads
                    .iter()
                    .map(|r| resolve_ref(*r, sig_count, specs.len()))
                    .collect()
            })
            .collect();

        // Build the live graph.
        let signals: Vec<Signal<i64>> = sig_init.iter().copied().map(Signal::new).collect();
        let mut computeds: Vec<Computed<i64>> = Vec::new();
        let mut comp_counts: Vec<Rc<Cell<usize>>> = Vec::new();
        for spec in &specs {
            let count = Rc::new(Cell::new(0usize));
            let computed = Computed::new({
                let spec = spec.clone();
                let signals = signals.clone();
                let prior = computeds.clone();
                let count = Rc::clone(&count);
                move || {
                    count.set(count.get() + 1);
                    match &spec {
                        CompSpec::Quantize { srcs, div } => {
                            srcs.iter().map(|s| live_read(*s, &signals, &prior)).sum::<i64>()
                                / div
                        }
                        CompSpec::Branch { cond, then_, else_ } => {
                            if live_read(*cond, &signals, &prior) % 2 == 0 {
                                live_read(*then_, &signals, &prior)
                            } else {
                                live_read(*else_, &signals, &prior)
                            }
                        }
                    }
                }
            });
            computeds.push(computed);
            comp_counts.push(count);
        }

        let probes: Vec<Rc<EffectProbe>> = effect_reads
            .iter()
            .map(|_| {
                Rc::new(EffectProbe {
                    runs: Cell::new(0),
                    seen: RefCell::new(Vec::new()),
                })
            })
            .collect();
        let mut effects: Vec<Option<Effect>> = effect_reads
            .iter()
            .zip(&probes)
            .map(|(reads, probe)| {
                Some(Effect::new({
                    let reads = reads.clone();
                    let signals = signals.clone();
                    let computeds = computeds.clone();
                    let probe = Rc::clone(probe);
                    move || {
                        let values: Vec<i64> = reads
                            .iter()
                            .map(|r| live_read(*r, &signals, &computeds))
                            .collect();
                        *probe.seen.borrow_mut() = values;
                        probe.runs.set(probe.runs.get() + 1);
                    }
                }))
            })
            .collect();

        // Which computeds can any effect possibly reach? Everything outside
        // this set must never compute — laziness, statically provable.
        let mut reachable = vec![false; specs.len()];
        for reads in &effect_reads {
            for r in reads {
                possible_comps(*r, &specs, &mut reachable);
            }
        }
        for (i, count) in comp_counts.iter().enumerate() {
            if !reachable[i] {
                prop_assert_eq!(count.get(), 0, "unreachable computed {} ran eagerly", i);
            }
        }

        let static_edges = static_edge_count(&specs, &effect_reads);
        let mut model_sigs = sig_init.clone();
        let _ = take_mark_visits();

        for op in &raw_ops {
            let before_runs: Vec<usize> = probes.iter().map(|p| p.runs.get()).collect();
            let before_computes: Vec<usize> = comp_counts.iter().map(|c| c.get()).collect();
            let before_values: Vec<Vec<i64>> = effect_reads
                .iter()
                .map(|reads| reads.iter().map(|r| eval(*r, &model_sigs, &specs)).collect())
                .collect();

            // Apply the op to the live graph and to the model. A signal
            // counts as "changed" if any single write actually changed its
            // value at write time — an A→B→A batch changes it twice even
            // though the net effect is zero, and a direct observer is
            // rightly re-run for it.
            let mut sig_changed = vec![false; sig_count];
            let mut writes_in_op = 0usize;
            match op {
                RawOp::Set { sig, value } => {
                    let sig = *sig as usize % sig_count;
                    signals[sig].set(*value);
                    sig_changed[sig] = model_sigs[sig] != *value;
                    model_sigs[sig] = *value;
                    writes_in_op = 1;
                }
                RawOp::BatchSet { writes } => {
                    batch(|| {
                        for (sig, value) in writes {
                            let sig = *sig as usize % sig_count;
                            signals[sig].set(*value);
                            sig_changed[sig] |= model_sigs[sig] != *value;
                            model_sigs[sig] = *value;
                        }
                    });
                    writes_in_op = writes.len();
                }
                RawOp::DropEffect { effect } => {
                    let idx = *effect as usize % effects.len();
                    effects[idx] = None;
                }
            }

            // Mark phase stays O(edges): each live edge flips at most one
            // flag, plus one visit per direct observer per write.
            let visits = take_mark_visits();
            let node_count = specs.len() + effect_reads.len();
            prop_assert!(
                visits <= static_edges + writes_in_op * node_count,
                "mark phase visited {} edges (static edges {}, writes {})",
                visits, static_edges, writes_in_op
            );

            for (i, probe) in probes.iter().enumerate() {
                let ran = probe.runs.get() - before_runs[i];
                prop_assert!(ran <= 1, "effect {} ran {} times in one transaction", i, ran);

                if effects[i].is_none() {
                    prop_assert_eq!(ran, 0, "dropped effect {} ran", i);
                    continue;
                }

                let after: Vec<i64> = effect_reads[i]
                    .iter()
                    .map(|r| eval(*r, &model_sigs, &specs))
                    .collect();
                // An effect must run iff a directly-read signal took an
                // effective write (even value-neutral A→B→A pairs), or any
                // read value settled to something new. Computeds are immune
                // to A→B→A: they recompute once, against final values, so
                // only their settled value matters.
                let should_run = after != before_values[i]
                    || effect_reads[i].iter().any(|r| match r {
                        NodeRef::Sig(s) => sig_changed[*s],
                        NodeRef::Comp(_) => false,
                    });
                prop_assert_eq!(
                    ran == 1,
                    should_run,
                    "effect {}: ran={}, expected-run={}",
                    i, ran, should_run
                );
                if should_run {
                    prop_assert_eq!(
                        &*probe.seen.borrow(),
                        &after,
                        "effect {} observed unsettled values",
                        i
                    );
                }
            }

            for (i, count) in comp_counts.iter().enumerate() {
                let computes = count.get() - before_computes[i];
                prop_assert!(
                    computes <= 1,
                    "computed {} recomputed {} times in one transaction",
                    i, computes
                );
            }
        }

        // Laziness held across every transaction: computeds unreachable
        // from any effect still have never computed.
        for (i, count) in comp_counts.iter().enumerate() {
            if !reachable[i] {
                prop_assert_eq!(count.get(), 0, "unreachable computed {} ran during ops", i);
            }
        }

        // Final settle: every computed, read directly, matches the model —
        // including ones no effect kept warm (the lazy path).
        for (i, computed) in computeds.iter().enumerate() {
            prop_assert_eq!(computed.get(), eval(NodeRef::Comp(i), &model_sigs, &specs));
        }
    }
}
