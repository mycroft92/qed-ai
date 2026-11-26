//! Reading a variable before it has been assigned.
//!
//! ```c
//! int f(void) {
//!   int x;
//!   return x;     // indeterminate: undefined behaviour, and it usually "works"
//! }
//! ```
//!
//! # Two questions, not one
//!
//! The obvious formulation is a single must-analysis — *is this variable
//! assigned on **every** path reaching the read?* — and it is right, but on its
//! own it produces a report nobody can act on. The reason is correlated
//! conditions:
//!
//! ```c
//! if (cond) { var = 5; }
//! ...
//! if (cond) { x = var + 5; }   // never actually reads an unassigned var
//! ```
//!
//! A must-analysis over one merged state reports here, and it is not wrong on
//! its own terms: the CFG contains the path *¬cond then cond*, which reaches
//! the read with `var` unassigned. That path is infeasible in any real
//! execution, but one set of variables per program point cannot record that
//! the two `cond`s are the same value.
//!
//! This is the pattern that made GCC's `-Wmaybe-uninitialized` a warning many
//! projects switch off.
//!
//! # Separating the paths
//!
//! So the analysis runs under [`Disjunctive`], paired with the interval-set
//! scalar domain ([`Both`]). The alternative that skipped the assignment also
//! carries `cond == 0`; the second `prune cond` refutes it, and the alternative
//! is dropped. Assignedness never reaches ⊥ on its own — the scalar half does
//! the refuting — and the verdict is taken over the alternatives that survive.
//!
//! No path-condition domain is involved: the fact lives in the value of the
//! tracked variable, and the load links relate the two SSA temporaries that
//! were each loaded from it. A store to the variable between the guards kills
//! the fact, so a guard that is genuinely re-evaluated is a fresh question.
//!
//! What still lands in `maybe`: guards the scalar half cannot relate (different
//! expressions, a variable whose address escapes, a value a call may have
//! changed) and procedures that branch more than [`BOUND`] allows, where
//! alternatives degrade to merging. On the `sds` corpus this removed a finding
//! the merged analysis made on `while (1)`: the loop's never-taken exit edge
//! reached `bufstrlen` unassigned.
//!
//! So the analysis answers **both** questions at once and the reports say which
//! it is:
//!
//! | | Meaning | Reported as |
//! |---|---|---|
//! | `v ∉ may` | **no** path assigns it | [`UNINITIALIZED_READ`] |
//! | `v ∈ may`, `v ∉ must` | some paths do, some do not | [`MAYBE_UNINITIALIZED_READ`] |
//! | `v ∈ must` | every path does | silent |
//!
//! The first bucket is the one worth putting at the top of a report: no
//! execution can reach that read with the variable assigned, so there is
//! nothing to argue about. The second is where a claim the analysis cannot
//! substantiate belongs; the correlated case above no longer lands there (see
//! *Separating the paths*), but guards the scalar half cannot relate still do.
//!
//! # Severity is not confidence
//!
//! Both are [`Severity::P1`], and that is deliberate. Severity says *how bad if
//! real* — a read of an indeterminate value is undefined behaviour either way,
//! not a lesser defect when the analysis is less certain. How sure the checker
//! is belongs to [`Soundness`], which is recorded per finding and rendered
//! beside it. Collapsing the two would lose the distinction that makes the
//! split worth having.
//!
//! # The domain
//!
//! ```text
//!   Lifted<Assignedness>
//!     Bottom          unreachable
//!     Value { must, may }
//! ```
//!
//! [`Assignedness`] carries both sets and joins them in opposite directions:
//! `must` by intersection (a universal question), `may` by union (an
//! existential one). Keeping them in one lattice value rather than a `Pair` of
//! two `Lifted`s means there is no representable state where one is unreachable
//! and the other is not.
//!
//! The invariant `must ⊆ may` holds at every point, and the transfer functions
//! preserve it by construction: every `gen` inserts into both, every `kill`
//! removes from both.
//!
//! # Soundness
//!
//! Neither bucket is `Sound`, and the two are unsound for different reasons.
//!
//! **The `maybe` bucket** is a heuristic by construction: it reports precisely
//! the cases the analysis cannot decide, which are fewer than they were but not
//! none (see above).
//!
//! **The definite bucket** rests on one approximation — a `store` through a
//! computed address (`store %p <- 1`) is not credited as assigning anything,
//! because a must-set may not grow on a maybe. If `%p` did point at the
//! variable, the report is a false positive. Answering that properly needs the
//! heap domain, and until then it is recorded as an [`Approximation`] on the
//! finding rather than left for a reader to deduce.
//!
//! Both directions also inherit the call assumption below.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::{Disjuncts, Effort, FiniteSet, InvertedSet, Lifted};
use qed_absint::domain::{AbstractDomain, LatticeValue};
use qed_absint::domains::interval_set::Intervals;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarState};
use qed_absint::fixpoint;
use qed_absint::transfer::{Disjunctive, TransferFunctions};
use qed_ir::{Exp, Instr, Loc, Metadata, NodeId, Procdesc, Pvar, PvarKind};
use qed_report::{
    Approximation, Issue, IssueLog, IssueType, Severity, Soundness, TraceStep,
};
use qed_summaries::SummaryStore;
use std::marker::PhantomData;
use tracing::{debug, debug_span, trace};

