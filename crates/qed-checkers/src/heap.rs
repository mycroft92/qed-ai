//! Memory errors, found by exploring the heap.
//!
//! `docs/HEAP.md` and roadmap wave 1. One checker with several issue types,
//! because they are one analysis read several ways: a bounded, under-
//! approximating symbolic execution over an abstract heap (see
//! [`qed_absint::explore`]), whose every finding is a path that really exists
//! in the model of the program.
//!
//! | Issue type | The state of the heap that is the bug |
//! |---|---|
//! | `use-after-free` | an address released by `free`/`close` is dereferenced or released again |
//! | `use-after-scope` | an address whose variable has left scope is dereferenced |
//! | `null-dereference` | a value that is exactly zero is dereferenced — including an unchecked allocation on the path where it failed |
//! | `memory-leak` | an allocation is released nowhere and unreachable at return |
//! | `resource-leak` | the same, for a handle: a `FILE *`, a descriptor |
//! | `stack-address-escape` | the address of a local is reachable from the return value, a global, or the caller's memory |
//! | `uninitialized-memory-read` | a field or heap cell nothing has written is read |
//! | `constant-address-dereference` | a constant, non-zero address is dereferenced (**off by default**) |
//!
//! # What "found" means here
//!
//! The previous generation of checkers over-approximated: silence meant the
//! property held, and findings were possibly spurious. This one inverts it. A
//! finding is a real path, and **silence proves nothing**: the search is
//! bounded, and a budget that is hit is recorded on every finding from the
//! procedure as [`Approximation::SearchTruncated`]. That is why the declared
//! soundness is [`Soundness::BoundedComplete`] — complete within the budget,
//! silent beyond it — and not `Sound`.
//!
//! # Latent and manifest
//!
//! Dereferencing something the caller supplied is not a finding, it is a demand
//! on the caller, recorded in the procedure's summary. When a caller applies
//! that summary and cannot meet the demand — it passes a freed pointer, or null
//! — the bug becomes manifest *at that call*, and the finding says which callee
//! dereferenced and where. This is how `maybe-divide-by-zero`-shaped noise
//! becomes findings worth reading, and why the checker leaves a summary behind.
//!
//! # What owns what
//!
//! A plain local read before its first write is `uninitialized`'s: it keeps the
//! maybe/definite split this domain does not make. This checker reports the
//! rest — fields, and memory that came from an allocation.

use qed_absint::domains::heap::{
    AllocKind, AttrKey, Callees, Crossing, Fault, FaultKind, HeapAnalysis, HeapState, HeapSummary,
    InvalidReason,
};
use qed_absint::domains::interval_set::Intervals;
use qed_absint::combinators::Effort;
use qed_absint::explore::{Budgets, DEFAULT_UNROLL, Exploration, Located, explore};
use qed_ir::{Const, Exp, Instr, Loc, NodeId, Procdesc, Procname};
use qed_report::{Approximation, Issue, IssueLog, IssueType, Severity, Soundness, TraceStep};
use qed_summaries::{ProcId, SummaryKind, SummaryStore};
use std::collections::HashSet;
use std::sync::Arc;
use tracing::{debug, debug_span};

use crate::Checker;

pub const USE_AFTER_FREE: IssueType = IssueType {
    id: "use-after-free",
    severity: Severity::P1,
    category: "memory",
    summary: "memory is used or released after it was already released",
    default_on: true,
};

pub const USE_AFTER_SCOPE: IssueType = IssueType {
    id: "use-after-scope",
    severity: Severity::P1,
    category: "memory",
    summary: "a pointer to a variable is used after the variable left scope",
    default_on: true,
};

pub const NULL_DEREF: IssueType = IssueType {
    id: "null-dereference",
    severity: Severity::P1,
    category: "correctness",
    summary: "a pointer that is null is dereferenced",
    default_on: true,
};

pub const UNCHECKED_ALLOCATION: IssueType = IssueType {
    id: "unchecked-allocation",
    severity: Severity::P2,
    category: "correctness",
    summary: "the result of an allocation that can fail is dereferenced without a check",
    // On by default, and the first thing a codebase with an aborting allocator
    // turns off. It is a different issue type from `null-dereference` for that
    // reason: "`malloc` can return null" is true everywhere and only matters
    // where allocation failure is survivable, and a user must be able to say so
    // without silencing a pointer that is null for a reason that is theirs.
    default_on: true,
};

pub const MEMORY_LEAK: IssueType = IssueType {
    id: "memory-leak",
    severity: Severity::P2,
    category: "memory",
    summary: "allocated memory is never released",
    default_on: true,
};

