//! An index outside the array it indexes.
//!
//! ```c
//! int f(void) {
//!   int xs[4];
//!   return xs[4];      // one past the end
//! }
//! ```
//!
//! # The specification
//!
//! For `Lindex(base, idx)` where `base` has array type of length `n`:
//!
//! ```text
//! defective(i)  ⟺  ∃σ ∈ Reach(i) . ⟦idx⟧σ < 0 ∨ ⟦idx⟧σ ≥ n
//! ```
//!
//! With the index abstracted to `[lo, hi]`, that splits into the two rules
//! every value-based checker here ends up with:
//!
//! ```text
//! certain:   hi < 0 ∨ lo ≥ n        every state that reaches it is out of bounds
//! possible:  lo < 0 ∨ hi ≥ n        some state might be
//! ```
//!
//! Reported as [`ARRAY_BOUNDS`] and [`MAYBE_ARRAY_BOUNDS`], the same shape
//! `uninitialized` and `divide-by-zero` use, and for the same reason: the two
//! differ in what a reader should do about them, so they should not be one
//! bucket sorted by hope.
//!
//! # What this version does not do
//!
//! **The length must be static.** `int xs[4]` has its length in its type;
//! `int *xs` does not, so the commonest real bug —
//!
//! ```c
//! void g(int *a, int n) {
//!   for (int i = 0; i <= n; i++) a[i] = 0;   // off by one, and invisible here
//! }
//! ```
//!
//! — is not reported at all. Saying `i ∈ [0, n]` requires a value domain with
//! *symbols* in it, which is wave 3 of `docs/ROADMAP.md`. Until then this
//! checker is deliberately the half that needs no new domain, and the tests
//! that need the other half are marked so rather than deleted.
//!
//! **The base must be a variable.** `Lfield` carries the struct's name and the
//! field's name, not the field's type, so resolving `s.xs[i]` needs the `Tenv`
//! — which a checker is not handed. An array reached through a field is
//! skipped rather than guessed at.
//!
//! # Why the loop case works anyway
//!
//! ```c
//! int xs[8];
//! for (int i = 0; i <= 8; i++) total += xs[i];   // `<=` should be `<`
//! ```
//!
//! Widening sends `i` to `[0, +∞)`, and the descending phase pulls it back to
//! `[0, 8]` from the loop's own exit test — so `hi = 8 ≥ 8` and the access is
//! reported as *possible*, which is exactly right: it is out of bounds on the
//! last iteration only. This is the narrowing in `docs/FIXPOINT.md` earning its
//! keep on a real defect rather than on a fixture.
//!
//! # Soundness
//!
//! `Heuristic`, and the `maybe` bucket ships off by default. An index the
//! analysis cannot bound reads as ⊤, and ⊤ is out of bounds for every array —
//! so with it on, every `xs[i]` for a parameter `i` reports. That is the same
//! trade `maybe-divide-by-zero` documents, and it is a question about how often
//! callers already guarantee the bound, which preconditions (wave 2) answer and
//! this checker cannot.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::Lifted;
use qed_absint::domains::interval_set::Intervals;
use qed_absint::domains::intervals::Bound;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarEnv};
use qed_absint::transfer::TransferFunctions;
use qed_absint::{AbstractDomain, fixpoint};
use qed_ir::{Exp, Instr, Loc, NodeId, Procdesc, Pvar, Terminator, Ty, TyKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use std::collections::HashMap;
use tracing::{debug, debug_span, trace};

use crate::Checker;

/// Every state that reaches the access indexes outside the array.
pub const ARRAY_BOUNDS: IssueType = IssueType {
    id: "array-bounds",
    severity: Severity::P1,
    category: "correctness",
    summary: "this index is outside the array",
    default_on: true,
};

/// Some state might.
pub const MAYBE_ARRAY_BOUNDS: IssueType = IssueType {
    id: "maybe-array-bounds",
    severity: Severity::P1,
    category: "correctness",
    summary: "this index can be outside the array",
    // Off by default for the reason in the module docs: an index the analysis
    // cannot bound is ⊤, and ⊤ is out of bounds for every array, so this fires
    // on every `xs[i]` where `i` is a parameter. Preconditions are what change
    // that, not a better interval.
    default_on: false,
};

type Analysis<'a> = ScalarAnalysis<Forward<'a>, Intervals>;

#[derive(Default)]
pub struct ArrayBounds;

impl Checker for ArrayBounds {
    const NAME: &'static str = "array-bounds";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "finds indexes outside a statically sized array";
    const ISSUE_TYPES: &'static [IssueType] = &[ARRAY_BOUNDS, MAYBE_ARRAY_BOUNDS];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("array-bounds", procedure = %proc.name());
        let _entered = span.enter();

        let lengths = static_lengths(proc);
        if lengths.is_empty() {
            return; // nothing here has a length to be outside of
        }
        debug!(arrays = lengths.len(), "statically sized arrays");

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
                continue; // unreachable
            }

            let mut state = entry.clone();
            for (index, instr) in cfg.instrs(node).iter().enumerate() {
                if let Lifted::Value(pair) = &state {
                    for (base, idx, at) in accesses_in(instr) {
                        check(proc, &analysis, &pair.first, &lengths, &base, &idx, at, log);
                    }
                }
                state = analysis.exec_instr(state, &cfg, node, index, instr);
            }

            // `return xs[4]` puts the access in the terminator, where a checker
            // that walks only instructions is silent — the same gap
            // `divide-by-zero` had to close.
            if let Lifted::Value(pair) = &state {
                for (base, idx, at) in accesses_in_terminator(proc, node) {
                    check(proc, &analysis, &pair.first, &lengths, &base, &idx, at, log);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check(
    proc: &Procdesc,
    analysis: &Analysis<'_>,
    env: &ScalarEnv<Intervals>,
    lengths: &HashMap<Pvar, u64>,
    base: &Exp,
    idx: &Exp,
    at: Loc,
    log: &mut IssueLog,
) {
    let Some(length) = length_of(base, lengths) else {
        return; // no static length: see the module docs
    };
    let value = analysis.eval(env, idx);
    let Some((lo, hi)) = value.hull().bounds() else {
        return; // bottom: no state reaches this with any index at all
    };

    let n = Bound::Finite(length as i128);
    let zero = Bound::Finite(0);
    let certain = hi < zero || lo >= n;
    let possible = lo < zero || hi >= n;
    if !possible {
        return;
    }

    let (issue_type, message) = if certain {
        (
            ARRAY_BOUNDS,
            format!("this index is outside the array, which has {length} element(s)"),
        )
    } else {
        (
            MAYBE_ARRAY_BOUNDS,
            format!("this index can be outside the array, which has {length} element(s)"),
        )
    };
    trace!(?idx, length, certain, "index out of bounds");
    log.report(Issue::new(
        ArrayBounds::NAME,
        issue_type,
        proc.name(),
        at,
        message,
        <ArrayBounds as Checker>::SOUNDNESS,
    ));
}

/// The declared length of every statically sized array in scope.
///
/// Locals and formals only. A formal of array type decays to a pointer in C, so
/// in practice this is locals — but a frontend for a language where it does not
/// decay should not have to change anything here.
fn static_lengths(proc: &Procdesc) -> HashMap<Pvar, u64> {
    let mut out = HashMap::new();
    let declared = proc
        .attrs
        .locals
        .iter()
        .chain(&proc.attrs.formals)
        .chain(&proc.attrs.captured);
    for (pvar, ty) in declared {
        if let Some(len) = array_len(*ty) {
            out.insert(*pvar, len);
        }
    }
    out
}

fn array_len(ty: Ty) -> Option<u64> {
    match ty.kind() {
        TyKind::Array { len, .. } => *len,
        _ => None,
    }
}

/// The length of the array an index expression is indexing into.
fn length_of(base: &Exp, lengths: &HashMap<Pvar, u64>) -> Option<u64> {
    match base {
        Exp::Lvar(pvar) => lengths.get(pvar).copied(),
        _ => None,
    }
}

/// Every `base[index]` in an instruction, with where it is.
fn accesses_in(instr: &Instr) -> Vec<(Exp, Exp, Loc)> {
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
        collect(exp, loc, &mut out);
    }
    out
}

fn accesses_in_terminator(proc: &Procdesc, node: NodeId) -> Vec<(Exp, Exp, Loc)> {
    let node = proc.node(node);
    let exps: Vec<&Exp> = match &node.terminator {
        Terminator::Ret(Some(exp)) | Terminator::Throw(exp) => vec![exp],
        Terminator::Ret(None) | Terminator::Jump(_) | Terminator::Unreachable => Vec::new(),
    };
    // A terminator carries no location, so anchor to the last instruction that
    // has one; reporting at 0:0 with no source to quote is worse than silence.
    let at = node
        .instrs
        .last()
        .map(|instr| instr.loc())
        .filter(|loc| !loc.is_unknown())
        .unwrap_or(node.loc);

    let mut out = Vec::new();
    for exp in exps {
        collect(exp, at, &mut out);
    }
    out
}

fn collect(exp: &Exp, loc: Loc, out: &mut Vec<(Exp, Exp, Loc)>) {
    match exp {
        Exp::Lindex(base, index) => {
            out.push(((**base).clone(), (**index).clone(), loc));
            collect(base, loc, out);
            collect(index, loc, out);
        }
        Exp::BinOp(_, lhs, rhs) => {
            collect(lhs, loc, out);
            collect(rhs, loc, out);
        }
        Exp::UnOp(_, inner) | Exp::Cast(_, inner) | Exp::Exn(inner) => collect(inner, loc, out),
        Exp::Lfield(base, _, _) => collect(base, loc, out),
        _ => {}
    }
}