use crate::Checker;

/// No path assigns it. There is nothing to argue about.
pub const UNINITIALIZED_READ: IssueType = IssueType {
    id: "uninitialized-read",
    severity: Severity::P1,
    category: "correctness",
    summary: "a variable is read before any path assigns it",
    default_on: true,
};

/// Some paths assign it and some do not, and the analysis cannot tell which
/// reach here.
pub const MAYBE_UNINITIALIZED_READ: IssueType = IssueType {
    id: "maybe-uninitialized-read",
    severity: Severity::P1,
    category: "correctness",
    summary: "a variable may be read before it is assigned",
    default_on: true,
};

// ------------------------------------------------------------------- domain

/// What is assigned here, answered both ways at once.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Assignedness {
    /// Assigned on **every** path reaching this point. Joins by intersection.
    pub must: InvertedSet<Pvar>,
    /// Assigned on **some** path reaching this point. Joins by union.
    pub may: FiniteSet<Pvar>,
}

impl Assignedness {
    /// Nothing known assigned, and nothing yet reached.
    fn empty() -> Assignedness {
        Assignedness {
            must: InvertedSet::top(),
            may: FiniteSet::empty(),
        }
    }

    /// `gen`, in dataflow terms — spelled out because `gen` is a reserved word
    /// in Rust 2024, and `r#gen` reads worse than the English.
    fn assign(&self, pvar: Pvar) -> Assignedness {
        Assignedness {
            must: self.must.insert(pvar),
            may: self.may.insert(pvar),
        }
    }

    /// `kill`: a *new* variable of this name exists from here, unassigned.
    fn kill(&self, pvar: &Pvar) -> Assignedness {
        Assignedness {
            must: self.must.remove(pvar),
            may: self.may.remove(pvar),
        }
    }

    /// What the reporting rule needs, in one word.
    fn verdict(&self, pvar: &Pvar) -> Verdict {
        if self.must.contains(pvar) {
            Verdict::Assigned
        } else if self.may.contains(pvar) {
            Verdict::Maybe
        } else {
            Verdict::Never
        }
    }
}

impl LatticeValue for Assignedness {
    fn leq(&self, rhs: &Self) -> bool {
        self.must.leq(&rhs.must) && self.may.leq(&rhs.may)
    }

    fn join(&self, rhs: &Self) -> Self {
        Assignedness {
            // Opposite directions, which is the whole point: a variable is
            // definitely assigned after a merge only if both sides assigned it,
            // and possibly assigned if either did.
            must: self.must.join(&rhs.must),
            may: self.may.join(&rhs.may),
        }
    }

    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        // Both components are sets over a key space bounded by the procedure,
        // so the lattice has finite height and joining terminates.
        Assignedness {
            must: LatticeValue::widen(&prev.must, &next.must, num_iters),
            may: LatticeValue::widen(&prev.may, &next.may, num_iters),
        }
    }
}

/// The abstract state: [`Assignedness`], plus a bottom meaning *unreachable*.
///
/// `Lifted` because neither component supplies one usefully — `InvertedSet`
/// has no least element at all, and `FiniteSet`'s empty set means "nothing
/// assigned yet", which is a reachable and extremely common state rather than
/// an unreachable one. The engine reads `is_bottom` as unreachable; see
/// `crates/qed-absint/bug_summaries/001` for what happens when those are
/// conflated.
pub type Assigned = Lifted<Assignedness>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
    Assigned,
    Maybe,
    Never,
}

