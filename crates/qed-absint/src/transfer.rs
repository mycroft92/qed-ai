//! Transfer functions: what a checker actually writes.
//!
//! A checker is a [`AbstractDomain`](crate::AbstractDomain) plus an
//! implementation of this trait. Everything else — iteration order, widening,
//! convergence, the invariant map — is the engine's job.

use crate::cfg::ProcCfg;
use crate::domain::AbstractDomain;
use qed_ir::{Instr, NodeId};

/// The abstract semantics of a single analysis.
pub trait TransferFunctions {
    type Domain: AbstractDomain;
    type Cfg: ProcCfg;

    /// Whether [`exec_edge`](Self::exec_edge) binds node parameters.
    ///
    /// Node parameters are the IR's phi nodes. An analysis that tracks values
    /// and ignores them would silently read stale bindings, so the engine
    /// refuses to run such an analysis on a CFG that has them. Frontends that
    /// keep locals in memory — the Clang one does — never emit parameters, so
    /// most checkers can leave this alone.
    const HANDLES_NODE_PARAMS: bool = false;

    /// The state on entry to the analysis. For a forward view this is the
    /// procedure's precondition; for a backward one, what holds at each exit.
    fn initial(&self, cfg: &Self::Cfg, entry: NodeId) -> Self::Domain;

    /// The abstract effect of one instruction.
    ///
    /// Returning `bottom` means "this instruction cannot complete" — the usual
    /// way to say a `prune` refuted the path. The engine stops walking the
    /// node when the state becomes bottom.
    fn exec_instr(
        &self,
        pre: Self::Domain,
        cfg: &Self::Cfg,
        node: NodeId,
        index: usize,
        instr: &Instr,
    ) -> Self::Domain;

    /// The abstract effect of a node's terminator. Called after the
    /// instructions in a forward view and before them in a backward one.
    fn exec_terminator(
        &self,
        state: Self::Domain,
        cfg: &Self::Cfg,
        node: NodeId,
    ) -> Self::Domain {
        let _ = (cfg, node);
        state
    }

    /// The abstract effect of taking the edge `from → to`.
    ///
    /// The default is the identity, which is right for the common case:
    /// branch conditions live in the `prune` at the top of the target node
    /// rather than on the edge, so there is usually nothing for an edge to do.
    /// Override it to bind node parameters, or to refine state per-successor.
    fn exec_edge(
        &self,
        state: Self::Domain,
        cfg: &Self::Cfg,
        from: NodeId,
        to: NodeId,
    ) -> Self::Domain {
        let _ = (cfg, from, to);
        state
    }
}
