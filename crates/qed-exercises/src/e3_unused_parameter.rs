//! # Exercise 3 — a parameter the procedure never reads
//!
//! ```text
//! cargo test -p qed-exercises --test e3_unused_parameter
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(int used, int ignored) {   // `ignored` is never read
//!   return used;
//! }
//! ```
//!
//! ## Why this one is short
//!
//! Because you should not write an analysis for it. The question "is this
//! formal ever read before being overwritten" is *exactly* liveness, asked at
//! one program point, and [`qed_checkers::liveness::live_in`] already answers
//! it.
//!
//! That is the lesson: **most checkers are an existing analysis plus a
//! different question asked of the invariant map.** If a new checker is making
//! you write a new domain, ask first whether one already computes the facts.
//!
//! ---
//!
//! ## Step 1 — specify
//!
//! Only three questions this time, but the first is the whole exercise.
//!
//! 1. **Which program point?** `live_in` is keyed by node. Which node, and why
//!    that one? Write out what the set at that node *means* in words.
//!
//!    > TODO
//!
//! 2. **Which variables count?** A formal is a `Pvar` with
//!    [`PvarKind::Formal`](qed_ir::PvarKind). Should a local ever be reported
//!    here? A global?
//!
//!    > TODO
//!
//! 3. **When must you stay quiet?** Three cases, at least. One is in the tests
//!    and will surprise you; find it by reading them before you start.
//!
//!    > TODO
//!
//! ## A trap worth stating up front
//!
//! ```c
//! void f(int p) { p = 1; g(&p); }
//! ```
//!
//! Is `p` used? `g` certainly reads the storage — but the *caller's argument*
//! is overwritten before `g` can see it, so the value passed in is dead. That
//! is the finding. If your answer disagrees, check which program point you
//! chose in question 1.
//!
//! This is also why `live_in` returns `LiveIn(n)` rather than `LiveOut(n)`, and
//! why the distinction is worth a paragraph in
//! [`docs/LATTICES.md`](../../../docs/LATTICES.md) §9.10: a checker built on
//! the wrong one passes its tests for the wrong reason.
//! (`crates/qed-checkers/bug_summaries/001` — it happened.)
//!
//! ## Hints
//!
//! <details>
//!
//! 1. `proc.start()` is the entry node. `live_in` is keyed by `NodeId`.
//! 2. `live_in` returns `Option`: `None` means the analysis did not converge,
//!    and reporting on a non-fixpoint is never right.
//! 3. The state is `Lifted`. `Lifted::Bottom` at the entry means the entry is
//!    unreachable, which is a different situation from "nothing is live".
//! 4. `proc.attrs.formals` is a `Vec<(Pvar, Ty)>`.
//! 5. A declaration with no body has no reads because it has no code. Should
//!    that be reported? What does `proc.attrs.is_defined` say?
//!
//! </details>

use qed_absint::combinators::{FiniteSet, Lifted};
use qed_ir::{Loc, Procdesc, Pvar};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;
use qed_checkers::liveness::live_in;

/// Note `default_on: false`. An unused parameter is frequently deliberate —
/// interface conformance, a callback signature, a virtual override — so this
/// fires only when asked for. That is a product decision, not a soundness one,
/// and it is the kind of judgement that decides whether a checker survives
/// contact with a real codebase.
pub const UNUSED_PARAMETER: IssueType = IssueType {
    id: "unused-parameter",
    severity: Severity::P1,
    category: "maintainability",
    summary: "TODO",
    default_on: false,
};

#[derive(Default)]
pub struct UnusedParameter;

impl Checker for UnusedParameter {
    const NAME: &'static str = "unused-param";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[UNUSED_PARAMETER];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // --- given: plumbing ------------------------------------------------
        //
        // `None` means liveness did not converge, and reporting on a
        // non-fixpoint is never right.
        let Some(live) = live_in(proc) else {
            return;
        };
        // `live_in` is keyed by node and holds `LiveIn(n)`. Which node answers
        // "was the caller's argument ever read?" is question 1.
        let Some(Lifted::Value(at_entry)) = live.get(&proc.start()) else {
            return; // the entry is unreachable, which is somebody else's bug
        };

        for (pvar, at) in unused_formals(proc, at_entry) {
            report(proc, pvar, at, log);
        }
    }
}

// ---------------------------------------------------------------- your turn

/// TODO — the whole exercise.
///
/// Given the live set at the procedure's entry, which formals are unused?
/// Return each with somewhere to point the finding.
///
/// Three questions to have answered before you write it:
///   - which `PvarKind`s belong here?
///   - what does membership in `at_entry` mean, and which way round is it?
///   - what location does a *parameter* have? (`proc.attrs.loc` is the
///     procedure's; there is nothing finer, and that is worth a comment.)
fn unused_formals(proc: &Procdesc, at_entry: &FiniteSet<Pvar>) -> Vec<(Pvar, Loc)> {
    let _ = (proc, at_entry);
    todo!("exercise 3")
}

// --- given: reporting -------------------------------------------------------

fn report(proc: &Procdesc, pvar: Pvar, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        UnusedParameter::NAME,
        UNUSED_PARAMETER,
        proc.name(),
        at,
        format!(
            "the argument passed as `{}` is never read by `{}`",
            pvar.name,
            proc.name()
        ),
        <UnusedParameter as Checker>::SOUNDNESS,
    ));
}
