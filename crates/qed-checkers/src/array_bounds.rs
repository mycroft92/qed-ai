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
//! analysis cannot bound reads as ⊤, and ⊤ is out of bounds for every array.
//!
//! # Latent and manifest
//!
//! `xs[i]` for a parameter `i` is not wrong where it is; it is wrong at a caller
//! that passes an `i` outside `[0, len)`. When the index is the parameter as it
//! is, the procedure's [`BoundsSummary`] records "formal `i` must be in
//! `[0, len)`", and each caller is checked against the interval of its argument.
//! The checker finds these by running the procedure with the formal held at two
//! different in-range values: a site that is safe under both, and whose index
//! follows the formal exactly, depends on it as it is. An index that is some
//! function of the parameter (`xs[i + 1]`) is not a bound on the argument, so it
//! stays a possible finding where it is.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::Lifted;
use qed_absint::domains::interval_set::Intervals;
use qed_absint::domains::intervals::Bound;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarEnv, ScalarValue};
use qed_absint::{AbstractDomain, Replay, fixpoint};
use qed_ir::{Const, Exp, Instr, Loc, NodeId, Procdesc, Procname, Pvar, Ty, TyKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness, TraceStep};
use qed_summaries::{ProcId, SummaryKind, SummaryStore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::{debug, debug_span, trace};

use crate::Checker;
use crate::latent::Site;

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

/// What a procedure leaves for its callers: the formals that are used, as they
/// are, to index an array of known length.
///
/// Each is a **latent** defect. `xs[i]` for a parameter `i` is not wrong in the
/// procedure; it is wrong at a caller that passes an `i` outside `[0, len)`,
/// which is where it is reported.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct BoundsSummary {
    pub requires: Vec<IndexRequirement>,
}

/// One formal that must be a valid index, and into what.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct IndexRequirement {
    /// Position among the callee's formals.
    pub formal: u32,
    /// The length of the array the formal indexes.
    pub len: u64,
    /// Where the access is.
    pub at: Site,
    /// When the index is passed on to another procedure rather than used here,
    /// that procedure.
    pub through: Option<String>,
}

impl SummaryKind for ArrayBounds {
    const NAME: &'static str = "array-bounds";
    type Summary = BoundsSummary;
}

#[derive(Default)]
pub struct ArrayBounds;

impl Checker for ArrayBounds {
    const NAME: &'static str = "array-bounds";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "finds indexes outside a statically sized array";
    const ISSUE_TYPES: &'static [IssueType] = &[ARRAY_BOUNDS, MAYBE_ARRAY_BOUNDS];

    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("array-bounds", procedure = %proc.name());
        let _entered = span.enter();

        let lengths = static_lengths(proc);
        let Some(base) = scan(proc, summaries, &lengths, None) else {
            debug!("did not converge; not reporting");
            return;
        };

        // Which sites depend on a parameter as it is? Run with the parameter
        // held at two different in-range values: a site that is safe under
        // both, and whose index follows the parameter exactly, is a requirement
        // on callers. One whose index is some function of it (`xs[i + 1]`) is
        // left where it is, as a possible finding, because a caller cannot be
        // checked against a bound that is not the bound on the argument.
        let mut requires: Vec<IndexRequirement> = Vec::new();
        let mut explained: Vec<Key> = Vec::new();
        for (position, (pvar, ty)) in proc.attrs.formals.iter().enumerate() {
            if !matches!(ty.kind(), TyKind::Int(_)) {
                continue;
            }
            let (Some(at_zero), Some(at_five)) = (
                scan(proc, summaries, &lengths, Some((*pvar, 0))),
                scan(proc, summaries, &lengths, Some((*pvar, 5))),
            ) else {
                continue;
            };
            for hit in base.iter().filter(|hit| hit.possible()) {
                let follows = |run: &[Hit], value: i128| {
                    run.iter().find(|h| h.key == hit.key).is_some_and(|h| {
                        h.index == (Bound::Finite(value), Bound::Finite(value))
                    })
                };
                let safe_at_zero = !at_zero.iter().any(|h| h.key == hit.key && h.possible());
                if safe_at_zero && follows(&at_zero, 0) && follows(&at_five, 5) {
                    explained.push(hit.key);
                    requires.push(IndexRequirement {
                        formal: position as u32,
                        len: hit.len,
                        at: Site::of(hit.at),
                        through: hit.callee.map(|callee| callee.name.as_str().to_string()),
                    });
                }
            }
        }
        // Several sites can ask the same of one formal; the first is the one a
        // reader is shown, and the summary stays small and stable.
        requires.sort_by_key(|r| (r.formal, r.len, r.at.line, r.at.col));
        requires.dedup_by_key(|r| (r.formal, r.len));

