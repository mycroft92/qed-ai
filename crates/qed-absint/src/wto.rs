//! Weak topological ordering (Bourdoncle, 1993).
//!
//! *Efficient chaotic iteration strategies with widenings*, F. Bourdoncle,
//! Formal Methods in Programming and their Applications, LNCS 735.
//!
//! A WTO is a hierarchical ordering of a graph's nodes. Acyclic stretches come
//! out as a flat sequence; each loop becomes a **component** with a
//! distinguished *head*. The engine iterates a component until its head
//! stabilizes, and applies widening **only at heads**.
//!
//! This is why the ordering matters rather than being an implementation
//! detail. Reverse postorder plus "widen wherever a node is revisited too
//! often" also terminates, but it widens at nodes that are not loop heads and
//! it re-stabilizes an inner loop every time an outer one turns over. The WTO
//! makes the widening points exactly the loop heads and stabilizes innermost
//! components first, which is both faster and more precise.
//!
//! For `while (i < n) { ... }` nested in another loop, the ordering reads
//! `outer_head (inner_head body...) tail...`, and the engine's iteration
//! strategy follows the parentheses.

use qed_ir::NodeId;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::fmt;

/// One element of a weak topological ordering.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WtoComponent {
    /// A node with no back edge into it: visit once.
    Node(NodeId),
    /// A loop. Iterate until `head` stabilizes; `body` is itself a WTO, so
    /// nested loops nest here.
    Component {
        head: NodeId,
        body: Vec<WtoComponent>,
    },
}

impl WtoComponent {
    /// The node this component is entered at.
    pub fn head(&self) -> NodeId {
        match self {
            WtoComponent::Node(id) => *id,
            WtoComponent::Component { head, .. } => *head,
        }
    }

    /// Every node in this component, outermost head first.
    pub fn nodes(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<NodeId>) {
        match self {
            WtoComponent::Node(id) => out.push(*id),
            WtoComponent::Component { head, body } => {
                out.push(*head);
                for component in body {
                    component.collect(out);
                }
            }
        }
    }
}

/// A weak topological ordering of a procedure's nodes.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Wto {
    components: Vec<WtoComponent>,
}

/// Bourdoncle's own notation: nodes in order, components parenthesized with
/// their head first, nesting shown by nesting. `#0 (#1 #2 (#3 #4)) #5` is a
/// loop headed at `#1` containing a loop headed at `#3`.
///
/// This is what gets logged when an analysis is slow or imprecise, so it is
/// worth being readable rather than `Debug`-shaped.
impl fmt::Display for Wto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, component) in self.components.iter().enumerate() {
            if at > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{component}")?;
        }
        Ok(())
    }
}

impl fmt::Display for WtoComponent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WtoComponent::Node(id) => write!(f, "{id}"),
            WtoComponent::Component { head, body } => {
                write!(f, "({head}")?;
                for component in body {
                    write!(f, " {component}")?;
                }
                f.write_str(")")
            }
        }
    }
}

impl Wto {
    /// Build the ordering for everything reachable from `entries`.
    ///
    /// More than one entry is normal for a backward view, where every `ret`
    /// and `throw` starts the traversal. Unreachable nodes are absent: the
    /// engine has nothing to say about them, and including them would make the
    /// fixpoint claim things about code that never runs.
    pub fn build(entries: &[NodeId], succs: impl Fn(NodeId) -> Vec<NodeId>) -> Wto {
        let mut builder = Builder {
            dfn: HashMap::new(),
            num: 0,
            stack: Vec::new(),
            partition: VecDeque::new(),
            succs: &succs,
        };
        for entry in entries {
            if builder.dfn(*entry) == 0 {
                builder.visit(*entry);
            }
        }
        Wto {
            components: builder.partition.into_iter().collect(),
        }
    }

    pub fn components(&self) -> &[WtoComponent] {
        &self.components
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    /// Every node in iteration order.
    pub fn nodes(&self) -> Vec<NodeId> {
        self.components.iter().flat_map(|c| c.nodes()).collect()
    }

    /// The loop heads enclosing each node, outermost first. Useful for
    /// reporting ("inside the loop at line N") and for deciding where a
    /// checker may afford to be expensive.
    pub fn nesting(&self) -> HashMap<NodeId, Vec<NodeId>> {
        let mut out = HashMap::new();
        for component in &self.components {
            Self::walk_nesting(component, &mut Vec::new(), &mut out);
        }
        out
    }

    fn walk_nesting(
        component: &WtoComponent,
        enclosing: &mut Vec<NodeId>,
        out: &mut HashMap<NodeId, Vec<NodeId>>,
    ) {
        match component {
            WtoComponent::Node(id) => {
                out.insert(*id, enclosing.clone());
            }
            WtoComponent::Component { head, body } => {
                out.insert(*head, enclosing.clone());
                enclosing.push(*head);
                for inner in body {
                    Self::walk_nesting(inner, enclosing, out);
                }
                enclosing.pop();
            }
        }
    }
}

/// Bourdoncle's construction: Tarjan's SCC walk, with the recursion arranged so
/// that closing an SCC also produces the ordering of its interior.
struct Builder<'a, F: Fn(NodeId) -> Vec<NodeId>> {
    /// Depth-first numbering. `0` means unvisited, `u32::MAX` means finished.
    dfn: HashMap<NodeId, u32>,
    num: u32,
    stack: Vec<NodeId>,
    partition: VecDeque<WtoComponent>,
    succs: &'a F,
}

impl<F: Fn(NodeId) -> Vec<NodeId>> Builder<'_, F> {
    fn dfn(&self, node: NodeId) -> u32 {
        self.dfn.get(&node).copied().unwrap_or(0)
    }

    /// Recursion depth is bounded by the length of the longest simple path in
    /// the CFG. Procedures large enough to overflow the stack here would
    /// already be pathological, but if that ever shows up, this is the place
    /// to switch to an explicit worklist.
    fn visit(&mut self, node: NodeId) -> u32 {
        self.stack.push(node);
        self.num += 1;
        self.dfn.insert(node, self.num);
        let mut head = self.num;
        let mut is_loop = false;

        for succ in (self.succs)(node) {
            let min = if self.dfn(succ) == 0 {
                self.visit(succ)
            } else {
                self.dfn(succ)
            };
            if min <= head {
                head = min;
                is_loop = true;
            }
        }

        if head == self.dfn(node) {
            // `node` closes a strongly connected component.
            self.dfn.insert(node, u32::MAX);
            let mut element = self.stack.pop().expect("node was pushed");
            if is_loop {
                // Reset everything above `node` so `component` can re-walk the
                // interior, which is what produces the nested ordering.
                while element != node {
                    self.dfn.insert(element, 0);
                    element = self.stack.pop().expect("component members were pushed");
                }
                let body = self.component(node);
                self.partition
                    .push_front(WtoComponent::Component { head: node, body });
            } else {
                self.partition.push_front(WtoComponent::Node(node));
            }
        }
        head
    }

    /// The interior ordering of the component headed by `node`, built into a
    /// fresh partition so it nests rather than flattening into the parent.
    fn component(&mut self, node: NodeId) -> Vec<WtoComponent> {
        let saved = std::mem::take(&mut self.partition);
        for succ in (self.succs)(node) {
            if self.dfn(succ) == 0 {
                self.visit(succ);
            }
        }
        let body = std::mem::replace(&mut self.partition, saved);
        body.into_iter().collect()
    }
}
