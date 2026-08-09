//! # Exercise 1 — falling off the end of a value-returning procedure
//!
//! ```text
//! cargo test -p qed-exercises --test e1_missing_return
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(int a) {
//!   int b = a + 1;
//!   (void)b;
//! }               // no return: the caller reads whatever was in the register
//! ```
//!
//! ## What the IR gives you
//!
//! The frontend already marks this. A non-void procedure whose control falls
//! off the end terminates in `unreachable`:
//!
//! ```text
//! define falls_off_the_end(&a : i32) : i32 !18:5 {
//!   #entry [start]:
//!     var_begin &b : i32
//!     %n0 = load &a : i32
//!     store &b <- %n0 + 1 : i32
//!     exit_scope &b
//!     unreachable                <- the defect, already in the IR
//! }
//! ```
//!
//! So the bug site is a *syntactic* property of a node, and the only real
//! question is **which nodes can actually be reached**. A procedure may contain
//! an `unreachable` that no execution gets to — after a call to `exit()`, say,
//! or on a branch the analysis has refuted — and reporting that would be a
//! false positive.
//!
//! That is what makes this the right first exercise: there is almost no domain,
//! and all of the work is in reading an invariant map correctly.
//!
//! ---
//!
//! ## Step 1 — specify the framework
//!
//! Answer these in prose, here, before writing any Rust.
//!
//! 1. **Carrier.** What does the abstract state at a program point hold?
//!    (This one is nearly trivial. Say so, and say why.)
//!
//!    > BooleanOr, whether a path reaches this particular node or not
//!
//! 2. **Order and join.** What is `⊑`? What is `⊔`? What is `⊥`?
//!
//!    > Join is ||, order is boolean order false \subseteq true.
//!
//! 3. **Direction.** Forward or backward, and *why*? Write the reason as a
//!    question about the program: reachability of a point depends on what
//!    happens ______ it.
//!
//!    > Forward
//!
//! 4. **Transfer function.** What does `f_i` do to the state, for each kind of
//!    instruction? (Careful: is there any instruction that should make the rest
//!    of the node unreachable? The engine already has an opinion — see
//!    `docs/LATTICES.md` §9.12.)
//!
//!    > TODO
//!
//! 5. **Boundary condition.** What holds at the entry?
//!
//!    > Everything reaches entry
//!
//! 6. **Reporting rule.** Complete it:
//!
//!    > report a procedure when it has a node `n` such that ______ and ______.
//!
//!    > TODO
//!
//! 7. **Soundness.** If this checker is silent, what have you been promised?
//!    Which [`Soundness`](qed_report::Soundness) is honest here?
//!
//!    > Soundness
//!
//! ## Step 2 — write it
//!
//! Fill in the `todo!()`s below. You need less code than you expect: the
//! engine's `InvariantMap` already answers "is this node reachable", and
//! `qed_absint::fixpoint` will run any transfer function you hand it.
//!
//! Look at [`qed_checkers::liveness`] for the shape of a checker. You want the
//! `Forward` view here, not `Backward`.
//!
//! ## Step 3 — the tests
//!
//! Nine of them, in `tests/e1_missing_return.rs`. Four say "report this", five
//! say "stay quiet". The quiet ones are the interesting half — a checker that
//! only passes the positive tests is a checker nobody will keep switched on.
//!
//! ## Hints
//!
//! <details>
//!
//! 1. You may not need a `TransferFunctions` impl at all. Reachability of a
//!    node is already recorded by anything that ran over the CFG — including a
//!    domain that carries no information whatsoever.
//! 2. `InvariantMap::is_reachable` exists. Look at what it actually checks, and
//!    at what `Lifted::Bottom` means to the engine.
//!    (`crates/qed-absint/bug_summaries/001`.)
//! 3. `Terminator::Unreachable` is the marker. `Procdesc::nodes()` gives you
//!    every node and `node.terminator` gives you its terminator.
//! 4. Return type: `proc.attrs.ret_ty`. A `void` procedure falling off the end
//!    is correct C and must not be reported. `TyKind::Void` is how you ask.
//!
//! </details>

use qed_absint::AbstractDomain;
use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::BooleanOr;
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_checkers::Checker;
use qed_ir::{Const, UnOp, Exp, Instr, Loc, NodeId, Procdesc, Terminator, TyKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;
use std::marker::PhantomData;
use tracing::{debug, debug_span};

/// TODO: fill in `severity`, `category` and `summary`.
///
/// `severity` is a judgement, not a fact: how much should this ruin someone's
/// day? Compare `dead-store` (a warning) with `null-dereference` (an error).
pub const MISSING_RETURN: IssueType = IssueType {
    id: "missing-return",
    severity: Severity::P1, // TODO: is this right?
    category: "correctness",
    summary: "Non-void function has a void return path",
    default_on: true,
};

pub type RetVal = BooleanOr;

#[derive(Default)]
pub struct MissingReturn;

struct MissingReturnTransfer<C> {

    marker: PhantomData<fn() -> C>,
}

impl<C: ProcCfg> TransferFunctions for MissingReturnTransfer<C> {
    type Domain = RetVal;
    type Cfg = C;

    fn initial(&self,  _cfg: &Self::Cfg, _entry: NodeId) -> RetVal {
       BooleanOr(true)
    }

    fn exec_instr (
        &self,
        pre: RetVal,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> RetVal {
        let mut ret  = pre;
        match instr {
        Instr::Store {..} | Instr::Load {..} | Instr::Metadata {..}=> ret,
        Instr::Prune{cond, ..} => BooleanOr(pre.0 && may_hold(cond)),
        Instr::Call{flags,..} => {if flags.no_return {BooleanOr(false)} else {ret}}
        }

    }

}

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
        Exp::Const(Const::Int(n)) => *n != 0,
        Exp::UnOp(UnOp::LNot, inner) => provably_false(inner),
        _ => false,
    }
}

impl Checker for MissingReturn {
    const NAME: &'static str = "missing-return";

    const SOUNDNESS: Soundness = Soundness::Sound;

    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[MISSING_RETURN];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("missing_return", procedure = %proc.name());
        let _entered = span.enter();

        // A `void` procedure falling off the end is correct C. Nothing to do,
        // and checking first saves running a fixpoint over every such body.
        if matches!(proc.attrs.ret_ty.kind(), TyKind::Void) {
            return;
        }

        let cfg = Forward::new(proc);
        let transfer: MissingReturnTransfer<Forward> = MissingReturnTransfer {
            marker: PhantomData,
        };
        let invariants = fixpoint::analyze(&transfer, &cfg);

        if !invariants.converged() {
            // Two elements, so this cannot happen from the domain's side. If it
            // ever does, reporting on a non-fixpoint would be unsound.
            debug!("did not converge; not reporting");
            return;
        }

        for node in cfg.nodes() {
            if !matches!(proc.node(node).terminator, Terminator::Unreachable) {
                continue;
            }
            // `post`, not `pre`. The terminator runs after the node's
            // instructions, so the question is whether control reaches the
            // *end* of the node — a `prune` inside it may already have refuted
            // the path. `pre` would say the node was entered, which is a
            // different and weaker claim. See docs/LATTICES.md §9.10.
            let reaches_the_end = invariants
                .post(node)
                .is_some_and(|state| !state.is_bottom());

            if reaches_the_end {
                debug!(node = %node, "reachable node falls off the end");
                report(proc, loc_of(proc, node), log);
            }
        }
    }
}

/// Somewhere to point the finding.
///
/// `Terminator` carries no location of its own, so the best available anchor is
/// the last instruction in the node — that is the last thing the programmer
/// wrote before control ran out. A node with no instructions falls back to the
/// node's own location.
fn loc_of(proc: &Procdesc, node: NodeId) -> Loc {
    let node = proc.node(node);
    node.instrs
        .last()
        .map(|instr| match instr {
            Instr::Load { loc, .. }
            | Instr::Store { loc, .. }
            | Instr::Prune { loc, .. }
            | Instr::Call { loc, .. }
            | Instr::Metadata { loc, .. } => *loc,
        })
        .unwrap_or(node.loc)
}

/// Build the finding. Given, so that the exercise stays about the analysis.
///
/// Note what it does *not* do yet: no trace, no approximations. Adding those is
/// part of productizing it later — see `crates/qed-checkers/src/null_deref.rs`
/// for what a finished one carries.
#[allow(dead_code)]
fn report(proc: &Procdesc, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        MissingReturn::NAME,
        MISSING_RETURN,
        proc.name(),
        at,
        format!(
            "control reaches the end of `{}` without returning a value",
            proc.name()
        ),
        <MissingReturn as Checker>::SOUNDNESS,
    ));
}
