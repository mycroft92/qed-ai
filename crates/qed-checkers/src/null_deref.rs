//! Null dereference, across procedure boundaries.
//!
//! The first checker that leaves something behind for its callers, and the one
//! that makes summaries earn their keep:
//!
//! ```c
//! int *get_config(void) { return 0; }        // summary: always returns null
//! int read(void)        { int *p = get_config(); return *p; }   // <- reported
//! ```
//!
//! Neither procedure is wrong on its own. The bug exists only in the
//! composition, which is exactly the class of defect an intraprocedural
//! analyzer cannot see.
//!
//! # The summary
//!
//! [`NullReturn`] records whether a procedure returns null on **every** path.
//! A *must* reading rather than a *may* one, deliberately: a caller
//! dereferencing an always-null value is a definite bug, whereas
//! "might sometimes be null" produces the flood of speculative warnings that
//! gets a checker switched off.
//!
//! # Soundness: heuristic, and honestly so
//!
//! This tracks nullness through SSA temporaries and directly-addressed locals.
//! It does not model the heap, so a null stored into a struct field or reached
//! through a pointer is invisible to it. Missed bugs are expected; reported
//! ones should be real. When the heap domain lands (build-order step 7) this
//! checker is the natural thing to rebuild on top of it.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::{Flat, Lifted, MapDomain, Pair};
use qed_absint::domain::HasTop;
use qed_absint::domains::scalar::escaping_places;
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{Const, Exp, Ident, Instr, Loc, NodeId, Procdesc, Pvar, Terminator};
use qed_report::{Approximation, Issue, IssueLog, IssueType, Severity, Soundness, TraceStep};
use qed_summaries::{ProcId, SummaryKind, SummaryStore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::marker::PhantomData;
use tracing::{debug, debug_span, trace};

use crate::Checker;

pub const NULL_DEREF: IssueType = IssueType {
    id: "null-dereference",
    severity: Severity::Error,
    category: "correctness",
    summary: "a pointer known to be null is dereferenced",
    default_on: true,
};

/// What a procedure tells its callers about what it returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct NullReturn {
    /// True when every path out of the procedure returns null.
    pub always_null: bool,
}

#[derive(Default)]
pub struct NullDeref;

impl SummaryKind for NullDeref {
    const NAME: &'static str = "null-deref";
    type Summary = NullReturn;
}

/// Whether a value is known to be null.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NullValue {
    Null,
    NotNull,
}

/// `Bottom` unreachable, `Value(_)` known, `Top` unknown.
pub type Nullness = Flat<NullValue>;

/// SSA temporaries and locals, tracked side by side.
pub type State = Lifted<Pair<MapDomain<Ident, Nullness>, MapDomain<Pvar, Nullness>>>;

impl Checker for NullDeref {
    const NAME: &'static str = "null-deref";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "finds dereferences of pointers known to be null";
    const ISSUE_TYPES: &'static [IssueType] = &[NULL_DEREF];

    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("null-deref", procedure = %proc.name());
        let _entered = span.enter();

        let cfg = Forward::new(proc);
        let escaping = escaping_places(proc);
        let transfer: NullTransfer<Forward> = NullTransfer {
            callees: callee_returns(proc, summaries),
            escaping: all_locals(proc)
                .into_iter()
                .filter(|pvar| escaping.contains(pvar))
                .collect(),
            locals: all_locals(proc),
            marker: PhantomData,
        };
        // What this procedure's analysis had to guess at. Attached to every
        // finding it produces, because a wrong verdict is always some
        // approximation having been too coarse, and the reader should not have
        // to reconstruct which.
        let approximations = approximations_of(proc, &transfer);
        let invariants = fixpoint::analyze(&transfer, &cfg);

        if !invariants.converged() {
            debug!("did not converge; not reporting and leaving no summary");
            return;
        }

        // Report, then summarize. Both are replays of the invariant over each
        // node — the map holds one state per node, and a dereference is an
        // instruction.
        for node in cfg.nodes() {
            let Some(pre) = invariants.pre(node) else {
                continue;
            };
            report_node(proc, &cfg, node, pre, &transfer, &approximations, log);
        }

        let summary = summarize(proc, &cfg, &invariants, &transfer);
        trace!(always_null = summary.always_null, "summary");
        summaries.put::<NullDeref>(ProcId::of(proc.name()), summary);
    }
}

// ------------------------------------------------------------------ transfer

struct NullTransfer<C> {
    /// What each statically known callee returns, read from the store before
    /// the fixpoint starts so the transfer function stays pure.
    callees: HashMap<qed_ir::Procname, NullReturn>,
    /// Every local and formal, so the initial state can bind them all.
    locals: Vec<Pvar>,
    /// Of those, the ones whose address escaped. Only these can be written by
    /// a callee or through a pointer, so only these have to be forgotten.
    escaping: Vec<Pvar>,
    marker: PhantomData<fn() -> C>,
}

impl<C: ProcCfg> TransferFunctions for NullTransfer<C> {
    type Domain = State;
    type Cfg = C;

