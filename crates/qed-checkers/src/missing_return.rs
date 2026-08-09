//! Control reaching the end of a value-returning procedure.
//!
//! ```c
//! int f(int a) {
//!   int b = a + 1;
//!   (void)b;
//! }               // no return: the caller reads an indeterminate value
//! ```
//!
//! # The frontend has already found the site
//!
//! A non-`void` procedure whose control falls off the end is lowered with
//! `Terminator::Unreachable`, so *where* the defect could be is syntactic. The
//! analysis exists to answer the other half — **can that node actually be
//! reached** — because a procedure may contain an `unreachable` no execution
//! gets to:
//!
//! ```c
//! int g(int c) {
//!   if (1) return 1;
//!   // the else branch also ends in `unreachable`, and is dead
//! }
//! ```
//!
//! Reporting that would be a false positive, and it is the only reason this is
//! an analysis rather than a `grep`.
//!
//! # The domain is one bit
//!
//! [`BooleanOr`] — *"some path reaches here"*. Join is disjunction, which falls
//! out of reading the order as implication: `a ⊑ b` exactly when `a → b`, and
//! the least upper bound under implication is `∨`.
//!
//! Its `⊥` is `BooleanOr(false)`, which already means *unreachable*, so unlike a
//! may-set this needs no `Lifted` wrapper — see
//! `crates/qed-absint/bug_summaries/001` for what that wrapper is normally for.
//!
//! The concretization is the coarsest one that still says anything:
//!
//! ```text
//!   γ( BooleanOr(false) ) = ∅              no concrete state reaches here
//!   γ( BooleanOr(true)  ) = every state    something might
//! ```
//!
//! # Why this is intraprocedural, deliberately
//!
//! If `b` falls off the end and `a`, `c` and `d` all call it, propagating the
//! defect to callers produces four findings for one bug. Fix `b` and all four
//! vanish. **Report at the defect, not at every consumer of it** — otherwise
//! one broken utility floods the report, and a flooded report is one nobody
//! reads.
//!
//! So the `inter_*` cases in `clang-plugin/tests/smoke/missing_return.c` are
//! correctly *not* reported at the caller. The callee is reported, which is
//! where the fix goes.
//!
//! This is not a gap waiting to be filled with a summary. When a summary does
//! become useful here it will run the other way — to **suppress** findings, not
//! to add them:
//!
//! ```c
//! int b(int x) {
//!   if (x > 0) return 1;
//!   // falls off the end — reported today
//! }
//! int a(void) { return b(42); }   // ...but no caller can reach that path
//! ```
//!
//! Deciding that needs a summary of the shape *"`b` falls off the end under
//! precondition `x ≤ 0`"* and a satisfiability check against the callers —
//! which is a predicate domain (build-order step 8), not this one bit. `⊥` here
//! says only *"no path reaches this point"*; it cannot say *under what
//! condition* a path reaches it, and that is exactly the information the
//! suppression would need.
//!
//! # Soundness
//!
//! Sound with respect to the IR it is given: reachability is
//! *over*-approximated, because a condition this checker cannot decide is
//! assumed to be satisfiable. So silence is a guarantee — a value-returning
//! path that falls off the end will always be reported — and the errors run the
//! other way, as findings on code that is dead for a reason the checker cannot
//! see, including the caller-precondition case above.

use qed_absint::AbstractDomain;
use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::BooleanOr;
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{Const, Exp, Instr, Loc, NodeId, Procdesc, Terminator, TyKind, UnOp};
use qed_report::{
    Approximation, Issue, IssueLog, IssueType, Severity, Soundness, TraceStep,
};
use qed_summaries::SummaryStore;
use std::marker::PhantomData;
use tracing::{debug, debug_span, trace};

use crate::Checker;

pub const MISSING_RETURN: IssueType = IssueType {
    id: "missing-return",
    severity: Severity::P1,
    category: "correctness",
    summary: "control reaches the end of a value-returning procedure",
    default_on: true,
};

/// *"Some path reaches this point."*
pub type Reachable = BooleanOr;

#[derive(Default)]
pub struct MissingReturn;

impl Checker for MissingReturn {
    const NAME: &'static str = "missing-return";
    const SOUNDNESS: Soundness = Soundness::Sound;
    const SUMMARY: &'static str =
        "finds value-returning procedures that can fall off the end";
    const ISSUE_TYPES: &'static [IssueType] = &[MISSING_RETURN];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("missing-return", procedure = %proc.name());
        let _entered = span.enter();

        // A `void` procedure falling off the end is correct C. Checking first
        // also saves running a fixpoint over every such body.
        if matches!(proc.attrs.ret_ty.kind(), TyKind::Void) {
            return;
        }

        let cfg = Forward::new(proc);
        let transfer: ReachableTransfer<Forward> = ReachableTransfer {
            marker: PhantomData,
        };
        let invariants = fixpoint::analyze(&transfer, &cfg);

        if !invariants.converged() {
            // Two elements, so this cannot happen from the domain's side. If it
            // ever does, the engine or the CFG is wrong, and reporting on a
            // non-fixpoint would be unsound.
            debug!("did not converge; not reporting");
            return;
        }

        let approximations = approximations_of(proc);

        for node in cfg.nodes() {
            if !matches!(proc.node(node).terminator, Terminator::Unreachable) {
                continue;
            }
            // `post`, not `pre`. The terminator runs after the node's
            // instructions, so the question is whether control reaches the
            // *end* of the node — a `prune` inside it may already have refuted
            // the path. `pre` says only that the node was entered, which is a
            // weaker and different claim. See `docs/LATTICES.md` §9.10.
            let reaches_the_end = invariants
                .post(node)
                .is_some_and(|state| !state.is_bottom());

            if reaches_the_end {
                trace!(node = %node, "reachable, and falls off the end");
                report(proc, node, &approximations, log);
            }
        }
    }
}

