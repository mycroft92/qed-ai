//! # Exercise 2 — reading a variable no path has written
//!
//! ```text
//! cargo test -p qed-exercises --test e2_uninitialized
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(void) {
//!   int x;
//!   return x;     // x was never assigned
//! }
//! ```
//!
//! ## Why this one matters most of the six
//!
//! It is **liveness turned inside out**, and doing them one after the other is
//! the fastest way to internalise where join direction comes from.
//!
//! | | Liveness | This |
//! |---|---|---|
//! | Question | may a variable be read later? | is a variable definitely written already? |
//! | Quantifier | **some** path | **every** path |
//! | Direction | backward | forward |
//! | Join | union | ? |
//! | Combinator | `FiniteSet` | ? |
//!
//! Fill in the two question marks before you write anything. Getting them
//! backwards is the classic beginner error and it does not announce itself —
//! the checker will simply report things that are only true on one branch.
//! [`docs/LATTICES.md`](../../../docs/LATTICES.md) §8 is the reference.
//!
//! ## What the IR gives you
//!
//! ```text
//! define intra_read_before_write() : i32 !15:5 {
//!   local &x : i32;
//!
//!   #entry [start]:
//!     var_begin &x : i32       <- x comes into scope, uninitialised
//!     %n0 = load &x : i32      <- the defect
//!     exit_scope &x
//!     ret %n0
//! }
//! ```
//!
//! ---
//!
//! ## Step 1 — specify the framework
//!
//! 1. **Carrier.** The state is a set of what?
//!
//!    > Set of intialized variables
//!
//! 2. **Order.** Which is more precise, a larger set or a smaller one? Write
//!    the reason out: knowing *more* variables are assigned is a ______ claim.
//!
//!    > Bigger set
//!
//! 3. **Join.** Union or intersection, and why does the quantifier in the
//!    question decide it?
//!
//!    > Intersection (any uninit var in any path is a potential problem)
//!
//! 4. **⊥ and ⊤.** What is the least element? Does this domain have a natural
//!    top? Careful — one of `FiniteSet` / `InvertedSet` has no bottom, and
//!    `docs/LATTICES.md` §2 explains which and why it matters.
//!
//!    > Top (All vars are uninitialised is the weakest answer)
//!
//! 5. **gen and kill.** For each instruction kind:
//!
//!    > `gen(i)` = In(i) \cup write(i)
//!    > `kill(i)` = \phi
//!
//!    Two traps to think about now rather than discover later:
//!    - `store &x <- x + 1` reads `x` *and* assigns it. Which happens first?
//!    - `call f(&x)` passes `x`'s address. Has `x` been assigned afterwards?
//!      Is it a *must*?
//!
//! 6. **Boundary condition.** At the procedure entry, which variables are
//!    already assigned? (Formals are. Locals are not. Globals?)
//!
//!    > Only formals to be safe but we can assume globals are initialized to be less noisy.
//!
//! 7. **Reporting rule.**
//!
//!    > report a `load` of `Lvar(v)` when ______
//!
//!    > it uuses a var not initialized
//!
//! 8. **Soundness.** Same question as exercise 1, and the answer is probably
//!    different. Which direction do this checker's approximations err in?
//!
//!    > Sound (if only formals are considered initialized otherwise not even that).
//!
//! ## Step 2 — write it
//!
//! `qed_checkers::liveness` is the model. You are writing the same shape with
//! the direction, the combinator and the join all flipped.
//!
//! ## Step 3 — the tests
//!
//! Eleven, in `tests/e2_uninitialized.rs`. Six must stay quiet. Read them
//! before you start: several encode decisions you have to make in step 1, and
//! it is easier to decide deliberately than to discover from a failure.
//!
//! ## Hints
//!
//! <details>
//!
//! 1. `InvertedSet` joins by intersection and has no natural bottom. Read its
//!    doc comment and then read `Lifted`'s.
//! 2. The engine reads `is_bottom` as *unreachable*, not as *least element*.
//!    Whatever you build, ask what its bottom means.
//!    (`crates/qed-absint/bug_summaries/001`.)
//! 3. `var_begin` is the moment a local exists and is *not* assigned. If your
//!    state carries a variable across it, a shadowed declaration in a loop will
//!    look initialised on the second iteration.
//! 4. A `store` through a computed address assigns *something*, but you cannot
//!    say what. A **must**-set must not grow on a maybe.
//! 5. `escaping_places` tells you whose address was taken. A callee may or may
//!    not assign through it — think about which side of "must" that falls on,
//!    and note that the honest answer costs you findings rather than
//!    correctness.
//!
//! </details>

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::{InvertedSet, Lifted};
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{Exp, Instr, Loc, Metadata, NodeId, Procdesc, Pvar, PvarKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use std::marker::PhantomData;
use tracing::{debug, debug_span, trace};

use qed_checkers::Checker;

pub const UNINITIALIZED_READ: IssueType = IssueType {
    id: "uninitialized-read",
    // A read of an indeterminate value is undefined behaviour, not a style
    // problem: it compiles, it usually "works", and it stops working when the
    // stack happens to hold something else. P1 with the rest for now.
    severity: Severity::P1,
    category: "correctness",
    summary: "a variable is read before any path assigns it",
    default_on: true,
};

/// The variables **definitely** assigned on every path reaching this point.
///
/// `InvertedSet` because the question carries a universal quantifier — a
/// variable is safe to read only if *every* incoming path wrote it — so join
/// is intersection and a larger set is the more precise claim.
///
/// `Lifted` because `InvertedSet` has a top (the empty set: nothing is known
/// to be assigned) but no natural bottom: the least element would be the set
/// of *all* variables, which a set storing its members explicitly cannot
/// represent. The wrapper supplies one, and the engine reads it as
/// **unreachable** — see `crates/qed-absint/bug_summaries/001`.
///
/// So the two elements to keep apart:
///
/// ```text
///   Lifted::Bottom                      no path reaches here
///   Lifted::Value(InvertedSet::top())   a path reaches here, and nothing
///                                       is known to be assigned yet
/// ```
pub type Assigned = Lifted<InvertedSet<Pvar>>;

#[derive(Default)]
pub struct UninitializedRead;

impl Checker for UninitializedRead {
    const NAME: &'static str = "uninitialized";
    // Not `Sound`, and the reason is one deliberate decision: a variable whose
    // address reaches a call is treated as assigned (see `exec_instr`). That
    // over-approximates the assigned set, which *under*-reports — so silence
    // here is not a guarantee. The alternative is a false positive on every
    // out-parameter in the codebase, which is not a checker anyone runs twice.
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str =
        "finds variables read before any path has assigned them";
    const ISSUE_TYPES: &'static [IssueType] = &[UNINITIALIZED_READ];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("uninitialized", procedure = %proc.name());
        let _entered = span.enter();

        // --- given: plumbing ------------------------------------------------
        let cfg = Forward::new(proc);
        let transfer: AssignedTransfer<Forward> = AssignedTransfer {
            marker: PhantomData,
        };
        let invariants = fixpoint::analyze(&transfer, &cfg);
        if !invariants.converged() {
            debug!("Failed to converge on unintialized checker");
            return;
        }

        for node in cfg.nodes() {
            let Some(Lifted::Value(entry)) = invariants.pre(node) else {
                continue; // unreachable
            };
            // The invariant map is per *node*; the defect is per *instruction*.
            // So replay the node, and because this is a forward analysis the
            // running state is exactly the state *before* each instruction —
            // which is what `defect_at` needs.
            let mut state = Lifted::Value(entry.clone());
            for instr in cfg.instrs(node) {
                if let Lifted::Value(assigned) = &state
                    && let Some((pvar, at)) = defect_at(assigned, instr)
                {
                    report(proc, pvar, at, log);
                }
                state = transfer.exec_instr(state, &cfg, node, 0, instr);
            }
        }
    }
}

// ---------------------------------------------------------------- your turn

struct AssignedTransfer<C> {
    marker: PhantomData<fn() -> C>,
}

impl<C: ProcCfg> TransferFunctions for AssignedTransfer<C> {
    type Domain = Assigned;
    type Cfg = C;

    /// The boundary condition: what the caller has already written.
    ///
    /// **Formals** arrive assigned — that is what a call *is*. **Captured**
    /// variables likewise, since the enclosing scope assigned them before the
    /// closure could capture them. Locals do not, which is the whole point.
    ///
    /// Globals are absent because a `Procdesc` cannot enumerate them, and it
    /// does not need to: they are excluded at the reporting rule instead.
    ///
    /// Note this is `Value`, never `Bottom`. The entry node is reachable by
    /// definition, and returning `Bottom` would say the procedure never runs —
    /// the engine short-circuits on bottom, every node stays bottom, and the
    /// checker silently reports nothing.
    fn initial(&self, cfg: &Self::Cfg, _entry: NodeId) -> Assigned {
        let attrs = &cfg.procdesc().attrs;
        let mut assigned = InvertedSet::top();
        for (pvar, _ty) in attrs.formals.iter().chain(&attrs.captured) {
            assigned = assigned.insert(*pvar);
        }
        Lifted::Value(assigned)
    }

    /// `f_i(S) = (S ∖ kill(i)) ∪ gen(i)`.
    ///
    /// `kill` is empty everywhere except `var_begin`, and `gen` is "the
    /// variables this instruction certainly wrote".
    fn exec_instr(
        &self,
        pre: Assigned,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> Assigned {
        let Lifted::Value(assigned) = pre else {
            return Lifted::Bottom; // unreachable stays unreachable
        };

        let assigned = match instr {
            // A store to a named variable is the one unambiguous assignment.
            //
            // `store &x <- %n0 + 1` needs no special handling for the
            // self-referential case: the read is a *separate* `Load`
            // instruction earlier in the node, so the IR has already ordered
            // them and the load is judged against the state before this.
            Instr::Store {
                lhs: Exp::Lvar(pvar),
                ..
            } => assigned.insert(*pvar),

            // `store %p <- 1` assigns *something*, and there is no saying
            // what. A must-set may not grow on a maybe, so this generates
            // nothing — losing precision in the direction that reports rather
            // than the direction that hides.
            Instr::Store { .. } => assigned,

            // A callee handed the address of a variable may write through it.
            // It may equally not, so this is the one place the analysis leaves
            // the safe side deliberately: assuming the write happened costs
            // findings, and assuming it did not would fire on every
            // out-parameter in the codebase.
            //
            // Recorded in `SOUNDNESS`, which is why this checker is not
            // `Sound`.
            Instr::Call { args, .. } => args
                .iter()
                .fold(assigned, |acc, (arg, _ty)| match address_taken(arg) {
                    Some(pvar) => acc.insert(pvar),
                    None => acc,
                }),

            // `var_begin` is a *new* variable coming into scope, uninitialised.
            // Without this kill, a declaration inside a loop keeps the previous
            // iteration's assignment and the second time round looks fine —
            // a wrong answer the fixpoint converges on quietly.
            Instr::Metadata {
                md: Metadata::VariableLifetimeBegins { pvar, .. },
                ..
            } => assigned.remove(pvar),

            // A `Load` assigns an `Ident`, which is SSA and needs no tracking:
            // it is defined once, at its definition, and cannot be read before
            // it. Prunes and the remaining metadata assign nothing.
            Instr::Load { .. } | Instr::Prune { .. } | Instr::Metadata { .. } => assigned,
        };

        trace!(?instr, size = assigned.len(), "assigned");
        Lifted::Value(assigned)
    }
}

/// Report a `load` of `Lvar(v)` when `v` is a local that no path has assigned.
///
/// # Only a `Load` reads a variable
///
/// This is the part worth stating, because it looks like an omission. A `Pvar`
/// appearing in a *value* position is its **address**, not its contents:
///
/// ```text
///   %n0 = load &x : i32        reads x        <- the only shape that does
///   store &x <- %n0 + 1        writes x
///   call init(&x : *i32)       passes x's address
/// ```
///
/// So "reads in stores and call arguments" needs no separate handling: every
/// read of a variable's *value* has already been hoisted into a `Load` by the
/// frontend, and that is exactly what makes this rule one line. Reporting
/// `Lvar` in an argument would fire on every out-parameter.
///
/// A load through a computed address — `%n1 = load %n0` — reads no variable at
/// all, only whatever that pointer refers to. Answering that needs the heap
/// domain, not this one.
fn defect_at(assigned: &InvertedSet<Pvar>, instr: &Instr) -> Option<(Pvar, Loc)> {
    let (pvar, at) = directly_loaded(instr)?;

    // Globals are assigned by someone else — another translation unit, a
    // static initialiser, the loader. `initial` cannot enumerate them from a
    // `Procdesc`, so they are excluded here instead. Formals and captures are
    // already in the set; this keeps them out of the report even if a caller
    // hands us a `Procdesc` whose attributes disagree with its body.
    if pvar.kind != PvarKind::Local {
        return None;
    }
    if assigned.contains(&pvar) {
        return None;
    }
    Some((pvar, at))
}

// --- given: reporting -------------------------------------------------------

fn report(proc: &Procdesc, pvar: Pvar, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        UninitializedRead::NAME,
        UNINITIALIZED_READ,
        proc.name(),
        at,
        format!("`{}` is read here before any path assigns it", pvar.name),
        <UninitializedRead as Checker>::SOUNDNESS,
    ));
}

/// The variable a load reads directly, if it reads one at all. A load through
/// a computed address reads no *variable*.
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

/// The variable whose address an argument expression denotes, if any.
///
/// `&x` is `Lvar(x)`; `&x.field` and `&a[i]` are that wrapped in `Lfield` and
/// `Lindex`. All three hand the callee a route to `x`'s storage, so all three
/// count. A `Cast` may sit on top — `(void *)&x` — and changes nothing about
/// what is reachable.
fn address_taken(exp: &Exp) -> Option<Pvar> {
    match exp {
        Exp::Lvar(pvar) => Some(*pvar),
        Exp::Lfield(base, ..) => address_taken(base),
        Exp::Lindex(base, _) => address_taken(base),
        Exp::Cast(_, inner) => address_taken(inner),
        _ => None,
    }
}