    fn initial(&self, _cfg: &Self::Cfg, _entry: NodeId) -> State {
        // Every variable is bound to top up front. `MapDomain` reads a missing
        // key as *bottom*, so an unbound variable set on one branch and not
        // the other would join to the value from the branch that set it —
        // claiming knowledge that only one path supports. Seeding the map is
        // what keeps the join honest.
        let mut vars = MapDomain::empty();
        for pvar in &self.locals {
            vars = vars.insert(*pvar, Nullness::top());
        }
        Lifted::Value(Pair::new(MapDomain::empty(), vars))
    }

    fn exec_instr(
        &self,
        pre: State,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> State {
        let Lifted::Value(state) = pre else {
            return Lifted::Bottom;
        };
        Lifted::Value(self.step(state, instr))
    }
}

type Env = Pair<MapDomain<Ident, Nullness>, MapDomain<Pvar, Nullness>>;

impl<C> NullTransfer<C> {
    fn step(&self, state: Env, instr: &Instr) -> Env {
        match instr {
            Instr::Load { id, exp, .. } => {
                let value = match exp {
                    // Reading a variable's slot: the value is whatever that
                    // slot holds.
                    Exp::Lvar(pvar) => self.of_pvar(&state, pvar),
                    // Reading *through* a temporary: a dereference. Whether it
                    // faults is `report_node`'s business; the loaded value is
                    // unknown either way.
                    _ => Nullness::top(),
                };
                Pair::new(state.first.insert(*id, value), state.second.clone())
            }
            Instr::Store { lhs, rhs, .. } => {
                let value = self.eval(&state, rhs);
                match lhs {
                    Exp::Lvar(pvar) => {
                        Pair::new(state.first.clone(), state.second.insert(*pvar, value))
                    }
                    // A store through a pointer may hit anything this analysis
                    // tracks, so everything it knows about locals is dropped.
                    // Sound, blunt, and correct until there is a heap domain.
                    _ => Pair::new(state.first.clone(), self.forget_escaping(&state.second)),
                }
            }
            Instr::Call { ret, callee, .. } => {
                let value = match callee {
                    Exp::Const(Const::Fun(name)) => match self.callees.get(name) {
                        Some(summary) if summary.always_null => Nullness::Value(NullValue::Null),
                        // Note the asymmetry: a summary saying "not always
                        // null" does not make the result *non*-null, only
                        // unknown. Claiming otherwise would suppress real bugs.
                        _ => Nullness::top(),
                    },
                    _ => Nullness::top(),
                };
                let vars = self.forget_escaping(&state.second);
                match ret {
                    Some(id) => Pair::new(state.first.insert(*id, value), vars),
                    None => Pair::new(state.first.clone(), vars),
                }
            }
            // Prunes could refine — `if (p)` proves `p` non-null on one side —
            // but that needs the frontend's comparison shape, and without it
            // the analysis is merely imprecise rather than wrong.
            Instr::Prune { .. } | Instr::Metadata { .. } => state,
        }
    }

    fn eval(&self, state: &Env, exp: &Exp) -> Nullness {
        match exp {
            Exp::Const(Const::Null) => Nullness::Value(NullValue::Null),
            // The address of a variable is never null.
            Exp::Lvar(_) => Nullness::Value(NullValue::NotNull),
            Exp::Var(id) => self.of_ident(state, id),
            Exp::Cast(_, inner) => self.eval(state, inner),
            _ => Nullness::top(),
        }
    }

    fn of_ident(&self, state: &Env, id: &Ident) -> Nullness {
        state.first.get(id).cloned().unwrap_or_else(Nullness::top)
    }

    fn of_pvar(&self, state: &Env, pvar: &Pvar) -> Nullness {
        state
            .second
            .get(pvar)
            .cloned()
            .unwrap_or_else(Nullness::top)
    }

