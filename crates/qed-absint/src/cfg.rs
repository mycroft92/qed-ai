//! CFG views.
//!
//! The fixpoint engine never looks at a [`Procdesc`] directly. It goes through
//! [`ProcCfg`], so the same engine and the same transfer functions serve a
//! forward analysis, a backward one, and one that follows exception edges —
//! by swapping the view rather than by writing three engines.
//!
//! That is why liveness and dead-store cost nothing extra: they are ordinary
//! transfer functions run over [`Backward`].

use qed_ir::{Instr, NodeId, Procdesc};

/// Which way a view runs. The engine needs this only to decide whether a
/// node's terminator is processed before or after its instructions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    Forward,
    Backward,
}

/// A directed view of a procedure's control flow.
pub trait ProcCfg {
    fn direction(&self) -> Direction;

    /// Where the analysis starts. A forward view has one entry; a backward
    /// view has one per `ret`/`throw`.
    fn entries(&self) -> Vec<NodeId>;

    /// Every node the view contains, in no particular order.
    fn nodes(&self) -> Vec<NodeId>;

    /// Nodes control flows *to* in this view's direction.
    fn succs(&self, node: NodeId) -> Vec<NodeId>;

    /// Nodes control flows *from* in this view's direction.
    fn preds(&self, node: NodeId) -> Vec<NodeId>;

    /// The node's instructions, ordered the way this view traverses them —
    /// reversed for a backward view.
    fn instrs(&self, node: NodeId) -> Vec<&Instr>;

    /// The underlying procedure, for transfer functions that need the
    /// terminator, node labels, or attributes.
    fn procdesc(&self) -> &Procdesc;
}

/// Which edges a view follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Edges {
    /// Normal control flow only.
    #[default]
    Normal,
    /// Normal flow plus exception edges. Sound for anything that must hold
    /// even when an exception propagates — resource leaks, lock release.
    Exceptional,
}

/// The ordinary forward view: entry first, following the terminator.
pub struct Forward<'a> {
    proc: &'a Procdesc,
    edges: Edges,
    preds: Vec<Vec<NodeId>>,
}

impl<'a> Forward<'a> {
    pub fn new(proc: &'a Procdesc) -> Self {
        Forward::with_edges(proc, Edges::Normal)
    }

    pub fn with_edges(proc: &'a Procdesc, edges: Edges) -> Self {
        let mut preds = proc.preds();
        if edges == Edges::Exceptional {
            for (index, exn) in proc.exn_preds().into_iter().enumerate() {
                preds[index].extend(exn);
            }
        }
        Forward { proc, edges, preds }
    }
}

impl ProcCfg for Forward<'_> {
    fn direction(&self) -> Direction {
        Direction::Forward
    }

    fn entries(&self) -> Vec<NodeId> {
        vec![self.proc.start()]
    }

    fn nodes(&self) -> Vec<NodeId> {
        self.proc.nodes().iter().map(|n| n.id).collect()
    }

    fn succs(&self, node: NodeId) -> Vec<NodeId> {
        let node = self.proc.node(node);
        let mut out = node.succs();
        if self.edges == Edges::Exceptional {
            out.extend(node.exn_succs.iter().copied());
        }
        out
    }

    fn preds(&self, node: NodeId) -> Vec<NodeId> {
        self.preds[node.0 as usize].clone()
    }

    fn instrs(&self, node: NodeId) -> Vec<&Instr> {
        self.proc.node(node).instrs.iter().collect()
    }

    fn procdesc(&self) -> &Procdesc {
        self.proc
    }
}

/// The reverse view: starts at the procedure's exits, follows edges backwards,
/// and hands back each node's instructions in reverse.
///
/// A backward analysis is then just a transfer function over this view. The
/// engine, the WTO, and the widening machinery are unchanged.
pub struct Backward<'a> {
    proc: &'a Procdesc,
    edges: Edges,
    preds: Vec<Vec<NodeId>>,
}

impl<'a> Backward<'a> {
    pub fn new(proc: &'a Procdesc) -> Self {
        Backward::with_edges(proc, Edges::Normal)
    }

    pub fn with_edges(proc: &'a Procdesc, edges: Edges) -> Self {
        let mut preds = proc.preds();
        if edges == Edges::Exceptional {
            for (index, exn) in proc.exn_preds().into_iter().enumerate() {
                preds[index].extend(exn);
            }
        }
        Backward { proc, edges, preds }
    }
}

impl ProcCfg for Backward<'_> {
    fn direction(&self) -> Direction {
        Direction::Backward
    }

    /// Every node that leaves the procedure. There may be several, and a
    /// procedure whose only exit is `unreachable` has none — in which case the
    /// backward analysis correctly has nothing to say.
    fn entries(&self) -> Vec<NodeId> {
        self.proc.exits()
    }

    fn nodes(&self) -> Vec<NodeId> {
        self.proc.nodes().iter().map(|n| n.id).collect()
    }

    fn succs(&self, node: NodeId) -> Vec<NodeId> {
        self.preds[node.0 as usize].clone()
    }

    fn preds(&self, node: NodeId) -> Vec<NodeId> {
        let node = self.proc.node(node);
        let mut out = node.succs();
        if self.edges == Edges::Exceptional {
            out.extend(node.exn_succs.iter().copied());
        }
        out
    }

    fn instrs(&self, node: NodeId) -> Vec<&Instr> {
        self.proc.node(node).instrs.iter().rev().collect()
    }

    fn procdesc(&self) -> &Procdesc {
        self.proc
    }
}