        let summary = BoundsSummary { requires };
        let id = ProcId::of(proc.name());
        if summaries.get::<ArrayBounds>(&id).as_deref() != Some(&summary) {
            summaries.put::<ArrayBounds>(id, summary);
        }

        for hit in &base {
            if !hit.possible() {
                continue;
            }
            // Possible, not certain, and tied to a parameter: the callers
            // decide, and the report goes to one that passes a bad index.
            if !hit.certain() && explained.contains(&hit.key) {
                continue;
            }
            report(proc, hit, log);
        }
    }
}

/// Where in a procedure: a node and an index, the terminator counting as one
/// past the instructions.
type Key = (NodeId, usize, usize);

/// An access, or a call passing an index to a callee that accesses, together
/// with what is known about the index there.
struct Hit {
    /// Node, position in it, and which access in that position.
    key: Key,
    at: Loc,
    len: u64,
    index: (Bound, Bound),
    callee: Option<Procname>,
    requirement: Option<IndexRequirement>,
}

impl Hit {
    fn certain(&self) -> bool {
        let n = Bound::Finite(self.len as i128);
        self.index.1 < Bound::Finite(0) || self.index.0 >= n
    }

    fn possible(&self) -> bool {
        let n = Bound::Finite(self.len as i128);
        self.index.0 < Bound::Finite(0) || self.index.1 >= n
    }
}

/// Every index in `proc` that is, or can be, outside the array it indexes, with
/// `seed` (a formal and a value) in force on entry when given. `None` if the
/// analysis did not converge. Sites that cannot be outside are kept too, since
/// "safe under this seed" is what the caller of this function asks.
fn scan(
    proc: &Procdesc,
    summaries: &SummaryStore,
    lengths: &HashMap<Pvar, u64>,
    seed: Option<(Pvar, i128)>,
) -> Option<Vec<Hit>> {
    let calls = proc.nodes().iter().any(|node| {
        node.instrs.iter().any(|instr| {
            matches!(instr, Instr::Call { callee: Exp::Const(Const::Fun(name)), .. }
                if summaries.get::<ArrayBounds>(&ProcId::of(*name)).is_some_and(|s| !s.requires.is_empty()))
        })
    });
    if lengths.is_empty() && !calls {
        return Some(Vec::new()); // nothing here has a length to be outside of
    }

    let mut inner: Analysis<'_> = ScalarAnalysis::new(proc);
    if let Some((pvar, value)) = seed {
        inner = inner.with_seed(pvar, Intervals::constant(value));
    }
    let analysis = inner;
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

        let replay = Replay::of(&analysis, &cfg, node, entry.clone());
        for (position, step) in replay.steps().enumerate() {
            let Lifted::Value(pair) = &step.pre else {
                continue;
            };
            for (which, (base, idx, at)) in accesses_in(step.instr).into_iter().enumerate() {
                if let Some(hit) = access(&analysis, &pair.first, lengths, &base, &idx, at, (node, position, which)) {
                    hits.push(hit);
                }
            }
            // A call that hands an index to a procedure that indexes with it.
            if let Instr::Call {
                callee: Exp::Const(Const::Fun(name)),
                args,
                loc,
                ..
            } = step.instr
                && let Some(summary) = summaries.get::<ArrayBounds>(&ProcId::of(*name))
            {
                for (which, requirement) in summary.requires.iter().enumerate() {
                    let Some((arg, _)) = args.get(requirement.formal as usize) else {
                        continue;
                    };
                    let value = analysis.eval(&pair.first, arg);
                    let Some(index) = value.hull().bounds() else {
                        continue;
                    };
                    hits.push(Hit {
                        key: (node, position, 1000 + which),
                        at: *loc,
                        len: requirement.len,
                        index,
                        callee: Some(*name),
                        requirement: Some(requirement.clone()),
                    });
                }
            }
        }

        // `return xs[4]` puts the access in the terminator, where a checker
        // that walks only instructions is silent — the same gap
        // `divide-by-zero` had to close.
        if let Lifted::Value(pair) = replay.after() {
            for (which, (base, idx, at)) in accesses_in_terminator(proc, node).into_iter().enumerate() {
                if let Some(hit) = access(&analysis, &pair.first, lengths, &base, &idx, at, (node, usize::MAX, which)) {
                    hits.push(hit);
                }
            }
        }
    }
    Some(hits)
}

