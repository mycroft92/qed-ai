//! A parameter whose value the procedure never reads.
//!
//! ```c
//! int f(int used, int ignored) {   // the caller's `ignored` goes nowhere
//!   return used;
//! }
//! ```
//!
//! # The whole checker is one set membership
//!
//! ```text
//! unused(v)  ⟺  v ∉ LiveIn(entry(p))
//! ```
//!
//! [`live_in`] already computes that map, so there is no domain here and no
//! transfer function — this is liveness asked at one node. That is worth
//! saying plainly because it is the common case: **most checkers are an
//! existing analysis plus a different question asked of the invariant map.** A
//! new checker that starts by writing a new domain should first be asked
//! whether one already computes the facts.
//!
//! # Which end of the entry node
//!
//! `LiveIn(entry)`, not `LiveOut(entry)`, and the difference is the whole
//! correctness of the check:
//!
//! ```c
//! void f(int p) { p = 1; g(&p); }
//! ```
//!
//! `g` reads the storage, so `p` is live *out* of the entry node. But the
//! value the **caller passed** is overwritten by `p = 1` before anything reads
//! it, and that value is what this checker is about. `LiveIn` says so. A
//! checker built on the other one passes its tests for the wrong reason —
//! `bug_summaries/001` is the same confusion in the dead-store checker.
//!
//! # Soundness
//!
//! Inherited, exactly. `live_in` over-approximates: it may claim a variable is
//! live when no execution reads it. So `v ∉ LiveIn` implies `v` is genuinely
//! never read — every finding is real — and the ones missed are the price of
//! the approximation. `Sound` here means what it means for liveness.
//!
//! # Why it is off by default
//!
//! An unused parameter is frequently deliberate: interface conformance, a
//! callback signature, a virtual override, a parameter kept for symmetry with
//! its siblings. Reporting it unasked would bury the findings that indicate a
//! defect under ones that indicate a design.
//!
//! That is a product judgement rather than a soundness one, and it is the kind
//! that decides whether a checker survives contact with a real codebase. Run
//! it with `--checkers unused-parameter` when the question is being asked.

use qed_ir::{Procdesc, Pvar, PvarKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use tracing::{debug, debug_span, trace};

use crate::Checker;
use crate::liveness::live_in;

pub const UNUSED_PARAMETER: IssueType = IssueType {
    id: "unused-parameter",
    severity: Severity::P3,
    category: "maintainability",
    summary: "a parameter's value is never read",
    // See the module docs: usually deliberate, so it fires only when asked for.
    default_on: false,
};

#[derive(Default)]
pub struct UnusedParameter;

impl Checker for UnusedParameter {
    const NAME: &'static str = "unused-parameter";
    const SOUNDNESS: Soundness = Soundness::Sound;
    const SUMMARY: &'static str = "finds parameters whose value is never read";
    const ISSUE_TYPES: &'static [IssueType] = &[UNUSED_PARAMETER];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("unused-parameter", procedure = %proc.name());
        let _entered = span.enter();

        if proc.attrs.formals.is_empty() {
            return;
        }

        // `None` means liveness did not converge. Reporting anyway would be
        // reporting on a guess, and a *not*-in-set test on a guess is the
        // direction that invents findings rather than missing them.
        let Some(live) = live_in(proc) else {
            debug!("liveness did not converge; not reporting");
            return;
        };
        let Some(entry) = live.get(&proc.start()) else {
            debug!("no live set at the entry node; not reporting");
            return;
        };

        for (pvar, _) in &proc.attrs.formals {
            if !is_parameter(*pvar) {
                continue;
            }
            if is_live(entry, *pvar) {
                continue;
            }
            trace!(parameter = %pvar.name, "never read");
            log.report(Issue::new(
                Self::NAME,
                UNUSED_PARAMETER,
                proc.name(),
                proc.attrs.loc,
                format!("the value passed as `{}` is never read", pvar.name),
                Self::SOUNDNESS,
            ));
        }
    }
}

/// Only actual parameters. `formals` is where a frontend records the calling
/// convention, and a lowering that puts `this` or a captured variable there
/// would otherwise be reported as a parameter the author could delete.
fn is_parameter(pvar: Pvar) -> bool {
    pvar.kind == PvarKind::Formal
}

/// Whether the entry live set admits `pvar`.
///
/// Bottom is the unreachable state, not the empty set — a procedure whose entry
/// is unreachable tells us nothing about its parameters, so nothing is
/// reported. See `qed-absint/bug_summaries/001`.
fn is_live(entry: &crate::liveness::Live, pvar: Pvar) -> bool {
    match entry {
        qed_absint::Lifted::Bottom => true,
        qed_absint::Lifted::Value(set) => set.contains(&pvar),
    }
}
