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

// --------------------------------------------------------------- Disjunctive

use crate::combinators::Disjuncts;

/// Run any analysis over a bounded set of alternatives instead of one merged
/// state.
///
/// This is the whole adapter. Alternatives arise at **joins**, not from
/// instructions — two incoming edges contribute two states rather than one
/// merged one — so an instruction is simply executed in each, and the domain's
/// `join` does the rest.
///
/// # What it buys, and what it does not
///
/// It preserves the *opportunity* to refute a path. Something else has to take
/// it: the wrapped analysis must be able to reach `bottom` at a `prune`, which
/// in practice means it tracks values.
///
/// ```text
///   if (cond) { var = 5; }        two alternatives survive the join:
///   ...                             one with cond ≠ 0 and var assigned
///   if (cond) { read var; }         one with cond == 0 and var not
/// ```
///
/// In the second alternative a scalar domain holds `cond == 0`, so the
/// `prune cond` at the top of the then-branch refutes it and the read is never
/// reached with `var` unassigned. Merged into one state, `cond` joins to ⊤ and
/// the refutation is impossible — which is the false positive this exists to
/// remove.
///
/// Wrapping an analysis that cannot contradict itself — a plain set of
/// variables, say — buys nothing but cost.
///
/// # Cost
///
/// Linear in `MAX`: every alternative pays for every instruction of every
/// iteration. `Effort` presets sensible bounds.
pub struct Disjunctive<A, const MAX: usize> {
    inner: A,
}

impl<A, const MAX: usize> Disjunctive<A, MAX> {
    pub fn new(inner: A) -> Self {
        Disjunctive { inner }
    }

    /// The wrapped analysis, for reporting rules that need to ask it questions.
    pub fn inner(&self) -> &A {
        &self.inner
    }
}

impl<A: TransferFunctions, const MAX: usize> TransferFunctions for Disjunctive<A, MAX> {
    type Domain = Disjuncts<A::Domain, MAX>;
    type Cfg = A::Cfg;

    const HANDLES_NODE_PARAMS: bool = A::HANDLES_NODE_PARAMS;

    fn initial(&self, cfg: &Self::Cfg, entry: NodeId) -> Self::Domain {
        Disjuncts::single(self.inner.initial(cfg, entry))
    }

    fn exec_instr(
        &self,
        pre: Self::Domain,
        cfg: &Self::Cfg,
        node: NodeId,
        index: usize,
        instr: &Instr,
    ) -> Self::Domain {
        // `map` drops alternatives that became bottom, so a `prune` refuting
        // one alternative removes it and leaves the others alone. That is the
        // entire mechanism.
        pre.map(|state| self.inner.exec_instr(state.clone(), cfg, node, index, instr))
    }

    fn exec_terminator(&self, state: Self::Domain, cfg: &Self::Cfg, node: NodeId) -> Self::Domain {
        state.map(|one| self.inner.exec_terminator(one.clone(), cfg, node))
    }

    fn exec_edge(
        &self,
        state: Self::Domain,
        cfg: &Self::Cfg,
        from: NodeId,
        to: NodeId,
    ) -> Self::Domain {
        state.map(|one| self.inner.exec_edge(one.clone(), cfg, from, to))
    }
}