pub const RESOURCE_LEAK: IssueType = IssueType {
    id: "resource-leak",
    severity: Severity::P2,
    category: "memory",
    summary: "an opened handle is never closed",
    default_on: true,
};

pub const STACK_ADDRESS_ESCAPE: IssueType = IssueType {
    id: "stack-address-escape",
    severity: Severity::P1,
    category: "memory",
    summary: "the address of a local variable outlives it",
    default_on: true,
};

pub const UNINITIALIZED_MEMORY_READ: IssueType = IssueType {
    id: "uninitialized-memory-read",
    severity: Severity::P1,
    category: "correctness",
    summary: "a field or allocated cell is read before anything wrote it",
    default_on: true,
};

pub const CONSTANT_ADDRESS: IssueType = IssueType {
    id: "constant-address-dereference",
    severity: Severity::P3,
    category: "correctness",
    summary: "a constant, non-zero address is dereferenced",
    // Off by default, and the reason is a class of customer rather than a class
    // of bug: memory-mapped I/O is written exactly this way, deliberately, and
    // an embedded codebase would drown in findings that are the whole point of
    // the code. Anyone who wants it asks for it.
    default_on: false,
};

/// How hard to look.
///
/// `High` rather than the default `Low`: every allocation forks the path (it
/// succeeds or does not) and so does every branch, and ten alternatives at a
/// join is exhausted by an ordinary function with four allocations in it. The
/// bound is in deterministic units (rule 4), so raising it changes the answer
/// the same way everywhere; what it costs is time, and the benchmark corpora
/// are the place to read that cost.
const BUDGETS: Budgets = Budgets {
    paths: Effort::HIGH,
    unroll: DEFAULT_UNROLL,
};

/// What the heap checker leaves behind for its callers.
#[derive(Default)]
pub struct Heap;

impl SummaryKind for Heap {
    const NAME: &'static str = "heap";
    type Summary = HeapSummary;
}

/// The summaries callees left in the store, as the domain wants them.
struct FromStore<'a>(&'a SummaryStore);

impl Callees for FromStore<'_> {
    fn summary(&self, callee: &Procname) -> Option<Arc<HeapSummary>> {
        self.0.get::<Heap>(&ProcId::of(*callee))
    }
}

impl Checker for Heap {
    const NAME: &'static str = "heap";
    const SOUNDNESS: Soundness = Soundness::BoundedComplete;
    const SUMMARY: &'static str =
        "finds use-after-free, null dereference, leaks, and dangling stack addresses \
         by exploring an abstract heap";
    const ISSUE_TYPES: &'static [IssueType] = &[
        USE_AFTER_FREE,
        USE_AFTER_SCOPE,
        NULL_DEREF,
        UNCHECKED_ALLOCATION,
        MEMORY_LEAK,
        RESOURCE_LEAK,
        STACK_ADDRESS_ESCAPE,
        UNINITIALIZED_MEMORY_READ,
        CONSTANT_ADDRESS,
    ];

    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("heap", procedure = %proc.name());
        let _entered = span.enter();

        let started = std::time::Instant::now();
        let analysis = HeapAnalysis::<Intervals, _>::with_callees(FromStore(summaries))
            .with_constants(summaries.global_constants().as_ref().clone());
        let exploration = explore(proc, &analysis, BUDGETS);
        debug!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            exits = exploration.exits.len(),
            faults = exploration.faults.len(),
            truncations = exploration.truncations.len(),
            subsumed = exploration.subsumed,
            "explored"
        );

        // Always leave a summary, even for a procedure that produced findings:
        // what it does to memory is what its callers need, whether or not it
        // also has a bug.
        let summary = HeapSummary::from_exploration(proc, &exploration);
        // Only when it changed. The driver decides a recursive component has
        // stabilized by whether anything was *written* in a round, so a checker
        // that rewrites an identical summary every time keeps `parse_value`,
        // `parse_object` and `parse_array` iterating to the round cap — which
        // on cJSON was forty-odd re-analyses of a procedure that takes a
        // second each.
        let id = ProcId::of(proc.name());
        if summaries.get::<Heap>(&id).as_deref() != Some(&summary) {
            summaries.put::<Heap>(id, summary);
        }

        let approximations = approximations_of(proc, &exploration, summaries);
        report_faults(proc, &exploration, &approximations, log);
        report_exits(proc, &exploration, &approximations, log);
    }
}

// ------------------------------------------------------------------- faults

