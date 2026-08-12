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
//! # Why `maybe` is still off by default
//!
//! The reason has changed and shrunk. It is no longer that guarded code is
//! misread — it is that **unguarded code on an unconstrained value reports**,
//! and intraprocedurally that is most divisions by a parameter:
//!
//! ```c
//! int f(int n) { return 100 / n; }   // ⊤ may be zero, so: reported
//! ```
//!
//! Whether that is noise or a finding worth having depends on how often real
//! callers already guarantee it, which is a question about corpora rather than
//! about representation — so it waits on findings baselines over `benchmarks/`
//! rather than on another domain. [`DIVIDE_BY_ZERO`], which requires the
//! divisor to be *definitely* zero, is unaffected and stays on.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::{Disjuncts, Effort, Lifted, Pair};
use qed_absint::domains::interval_set::Intervals;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarEnv};
use qed_absint::transfer::Disjunctive;
use qed_absint::domains::scalar::{LoadLinks, ScalarValue};
use qed_absint::{AbstractDomain, fixpoint};
use qed_ir::{BinOp, Exp, Instr, Loc, Procdesc};
use qed_report::{Approximation, Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use tracing::{debug, debug_span, trace};

use crate::Checker;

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

#[derive(Default)]
pub struct DivideByZero;

impl Checker for DivideByZero {
    const NAME: &'static str = "divide-by-zero";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "finds divisions whose divisor can be zero";
    const ISSUE_TYPES: &'static [IssueType] = &[DIVIDE_BY_ZERO, MAYBE_DIVIDE_BY_ZERO];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("divide-by-zero", procedure = %proc.name());
        let _entered = span.enter();

        let analysis: Analysis<'_> = Disjunctive::new(ScalarAnalysis::new(proc));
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
                continue; // unreachable
            }

            // Replay the node: a `prune` earlier in it may already have refuted
            // the alternative a later division would have been judged against.
            let mut state: State = entry.clone();
            for (index, instr) in cfg.instrs(node).iter().enumerate() {
                for (divisor, at) in divisions_in(instr) {
                    if let Some(verdict) = verdict_for(&analysis, &state, &divisor) {
                        trace!(?divisor, ?verdict, "divisor can be zero");
                        report(proc, at, verdict, &state, log);
                    }
                }
                state = analysis_step(&analysis, state, &cfg, node, index, instr);
            }

            // The terminator too. `return a / b` puts the division in
            // `Terminator::Ret`, not in any instruction — and a checker that
            // walks only instructions is silent on the commonest shape there
            // is, without anything indicating it looked.
            for (divisor, at) in divisions_in_terminator(proc, node) {
                if let Some(verdict) = verdict_for(&analysis, &state, &divisor) {
                    trace!(?divisor, ?verdict, "divisor can be zero");
                    report(proc, at, verdict, &state, log);
                }
            }
        }
    }
}

fn analysis_step(
    analysis: &Analysis<'_>,
    state: State,
    cfg: &Forward<'_>,
    node: qed_ir::NodeId,
    index: usize,
    instr: &Instr,
) -> State {
    use qed_absint::transfer::TransferFunctions;
    analysis.exec_instr(state, cfg, node, index, instr)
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

fn report(proc: &Procdesc, at: Loc, verdict: Verdict, state: &State, log: &mut IssueLog) {
    let (issue_type, message) = match verdict {
        Verdict::Always => (
            DIVIDE_BY_ZERO,
            "the divisor here is zero on every path that reaches it".to_string(),
        ),
        Verdict::Sometimes => (
            MAYBE_DIVIDE_BY_ZERO,
            "the divisor here can be zero".to_string(),
        ),
    };

    let mut approximations = Vec::new();
    if state.saturated() {
        // Past the bound alternatives were merged, so this verdict was reached
        // by something closer to the merged analysis than the disjunctive one.
        // A reader deciding whether to believe it should know which.
        approximations.push(Approximation::WidenedLoop { at });
    }

    log.report(
        Issue::new(
            DivideByZero::NAME,
            issue_type,
            proc.name(),
            at,
            message,
            <DivideByZero as Checker>::SOUNDNESS,
        )
        .with_approximations(approximations),
    );
}

// -------------------------------------------------------------- finding them

/// Every division and remainder in an instruction, with its divisor and where
/// it is.
///
/// Division is nested inside expressions rather than being its own
/// instruction, so this walks them. `%` is included: `a % 0` is the same
/// undefined behaviour as `a / 0`, from the same cause, and splitting them
/// into two issue types would make a reader triage the same bug twice.
fn divisions_in(instr: &Instr) -> Vec<(Exp, Loc)> {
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
        collect_divisors(exp, loc, &mut out);
    }
    out
}

/// Divisions in a node's terminator, located at the node.
///
/// `Terminator` carries no location of its own, so findings anchor to the
/// node — which for a `ret` is the line the return is on.
fn divisions_in_terminator(proc: &Procdesc, node: qed_ir::NodeId) -> Vec<(Exp, Loc)> {
    let node = proc.node(node);
    let exps: Vec<&Exp> = match &node.terminator {
        qed_ir::Terminator::Ret(Some(exp)) | qed_ir::Terminator::Throw(exp) => vec![exp],
        qed_ir::Terminator::Ret(None)
        | qed_ir::Terminator::Jump(_)
        | qed_ir::Terminator::Unreachable => Vec::new(),
    };
    // `Terminator` carries no location, so anchor to the last instruction of
    // the node — the last thing written before control left it. A node whose
    // location is unknown would otherwise report at 0:0, with no source to
    // quote, which is worse than not reporting.
    let at = node
        .instrs
        .last()
        .map(|instr| match instr {
            Instr::Load { loc, .. }
            | Instr::Store { loc, .. }
            | Instr::Prune { loc, .. }
            | Instr::Call { loc, .. }
            | Instr::Metadata { loc, .. } => *loc,
        })
        .filter(|loc| !loc.is_unknown())
        .unwrap_or(node.loc);

    let mut out = Vec::new();
    for exp in exps {
        collect_divisors(exp, at, &mut out);
    }
    out
}

fn collect_divisors(exp: &Exp, loc: Loc, out: &mut Vec<(Exp, Loc)>) {
    match exp {
        Exp::BinOp(BinOp::Div | BinOp::Rem, lhs, rhs) => {
            out.push(((**rhs).clone(), loc));
            collect_divisors(lhs, loc, out);
            collect_divisors(rhs, loc, out);
        }
        Exp::BinOp(_, lhs, rhs) => {
            collect_divisors(lhs, loc, out);
            collect_divisors(rhs, loc, out);
        }
        Exp::UnOp(_, inner) | Exp::Cast(_, inner) | Exp::Exn(inner) => {
            collect_divisors(inner, loc, out)
        }
        Exp::Lfield(base, _, _) => collect_divisors(base, loc, out),
        Exp::Lindex(base, index) => {
            collect_divisors(base, loc, out);
            collect_divisors(index, loc, out);
        }
        _ => {}
    }
}
