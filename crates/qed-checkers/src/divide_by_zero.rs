//! Division by a divisor that can be zero.
//!
//! ```c
//! int f(int n) {
//!   int d = 0;
//!   if (n > 0) { d = n; }
//!   return 100 / d;     // zero when n <= 0
//! }
//! ```
//!
//! # The first checker that needs the engine to keep paths apart
//!
//! Liveness and `uninitialized` reason about *which variables*; this one
//! reasons about *what value*, and that is where merging at a join starts
//! costing real answers:
//!
//! ```c
//! if (c) { d = 1; } else { d = 2; }
//! return 100 / d;      // safe
//! ```
//!
//! A single merged state has to say `d = ⊤` — the flat domain has no element
//! for "1 or 2" — and ⊤ may be zero, so a merged analysis reports. Kept apart,
//! each alternative still knows exactly what its path stored, and neither is
//! zero.
//!
//! So this runs under [`Disjunctive`], and that is not a tuning choice: without
//! it the checker fires on most branches that assign a divisor, which is most
//! code that divides.
//!
//! # Two verdicts, as in `uninitialized`
//!
//! | | Meaning | Reported as |
//! |---|---|---|
//! | every alternative has divisor `= 0` | it is always zero | [`DIVIDE_BY_ZERO`] |
//! | some alternative *may* be zero | depends which path runs | [`MAYBE_DIVIDE_BY_ZERO`] |
//!
//! Both are `P1`: dividing by zero is undefined behaviour whichever it turns
//! out to be. They differ in [`Soundness`], which the report sorts on, so the
//! findings worth acting on come first without severity having to encode
//! confidence.
//!
//! # Why the value domain has holes in it
//!
//! The divisor domain is [`Intervals`] — a union of disjoint ranges — rather
//! than a single interval, and that is not a refinement either. `if (d != 0)`
//! is *the* way C guards a division, and `⊤ ∖ {0}` is not an interval, so a
//! convex domain refines nothing at the guard and the division that follows
//! still looks unsafe:
//!
//! ```c
//! if (d != 0) { return 100 / d; }   // understood; was reported before
//! ```
//!
//! With holes the guard lands as `[-∞,-1] ∪ [1,+∞]`, and the division asks a
//! question the value can answer. Ordered guards worked either way —
//! `if (d > 0)` narrows to `[1, +∞)`, which is convex — as did `!= 0` when
//! zero sat at an endpoint. It was the unbounded case, the common one, that
//! failed.
//!
//! Note that this is a *value* budget, separate from the path budget below.
//! Splitting the path at every disequality would have spent the alternatives
//! this checker needs for its other precision on a fact about one variable.
//!
//! # Soundness
//!
//! Neither verdict is `Sound`, for two reasons worth stating.
//!
//! The domain **over**-approximates, so a divisor the analysis cannot bound
//! reads as ⊤ and "may be zero" — that direction produces false positives, and
//! it is why the `maybe` bucket exists rather than being merged into the
//! definite one.
//!
//! Past the disjunct bound alternatives are joined, so a program with more
//! branching than [`Effort`] allows degrades to the merged analysis and its
//! precision. A finding that was decided after saturation says so.
//!
//! # Latent and manifest
//!
//! A division by a *parameter* is not wrong where it is:
//!
//! ```c
//! int f(int n) { return 100 / n; }   // wrong only for a caller that passes 0
//! ```
//!
//! So it is not reported there. The checker analyzes the procedure again for each
//! integer formal, holding that formal at zero on entry; a division that is
//! worse under the seed than without it depends on that formal, and the
//! procedure's [`DivideSummary`] records the formal and the division. A caller
//! that passes zero gets the finding, at the call, with the division as the last
//! step of the trace; a caller that passes its own parameter passes the
//! requirement up. A division whose divisor is unknown for any other reason (a
//! call result) is still reported where it is, as a maybe.
//!
//! `maybe-divide-by-zero` stays off by default: a caller that passes a value
//! nothing is known about, other than its own parameter, is a possibility, not a
//! finding. [`DIVIDE_BY_ZERO`], which requires the divisor to be *definitely*
//! zero, stays on.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::{Disjuncts, Effort, Lifted, Pair};
use qed_absint::domains::interval_set::Intervals;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarEnv};
use qed_absint::transfer::Disjunctive;
use qed_absint::domains::scalar::{LoadLinks, ScalarValue};
use qed_absint::{AbstractDomain, Replay, fixpoint};
use qed_ir::{BinOp, Const, Exp, Instr, Loc, Procdesc, Procname};
use qed_report::{Approximation, Issue, IssueLog, IssueType, Severity, Soundness, TraceStep};
use qed_summaries::{ProcId, SummaryKind, SummaryStore};
use serde::{Deserialize, Serialize};
use tracing::{debug, debug_span, trace};

