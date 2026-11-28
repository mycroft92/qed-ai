//! Bounded exploration: the engine for an under-approximating domain.
//!
//! `docs/HEAP.md` §4 and §8 step 2. A sibling of [`fixpoint`](crate::fixpoint),
//! not an extension of it, because the two answer different questions.
//!
//! | | `fixpoint` | `explore` |
//! |---|---|---|
//! | iteration | weak topological order, widening at component heads | bounded unrolling, no widening |
//! | at the bound | **join** the excess | **drop** the excess |
//! | terminates because | widening on a finite-height lattice | both budgets are finite |
//! | yields | invariant map, `NodeId → (pre, post)` | the states that reached an exit |
//! | soundness | over-approximate | under-approximate |
//!
//! # Why dropping is not a bug
//!
//! [`Disjuncts`](crate::Disjuncts) joins the excess, which keeps the lattice
//! laws and the soundness argument the fixpoint engine rests on. A joined heap
//! state is also exactly where "every state here is reachable" stops being
//! true, and that is the guarantee an incorrectness-style checker sells. So
//! this engine never joins: every state it holds is the result of one real
//! path, and a finding on it is real. What it gives up is the converse. **Not
//! finding something proves nothing**, which is why every budget that is hit is
//! recorded in [`Exploration::truncations`] and not silently absorbed.
//!
//! # What it does
//!
//! Breadth-first from the entry, one state per path. Branches fork by sending
//! the state to every successor and letting the `prune` at the top of each
//! refute the ones that cannot be taken, so two arms of an `if` stay apart all
//! the way to the exit. Nothing is merged at a join.
//!
//! A state is dropped, and the drop recorded, when:
//!
//! - **unroll** — it would visit one node more than [`Budgets::unroll`] times
//!   along its own path. This is what bounds loops;
//! - **paths** — [`Budgets::paths`] states have already been admitted at that
//!   node.
//!
//! A state is dropped *without* being a truncation when an already-explored
//! state at the same node covers it ([`HeapState::leq`]). That adds nothing a
//! finding could report, so it costs no budget and loses nothing. `leq` is
//! incomplete (it answers "not ⊑" for some states that are), which costs
//! exploration and never correctness.
//!
//! Every budget is in deterministic units (rule 4). The order is fixed: nodes
//! in successor order, states first-in first-out, so the same input gives the
//! same findings on any machine.
//!
//! # What it does not do
//!
//! No summaries, no calls (the domain treats one as unmodelled until step 3),
//! no exception edges (wave 4; see `bug_summaries/002`). A `throw` ends the path
//! and is reported as an exit of that kind.

use crate::combinators::Effort;
use crate::domains::heap::{AbsVal, Callees, Crossing, Fault, HeapAnalysis, HeapState, Portable};
use crate::domains::scalar::{Place, ScalarValue};
use crate::loops::{self, LoopShapes};
use crate::wto::Wto;
use imbl::HashMap as PersistentMap;
use qed_ir::{Instr, JumpTarget, NodeId, Procdesc, Terminator};
use std::collections::{BTreeMap, VecDeque};

/// How many times one path may visit a node before it is cut off.
///
/// Three separates "never", "once" and "again", which is what the first
/// loop-carried defects need. It is a constant here rather than a flag for the
/// reason `Effort` is a preset: nobody should have to tune it.
pub const DEFAULT_UNROLL: u32 = 3;

/// The two limits on the search, both counting and neither timing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Budgets {
    /// States admitted at any one node, over the whole exploration.
    pub paths: usize,
    /// Visits to any one node along any one path.
    pub unroll: u32,
}

impl Budgets {
    pub fn new(effort: Effort) -> Budgets {
        Budgets {
            paths: effort.bound(),
            unroll: DEFAULT_UNROLL,
        }
    }
}

impl Default for Budgets {
    fn default() -> Budgets {
        Budgets::new(Effort::default())
    }
}

/// Which limit cut a state off.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Budget {
    Paths,
    Unroll,
}

impl Budget {
    /// The name a finding carries (`Approximation::SearchTruncated`).
    pub fn name(self) -> &'static str {
        match self {
            Budget::Paths => "paths",
            Budget::Unroll => "unroll",
        }
    }
}