    /// Forget what is known about the variables a callee -- or a store through
    /// a pointer -- could have written.
    ///
    /// Only the **escaping** ones. If `Lvar(p)` never appears as a value then
    /// no pointer to `p` exists, so nothing reachable from a callee can write
    /// it, and dropping its binding would discard a fact that still holds.
    /// Forgetting every local instead is sound but throws away most of the
    /// analysis: one call, and a null tracked three lines earlier is gone.
    fn forget_escaping(&self, vars: &MapDomain<Pvar, Nullness>) -> MapDomain<Pvar, Nullness> {
        let mut vars = vars.clone();
        for pvar in &self.escaping {
            vars = vars.insert(*pvar, Nullness::top());
        }
        vars
    }
}

// ------------------------------------------------------------------ reporting

fn report_node<C: ProcCfg>(
    proc: &Procdesc,
    cfg: &C,
    node: NodeId,
    pre: &State,
    transfer: &NullTransfer<C>,
    approximations: &[Approximation],
    log: &mut IssueLog,
) {
    let Lifted::Value(state) = pre else {
        return;
    };
    let mut state = state.clone();

    for instr in cfg.instrs(node) {
        // A dereference is a load or store whose address is a temporary. If
        // that temporary is known null on every path reaching here, the
        // program faults.
        let faulting = match instr {
            Instr::Load { exp: Exp::Var(id), loc, .. } => {
                Some((*id, *loc)).filter(|_| is_null(&transfer.of_ident(&state, id)))
            }
            Instr::Store { lhs: Exp::Var(id), loc, .. } => {
                Some((*id, *loc)).filter(|_| is_null(&transfer.of_ident(&state, id)))
            }
            _ => None,
        };
        if let Some((_, loc)) = faulting {
            trace!(loc = %loc, "null dereference");
            log.report(
                Issue::new(
                    <NullDeref as Checker>::NAME,
                    NULL_DEREF,
                    proc.name(),
                    loc,
                    "this pointer is null here and is dereferenced",
                    <NullDeref as Checker>::SOUNDNESS,
                )
                .with_trace(vec![TraceStep::new(
                    loc,
                    proc.name(),
                    "dereferenced here, and every path reaching it leaves the pointer null",
                )])
                .with_approximations(approximations.to_vec()),
            );
        }
        state = transfer.step(state, instr);
    }
}

/// What this procedure promises its callers.
fn summarize<C: ProcCfg>(
    proc: &Procdesc,
    cfg: &C,
    invariants: &fixpoint::InvariantMap<State>,
    transfer: &NullTransfer<C>,
) -> NullReturn {
    let mut saw_return = false;
    let mut always_null = true;

    for node in cfg.nodes() {
        let Terminator::Ret(Some(exp)) = &proc.node(node).terminator else {
            continue;
        };
        let Some(Lifted::Value(pre)) = invariants.pre(node) else {
            continue; // unreachable: contributes no return value
        };

        // Replay to the end of the node: the terminator reads the state after
        // the instructions, not before them.
        let mut state = pre.clone();
        for instr in cfg.instrs(node) {
            state = transfer.step(state, instr);
        }

        saw_return = true;
        if !is_null(&transfer.eval(&state, exp)) {
            always_null = false;
        }
    }

    NullReturn {
        // A procedure with no reachable value-returning exit promises nothing.
        always_null: saw_return && always_null,
    }
}

fn is_null(value: &Nullness) -> bool {
    matches!(value, Flat::Value(NullValue::Null))
}

// ------------------------------------------------------------------- helpers

/// Everything this procedure's analysis had to assume.
///
/// Computed once, before the fixpoint, from the same information the transfer
/// function uses — so it describes the analysis that actually ran rather than
/// a plausible reconstruction of it.
fn approximations_of<C: ProcCfg>(
    proc: &Procdesc,
    transfer: &NullTransfer<C>,
) -> Vec<Approximation> {
    let mut out = Vec::new();
    let mut seen_missing: Vec<qed_ir::Procname> = Vec::new();

    for node in proc.nodes() {
        for instr in &node.instrs {
            let Instr::Call { callee, loc, .. } = instr else {
                continue;
            };
            match callee {
                Exp::Const(Const::Fun(name)) => {
                    // Named, but nothing was left for us: not analyzed, or
                    // analyzed and silent. Either way its effects are unknown,
                    // and a null flowing out of it would be invisible.
                    if !transfer.callees.contains_key(name) && !seen_missing.contains(name) {
                        seen_missing.push(*name);
                        out.push(Approximation::MissingSummary {
                            callee: name.to_string(),
                        });
                    }
                }
                _ => out.push(Approximation::UnresolvedCall { at: *loc }),
            }
        }
    }

    // A store through a pointer drops everything known about locals, so an
    // address-taken variable is why a null may have been lost track of.
    let mut escaping: Vec<String> = escaping_places(proc)
        .iter()
        .map(|pvar| pvar.name.to_string())
        .collect();
    escaping.sort();
    for variable in escaping {
        out.push(Approximation::AddressTaken { variable });
    }

    out
}

/// Summaries of every statically known callee, read once before the fixpoint.
fn callee_returns(proc: &Procdesc, summaries: &SummaryStore) -> HashMap<qed_ir::Procname, NullReturn> {
    let mut out = HashMap::new();
    for node in proc.nodes() {
        for instr in &node.instrs {
            let Instr::Call {
                callee: Exp::Const(Const::Fun(name)),
                ..
            } = instr
            else {
                continue;
            };
            if let Some(summary) = summaries.get::<NullDeref>(&ProcId::of(*name)) {
                out.insert(*name, *summary);
            }
        }
    }
    out
}

fn all_locals(proc: &Procdesc) -> Vec<Pvar> {
    proc.attrs
        .locals
        .iter()
        .chain(&proc.attrs.formals)
        .chain(&proc.attrs.captured)
        .map(|(pvar, _)| *pvar)
        .collect()
}

/// Unused today, kept because the reporting path will want it once traces
/// cross procedures.
#[allow(dead_code)]
fn loc_of(instr: &Instr) -> Loc {
    match instr {
        Instr::Load { loc, .. }
        | Instr::Store { loc, .. }
        | Instr::Prune { loc, .. }
        | Instr::Call { loc, .. }
        | Instr::Metadata { loc, .. } => *loc,
    }
}
