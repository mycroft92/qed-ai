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
//!    > TODO
//!
//! 2. **Order.** Which is more precise, a larger set or a smaller one? Write
//!    the reason out: knowing *more* variables are assigned is a ______ claim.
//!
//!    > TODO
//!
//! 3. **Join.** Union or intersection, and why does the quantifier in the
//!    question decide it?
//!
//!    > TODO
//!
//! 4. **⊥ and ⊤.** What is the least element? Does this domain have a natural
//!    top? Careful — one of `FiniteSet` / `InvertedSet` has no bottom, and
//!    `docs/LATTICES.md` §2 explains which and why it matters.
//!
//!    > TODO
//!
//! 5. **gen and kill.** For each instruction kind:
//!
//!    > `gen(i)` = TODO
//!    > `kill(i)` = TODO
//!
//!    Two traps to think about now rather than discover later:
//!    - `store &x <- x + 1` reads `x` *and* assigns it. Which happens first?
//!    - `call f(&x)` passes `x`'s address. Has `x` been assigned afterwards?
//!      Is it a *must*?
//!
//! 6. **Boundary condition.** At the procedure entry, which variables are
//!    already assigned? (Formals are. Locals are not. Globals?)
//!
//!    > TODO
//!
//! 7. **Reporting rule.**
//!
//!    > report a `load` of `Lvar(v)` when ______
//!
//!    > TODO
//!
//! 8. **Soundness.** Same question as exercise 1, and the answer is probably
//!    different. Which direction do this checker's approximations err in?
//!
//!    > TODO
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
use qed_ir::{Exp, Instr, Loc, NodeId, Procdesc, Pvar};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use std::marker::PhantomData;

use qed_checkers::Checker;

pub const UNINITIALIZED_READ: IssueType = IssueType {
    id: "uninitialized-read",
    severity: Severity::P1, // TODO: defend this, or change it
    category: "correctness",
    summary: "TODO",
    default_on: true,
};

/// TODO: the abstract state.
///
/// Write it as a type alias, the way `liveness::Live` is. If you cannot name
/// it in one line, the specification in step 1 is not finished yet.
///
/// The two candidates are in scope already; one of them is wrong, and §0.4 of
/// `MATH.md` says which by looking at the quantifier in the question.
pub type Assigned = Lifted<InvertedSet<Pvar>>;

#[derive(Default)]
pub struct UninitializedRead;

impl Checker for UninitializedRead {
    const NAME: &'static str = "uninitialized";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[UNINITIALIZED_READ];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // --- given: plumbing ------------------------------------------------
        let cfg = Forward::new(proc);
        let transfer: AssignedTransfer<Forward> = AssignedTransfer {
            marker: PhantomData,
        };
        let invariants = fixpoint::analyze(&transfer, &cfg);
        if !invariants.converged() {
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

    /// TODO — the boundary condition. Which variables are already assigned when
    /// the procedure starts? `cfg.procdesc()` gets you `attrs.formals`, and
    /// `PvarKind` tells you what a `Pvar` is.
    fn initial(&self, _cfg: &Self::Cfg, _entry: NodeId) -> Assigned {
        todo!("exercise 2: the boundary condition")
    }

    /// TODO — `f_i(S) = (S ∖ kill(i)) ∪ gen(i)`, with your gen and kill.
    ///
    /// Watch the three traps from the doc comment: `store &x <- x + 1`,
    /// `call f(&x)`, and `store %p <- 1`.
    fn exec_instr(
        &self,
        pre: Assigned,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> Assigned {
        let _ = (pre, instr);
        todo!("exercise 2: the transfer function")
    }
}

/// TODO — the reporting rule.
///
/// > report a `load` of `Lvar(v)` when ______
///
/// Return the variable and where it was read, or `None`.
fn defect_at(assigned: &InvertedSet<Pvar>, instr: &Instr) -> Option<(Pvar, Loc)> {
    let _ = (assigned, instr);
    todo!("exercise 2: the reporting rule")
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

/// Handy while writing `defect_at`: the variable a load reads directly, if it
/// reads one at all. A load through a computed address reads no *variable*.
#[allow(dead_code)]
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