// ------------------------------------------------------------------ checker

#[derive(Default)]
pub struct Uninitialized;

impl Checker for Uninitialized {
    const NAME: &'static str = "uninitialized";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str =
        "finds variables read before they are assigned, separating the definite \
         case from the one that depends on which path runs";
    const ISSUE_TYPES: &'static [IssueType] = &[UNINITIALIZED_READ, MAYBE_UNINITIALIZED_READ];

    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("uninitialized", procedure = %proc.name());
        let _entered = span.enter();

        let cfg = Forward::new(proc);
        let transfer: Analysis<'_> = Disjunctive::new(Product {
            assigned: AssignedTransfer {
                marker: PhantomData,
            },
            scalar: ScalarAnalysis::new(proc)
                .with_constants(summaries.global_constants().as_ref().clone())
                .with_return_constants(summaries.return_constants().as_ref().clone()),
        });
        let invariants = fixpoint::analyze(&transfer, &cfg);
        if !invariants.converged() {
            debug!("did not converge; not reporting");
            return;
        }

        let approximations = approximations_of(proc);

        for node in cfg.nodes() {
            let Some(entry) = invariants.pre(node) else {
                continue; // unreachable
            };
            // The invariant map is per node; the defect is per instruction. So
            // replay the node — in a forward analysis the running state is
            // exactly the state *before* each instruction, which is what the
            // reporting rule needs.
            let mut state = entry.clone();
            for instr in cfg.instrs(node) {
                // The surviving alternatives are exactly the feasible paths, so
                // joining their assignedness gives the old merged answer minus
                // the paths a scalar fact refuted.
                if let Some(assigned) = feasible_assignedness(&state)
                    && let Some((pvar, at, verdict)) = defect_at(&assigned, instr)
                {
                    trace!(%pvar, ?verdict, "read of an unassigned variable");
                    report(proc, pvar, at, verdict, &approximations, log);
                }
                state = transfer.exec_instr(state, &cfg, node, 0, instr);
            }
        }
    }
}

/// Path separation costs one alternative per live branch; `Low` separates a
/// couple of nested conditionals, which is where correlated guards live.
const BOUND: usize = Effort::LOW;

type Analysis<'a> = Disjunctive<Product<'a>, BOUND>;

fn feasible_assignedness(state: &Disjuncts<Both, BOUND>) -> Option<Assignedness> {
    state
        .iter()
        .filter_map(|both| match &both.assigned {
            Lifted::Value(a) => Some(a.clone()),
            Lifted::Bottom => None,
        })
        .reduce(|a, b| a.join(&b))
}

// ------------------------------------------------------------------ product

/// Assignedness and a scalar environment, in lockstep.
///
/// Neither refutes the other's paths on its own: assignedness never reaches ⊥
/// at a `prune`, and the scalar environment knows nothing of assignment. Paired
/// so that when the scalar half refutes a path the whole alternative is
/// dropped, which is what lets `Disjuncts` discard it.
#[derive(Clone, PartialEq, Debug)]
pub struct Both {
    assigned: Assigned,
    scalar: ScalarState<Intervals>,
}

impl Both {
    fn new(assigned: Assigned, scalar: ScalarState<Intervals>) -> Both {
        if assigned.is_bottom() || scalar.is_bottom() {
            Both::bottom()
        } else {
            Both { assigned, scalar }
        }
    }
}

impl AbstractDomain for Both {
    fn bottom() -> Both {
        Both {
            assigned: Lifted::Bottom,
            scalar: Lifted::Bottom,
        }
    }

    fn is_bottom(&self) -> bool {
        self.assigned.is_bottom() || self.scalar.is_bottom()
    }
}

impl LatticeValue for Both {
    fn leq(&self, rhs: &Both) -> bool {
        self.assigned.leq(&rhs.assigned) && self.scalar.leq(&rhs.scalar)
    }

    fn join(&self, rhs: &Both) -> Both {
        Both {
            assigned: self.assigned.join(&rhs.assigned),
            scalar: self.scalar.join(&rhs.scalar),
        }
    }

    fn widen(prev: &Both, next: &Both, num_iters: u32) -> Both {
        Both {
            assigned: LatticeValue::widen(&prev.assigned, &next.assigned, num_iters),
            scalar: LatticeValue::widen(&prev.scalar, &next.scalar, num_iters),
        }
    }
}

