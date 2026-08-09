//! # Exercise 6 — an index outside the array
//!
//! ```text
//! cargo test -p qed-exercises --test e6_array_bounds
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(void) {
//!   int a[4];
//!   return a[7];     // out of bounds
//! }
//! ```
//!
//! ## This exercise is different
//!
//! **You are meant to hit a wall.** The first half is ordinary: with intervals
//! you will catch the constant cases and several of the loop cases, and that is
//! a real checker. The second half is a set of tests you *cannot* pass with a
//! non-relational domain, marked `#[ignore]` so they do not block you.
//!
//! ```c
//! void g(int *a, int n) {          // n is the length of a
//!   for (int i = 0; i < n; i++) {
//!     a[i] = 0;                    // safe — but why?
//!   }
//! }
//! ```
//!
//! `i ∈ [0, +∞)` and `n ∈ (-∞, +∞)` after widening. Nothing in an interval
//! domain records that `i < n`, because an interval domain stores **one fact
//! per variable** and this is a fact *between* two. That is the definition of
//! non-relational, and no amount of tuning fixes it.
//!
//! Write down, once you have felt it:
//!
//! > The fact I need is ______, which the domain cannot express because ______.
//!
//! > TODO
//!
//! Then read Miné's octagon paper. It will make sense in a way it would not
//! have a week ago.
//!
//! ---
//!
//! ## Step 1 — specify
//!
//! 1. **Where is the length?** `Lindex(base, index)` gives you the index. The
//!    length is in the *type* of the base — [`TyKind`](qed_ir::TyKind) has an
//!    array variant with an optional static length. What does `None` mean, and
//!    what must you do about it?
//!
//!    > TODO
//!
//! 2. **Two ways to be out of bounds.** Negative, and past the end. Are they
//!    one issue type or two? (Consider how a reader would want to filter them.)
//!
//!    > TODO
//!
//! 3. **The reporting rule.** In terms of the index's interval `[lo, hi]` and
//!    the length `n`:
//!
//!    > report when ______
//!
//!    > TODO
//!
//! 4. **Sound or usable, again.** As in exercise 5, "may be out of bounds"
//!    reports every `a[i]` where `i` came from a parameter. What do you ship?
//!
//!    > TODO
//!
//! 5. **What a pointer is not.** `int *a` has no length in its type at all.
//!    Everything you can say about `a[i]` there is nothing. Is that a gap in
//!    the checker, in the IR, or in C?
//!
//!    > TODO
//!
//! ## Hints
//!
//! <details>
//!
//! 1. `Exp::Lindex(base, index)` — and note it can appear as the target of a
//!    store or the operand of a load, so both need walking.
//! 2. `Ty` resolves through `Tenv`; an array's element type and length are on
//!    the type, not on the expression.
//! 3. An interval `[lo, hi]` is out of bounds for length `n` when `hi >= n` or
//!    `lo < 0`. Which of those is a *may* and which is a *must*?
//! 4. For the ignored tests: the missing fact is a relation between the index
//!    and the bound. Octagons express `x - y <= c`, which is exactly the shape
//!    of `i - n <= -1`.
//!
//! </details>

use qed_ir::Procdesc;
use qed_report::{IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const ARRAY_BOUNDS: IssueType = IssueType {
    id: "array-out-of-bounds",
    severity: Severity::Error,
    category: "correctness",
    summary: "TODO",
    default_on: true,
};

#[derive(Default)]
pub struct ArrayBounds;

impl Checker for ArrayBounds {
    const NAME: &'static str = "array-bounds";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[ARRAY_BOUNDS];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // TODO
        let _ = (proc, log);
        todo!("exercise 6")
    }
}