/// States dropped at one node because a budget ran out.
///
/// Findings past this point are still real; the *absence* of findings no
/// longer means anything.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Truncation {
    pub budget: Budget,
    pub node: NodeId,
    pub dropped: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitKind {
    Return,
    Throw,
}

/// A path that reached the end of the procedure.
#[derive(Clone, Debug)]
pub struct Exit<V: ScalarValue> {
    pub node: NodeId,
    pub kind: ExitKind,
    /// What the `ret` expression denoted in `state`, for a value-returning
    /// return. Step 4's summary reads this.
    pub returned: Option<AbsVal>,
    pub state: HeapState<V>,
}

/// What a search found.
#[derive(Clone, Debug)]
pub struct Exploration<V: ScalarValue> {
    pub exits: Vec<Exit<V>>,
    /// Every budget that was hit, ordered by budget and node. Empty means the
    /// search was exhaustive within the unrolling the budgets allow.
    pub truncations: Vec<Truncation>,
    /// Every bug found, with where. The same bug on many paths appears once per
    /// path; a checker that reports one finding per site deduplicates.
    pub faults: Vec<Located>,
    /// Every counted loop a path left by summary instead of by running it, in
    /// node order. A finding on a path that did so rests on that loop having
    /// been abstracted, and a checker says so ([`Summarized`]).
    pub summarized: Vec<Summarized>,
    /// Paths ended by a `prune` that cannot hold.
    pub refuted: u32,
    /// States skipped because one already explored covers them.
    pub subsumed: u32,
}

impl<V: ScalarValue> Exploration<V> {
    /// Whether no budget was hit. Not a claim that every path was found: loops
    /// are unrolled, not exhausted, and a path can still be cut by `unroll`
    /// only if it shows up here.
    pub fn complete(&self) -> bool {
        self.truncations.is_empty()
    }
}

/// A counted loop that paths left by summary.
///
/// The counter was set to its exit value and the places the body writes were
/// forgotten ([`HeapAnalysis::leave_loop`]). That is an over-approximation of
/// the loop, so a path through it is no longer one real execution, and the
/// engine's "every state is a real path" claim holds only for paths that never
/// appear here. Recorded the way [`Truncation`] is, for the same reason: the
/// only evidence is the record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Summarized {
    /// The loop head.
    pub node: NodeId,
    /// How many paths left this loop that way.
    pub count: u32,
}

/// A fault and the instruction it was found at.
#[derive(Clone, Debug)]
pub struct Located {
    pub node: NodeId,
    pub index: usize,
    pub fault: Fault,
    /// What the path to this fault passed through. Empty means the witness is
    /// one real execution.
    pub crossed: Vec<Crossing>,
}

/// An instruction about to execute, and the state it executes in.
pub struct Step<'a, V: ScalarValue> {
    pub node: NodeId,
    pub index: usize,
    pub pre: &'a HeapState<V>,
    pub instr: &'a Instr,
}

struct Work<V: ScalarValue> {
    node: NodeId,
    state: HeapState<V>,
    visits: PersistentMap<NodeId, u32>,
}