struct Product<'a> {
    assigned: AssignedTransfer<Forward<'a>>,
    scalar: ScalarAnalysis<Forward<'a>, Intervals>,
}

impl<'a> TransferFunctions for Product<'a> {
    type Domain = Both;
    type Cfg = Forward<'a>;

    fn initial(&self, cfg: &Self::Cfg, entry: NodeId) -> Both {
        Both::new(
            self.assigned.initial(cfg, entry),
            self.scalar.initial(cfg, entry),
        )
    }

    fn exec_instr(&self, pre: Both, cfg: &Self::Cfg, node: NodeId, index: usize, instr: &Instr) -> Both {
        Both::new(
            self.assigned.exec_instr(pre.assigned, cfg, node, index, instr),
            self.scalar.exec_instr(pre.scalar, cfg, node, index, instr),
        )
    }

    fn exec_edge(&self, state: Both, cfg: &Self::Cfg, from: NodeId, to: NodeId) -> Both {
        Both::new(
            state.assigned,
            self.scalar.exec_edge(state.scalar, cfg, from, to),
        )
    }
}

// ----------------------------------------------------------------- transfer

struct AssignedTransfer<C> {
    marker: PhantomData<fn() -> C>,
}

impl<C: ProcCfg> TransferFunctions for AssignedTransfer<C> {
    type Domain = Assigned;
    type Cfg = C;

    /// What the caller has already written.
    ///
    /// **Formals** arrive assigned — that is what a call is. **Captured**
    /// variables likewise: the enclosing scope assigned them before the closure
    /// could capture them. Locals do not, which is the point of the checker.
    ///
    /// Globals are absent because a `Procdesc` cannot enumerate them, and does
    /// not need to: they are excluded at the reporting rule instead.
    ///
    /// `Value`, never `Bottom`. The entry node is reachable by definition, and
    /// `Bottom` would claim the procedure never runs — the engine
    /// short-circuits, every node stays bottom, and the checker silently
    /// reports nothing.
    fn initial(&self, cfg: &Self::Cfg, _entry: NodeId) -> Assigned {
        let attrs = &cfg.procdesc().attrs;
        let mut state = Assignedness::empty();
        for (pvar, _ty) in attrs.formals.iter().chain(&attrs.captured) {
            state = state.assign(*pvar);
        }
        Lifted::Value(state)
    }

