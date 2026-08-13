//! Instruction-granular states, without instruction-granular nodes.
//!
//! The [`InvariantMap`](crate::InvariantMap) is keyed by node, because that is
//! what the engine iterates. A checker usually wants something finer — the
//! state *before this particular instruction* — and the three that needed it
//! each wrote the same loop:
//!
//! ```ignore
//! let mut state = invariants.pre(node).clone();
//! for (index, instr) in cfg.instrs(node).iter().enumerate() {
//!     // ... ask a question of `state` ...
//!     state = analysis.exec_instr(state, cfg, node, index, instr);
//! }
//! ```
//!
//! [`Replay`] is that loop, once.
//!
//! # Why this and not a `OneInstrPerNode` CFG view
//!
//! The original plan was a [`ProcCfg`] adapter presenting each instruction as
//! its own node, so the engine would store a state per instruction directly.
//! It is the wrong shape here, for a reason specific to this codebase.
//!
//! A view like that needs a **synthetic `NodeId` space** — one id per
//! instruction rather than per node. But `ProcCfg::procdesc` hands back the
//! real [`Procdesc`], and transfer functions and checkers index it with the
//! `NodeId` they were given: `proc.node(node)` to reach a terminator, a label,
//! a node kind. Every one of those would silently read *a different node* under
//! such a view. Not fail — read the wrong one, and keep going. That is a
//! landmine in exchange for a convenience.
//!
//! Replaying instead recomputes the intermediate states on demand, from a
//! fixpoint the engine already reached. Same answers, no second id space, and
//! the memory cost stays proportional to nodes rather than to instructions.
//! The one thing it gives up is *widening* at instruction granularity, which
//! no checker has wanted and which would make the fixpoint slower for
//! everybody.
//!
//! # Bottom stops the walk
//!
//! As in the engine: once the state is bottom the rest of the node cannot
//! execute, so no further steps are produced. A `prune` in the middle of a node
//! that refutes the path ends it, and a checker asking questions of the
//! instructions after it would be asking about code that cannot run.

use crate::cfg::ProcCfg;
use crate::domain::AbstractDomain;
use crate::transfer::TransferFunctions;
use qed_ir::{Instr, NodeId};

/// One node re-executed, with the state before each instruction kept.
pub struct Replay<'a, D> {
    steps: Vec<Step<'a, D>>,
    after: D,
}

/// An instruction and the state that reaches it.
pub struct Step<'a, D> {
    /// Position within the node, as `exec_instr` numbers them.
    pub index: usize,
    pub instr: &'a Instr,
    /// The state *before* `instr` runs.
    pub pre: D,
}

impl<'a, D: AbstractDomain> Replay<'a, D> {
    /// Re-execute `node` from `entry`.
    ///
    /// `entry` is normally `invariants.pre(node)`. Anything else is a
    /// hypothetical, which is occasionally what an explanation wants.
    pub fn of<A>(analysis: &A, cfg: &'a A::Cfg, node: NodeId, entry: D) -> Self
    where
        A: TransferFunctions<Domain = D>,
    {
        let mut steps = Vec::new();
        let mut state = entry;
        for (index, instr) in cfg.instrs(node).into_iter().enumerate() {
            if state.is_bottom() {
                break;
            }
            steps.push(Step {
                index,
                instr,
                pre: state.clone(),
            });
            state = analysis.exec_instr(state, cfg, node, index, instr);
        }
        Replay {
            steps,
            after: state,
        }
    }

    /// Each instruction with the state that reaches it, in the view's order.
    pub fn steps(&self) -> impl Iterator<Item = &Step<'a, D>> {
        self.steps.iter()
    }

    /// The state after the last instruction ran.
    ///
    /// What a terminator sees. `return a / b` puts the division in the
    /// terminator rather than in any instruction, so a checker that stops at
    /// the last instruction is silent on the commonest shape there is.
    pub fn after(&self) -> &D {
        &self.after
    }
}