/// Explore `proc` from `initial`, calling `observe` before every instruction
/// of every path.
///
/// `observe` is how a checker looks at the states: a rule that needs the state
/// before an instruction gets exactly that. Faults need no observer; they come
/// back in [`Exploration::faults`].
pub fn explore_observed<V: Portable, C: Callees>(
    proc: &Procdesc,
    analysis: &HeapAnalysis<V, C>,
    initial: HeapState<V>,
    budgets: Budgets,
    mut observe: impl FnMut(&Step<'_, V>),
) -> Exploration<V> {
    let mut search = Search {
        budgets,
        admitted: vec![0; proc.nodes().len()],
        explored: vec![Vec::new(); proc.nodes().len()],
        dropped: BTreeMap::new(),
        queue: VecDeque::new(),
        subsumed: 0,
        loops: loops::analyze(proc, &Wto::build(&[proc.start()], |n| proc.node(n).succs())),
        summarized: BTreeMap::new(),
    };
    let mut exits = Vec::new();
    let mut faults = Vec::new();
    let mut refuted = 0;

    search.arrive(analysis, proc.start(), initial, &PersistentMap::new());

    while let Some(work) = search.queue.pop_front() {
        let node = proc.node(work.node);
        // An instruction can fork the path, so a node is walked with every
        // state it has split into so far, each with the value the procedure
        // will return from it once that is known.
        //
        // The return expression is evaluated *before* the node's trailing scope
        // metadata runs. `return &x;` is lowered as `exit_scope &x; ret &x`, and
        // evaluating `&x` after the scope ended would name a fresh cell, not the
        // one just invalidated — so the dangling address would be invisible, and
        // it is the whole of what `stack-address-escape` looks for.
        let ret_at = match &node.terminator {
            Terminator::Ret(Some(_)) => Some(trailing_scope_start(&node.instrs)),
            _ => None,
        };
        let mut states: Vec<(HeapState<V>, Option<AbsVal>)> = vec![(work.state, None)];
        for (index, instr) in node.instrs.iter().enumerate() {
            if ret_at == Some(index) {
                states = evaluate_return(analysis, &node.terminator, states);
            }
            let mut next_states = Vec::new();
            for (state, returned) in states {
                observe(&Step {
                    node: work.node,
                    index,
                    pre: &state,
                    instr,
                });
                let state_crossed = state.crossed();
                let outcome = analysis.step(state, instr);
                let has_fault = !outcome.faults.is_empty();
                for fault in outcome.faults {
                    let mut crossed = state_crossed.clone();
                    if fault.via_abstracted && let Some(callee) = fault.via {
                        crossed.push(Crossing::Callee(callee));
                    }
                    faults.push(Located {
                        node: work.node,
                        index,
                        fault,
                        crossed,
                    });
                }
                if outcome.next.is_empty() && !has_fault {
                    refuted += 1;
                }
                next_states.extend(outcome.next.into_iter().map(|next| (next, returned)));
            }
            if next_states.len() > budgets.paths {
                let cut = next_states.len() - budgets.paths;
                next_states.truncate(budgets.paths);
                *search
                    .dropped
                    .entry((Budget::Paths, work.node))
                    .or_insert(0) += cut as u32;
            }
            states = next_states;
            if states.is_empty() {
                break;
            }
        }
        if ret_at == Some(node.instrs.len()) {
            states = evaluate_return(analysis, &node.terminator, states);
        }

        for (state, returned) in states {
            match &node.terminator {
                Terminator::Jump(targets) => {
                    for target in targets {
                        let arrived = bind_params(analysis, proc, &state, target);
                        search.arrive(analysis, target.node, arrived, &work.visits);
                    }
                }
                Terminator::Ret(_) => exits.push(Exit {
                    node: work.node,
                    kind: ExitKind::Return,
                    returned,
                    state,
                }),
                Terminator::Throw(exp) => {
                    let (state, thrown) = analysis.eval(state, exp);
                    exits.push(Exit {
                        node: work.node,
                        kind: ExitKind::Throw,
                        returned: Some(thrown),
                        state,
                    });
                }
                Terminator::Unreachable => {}
            }
        }
    }

    Exploration {
        exits,
        truncations: search
            .dropped
            .into_iter()
            .map(|((budget, node), dropped)| Truncation {
                budget,
                node,
                dropped,
            })
            .collect(),
        faults,
        summarized: search
            .summarized
            .into_iter()
            .map(|(node, count)| Summarized { node, count })
            .collect(),
        refuted,
        subsumed: search.subsumed,
    }
}

/// [`explore_observed`] without an observer, from the empty state.
pub fn explore<V: Portable, C: Callees>(
    proc: &Procdesc,
    analysis: &HeapAnalysis<V, C>,
    budgets: Budgets,
) -> Exploration<V> {
    explore_observed(proc, analysis, HeapState::new(), budgets, |_| {})
}

/// Where the scope-ending metadata at the end of a node begins.
///
/// `exit_scope`, `var_end` and `nullify` after the last real instruction are the
/// frontend's account of locals dying as the procedure leaves; the returned
/// value was computed before any of them.
fn trailing_scope_start(instrs: &[Instr]) -> usize {
    use qed_ir::Metadata;
    instrs
        .iter()
        .rposition(|instr| {
            !matches!(
                instr,
                Instr::Metadata {
                    md: Metadata::ExitScope { .. }
                        | Metadata::VariableLifetimeEnds { .. }
                        | Metadata::Nullify { .. },
                    ..
                }
            )
        })
        .map_or(0, |last| last + 1)
}

/// Evaluate the `ret` expression in each state, recording the value.
fn evaluate_return<V: Portable, C: Callees>(
    analysis: &HeapAnalysis<V, C>,
    terminator: &Terminator,
    states: Vec<(HeapState<V>, Option<AbsVal>)>,
) -> Vec<(HeapState<V>, Option<AbsVal>)> {
    let Terminator::Ret(Some(exp)) = terminator else {
        return states;
    };
    states
        .into_iter()
        .map(|(state, _)| {
            let (state, value) = analysis.eval(state, exp);
            (state, Some(value))
        })
        .collect()
}

/// Evaluate a jump's arguments and bind them to the target's parameters.
fn bind_params<V: Portable, C: Callees>(
    analysis: &HeapAnalysis<V, C>,
    proc: &Procdesc,
    state: &HeapState<V>,
    target: &JumpTarget,
) -> HeapState<V> {
    let params = &proc.node(target.node).params;
    let mut state = state.clone();
    if params.is_empty() {
        return state;
    }
    let mut values = Vec::with_capacity(target.args.len());
    for arg in &target.args {
        let (next, value) = analysis.eval(state, arg);
        state = next;
        values.push(value);
    }
    // Bind after every argument is evaluated, so one parameter's new value is
    // never read by another argument of the same jump.
    for ((param, _ty), value) in params.iter().zip(values) {
        state = state.bind(Place::Temp(*param), value);
    }
    state
}

struct Search<V: ScalarValue> {
    budgets: Budgets,
    admitted: Vec<usize>,
    explored: Vec<Vec<HeapState<V>>>,
    dropped: BTreeMap<(Budget, NodeId), u32>,
    queue: VecDeque<Work<V>>,
    subsumed: u32,
    loops: LoopShapes,
    summarized: BTreeMap<NodeId, u32>,
}

impl<V: ScalarValue> Search<V> {
    /// A state reaches `node`: admit it, or record why not.
    ///
    /// A state past the unroll bound at the head of a counted loop is not
    /// dropped when the loop can be left by summary: it continues from the
    /// head with the counter at its exit value, where the guard fails and the
    /// code after the loop is reached. Otherwise it is dropped, as before.
    fn arrive<C: Callees>(
        &mut self,
        analysis: &HeapAnalysis<V, C>,
        node: NodeId,
        state: HeapState<V>,
        visits: &PersistentMap<NodeId, u32>,
    ) where
        V: Portable,
    {
        let mut seen = visits.get(&node).copied().unwrap_or(0) + 1;
        let mut state = state;
        let mut visits = visits.clone();
        if seen > self.budgets.unroll {
            let left = self
                .loops
                .at(node)
                .and_then(|counted| Some((counted, analysis.leave_loop(&state, counted)?)));
            let Some((counted, (left, summarized))) = left else {
                *self.dropped.entry((Budget::Unroll, node)).or_insert(0) += 1;
                return;
            };
            if summarized {
                *self.summarized.entry(node).or_insert(0) += 1;
            }
            state = if summarized {
                left.cross(Crossing::Loop(node))
            } else {
                left
            };
            // The loop is over on this path, run or summarized: the guard
            // fails at the head, the body's prune refutes, the exit's holds.
            // Counts left over from the iterations would cut the body before
            // its prune could refute it, and report a truncation for a path
            // that was never going to run.
            for inner in &counted.nodes {
                visits = visits.without(inner);
            }
            seen = 1;
        }

        let slot = node.0 as usize;
        let canonical = state.canonical();
        if self.explored[slot]
            .iter()
            // A state is covered only by one that is no *less* abstracted: a
            // clean path must not be dropped because a path through a loop
            // summary reached the same shape first, or its findings would be
            // reported as resting on an abstraction they never used.
            .any(|prior| canonical.leq_canonical(prior) && canonical.crossed_covers(prior))
        {
            self.subsumed += 1;
            return;
        }
        if self.admitted[slot] >= self.budgets.paths {
            *self.dropped.entry((Budget::Paths, node)).or_insert(0) += 1;
            return;
        }

        self.admitted[slot] += 1;
        self.explored[slot].push(canonical);
        self.queue.push_back(Work {
            node,
            state,
            visits: visits.update(node, seen),
        });
    }
}