    /// `f_i(S) = (S ∖ kill(i)) ∪ gen(i)`.
    fn exec_instr(
        &self,
        pre: Assigned,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> Assigned {
        let Lifted::Value(state) = pre else {
            return Lifted::Bottom; // unreachable stays unreachable
        };

        let state = match instr {
            // The one unambiguous assignment.
            //
            // `store &x <- %n0 + 1` needs no special handling for the
            // self-referential case: the read is a *separate* `Load` earlier in
            // the node, so the IR has already ordered them and the load is
            // judged against the state before this.
            Instr::Store {
                lhs: Exp::Lvar(pvar),
                ..
            } => state.assign(*pvar),

            // `store %p <- 1` assigns *something*, and there is no saying what.
            // A must-set may not grow on a maybe. Recorded as an approximation
            // on any finding from this procedure, because if `%p` did point at
            // the variable the report is a false positive.
            Instr::Store { .. } => state,

            // A callee handed a variable's address may write through it — or
            // may not. This is the one place the analysis leaves the safe side
            // deliberately: assuming the write happened costs findings, while
            // assuming it did not would fire on every out-parameter in the
            // codebase, and a checker nobody runs twice finds nothing at all.
            //
            // Deciding it properly needs a MOD summary — *does this procedure
            // write through parameter i?* — which in the presence of pointers
            // is a points-to question, so it waits on the heap domain.
            Instr::Call { args, .. } => args
                .iter()
                .fold(state, |acc, (arg, _ty)| match arg.addressed_pvar() {
                    Some(pvar) => acc.assign(pvar),
                    None => acc,
                }),

            // A *new* variable comes into scope here, unassigned. Without this
            // kill, a declaration inside a loop keeps the previous iteration's
            // assignment and looks fine the second time round — a wrong answer
            // the fixpoint converges on quietly.
            Instr::Metadata {
                md: Metadata::VariableLifetimeBegins { pvar, .. },
                ..
            } => state.kill(pvar),

            // `Load` assigns an `Ident`, which is SSA and needs no tracking: it
            // is defined once and cannot be read before that. Prunes and the
            // remaining metadata assign nothing.
            Instr::Load { .. } | Instr::Prune { .. } | Instr::Metadata { .. } => state,
        };

        Lifted::Value(state)
    }
}

// ---------------------------------------------------------------- reporting

/// Report a `load` of `Lvar(v)` when `v` is a local that some path — or no path
/// at all — has assigned.
///
/// # Only a `Load` reads a variable
///
/// Worth stating, because it looks like an omission. A `Pvar` in a *value*
/// position is its **address**, not its contents:
///
/// ```text
///   %n0 = load &x : i32        reads x        <- the only shape that does
///   store &x <- %n0 + 1        writes x
///   call init(&x : *i32)       passes x's address
/// ```
///
/// So reads inside stores and call arguments need no separate handling: the
/// frontend has already hoisted every read of a variable's *value* into a
/// `Load`. Treating an argument as a read would fire on every out-parameter.
///
/// A load through a computed address — `%n1 = load %n0` — reads no variable at
/// all, only whatever the pointer refers to. That is a heap-domain question.
fn defect_at(state: &Assignedness, instr: &Instr) -> Option<(Pvar, Loc, Verdict)> {
    let (pvar, at) = directly_loaded(instr)?;

    // Globals are assigned by someone else: another translation unit, a static
    // initialiser, the loader. `initial` cannot enumerate them from a
    // `Procdesc`, so they are excluded here.
    if pvar.kind != PvarKind::Local {
        return None;
    }
    match state.verdict(&pvar) {
        Verdict::Assigned => None,
        verdict => Some((pvar, at, verdict)),
    }
}

fn report(
    proc: &Procdesc,
    pvar: Pvar,
    at: Loc,
    verdict: Verdict,
    approximations: &[Approximation],
    log: &mut IssueLog,
) {
    let (issue_type, message, soundness) = match verdict {
        Verdict::Never => (
            UNINITIALIZED_READ,
            format!(
                "`{}` is read here, and no path to this point assigns it",
                pvar.name
            ),
            // Stronger than the checker's declared soundness, but not `Sound`:
            // a `store` through a computed address could have assigned it.
            Soundness::Heuristic,
        ),
        Verdict::Maybe => (
            MAYBE_UNINITIALIZED_READ,
            format!(
                "`{}` is assigned on some paths to this point but not others",
                pvar.name
            ),
            Soundness::Heuristic,
        ),
        Verdict::Assigned => return,
    };

    let mut issue = Issue::new(
        Uninitialized::NAME,
        issue_type,
        proc.name(),
        at,
        message,
        soundness,
    )
    .with_approximations(approximations.to_vec());

    if verdict == Verdict::Maybe {
        // Say what the reader has to check, because this is the bucket where
        // the analysis is admitting it does not know. Without this the finding
        // reads as a weaker version of the definite one rather than as a
        // different claim.
        issue = issue.with_trace(vec![TraceStep::new(
            at,
            proc.name(),
            "at least one path here assigns it and at least one does not; if the \
             branches are correlated through something the analysis does not \
             track, this is a false positive",
        )]);
    }
    log.report(issue);
}

/// What the analysis had to assume.
///
/// A `store` through a computed address is the one that matters: it assigns
/// *something*, this checker credits it with nothing, and if it pointed at the
/// variable then a definite finding is wrong. Recorded rather than left for a
/// reader to work out.
fn approximations_of(proc: &Procdesc) -> Vec<Approximation> {
    let mut out = Vec::new();
    for node in proc.nodes() {
        for instr in &node.instrs {
            match instr {
                Instr::Store { lhs, loc, .. } if !matches!(lhs, Exp::Lvar(_)) => {
                    out.push(Approximation::UnresolvedCall { at: *loc });
                }
                Instr::Call { callee, loc, .. }
                    if !matches!(callee, Exp::Const(qed_ir::Const::Fun(_))) =>
                {
                    out.push(Approximation::UnresolvedCall { at: *loc });
                }
                _ => {}
            }
        }
    }
    out
}

/// The variable a load reads directly, if it reads one at all.
fn directly_loaded(instr: &Instr) -> Option<(Pvar, Loc)> {
    match instr {
        Instr::Load {
            exp: Exp::Lvar(pvar),
            loc,
            ..
        } => Some((*pvar, *loc)),
        _ => None,
    }
}

