//! # Exercise 4 — a branch that always goes the same way
//!
//! ```text
//! cargo test -p qed-exercises --test e4_constant_condition
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(void) {
//!   int flag = 0;
//!   if (flag) {        // the condition is always false
//!     return 1;
//!   }
//!   return 2;
//! }
//! ```
//!
//! Usually a leftover debug switch, an inverted test, or a macro that expanded
//! to a constant. Occasionally deliberate, which is why the tests include cases
//! you must not report.
//!
//! ## What is new here
//!
//! Two things, and both are about *reuse*:
//!
//! - **You do not write a domain.** Constant propagation already exists —
//!   [`qed_absint::domains`]. Instantiate it and read its answers.
//! - **You report at a `prune`, not at a `store` or a `load`.** Up to now the
//!   defect has been at a memory operation. Here it is at a *condition*, and
//!   the interesting question is which program point's state to consult.
//!
//! Remember from [`tutorials/02`](../../../tutorials/02-writing-a-checker.md)
//! §6: there is no branch instruction. A conditional is a non-deterministic
//! jump whose successors each open with a `prune`, and `true_branch` is
//! reporting metadata with no semantic role. If you find yourself dispatching
//! on it to decide what a prune *means*, stop and re-read that section.
//!
//! ---
//!
//! ## Step 1 — specify
//!
//! 1. **Which domain, and at what precision?** Constants or intervals? Which
//!    one can decide `flag != 0` when `flag` is `0`, and does the other buy you
//!    anything here?
//!
//!    > TODO
//!
//! 2. **Which state?** A `prune` sits at the *top* of a successor node. Is the
//!    state you want the one before the node, or after the instructions before
//!    it in the same node? Say why in one sentence.
//!
//!    > TODO
//!
//! 3. **The reporting rule.** Complete it:
//!
//!    > report the prune at `i` when evaluating `cond` in the state at ______
//!    > yields ______.
//!
//!    > TODO
//!
//! 4. **Double reporting.** A source-level `if (0)` lowers to *two* prunes —
//!    `prune c` and `prune not c` — in two different nodes. Both are constant.
//!    How many findings should a reader see, and how will you arrange that?
//!
//!    > TODO
//!
//! 5. **When to stay quiet.** `while (1)` is idiomatic. `if (DEBUG)` where
//!    `DEBUG` is a compile-time constant is deliberate. `assert(0)` is a
//!    deliberate abort. Which of these can you even distinguish in the IR, and
//!    what does [`PruneKind`](qed_ir::PruneKind) give you?
//!
//!    > TODO
//!
//! ## Hints
//!
//! <details>
//!
//! 1. `PruneKind` distinguishes `If`, `While`, `For`, `Switch`, `Boolean`,
//!    `ExceptionHandler`. A `while` whose condition is constantly true is a
//!    deliberate loop; an `if` whose condition is constant is usually a bug.
//! 2. A short-circuit `&&` lowers to prunes of kind `Boolean`. Those are
//!    compiler-generated control flow, not something the programmer wrote, and
//!    reporting them is noise.
//! 3. The state to evaluate the condition in is the state on entry to the node
//!    the prune opens — the prune is the first instruction, so nothing in that
//!    node has run yet.
//! 4. Reporting only when `true_branch` is true halves the duplicates, but
//!    think about whether that is the *reason* to do it or a coincidence that
//!    happens to work.
//!
//! </details>

use qed_ir::Procdesc;
use qed_report::{IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const CONSTANT_CONDITION: IssueType = IssueType {
    id: "constant-condition",
    severity: Severity::Warning,
    category: "correctness",
    summary: "TODO",
    default_on: true,
};

#[derive(Default)]
pub struct ConstantCondition;

impl Checker for ConstantCondition {
    const NAME: &'static str = "constant-condition";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[CONSTANT_CONDITION];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // TODO
        //
        // `ScalarAnalysis::<Forward, Constant>::new(proc)` gives you the
        // analysis; run it, then walk the nodes looking for prunes.
        let _ = (proc, log);
        todo!("exercise 4")
    }
}