fn report_faults(
    proc: &Procdesc,
    exploration: &Exploration<Intervals>,
    approximations: &[Approximation],
    log: &mut IssueLog,
) {
    // The same bug on a hundred paths is one finding. Which path is not
    // interesting; the site is. Where a site is reached both with and without an
    // allocation having failed, the report is the one that does not need the
    // failure: it is the stronger claim, and it would be lost if the weaker
    // path happened to be found first.
    //
    // Likewise a path that crossed no abstraction beats one that did: the same
    // site reached by a real execution and by one through a loop summary is
    // reported as the real one, and keeps the stronger claim.
    let mut best: std::collections::BTreeMap<(usize, usize, String), (&Fault, &[Crossing])> =
        std::collections::BTreeMap::new();
    for Located {
        node,
        index,
        fault,
        crossed,
    } in &exploration.faults
    {
        let instr = &proc.node(*node).instrs[*index];
        if !wanted(fault, instr) {
            continue;
        }
        let key = (node.0 as usize, *index, format!("{:?}", fault.kind));
        let needs_failure = |f: &Fault| f.reason == Some(InvalidReason::AllocationFailed);
        let rank = |f: &Fault, c: &[Crossing]| (needs_failure(f), !c.is_empty());
        match best.get(&key) {
            Some((existing, existing_crossed))
                if rank(existing, existing_crossed) <= rank(fault, crossed) => {}
            _ => {
                best.insert(key, (fault, crossed.as_slice()));
            }
        }
    }
    for (fault, crossed) in best.values() {
        log.report(issue_for(proc, fault, crossed, approximations));
    }
}

/// Whether this checker, rather than another, owns the finding.
fn wanted(fault: &Fault, instr: &Instr) -> bool {
    match fault.kind {
        // A plain local read before any write belongs to `uninitialized`, which
        // splits the definite case from the maybe one. Reading `x` directly is
        // `load &x`; everything else — a field, a heap cell — is ours.
        FaultKind::UninitializedRead => !matches!(
            instr,
            Instr::Load {
                exp: Exp::Lvar(_),
                ..
            }
        ),
        _ => true,
    }
}

fn issue_for(
    proc: &Procdesc,
    fault: &Fault,
    crossed: &[Crossing],
    approximations: &[Approximation],
) -> Issue {
    let (issue_type, message) = describe(fault);
    Issue::new(
        <Heap as Checker>::NAME,
        issue_type,
        proc.name(),
        fault.at,
        message,
        soundness_of(crossed),
    )
    .with_trace(trace_of(proc, fault))
    .with_approximations(with_crossings(proc, approximations, crossed))
}

/// What a finding rests on. The checker is `BoundedComplete`: every finding is
/// a path that exists. A witness that crossed an abstraction is a path in an
/// over-approximation instead, and the claim is withdrawn for it.
fn soundness_of(crossed: &[Crossing]) -> Soundness {
    if crossed.is_empty() {
        <Heap as Checker>::SOUNDNESS
    } else {
        Soundness::Heuristic
    }
}

/// The procedure-wide approximations, plus the ones *this* witness crossed.
fn with_crossings(
    proc: &Procdesc,
    approximations: &[Approximation],
    crossed: &[Crossing],
) -> Vec<Approximation> {
    let mut out = approximations.to_vec();
    for crossing in crossed {
        let approximation = match crossing {
            Crossing::Loop(node) => Approximation::WidenedLoop {
                at: first_loc(proc, *node),
            },
            Crossing::Callee(callee) => Approximation::AbstractedCallee {
                callee: callee.name.as_str().to_string(),
            },
        };
        if !out.contains(&approximation) {
            out.push(approximation);
        }
    }
    out
}

/// The first position a node has: its own, or its first instruction's.
fn first_loc(proc: &Procdesc, node: NodeId) -> Loc {
    let node = proc.node(node);
    std::iter::once(node.loc)
        .chain(node.instrs.iter().map(|instr| instr.loc()))
        .find(|loc| loc.line != 0)
        .unwrap_or(node.loc)
}