// ------------------------------------------------------------------ transfer

struct ReachableTransfer<C> {
    marker: PhantomData<fn() -> C>,
}

impl<C: ProcCfg> TransferFunctions for ReachableTransfer<C> {
    type Domain = Reachable;
    type Cfg = C;

    /// Control reaches the entry. That is the whole boundary condition.
    fn initial(&self, _cfg: &Self::Cfg, _entry: NodeId) -> Reachable {
        BooleanOr(true)
    }

    fn exec_instr(
        &self,
        pre: Reachable,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> Reachable {
        match instr {
            // A path continues past a prune only if the condition can hold.
            //
            // Note `pre.0 &&`: the incoming state is *conjoined*, not
            // discarded. The engine happens to short-circuit before calling
            // this with a bottom state, so dropping `pre` would pass every test
            // — but a transfer function that resurrects a refuted path is wrong
            // on its own terms, and would become visible the moment the engine
            // stopped short-circuiting.
            Instr::Prune { cond, .. } => BooleanOr(pre.0 && may_hold(cond)),

            // `abort()`, `exit()`, `longjmp` — control never comes back, so
            // nothing after this executes.
            Instr::Call { flags, .. } if flags.no_return => BooleanOr(false),

            // Nothing else can end a path. `ret` and `throw` are terminators,
            // not instructions, and a node ending in one has no successors for
            // a poisoned state to reach.
            Instr::Call { .. }
            | Instr::Load { .. }
            | Instr::Store { .. }
            | Instr::Metadata { .. } => pre,
        }
    }
}

/// Can this condition hold?
///
/// **True unless provably otherwise.** The default has to be permissive: an
/// undecidable condition assumed false would under-approximate reachability and
/// silently drop real defects. Over-approximating costs a false positive, which
/// a reader can argue with; under-approximating costs a missed bug, which
/// nobody ever sees.
///
/// With no value domain the only decidable conditions are syntactic constants.
/// A `prune` on a variable that constant propagation could resolve is *not*
/// refuted here — that is a deliberate limit, not an oversight, and lifting it
/// means running a scalar domain alongside.
fn may_hold(cond: &Exp) -> bool {
    !provably_false(cond)
}

fn provably_false(cond: &Exp) -> bool {
    match cond {
        Exp::Const(Const::Int(0)) | Exp::Const(Const::Null) => true,
        Exp::UnOp(UnOp::LNot, inner) => provably_true(inner),
        _ => false,
    }
}

fn provably_true(cond: &Exp) -> bool {
    match cond {
        Exp::Const(Const::Int(value)) => *value != 0,
        Exp::UnOp(UnOp::LNot, inner) => provably_false(inner),
        _ => false,
    }
}

// ----------------------------------------------------------------- reporting

fn report(proc: &Procdesc, node: NodeId, approximations: &[Approximation], log: &mut IssueLog) {
    let at = loc_of(proc, node);
    log.report(
        Issue::new(
            MissingReturn::NAME,
            MISSING_RETURN,
            proc.name(),
            at,
            format!(
                "control can reach the end of `{}` without returning a value",
                proc.name()
            ),
            <MissingReturn as Checker>::SOUNDNESS,
        )
        .with_trace(vec![
            TraceStep::new(
                proc.attrs.loc,
                proc.name(),
                format!(
                    "`{}` is declared to return `{}`",
                    proc.name(),
                    proc.attrs.ret_ty
                ),
            ),
            TraceStep::new(
                at,
                proc.name(),
                "control reaches here and then leaves the procedure with no value",
            ),
        ])
        .with_approximations(approximations.to_vec()),
    );
}

/// Somewhere to point the finding.
///
/// `Terminator` carries no location, so this walks three fallbacks in order of
/// how useful each is to a reader:
///
/// 1. the node's last instruction — the last thing written before control ran
///    out, and the most precise anchor available;
/// 2. the node's own location;
/// 3. the **procedure's** location.
///
/// The third matters more than it looks. A procedure whose branches all fall
/// through joins at an *empty* node, which has no instructions and no location
/// of its own — so without it the commonest shape of this defect reports at
/// `0:0` with no source to quote, which is worse than not reporting at all.
fn loc_of(proc: &Procdesc, node: NodeId) -> Loc {
    let node = proc.node(node);
    let from_instr = node.instrs.last().map(|instr| match instr {
        Instr::Load { loc, .. }
        | Instr::Store { loc, .. }
        | Instr::Prune { loc, .. }
        | Instr::Call { loc, .. }
        | Instr::Metadata { loc, .. } => *loc,
    });
    from_instr
        .filter(|loc| !loc.is_unknown())
        .or(Some(node.loc).filter(|loc| !loc.is_unknown()))
        .unwrap_or(proc.attrs.loc)
}

/// What the analysis had to assume.
///
/// One thing matters here: an **indirect** call could be to a `no_return`
/// function, and there is no way to know. That makes code after it look
/// reachable when it may not be, which is the one way this checker produces a
/// false positive — so it is recorded rather than left for a reader to guess.
fn approximations_of(proc: &Procdesc) -> Vec<Approximation> {
    let mut out = Vec::new();
    for node in proc.nodes() {
        for instr in &node.instrs {
            if let Instr::Call { callee, loc, .. } = instr
                && !matches!(callee, Exp::Const(Const::Fun(_)))
            {
                out.push(Approximation::UnresolvedCall { at: *loc });
            }
        }
    }
    out
}