use crate::Checker;
use crate::latent::Site;

/// Every path that reaches here divides by zero.
pub const DIVIDE_BY_ZERO: IssueType = IssueType {
    id: "divide-by-zero",
    severity: Severity::P1,
    category: "correctness",
    summary: "the divisor here is always zero",
    default_on: true,
};

/// Some path reaching here divides by zero, and the analysis cannot rule it
/// out.
pub const MAYBE_DIVIDE_BY_ZERO: IssueType = IssueType {
    id: "maybe-divide-by-zero",
    severity: Severity::P1,
    category: "correctness",
    summary: "the divisor here can be zero",
    // Off by default until it has been measured on real corpora. Guarded code
    // is understood now that the value domain carries disequalities, but an
    // unconstrained divisor still reads as "may be zero" — see the module docs
    // — and how much of that is noise is a question findings baselines answer,
    // not one this comment should guess at.
    default_on: false,
};

/// How many alternatives to keep. `Low` separates a couple of nested
/// conditionals, which is where the false positives this checker would
/// otherwise produce come from.
const BOUND: usize = Effort::LOW;

type Analysis<'a> = Disjunctive<ScalarAnalysis<Forward<'a>, Intervals>, BOUND>;
type State = Disjuncts<Lifted<Pair<ScalarEnv<Intervals>, LoadLinks>>, BOUND>;

/// What a procedure leaves for its callers: the formals that, passed as zero,
/// make it divide by zero.
///
/// Each is a **latent** defect. It is not reported where the division is, since
/// there the divisor is just an unknown parameter; it is reported at a caller
/// that passes zero, where it becomes **manifest**, with the division as the
/// last step of the trace.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct DivideSummary {
    pub requires: Vec<Requirement>,
}

/// One formal that must not be zero, and why.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Requirement {
    /// Position among the callee's formals.
    pub formal: u32,
    /// Where the zero ends up divided by.
    pub at: Site,
    /// When the zero is passed on to another procedure rather than divided by
    /// here, that procedure.
    pub through: Option<String>,
}

#[derive(Default)]
pub struct DivideByZero;

impl SummaryKind for DivideByZero {
    const NAME: &'static str = "divide-by-zero";
    type Summary = DivideSummary;
}

impl Checker for DivideByZero {
    const NAME: &'static str = "divide-by-zero";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "finds divisions whose divisor can be zero";
    const ISSUE_TYPES: &'static [IssueType] = &[DIVIDE_BY_ZERO, MAYBE_DIVIDE_BY_ZERO];

    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("divide-by-zero", procedure = %proc.name());
        let _entered = span.enter();

        let Some(base) = scan(proc, summaries, None) else {
            debug!("did not converge; not reporting");
            return;
        };

        // What would happen if a caller passed zero for each integer formal?
        // A site that gets *worse* under that seed depends on the formal, and
        // is a requirement of this procedure instead of a finding in it.
        let mut requires: Vec<Requirement> = Vec::new();
        let mut explained: Vec<Key> = Vec::new();
        for (index, (pvar, ty)) in proc.attrs.formals.iter().enumerate() {
            if !matches!(ty.kind(), qed_ir::TyKind::Int(_)) {
                continue;
            }
            let Some(seeded) = scan(proc, summaries, Some(*pvar)) else {
                continue;
            };
            let mut found = false;
            for hit in &seeded {
                let before = base.iter().find(|b| b.key == hit.key).map_or(0, |b| b.strength());
                if hit.strength() <= before {
                    continue;
                }
                explained.push(hit.key);
                if !found {
                    found = true;
                    requires.push(Requirement {
                        formal: index as u32,
                        at: Site::of(hit.at),
                        through: hit.callee.map(|callee| callee.name.as_str().to_string()),
                    });
                }
            }
        }

        let summary = DivideSummary { requires };
        let id = ProcId::of(proc.name());
        if summaries.get::<DivideByZero>(&id).as_deref() != Some(&summary) {
            summaries.put::<DivideByZero>(id, summary);
        }

