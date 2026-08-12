//! A branch condition that can only go one way.
//!
//! ```c
//! if (x != 0) {
//!   if (x == 0) { ... }   // never runs
//! }
//! ```
//!
//! Either the guard is redundant or the code behind it is dead. Both are worth
//! knowing, and the second is usually a bug: it is the shape a mistyped
//! comparison, a stale refactor, or a misunderstood invariant leaves behind.
//!
//! # The specification
//!
//! For a `prune` at `i` with condition `c`:
//!
//! ```text
//! constant(i)  ⟺  ∃ b ∈ {0,1} . ∀ σ ∈ γ(In(i)) . (⟦c⟧σ ≠ 0) = b
//! ```
//!
//! The condition has the same truth value in every state that can reach it.
//! `In(i)` over-approximates the reachable states, so a condition constant over
//! `γ(In(i))` is constant over the states that actually occur — **the
//! approximation loses findings rather than inventing them**, which is the
//! direction to be wrong in.
//!
//! # Where the specification stops and judgement starts
//!
//! Three kinds of prune satisfy it and are not defects.
//!
//! **`while (1)`.** Constant by construction, and deliberate. The rule that
//! excludes it is not "skip loops" but: report only when the *analysis*
//! discovered the constancy. A condition that is a literal in the source says
//! what it does, and the reader already knows.
//!
//! **`&&` and `||`.** Short circuits lower to prunes nobody wrote —
//! `PruneKind::Boolean` — and `f() || g()` where the analysis pins `f()`
//! reports control flow the programmer never sees. Excluded.
//!
//! **Exception-handler entry.** Not a condition the source expresses either.
//!
//! `PruneKind` is in the IR precisely so a checker can make this distinction,
//! and making it is as much of the work as the analysis.
//!
//! # Why the merged analysis
//!
//! This runs the ordinary [`ScalarAnalysis`], not the disjunctive one. Keeping
//! paths apart would find strictly more constant conditions, but a merged state
//! is an over-approximation, so everything it *does* find is still constant on
//! every path — and a report that says "this is always true" is much easier to
//! act on when it did not depend on a disjunct budget that may have saturated.
//!
//! The interesting cases survive anyway, because [`Intervals`] can carry a
//! disequality: after `if (x != 0)`, `x` is `[-∞,-1] ∪ [1,+∞]` in the merged
//! state, and the inner `x == 0` is decided.
//!
//! # Soundness
//!
//! `Heuristic`. The domain over-approximates in the direction that loses
//! findings, but it is still an abstraction of a single procedure: a caller
//! that only ever passes `1` makes a condition constant in fact and not in this
//! analysis, and the reverse — a value the analysis pins that a caller could
//! change — is what preconditions will fix. Until summaries carry them, a
//! finding here is about this procedure's own reasoning.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::Lifted;
use qed_absint::domains::interval_set::Intervals;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarValue};
use qed_absint::transfer::TransferFunctions;
use qed_absint::{AbstractDomain, fixpoint};
use qed_ir::{Exp, Instr, PruneKind};
use qed_ir::{Procdesc};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use tracing::{debug, debug_span, trace};

use crate::Checker;

pub const CONSTANT_CONDITION: IssueType = IssueType {
    id: "constant-condition",
    severity: Severity::P2,
    category: "correctness",
    summary: "a branch condition always has the same value",
    default_on: true,
};

type Analysis<'a> = ScalarAnalysis<Forward<'a>, Intervals>;

#[derive(Default)]
pub struct ConstantCondition;

impl Checker for ConstantCondition {
    const NAME: &'static str = "constant-condition";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "finds branch conditions that can only go one way";
    const ISSUE_TYPES: &'static [IssueType] = &[CONSTANT_CONDITION];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("constant-condition", procedure = %proc.name());
        let _entered = span.enter();

        let analysis: Analysis<'_> = ScalarAnalysis::new(proc);
        let cfg = Forward::new(proc);
        let invariants = fixpoint::analyze(&analysis, &cfg);
        if !invariants.converged() {
            debug!("did not converge; not reporting");
            return;
        }

        for node in cfg.nodes() {
            let Some(entry) = invariants.pre(node) else {
                continue;
            };
            if entry.is_bottom() {
                continue; // unreachable: its conditions are not facts about the program
            }

            // Replay the node. A prune is usually the first instruction, but a
            // node may hold several, and the state each one sees is the state
            // its predecessors left.
            let mut state = entry.clone();
            for (index, instr) in cfg.instrs(node).iter().enumerate() {
                if let Instr::Prune {
                    cond,
                    true_branch,
                    kind,
                    loc,
                } = instr
                    && let Lifted::Value(pair) = &state
                    && reportable(*kind, cond)
                    && let Some(verdict) = decide(&analysis, &pair.first, cond)
                {
                    trace!(?cond, verdict, "condition is constant");
                    // The message is about the *condition*, not the arm. Both
                    // arms of one `if` are separate prunes at the same source
                    // location, and they agree about the condition — so saying
                    // it this way lets the log's deduplication fold them into
                    // the one finding a reader expects, rather than reporting
                    // "always taken" and "never taken" for the same line.
                    let _ = true_branch;
                    log.report(Issue::new(
                        Self::NAME,
                        CONSTANT_CONDITION,
                        proc.name(),
                        *loc,
                        format!(
                            "this condition is always {}",
                            if verdict { "true" } else { "false" }
                        ),
                        Self::SOUNDNESS,
                    ));
                }
                state = analysis.exec_instr(state, &cfg, node, index, instr);
            }
        }
    }
}

/// Whether a prune of this kind, on this condition, is one a programmer wrote
/// and could act on. See the module docs.
fn reportable(kind: PruneKind, cond: &Exp) -> bool {
    if matches!(kind, PruneKind::Boolean | PruneKind::ExceptionHandler) {
        return false;
    }
    // A literal condition is not a discovery. `while (1)` and `if (0)` say what
    // they do, and the analysis contributed nothing.
    !is_literal(cond)
}

/// Whether the condition is constant in the source rather than in the analysis.
fn is_literal(exp: &Exp) -> bool {
    match exp {
        Exp::Const(_) => true,
        Exp::UnOp(_, inner) | Exp::Cast(_, inner) => is_literal(inner),
        Exp::BinOp(_, lhs, rhs) => is_literal(lhs) && is_literal(rhs),
        _ => false,
    }
}

/// `Some(true)` when the condition holds in every state that reaches it,
/// `Some(false)` when it holds in none, `None` when the analysis cannot say.
fn decide(analysis: &Analysis<'_>, env: &qed_absint::domains::scalar::ScalarEnv<Intervals>, cond: &Exp) -> Option<bool> {
    let value = analysis.eval(env, cond);
    if value.is_bottom() {
        return None; // no states reach it; not a claim about the condition
    }
    match (value.may_be(0), value.may_be_nonzero()) {
        (false, true) => Some(true),
        (true, false) => Some(false),
        _ => None,
    }
}
