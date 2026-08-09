//! # Exercise 1 — falling off the end of a value-returning procedure
//!
//! ```text
//! cargo test -p qed-exercises --test e1_missing_return
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(int a) {
//!   int b = a + 1;
//!   (void)b;
//! }               // no return: the caller reads whatever was in the register
//! ```
//!
//! ## What the IR gives you
//!
//! The frontend already marks this. A non-void procedure whose control falls
//! off the end terminates in `unreachable`:
//!
//! ```text
//! define falls_off_the_end(&a : i32) : i32 !18:5 {
//!   #entry [start]:
//!     var_begin &b : i32
//!     %n0 = load &a : i32
//!     store &b <- %n0 + 1 : i32
//!     exit_scope &b
//!     unreachable                <- the defect, already in the IR
//! }
//! ```
//!
//! So the bug site is a *syntactic* property of a node, and the only real
//! question is **which nodes can actually be reached**. A procedure may contain
//! an `unreachable` that no execution gets to — after a call to `exit()`, say,
//! or on a branch the analysis has refuted — and reporting that would be a
//! false positive.
//!
//! That is what makes this the right first exercise: there is almost no domain,
//! and all of the work is in reading an invariant map correctly.
//!
//! ---
//!
//! ## Step 1 — specify the framework
//!
//! Answer these in prose, here, before writing any Rust.
//!
//! 1. **Carrier.** What does the abstract state at a program point hold?
//!    (This one is nearly trivial. Say so, and say why.)
//!
//!    > TODO
//!
//! 2. **Order and join.** What is `⊑`? What is `⊔`? What is `⊥`?
//!
//!    > TODO
//!
//! 3. **Direction.** Forward or backward, and *why*? Write the reason as a
//!    question about the program: reachability of a point depends on what
//!    happens ______ it.
//!
//!    > TODO
//!
//! 4. **Transfer function.** What does `f_i` do to the state, for each kind of
//!    instruction? (Careful: is there any instruction that should make the rest
//!    of the node unreachable? The engine already has an opinion — see
//!    `docs/LATTICES.md` §9.12.)
//!
//!    > TODO
//!
//! 5. **Boundary condition.** What holds at the entry?
//!
//!    > TODO
//!
//! 6. **Reporting rule.** Complete it:
//!
//!    > report a procedure when it has a node `n` such that ______ and ______.
//!
//!    > TODO
//!
//! 7. **Soundness.** If this checker is silent, what have you been promised?
//!    Which [`Soundness`](qed_report::Soundness) is honest here?
//!
//!    > TODO
//!
//! ## Step 2 — write it
//!
//! Fill in the `todo!()`s below. You need less code than you expect: the
//! engine's `InvariantMap` already answers "is this node reachable", and
//! `qed_absint::fixpoint` will run any transfer function you hand it.
//!
//! Look at [`qed_checkers::liveness`] for the shape of a checker. You want the
//! `Forward` view here, not `Backward`.
//!
//! ## Step 3 — the tests
//!
//! Nine of them, in `tests/e1_missing_return.rs`. Four say "report this", five
//! say "stay quiet". The quiet ones are the interesting half — a checker that
//! only passes the positive tests is a checker nobody will keep switched on.
//!
//! ## Hints
//!
//! <details>
//!
//! 1. You may not need a `TransferFunctions` impl at all. Reachability of a
//!    node is already recorded by anything that ran over the CFG — including a
//!    domain that carries no information whatsoever.
//! 2. `InvariantMap::is_reachable` exists. Look at what it actually checks, and
//!    at what `Lifted::Bottom` means to the engine.
//!    (`crates/qed-absint/bug_summaries/001`.)
//! 3. `Terminator::Unreachable` is the marker. `Procdesc::nodes()` gives you
//!    every node and `node.terminator` gives you its terminator.
//! 4. Return type: `proc.attrs.ret_ty`. A `void` procedure falling off the end
//!    is correct C and must not be reported. `TyKind::Void` is how you ask.
//!
//! </details>

use qed_ir::{Procdesc, Loc};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

/// TODO: fill in `severity`, `category` and `summary`.
///
/// `severity` is a judgement, not a fact: how much should this ruin someone's
/// day? Compare `dead-store` (a warning) with `null-dereference` (an error).
pub const MISSING_RETURN: IssueType = IssueType {
    id: "missing-return",
    severity: Severity::Warning, // TODO: is this right?
    category: "correctness",
    summary: "TODO: one line, shown in `qed checkers list`",
    default_on: true,
};

#[derive(Default)]
pub struct MissingReturn;

impl Checker for MissingReturn {
    const NAME: &'static str = "missing-return";

    /// TODO: which one is honest? If this checker is silent, what have you
    /// promised? Read the four variants' doc comments before choosing.
    const SOUNDNESS: Soundness = Soundness::Heuristic;

    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[MISSING_RETURN];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // TODO
        //
        // 1. Decide whether this procedure can have the defect at all.
        // 2. Work out which nodes are reachable.
        // 3. Report the ones that are reachable *and* end in `unreachable`.
        //
        // `report` below builds the finding once you know where it is.
        let _ = (proc, log);
        todo!("exercise 1")
    }
}

/// Build the finding. Given, so that the exercise stays about the analysis.
///
/// Note what it does *not* do yet: no trace, no approximations. Adding those is
/// part of productizing it later — see `crates/qed-checkers/src/null_deref.rs`
/// for what a finished one carries.
#[allow(dead_code)]
fn report(proc: &Procdesc, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        MissingReturn::NAME,
        MISSING_RETURN,
        proc.name(),
        at,
        format!(
            "control reaches the end of `{}` without returning a value",
            proc.name()
        ),
        <MissingReturn as Checker>::SOUNDNESS,
    ));
}