        for hit in &base {
            match (hit.verdict, hit.callee) {
                // Zero on every path: a defect here, whatever the callers do.
                (Verdict::Always, None) => report(proc, hit, log),
                (Verdict::Always, Some(_)) => report(proc, hit, log),
                // Possibly zero. If the value comes from a parameter, the
                // callers decide, and the report goes to one that passes zero.
                (Verdict::Sometimes, _) if explained.contains(&hit.key) => {}
                (Verdict::Sometimes, _) => report(proc, hit, log),
            }
        }
    }
}

/// Where in a procedure: a node and an index, the terminator counting as one
/// past the instructions.
type Key = (qed_ir::NodeId, usize);

/// A place where a divisor, or an argument a callee divides by, can be zero.
struct Hit {
    key: Key,
    at: Loc,
    verdict: Verdict,
    state_saturated: bool,
    /// Set when this is a call passing zero to a callee that divides by it.
    callee: Option<Procname>,
    requirement: Option<Requirement>,
}

impl Hit {
    fn strength(&self) -> u8 {
        match self.verdict {
            Verdict::Sometimes => 1,
            Verdict::Always => 2,
        }
    }
}

/// Every site in `proc` whose divisor can be zero, with `seed` (a formal) held
/// at zero on entry when given. `None` if the analysis did not converge.
fn scan(proc: &Procdesc, summaries: &SummaryStore, seed: Option<qed_ir::Pvar>) -> Option<Vec<Hit>> {
    let mut inner = ScalarAnalysis::new(proc);
    if let Some(pvar) = seed {
        inner = inner.with_seed(pvar, Intervals::constant(0));
    }
    let analysis: Analysis<'_> = Disjunctive::new(inner);
    let cfg = Forward::new(proc);
    let invariants = fixpoint::analyze(&analysis, &cfg);
    if !invariants.converged() {
        return None;
    }

    let mut hits = Vec::new();
    for node in cfg.nodes() {
        let Some(entry) = invariants.pre(node) else {
            continue;
        };
        if entry.is_bottom() {
            continue; // unreachable
        }

        // Replayed: a `prune` earlier in the node may already have refuted
        // the alternative a later division would have been judged against.
        let replay: Replay<'_, State> = Replay::of(&analysis, &cfg, node, entry.clone());
        for (index, step) in replay.steps().enumerate() {
            for (divisor, at) in divisions_in(step.instr) {
                if let Some(verdict) = verdict_for(&analysis, &step.pre, &divisor) {
                    trace!(?divisor, ?verdict, "divisor can be zero");
                    hits.push(Hit {
                        key: (node, index),
                        at,
                        verdict,
                        state_saturated: step.pre.saturated(),
                        callee: None,
                        requirement: None,
                    });
                }
            }
            // A call that passes a callee the zero it divides by.
            if let Instr::Call {
                callee: Exp::Const(Const::Fun(name)),
                args,
                loc,
                ..
            } = step.instr
                && let Some(summary) = summaries.get::<DivideByZero>(&ProcId::of(*name))
            {
                for requirement in &summary.requires {
                    let Some((arg, _)) = args.get(requirement.formal as usize) else {
                        continue;
                    };
                    if let Some(verdict) = verdict_for(&analysis, &step.pre, arg) {
                        hits.push(Hit {
                            key: (node, index),
                            at: *loc,
                            verdict,
                            state_saturated: step.pre.saturated(),
                            callee: Some(*name),
                            requirement: Some(requirement.clone()),
                        });
                    }
                }
            }
        }

        // The terminator too. `return a / b` puts the division in
        // `Terminator::Ret`, not in any instruction — and a checker that
        // walks only instructions is silent on the commonest shape there
        // is, without anything indicating it looked.
        let after = replay.after();
        for (divisor, at) in divisions_in_terminator(proc, node) {
            if let Some(verdict) = verdict_for(&analysis, after, &divisor) {
                trace!(?divisor, ?verdict, "divisor can be zero");
                hits.push(Hit {
                    key: (node, usize::MAX),
                    at,
                    verdict,
                    state_saturated: after.saturated(),
                    callee: None,
                    requirement: None,
                });
            }
        }
    }
    Some(hits)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
    /// Zero in every alternative that reaches here.
    Always,
    /// Zero in at least one, and not ruled out.
    Sometimes,
}