fn describe(fault: &Fault) -> (IssueType, String) {
    let through = fault.via.map(|callee| callee.name.as_str().to_string());
    match fault.kind {
        FaultKind::UseAfterFree => {
            let what = match fault.reason {
                Some(InvalidReason::Closed) => "closed",
                _ => "freed",
            };
            let message = match through {
                Some(callee) => format!(
                    "this call passes a pointer that was {what} to `{callee}`, which uses it"
                ),
                None => format!("this pointer was {what} and is used here"),
            };
            (USE_AFTER_FREE, message)
        }
        FaultKind::DoubleFree => {
            let message = match through {
                Some(callee) => {
                    format!("this call passes a pointer that was already released to `{callee}`, which releases it again")
                }
                None => "this pointer was already released and is released again here".to_string(),
            };
            (USE_AFTER_FREE, message)
        }
        FaultKind::UseAfterScope => {
            let message = match through {
                Some(callee) => format!(
                    "this call passes a pointer to a variable that has left scope to `{callee}`, which uses it"
                ),
                None => "this pointer refers to a variable that has left scope and is used here"
                    .to_string(),
            };
            (USE_AFTER_SCOPE, message)
        }
        FaultKind::NullDereference => {
            let failed = fault.reason == Some(InvalidReason::AllocationFailed);
            let message = match (through, failed) {
                (Some(callee), true) => format!(
                    "this call passes a result that can be null to `{callee}`, which dereferences it"
                ),
                (Some(callee), false) => {
                    format!("this call passes null to `{callee}`, which dereferences it")
                }
                (None, true) => {
                    "the result of this call can be null, and is dereferenced here without a check"
                        .to_string()
                }
                (None, false) => "this pointer is null here and is dereferenced".to_string(),
            };
            (if failed { UNCHECKED_ALLOCATION } else { NULL_DEREF }, message)
        }
        FaultKind::ConstantAddress => (
            CONSTANT_ADDRESS,
            match fault.constant {
                Some(address) => format!("this dereferences the constant address {address:#x}"),
                None => "this dereferences a constant address".to_string(),
            },
        ),
        FaultKind::UninitializedRead => (
            UNINITIALIZED_MEMORY_READ,
            "this reads memory that nothing has written".to_string(),
        ),
    }
}

/// The history of the bad state, then the bad access.
fn trace_of(proc: &Procdesc, fault: &Fault) -> Vec<TraceStep> {
    let name = proc.name();
    let mut steps: Vec<TraceStep> = fault
        .events
        .iter()
        .map(|event| TraceStep::new(event.loc, name, &*event.message))
        .collect();
    match fault.via {
        Some(callee) => {
            steps.push(TraceStep::new(
                fault.at,
                name,
                format!("passed to `{}` here", callee.name.as_str()),
            ));
            steps.extend(fault.via_events.iter().map(|event| {
                TraceStep::new(event.loc, name, format!("in `{}`: {}", callee.name.as_str(), event.message))
            }));
        }
        None => steps.push(TraceStep::new(
            fault.at,
            name,
            match fault.kind {
                FaultKind::DoubleFree => "released again here",
                FaultKind::UninitializedRead => "read here",
                _ => "used here",
            },
        )),
    }
    steps
}

// -------------------------------------------------------------------- exits

