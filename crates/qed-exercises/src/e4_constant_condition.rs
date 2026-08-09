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

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::Lifted;
use qed_absint::domains::constants::{Constant, ConstantAnalysis};
use qed_absint::domains::scalar::ScalarEnv;
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{Exp, Instr, Loc, Procdesc, PruneKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const CONSTANT_CONDITION: IssueType = IssueType {
    id: "constant-condition",
    severity: Severity::P1,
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
        // --- given: plumbing ------------------------------------------------
        //
        // No new domain: constant propagation already exists, so this
        // instantiates it and reads its answers.
        let analysis = ConstantAnalysis::<Forward>::new(proc);
        let cfg = Forward::new(proc);
        let invariants = fixpoint::analyze(&analysis, &cfg);
        if !invariants.converged() {
            return;
        }

        for node in cfg.nodes() {
            // A `prune` is the *first* instruction of the node it opens, so the
            // state to evaluate its condition in is the state entering the
            // node — nothing in this node has run yet. That is question 2.
            let Some(Lifted::Value(entry)) = invariants.pre(node) else {
                continue;
            };
            let env = &entry.first;

            for instr in cfg.instrs(node) {
                let Instr::Prune {
                    cond,
                    true_branch,
                    kind,
                    loc,
                } = instr
                else {
                    continue;
                };
                let value = analysis.eval(env, cond);
                if let Some(always) = verdict(&value, *kind, *true_branch) {
                    report(proc, always, *loc, log);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- your turn

/// TODO — the reporting rule, and the noise filter.
///
/// `value` is the condition's abstract value in the state reaching this prune.
/// Return `Some(b)` to report that the branch always goes `b`, or `None` to
/// stay quiet.
///
/// Four decisions live in this one function:
///
///   1. When is a condition *constant*? `Constant` is `Flat<i128>`; a condition
///      is a C truth value, so zero is false and everything else is true.
///      `ScalarValue::as_constant` is the accessor.
///   2. One source-level `if` lowers to **two** prunes in two nodes, both
///      constant. A reader should see one finding. `true_branch` is how you
///      pick which — and note you are using it for *deduplication*, not to
///      decide what the prune means.
///   3. `while (1)` satisfies the specification and is not a bug. `kind` tells
///      you it is a loop.
///   4. `PruneKind::Boolean` is a `&&` / `||` short circuit, generated by the
///      frontend. Nobody wrote it.
fn verdict(value: &Constant, kind: PruneKind, true_branch: bool) -> Option<bool> {
    let _ = (value, kind, true_branch);
    todo!("exercise 4: the reporting rule")
}

// --- given: reporting -------------------------------------------------------

fn report(proc: &Procdesc, always: bool, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        ConstantCondition::NAME,
        CONSTANT_CONDITION,
        proc.name(),
        at,
        format!(
            "this condition is always {}, so the branch never varies",
            if always { "true" } else { "false" }
        ),
        <ConstantCondition as Checker>::SOUNDNESS,
    ));
}

/// Handy while writing `verdict`: `env` maps places to values, and
/// `analysis.eval(env, exp)` folds an expression through it. Kept as a
/// reminder of the two types involved.
#[allow(dead_code)]
fn evaluate(analysis: &ConstantAnalysis<Forward>, env: &ScalarEnv<Constant>, exp: &Exp) -> Constant {
    analysis.eval(env, exp)
}
