//! # Exercise 5 — division by a value that can be zero
//!
//! ```text
//! cargo test -p qed-exercises --test e5_divide_by_zero
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(int a)          { return a / 0; }        // certain
//! int g(int a, int n)   { return a / n; }        // n could be anything
//! int h(int a)          { int n = 0; return a / n; }   // certain, one step later
//! ```
//!
//! ## What is new
//!
//! This is the first exercise where **widening actually matters**, and the
//! first where you have to make a precision-versus-noise decision that has no
//! right answer.
//!
//! ```c
//! int sum(int n) {
//!   int total = 0;
//!   for (int i = 1; i < n; i++) {
//!     total += 100 / i;      // i ∈ [1, ?]. Can it be zero?
//!   }
//!   return total;
//! }
//! ```
//!
//! `i` starts at 1 and only increases. An interval analysis that widens to
//! `[1, +∞)` keeps zero out and stays quiet. One that widens to `(-∞, +∞)`
//! reports a false positive. Same domain, same program, different widening —
//! and this is where `docs/FIXPOINT.md` §6 stops being abstract.
//!
//! ---
//!
//! ## Step 1 — specify
//!
//! 1. **Domain.** Constants or intervals? Write down a program each one gets
//!    right that the other does not.
//!
//!    > TODO
//!
//! 2. **The reporting rule, in two versions.** Write both, then choose:
//!
//!    > (a) report when the divisor's abstract value **is** exactly zero
//!    > (b) report when the divisor's abstract value **may include** zero
//!
//!    Which is sound? Which is usable? Which will you ship, and what does that
//!    make [`Soundness`](qed_report::Soundness)?
//!
//!    > TODO
//!
//! 3. **Where the divisor lives.** Division appears as
//!    `BinOp(Div | Rem, lhs, rhs)` and can be nested anywhere an expression
//!    can. Where do you look for it, and how do you evaluate `rhs` in the right
//!    state?
//!
//!    > TODO
//!
//! 4. **Prunes are your friend here.** `if (n != 0) return a / n;` is safe, and
//!    the only thing that makes it safe is the `prune` refining `n` on the way
//!    into the branch. Does the domain you picked do that? Check before
//!    assuming — `docs/LATTICES.md` §4 covers what prunes recover.
//!
//!    > TODO
//!
//! 5. **Remainder.** `a % 0` is the same defect. Is it the same *finding*?
//!
//!    > TODO
//!
//! ## Step 2 — the wall
//!
//! One test is marked `#[ignore]`. It is a program this design cannot get
//! right, included so you can see the boundary rather than read about it. Run
//! it with `--ignored`, work out *why* it fails, and write the reason down.
//! That reason is the subject of exercise 6.
//!
//! ## Hints
//!
//! <details>
//!
//! 1. `ScalarAnalysis::<Forward, Interval>::new(proc)`.
//! 2. `Interval` has `may_be(0)`. Read what it does before trusting it.
//! 3. Division appears inside expressions, not as its own instruction. You will
//!    need to walk expressions — `liveness::walk_exp` is one way to do it.
//! 4. A divisor that is a formal is unknown, which is `⊤`, which *may* be zero.
//!    If you report on "may", every `a / n` in the codebase is a finding. That
//!    is the decision in question 2, and it is why real tools ship (a).
//!
//! </details>

use qed_ir::Procdesc;
use qed_report::{IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const DIVIDE_BY_ZERO: IssueType = IssueType {
    id: "divide-by-zero",
    severity: Severity::Error,
    category: "correctness",
    summary: "TODO",
    default_on: true,
};

#[derive(Default)]
pub struct DivideByZero;

impl Checker for DivideByZero {
    const NAME: &'static str = "divide-by-zero";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[DIVIDE_BY_ZERO];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // TODO
        let _ = (proc, log);
        todo!("exercise 5")
    }
}
