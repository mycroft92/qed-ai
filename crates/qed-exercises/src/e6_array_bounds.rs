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

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::Lifted;
use qed_absint::domains::intervals::Interval;
use qed_absint::domains::scalar::ScalarAnalysis;
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{Exp, Instr, Loc, Procdesc, Ty, TyKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const ARRAY_BOUNDS: IssueType = IssueType {
    id: "array-out-of-bounds",
    severity: Severity::P1,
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
        // --- given: plumbing ------------------------------------------------
        let analysis = ScalarAnalysis::<Forward, Interval>::new(proc);
        let cfg = Forward::new(proc);
        let invariants = fixpoint::analyze(&analysis, &cfg);
        if !invariants.converged() {
            return;
        }

        for node in cfg.nodes() {
            let Some(Lifted::Value(entry)) = invariants.pre(node) else {
                continue;
            };
            let mut state = Lifted::Value(entry.clone());
            for (index, instr) in cfg.instrs(node).into_iter().enumerate() {
                if let Lifted::Value(current) = &state {
                    for (index_exp, length, at) in indexings_in(instr) {
                        let value = analysis.eval(&current.first, &index_exp);
                        if out_of_bounds(&value, length) {
                            report(proc, at, log);
                        }
                    }
                }
                state = analysis.exec_instr(state, &cfg, node, index, instr);
            }
        }
    }
}

// ---------------------------------------------------------------- your turn

/// TODO — the reporting rule.
///
/// `index` is the subscript's interval; `length` is the array's static length.
///
/// Two ways to be out of bounds, and the same certain-versus-possible choice as
/// exercise 5:
///
/// ```text
///   certain:   hi < 0  ∨  lo ≥ length
///   possible:  lo < 0  ∨  hi ≥ length
/// ```
///
/// `Interval::bounds()` returns `Option<(Bound, Bound)>`; `Bound` is where an
/// infinite end shows up, and an infinite end is exactly the case the ignored
/// tests are about.
fn out_of_bounds(index: &Interval, length: i128) -> bool {
    let _ = (index, length);
    todo!("exercise 6: the reporting rule")
}

// --- given: plumbing --------------------------------------------------------

/// Every array subscript in an instruction, with the length of the array it
/// indexes and where it is.
///
/// Only subscripts whose base has a **statically known** array length are
/// returned. A pointer carries no length, so nothing can be said about `p[i]` —
/// that is question 5, and it is a property of C rather than of this analysis.
fn indexings_in(instr: &Instr) -> Vec<(Exp, i128, Loc)> {
    let (exps, loc): (Vec<&Exp>, Loc) = match instr {
        Instr::Load { exp, loc, .. } => (vec![exp], *loc),
        Instr::Store { lhs, rhs, loc, .. } => (vec![lhs, rhs], *loc),
        Instr::Prune { cond, loc, .. } => (vec![cond], *loc),
        Instr::Call {
            callee, args, loc, ..
        } => (
            std::iter::once(callee)
                .chain(args.iter().map(|(arg, _)| arg))
                .collect(),
            *loc,
        ),
        Instr::Metadata { .. } => (Vec::new(), Loc::UNKNOWN),
    };

    let mut out = Vec::new();
    for exp in exps {
        collect_indexings(exp, loc, &mut out);
    }
    out
}

fn collect_indexings(exp: &Exp, loc: Loc, out: &mut Vec<(Exp, i128, Loc)>) {
    match exp {
        Exp::Lindex(base, index) => {
            if let Some(length) = static_length(base) {
                out.push(((**index).clone(), length, loc));
            }
            collect_indexings(base, loc, out);
            collect_indexings(index, loc, out);
        }
        Exp::BinOp(_, lhs, rhs) => {
            collect_indexings(lhs, loc, out);
            collect_indexings(rhs, loc, out);
        }
        Exp::UnOp(_, inner) | Exp::Cast(_, inner) | Exp::Exn(inner) => {
            collect_indexings(inner, loc, out)
        }
        Exp::Lfield(base, _, _) => collect_indexings(base, loc, out),
        _ => {}
    }
}

/// The static length of the array `base` denotes, if it has one.
fn static_length(base: &Exp) -> Option<i128> {
    let ty: Ty = match base {
        Exp::Lvar(pvar) => pvar_type(*pvar)?,
        _ => return None,
    };
    match ty.kind() {
        TyKind::Array { len: Some(len), .. } => Some(*len as i128),
        _ => None,
    }
}

/// The declared type of a variable is on the procedure, not on the expression,
/// so this needs threading through. Left as a `todo!` on purpose: working out
/// *where* a type lives is part of question 1.
fn pvar_type(_pvar: qed_ir::Pvar) -> Option<Ty> {
    todo!("exercise 6: where does a variable's declared type live?")
}

fn report(proc: &Procdesc, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        ArrayBounds::NAME,
        ARRAY_BOUNDS,
        proc.name(),
        at,
        "this index can be outside the array".to_string(),
        <ArrayBounds as Checker>::SOUNDNESS,
    ));
}
