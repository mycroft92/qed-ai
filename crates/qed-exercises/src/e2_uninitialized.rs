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

use qed_ir::Procdesc;
use qed_report::{IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const UNINITIALIZED_READ: IssueType = IssueType {
    id: "uninitialized-read",
    severity: Severity::Error, // TODO: defend this, or change it
    category: "correctness",
    summary: "TODO",
    default_on: true,
};

/// TODO: the abstract state.
///
/// Write it as a type alias, the way `liveness::Live` is. If you cannot name
/// it in one line, the specification in step 1 is not finished yet.
pub type Assigned = ();

#[derive(Default)]
pub struct UninitializedRead;

impl Checker for UninitializedRead {
    const NAME: &'static str = "uninitialized";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[UNINITIALIZED_READ];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // TODO
        //
        // The same five steps as liveness:
        //   1. pick the CFG view
        //   2. build the transfer function
        //   3. run the fixpoint
        //   4. refuse to report if it did not converge
        //   5. replay each node and report
        //
        // Step 5 is where the invariant map is per *node* and the defect is per
        // *instruction*. `liveness::report_node` shows the replay; note which
        // direction it walks and why the test comes before the step.
        let _ = (proc, log);
        todo!("exercise 2")
    }
}