/// Is this divisor zero, or possibly zero, in the states that reach it?
///
/// Asked of every alternative separately, which is the point: a divisor that is
/// `1` on one path and `2` on another is never zero, and only a merged state
/// would have to say otherwise.
fn verdict_for(analysis: &Analysis<'_>, state: &State, divisor: &Exp) -> Option<Verdict> {
    let mut any_may_be_zero = false;
    let mut all_are_zero = true;
    let mut alternatives = 0;

    for alternative in state.iter() {
        let Lifted::Value(pair) = alternative else {
            continue; // refuted; it reaches nothing
        };
        alternatives += 1;
        let value = analysis.inner().eval(&pair.first, divisor);
        if value.may_be(0) {
            any_may_be_zero = true;
        }
        if value.as_constant() != Some(0) {
            all_are_zero = false;
        }
    }

    if alternatives == 0 || !any_may_be_zero {
        return None;
    }
    Some(if all_are_zero {
        Verdict::Always
    } else {
        Verdict::Sometimes
    })
}

fn report(proc: &Procdesc, hit: &Hit, log: &mut IssueLog) {
    let at = hit.at;
    let (issue_type, message) = match (hit.verdict, hit.callee) {
        (Verdict::Always, None) => (
            DIVIDE_BY_ZERO,
            "the divisor here is zero on every path that reaches it".to_string(),
        ),
        (Verdict::Always, Some(callee)) => (
            DIVIDE_BY_ZERO,
            format!(
                "this call passes zero to `{}`, which divides by it",
                callee.name.as_str()
            ),
        ),
        (Verdict::Sometimes, None) => (
            MAYBE_DIVIDE_BY_ZERO,
            "the divisor here can be zero".to_string(),
        ),
        (Verdict::Sometimes, Some(callee)) => (
            MAYBE_DIVIDE_BY_ZERO,
            format!(
                "this call can pass zero to `{}`, which divides by it",
                callee.name.as_str()
            ),
        ),
    };

    let mut approximations = Vec::new();
    if hit.state_saturated {
        // Past the bound alternatives were merged, so this verdict was reached
        // by something closer to the merged analysis than the disjunctive one.
        // A reader deciding whether to believe it should know which.
        approximations.push(Approximation::WidenedLoop { at });
    }

    let mut issue = Issue::new(
        <DivideByZero as Checker>::NAME,
        issue_type,
        proc.name(),
        at,
        message,
        <DivideByZero as Checker>::SOUNDNESS,
    )
    .with_approximations(approximations);

    // Where the zero ends up: the callee's own division, so a reader sees the
    // whole path without opening the callee.
    if let (Some(callee), Some(requirement)) = (hit.callee, &hit.requirement) {
        let how = match &requirement.through {
            Some(next) => format!("passes it on to `{next}`"),
            None => "divides by it here".to_string(),
        };
        issue = issue.with_trace(vec![
            TraceStep::new(at, proc.name(), format!("zero is passed to `{}` here", callee.name.as_str())),
            TraceStep::new(requirement.at.loc(), callee, format!("`{}` {how}", callee.name.as_str())),
        ]);
    }
    log.report(issue);
}

// -------------------------------------------------------------- finding them

/// Every divisor in an instruction, with where it is.
///
/// Division is nested inside expressions rather than being its own
/// instruction, so this is a whole-tree walk. `%` is included: `a % 0` is the
/// same undefined behaviour as `a / 0`, from the same cause, and splitting them
/// into two issue types would make a reader triage the same bug twice.
fn divisions_in(instr: &Instr) -> Vec<(Exp, Loc)> {
    let loc = instr.loc();
    let mut out = Vec::new();
    instr.visit_subexps(&mut |exp| {
        if let Exp::BinOp(BinOp::Div | BinOp::Rem, _, rhs) = exp {
            out.push(((**rhs).clone(), loc));
        }
    });
    out
}

/// The same, for a node's terminator, anchored where a reader can find it.
fn divisions_in_terminator(proc: &Procdesc, node: qed_ir::NodeId) -> Vec<(Exp, Loc)> {
    let node = proc.node(node);
    let at = qed_report::node_anchor(node);
    let mut out = Vec::new();
    node.terminator.visit_subexps(&mut |exp| {
        if let Exp::BinOp(BinOp::Div | BinOp::Rem, _, rhs) = exp {
            out.push(((**rhs).clone(), at));
        }
    });
    out
}
