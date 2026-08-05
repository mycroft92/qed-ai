//! Procedure control-flow graphs.
//!
//! A node holds a straight-line instruction list and ends in a
//! [`Terminator`]. Successors are *derived* from the terminator rather than
//! stored alongside it, so the two can never disagree.
//!
//! Exceptional successors are separate and present from the start. Adding them
//! later would mean revisiting every traversal in the framework.

use crate::exp::Exp;
use crate::instr::Instr;
use crate::intern::Symbol;
use crate::loc::Loc;
use crate::name::{Annotation, Ident, Procname, Pvar};
use crate::typ::Ty;
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct NodeId(pub u32);

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Where control goes after a node.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Terminator {
    /// Transfer to one of the listed targets. More than one target means the
    /// choice is resolved by the `prune` instructions at the top of each.
    Jump(Vec<JumpTarget>),
    /// Return from the procedure. `None` for a `void` return.
    Ret(Option<Exp>),
    /// Raise an exception.
    Throw(Exp),
    /// Control provably does not reach here.
    Unreachable,
}

/// A jump target and the arguments bound to the target's parameters.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct JumpTarget {
    pub node: NodeId,
    pub args: Vec<Exp>,
}

impl JumpTarget {
    pub fn new(node: NodeId) -> JumpTarget {
        JumpTarget {
            node,
            args: Vec::new(),
        }
    }
}

/// How a node arose. Reporting and a few checkers read this; the fixpoint
/// engine does not.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum NodeKind {
    Start,
    Exit,
    #[default]
    Stmt,
    Prune,
    Join,
    Skip,
}

impl NodeKind {
    pub fn parse(text: &str) -> Option<NodeKind> {
        Some(match text {
            "start" => NodeKind::Start,
            "exit" => NodeKind::Exit,
            "stmt" => NodeKind::Stmt,
            "prune" => NodeKind::Prune,
            "join" => NodeKind::Join,
            "skip" => NodeKind::Skip,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Start => "start",
            NodeKind::Exit => "exit",
            NodeKind::Stmt => "stmt",
            NodeKind::Prune => "prune",
            NodeKind::Join => "join",
            NodeKind::Skip => "skip",
        }
    }
}

/// A basic block.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Node {
    pub id: NodeId,
    pub label: Symbol,
    pub kind: NodeKind,
    pub loc: Loc,
    /// SSA parameters, bound by the arguments of incoming jumps. This is how
    /// the IR expresses phi nodes.
    pub params: Vec<(Ident, Ty)>,
    pub instrs: Vec<Instr>,
    pub terminator: Terminator,
    /// Nodes reachable when an exception propagates out of this one.
    pub exn_succs: Vec<NodeId>,
}

impl Node {
    pub fn new(id: NodeId, label: Symbol) -> Node {
        Node {
            id,
            label,
            kind: NodeKind::Stmt,
            loc: Loc::UNKNOWN,
            params: Vec::new(),
            instrs: Vec::new(),
            terminator: Terminator::Unreachable,
            exn_succs: Vec::new(),
        }
    }

    /// Normal (non-exceptional) successors, derived from the terminator.
    pub fn succs(&self) -> Vec<NodeId> {
        match &self.terminator {
            Terminator::Jump(targets) => targets.iter().map(|t| t.node).collect(),
            Terminator::Ret(_) | Terminator::Throw(_) | Terminator::Unreachable => Vec::new(),
        }
    }
}

/// Everything about a procedure other than its body. A *declared* procedure
/// has attributes and no [`Procdesc`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProcAttributes {
    pub name: Procname,
    pub formals: Vec<(Pvar, Ty)>,
    pub locals: Vec<(Pvar, Ty)>,
    pub captured: Vec<(Pvar, Ty)>,
    pub ret_ty: Ty,
    pub loc: Loc,
    pub is_defined: bool,
    pub annotations: Vec<Annotation>,
}

impl ProcAttributes {
    pub fn new(name: Procname, ret_ty: Ty) -> ProcAttributes {
        ProcAttributes {
            name,
            formals: Vec::new(),
            locals: Vec::new(),
            captured: Vec::new(),
            ret_ty,
            loc: Loc::UNKNOWN,
            is_defined: false,
            annotations: Vec::new(),
        }
    }
}

/// A procedure body: a CFG over [`Node`]s.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Procdesc {
    pub attrs: ProcAttributes,
    nodes: Vec<Node>,
    start: NodeId,
}

impl Procdesc {
    /// Build a procedure from its nodes. `nodes[i].id` must equal `NodeId(i)`;
    /// the start node is `nodes[0]`.
    pub fn new(attrs: ProcAttributes, nodes: Vec<Node>) -> Procdesc {
        debug_assert!(
            nodes.iter().enumerate().all(|(i, n)| n.id.0 as usize == i),
            "node ids must be their own index"
        );
        Procdesc {
            attrs,
            nodes,
            start: NodeId(0),
        }
    }

    pub fn name(&self) -> Procname {
        self.attrs.name
    }

    pub fn start(&self) -> NodeId {
        self.start
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.0 as usize]
    }

    pub fn find_node(&self, label: Symbol) -> Option<NodeId> {
        self.nodes.iter().find(|n| n.label == label).map(|n| n.id)
    }

    /// Predecessors of every node, indexed by node id. Recomputed on demand;
    /// callers that need it repeatedly should cache it.
    pub fn preds(&self) -> Vec<Vec<NodeId>> {
        let mut preds = vec![Vec::new(); self.nodes.len()];
        for node in &self.nodes {
            for succ in node.succs() {
                preds[succ.0 as usize].push(node.id);
            }
        }
        preds
    }

    /// Exceptional predecessors of every node, indexed by node id.
    pub fn exn_preds(&self) -> Vec<Vec<NodeId>> {
        let mut preds = vec![Vec::new(); self.nodes.len()];
        for node in &self.nodes {
            for succ in &node.exn_succs {
                preds[succ.0 as usize].push(node.id);
            }
        }
        preds
    }

    /// Nodes whose terminator leaves the procedure.
    pub fn exits(&self) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|n| matches!(n.terminator, Terminator::Ret(_) | Terminator::Throw(_)))
            .map(|n| n.id)
            .collect()
    }
}