/// What is wrong with memory when the procedure returns: leaks, and addresses
/// of locals that outlive their variables.
fn report_exits(
    proc: &Procdesc,
    exploration: &Exploration<Intervals>,
    approximations: &[Approximation],
    log: &mut IssueLog,
) {
    let mut leaked: HashSet<Loc> = HashSet::new();
    let mut escaped: HashSet<NodeId> = HashSet::new();

    // Exits that crossed nothing first, so where one site is reached both by a
    // real execution and through an abstraction, the report is the real one.
    let mut exits: Vec<&qed_absint::explore::Exit<Intervals>> = exploration.exits.iter().collect();
    exits.sort_by_key(|exit| !exit.state.crossed().is_empty());
    for exit in exits {
        if exit.kind != qed_absint::explore::ExitKind::Return {
            continue; // an exception edge's state is wrong until wave 4
        }
        let state: &HeapState<Intervals> = &exit.state;
        let crossed = state.crossed();
        let reachable = state.escapes(exit.returned);
        // Deterministic order, so the finding set does not depend on a hash
        // map's iteration order.
        let mut cells: Vec<_> = state.attr_map().iter().collect();
        cells.sort_by_key(|(value, _)| value.index());

        for (value, attrs) in cells {
            let invalid = attrs.get(AttrKey::Invalid);

            if let Some(allocated) = attrs.get(AttrKey::Allocated)
                && invalid.is_none()
                && !reachable.contains(value)
                && let Some(kind) = allocated.alloc_kind()
            {
                let events = allocated.events();
                // The newest event is where *this* procedure got the storage:
                // the allocation itself, or the call that handed it back. A leak
                // is reported there, not inside a callee the reader is not
                // looking at.
                let Some(origin) = events.last().map(|event| event.loc) else {
                    continue;
                };
                if !leaked.insert(origin) {
                    continue;
                }
                let (issue_type, noun, verb) = match kind {
                    AllocKind::Memory => (MEMORY_LEAK, "memory", "allocated"),
                    AllocKind::Resource => (RESOURCE_LEAK, "a handle", "opened"),
                };
                let mut trace: Vec<TraceStep> = events
                    .iter()
                    .map(|event| TraceStep::new(event.loc, proc.name(), &*event.message))
                    .collect();
                trace.push(TraceStep::new(
                    exit_loc(proc, exit.node),
                    proc.name(),
                    "it is neither released nor reachable from here on",
                ));
                // A leak that needs some allocation to have failed is a leak on
                // an error path, which is real and which a reader weighs
                // differently from one on the way to a normal return.
                let on_failure = state.attr_map().values().any(|attrs| {
                    attrs
                        .get(AttrKey::Invalid)
                        .is_some_and(|attr| attr.invalid_reason() == Some(InvalidReason::AllocationFailed))
                });
                let qualifier = if on_failure {
                    ", on a path where an allocation failed"
                } else {
                    ""
                };
                log.report(
                    Issue::new(
                        <Heap as Checker>::NAME,
                        issue_type,
                        proc.name(),
                        origin,
                        format!("{noun} {verb} here is never released{qualifier}"),
                        soundness_of(&crossed),
                    )
                    .with_trace(trace)
                    .with_approximations(with_crossings(proc, approximations, &crossed)),
                );
            }

            if let Some(attr) = invalid
                && attr.invalid_reason() == Some(InvalidReason::GoneOutOfScope)
                && reachable.contains(value)
                && escaped.insert(exit.node)
            {
                let mut trace: Vec<TraceStep> = attr
                    .events()
                    .iter()
                    .map(|event| TraceStep::new(event.loc, proc.name(), &*event.message))
                    .collect();
                let at = exit_loc(proc, exit.node);
                trace.push(TraceStep::new(
                    at,
                    proc.name(),
                    "and its address is still reachable when the procedure returns",
                ));
                log.report(
                    Issue::new(
                        <Heap as Checker>::NAME,
                        STACK_ADDRESS_ESCAPE,
                        proc.name(),
                        at,
                        "the address of a local variable is reachable after the variable is gone",
                        soundness_of(&crossed),
                    )
                    .with_trace(trace)
                    .with_approximations(with_crossings(proc, approximations, &crossed)),
                );
            }
        }
    }
}

/// Where a procedure returns, for a trace step: the node's own position if it
/// has one, otherwise the last instruction in it that does.
fn exit_loc(proc: &Procdesc, node: NodeId) -> Loc {
    let node = proc.node(node);
    node.instrs
        .iter()
        .rev()
        .map(|instr| instr.loc())
        .chain(std::iter::once(node.loc))
        .find(|loc| loc.line != 0)
        .unwrap_or(node.loc)
}

// ----------------------------------------------------------- approximations

/// What this procedure's exploration gave up.
///
/// Attached to every finding from the procedure, because a wrong verdict is
/// always some approximation having been too coarse, and the reader should not
/// have to reconstruct which.
fn approximations_of(
    proc: &Procdesc,
    exploration: &Exploration<Intervals>,
    summaries: &SummaryStore,
) -> Vec<Approximation> {
    let mut out = Vec::new();

    for truncation in &exploration.truncations {
        let node = proc.node(truncation.node);
        // A join node has no source position of its own; the first instruction
        // that does is the nearest honest answer to "where".
        let at = std::iter::once(node.loc)
            .chain(node.instrs.iter().map(|instr| instr.loc()))
            .find(|loc| loc.line != 0)
            .unwrap_or(node.loc);
        out.push(Approximation::SearchTruncated {
            budget: truncation.budget.name().to_string(),
            at,
        });
    }

    // A loop left by summary is *not* listed here. It is a property of a path,
    // not of the procedure: a finding on a path that never entered the loop
    // does not rest on it. Each witness carries its own `Crossing`s.

    let mut missing: Vec<Procname> = Vec::new();
    for node in proc.nodes() {
        for instr in &node.instrs {
            let Instr::Call { callee, loc, .. } = instr else {
                continue;
            };
            match callee {
                Exp::Const(Const::Fun(name)) => {
                    if qed_absint::domains::heap::Intrinsic::of(callee).is_some() {
                        continue;
                    }
                    let known = summaries
                        .get::<Heap>(&ProcId::of(*name))
                        .is_some_and(|summary| !summary.specs.is_empty());
                    if !known && !missing.contains(name) {
                        missing.push(*name);
                        out.push(Approximation::MissingSummary {
                            callee: name.to_string(),
                        });
                    }
                }
                _ => out.push(Approximation::UnresolvedCall { at: *loc }),
            }
        }
    }
    out
}