fn access(
    analysis: &Analysis<'_>,
    env: &ScalarEnv<Intervals>,
    lengths: &HashMap<Pvar, u64>,
    base: &Exp,
    idx: &Exp,
    at: Loc,
    key: Key,
) -> Option<Hit> {
    let len = length_of(base, lengths)?; // no static length: see the module docs
    let index = analysis.eval(env, idx).hull().bounds()?; // bottom: nothing reaches it
    Some(Hit {
        key,
        at,
        len,
        index,
        callee: None,
        requirement: None,
    })
}

fn report(proc: &Procdesc, hit: &Hit, log: &mut IssueLog) {
    let length = hit.len;
    let certain = hit.certain();
    let (issue_type, message) = match (certain, hit.callee) {
        (true, None) => (
            ARRAY_BOUNDS,
            format!("this index is outside the array, which has {length} element(s)"),
        ),
        (false, None) => (
            MAYBE_ARRAY_BOUNDS,
            format!("this index can be outside the array, which has {length} element(s)"),
        ),
        (true, Some(callee)) => (
            ARRAY_BOUNDS,
            format!(
                "this call passes an index outside the array `{}` indexes, which has {length} element(s)",
                callee.name.as_str()
            ),
        ),
        (false, Some(callee)) => (
            MAYBE_ARRAY_BOUNDS,
            format!(
                "this call can pass an index outside the array `{}` indexes, which has {length} element(s)",
                callee.name.as_str()
            ),
        ),
    };
    trace!(length, certain, "index out of bounds");
    let mut issue = Issue::new(
        <ArrayBounds as Checker>::NAME,
        issue_type,
        proc.name(),
        hit.at,
        message,
        <ArrayBounds as Checker>::SOUNDNESS,
    );
    // Where the index ends up: the callee's own access, so a reader sees the
    // whole path without opening the callee.
    if let (Some(callee), Some(requirement)) = (hit.callee, &hit.requirement) {
        let how = match &requirement.through {
            Some(next) => format!("passes it on to `{next}`"),
            None => "indexes with it here".to_string(),
        };
        issue = issue.with_trace(vec![
            TraceStep::new(hit.at, proc.name(), format!("the index is passed to `{}` here", callee.name.as_str())),
            TraceStep::new(requirement.at.loc(), callee, format!("`{}` {how}", callee.name.as_str())),
        ]);
    }
    log.report(issue);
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
///
/// Indexing nests inside expressions rather than being its own instruction, so
/// this is a whole-tree walk. `Instr::visit_subexps` is that walk;
/// what is left here is the one line that says what this checker is looking
/// for.
fn accesses_in(instr: &Instr) -> Vec<(Exp, Exp, Loc)> {
    let loc = instr.loc();
    let mut out = Vec::new();
    instr.visit_subexps(&mut |exp| {
        if let Exp::Lindex(base, index) = exp {
            out.push(((**base).clone(), (**index).clone(), loc));
        }
    });
    out
}

/// The same, for a node's terminator, anchored where a reader can find it.
fn accesses_in_terminator(proc: &Procdesc, node: NodeId) -> Vec<(Exp, Exp, Loc)> {
    let node = proc.node(node);
    let at = qed_report::node_anchor(node);
    let mut out = Vec::new();
    node.terminator.visit_subexps(&mut |exp| {
        if let Exp::Lindex(base, index) = exp {
            out.push(((**base).clone(), (**index).clone(), at));
        }
    });
    out
}
