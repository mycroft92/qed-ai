//! Strongly connected components, and the DAG they condense to.
//!
//! Mutual recursion is a cycle in the call graph. Tarjan's algorithm finds
//! those cycles; collapsing each one to a single vertex leaves a DAG, and a
//! DAG can be scheduled.
//!
//! # Why the implementation is iterative
//!
//! The textbook Tarjan is recursive, and its recursion depth is the length of
//! the longest simple path in the call graph. A generated parser, a deeply
//! layered C++ codebase, or anything with a long call chain will overflow the
//! stack — and it will do so on a user's code, not in a test. The explicit
//! stack below is uglier and does not have that failure mode.
//!
//! # The order is the useful part
//!
//! Tarjan emits components in **reverse topological order** of the
//! condensation, which is exactly callees-before-callers. That is not a
//! coincidence to be re-derived by sorting afterwards; it falls out of the
//! algorithm, and [`Condensation::components`] preserves it.

use crate::callgraph::{CallGraph, NodeIndex};
use std::collections::BTreeSet;
use tracing::debug;

/// One strongly connected component.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Component {
    /// The procedures in it. A component of one is the common case.
    pub members: Vec<NodeIndex>,
    /// Whether analyzing this component needs iteration: either it has several
    /// members, or one member that calls itself.
    pub recursive: bool,
}

impl Component {
    pub fn is_singleton(&self) -> bool {
        self.members.len() == 1
    }
}

/// The call graph with each cycle collapsed to a vertex.
#[derive(Debug, Default)]
pub struct Condensation {
    /// Components in reverse topological order: callees first.
    components: Vec<Component>,
    /// Which component each procedure belongs to.
    owner: Vec<usize>,
    /// `depends[i]` are the components `components[i]` calls into. Always
    /// earlier in the vector, by the ordering above.
    depends: Vec<BTreeSet<usize>>,
}

impl Condensation {
    /// Run Tarjan over `graph`.
    pub fn of(graph: &CallGraph) -> Condensation {
        let mut state = Tarjan::new(graph);
        for node in graph.nodes() {
            if state.index_of[node].is_none() {
                state.run_from(node, graph);
            }
        }

        let components = state.components;
        let owner = state.owner;

        // Edges between components, derived once the membership is known.
        let mut depends = vec![BTreeSet::new(); components.len()];
        for from in graph.nodes() {
            for to in graph.callees(from) {
                let (a, b) = (owner[from], owner[to]);
                if a != b {
                    depends[a].insert(b);
                }
            }
        }

        debug!(
            components = components.len(),
            recursive = components.iter().filter(|c| c.recursive).count(),
            largest = components.iter().map(|c| c.members.len()).max().unwrap_or(0),
            "condensation built"
        );

        Condensation {
            components,
            owner,
            depends,
        }
    }

    /// Components in reverse topological order — callees before callers.
    pub fn components(&self) -> &[Component] {
        &self.components
    }

    /// The component a procedure belongs to.
    pub fn owner(&self, node: NodeIndex) -> usize {
        self.owner[node]
    }

    /// The components this one calls into. Every one has a lower index.
    pub fn depends_on(&self, component: usize) -> impl Iterator<Item = usize> + '_ {
        self.depends[component].iter().copied()
    }

    pub fn len(&self) -> usize {
        self.components.len()
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }
}

/// Tarjan's state, with the recursion made explicit.
struct Tarjan {
    index_of: Vec<Option<u32>>,
    lowlink: Vec<u32>,
    on_stack: Vec<bool>,
    stack: Vec<NodeIndex>,
    next_index: u32,
    components: Vec<Component>,
    owner: Vec<usize>,
}

/// One frame of the recursion we are not doing.
struct Frame {
    node: NodeIndex,
    /// Which callee to visit next, as an index into the node's callee list.
    at: usize,
}

impl Tarjan {
    fn new(graph: &CallGraph) -> Tarjan {
        let n = graph.len();
        Tarjan {
            index_of: vec![None; n],
            lowlink: vec![0; n],
            on_stack: vec![false; n],
            stack: Vec::new(),
            next_index: 0,
            components: Vec::new(),
            owner: vec![usize::MAX; n],
        }
    }

    fn run_from(&mut self, start: NodeIndex, graph: &CallGraph) {
        let mut frames: Vec<Frame> = vec![Frame { node: start, at: 0 }];
        self.enter(start);

        while let Some(frame) = frames.last_mut() {
            let node = frame.node;
            let callees: Vec<NodeIndex> = graph.callees(node).collect();

            if frame.at < callees.len() {
                let callee = callees[frame.at];
                frame.at += 1;

                match self.index_of[callee] {
                    None => {
                        // Descend. In the recursive form this is the call.
                        self.enter(callee);
                        frames.push(Frame {
                            node: callee,
                            at: 0,
                        });
                    }
                    Some(index) if self.on_stack[callee] => {
                        // A back edge into the component being built.
                        self.lowlink[node] = self.lowlink[node].min(index);
                    }
                    Some(_) => {
                        // Already in a finished component: not our cycle.
                    }
                }
                continue;
            }

            // Every callee visited. In the recursive form this is the return.
            frames.pop();
            if let Some(parent) = frames.last() {
                self.lowlink[parent.node] = self.lowlink[parent.node].min(self.lowlink[node]);
            }

            // A root of a component: pop it off the stack.
            if self.lowlink[node] == self.index_of[node].expect("visited") {
                self.close_component(node, graph);
            }
        }
    }

    fn enter(&mut self, node: NodeIndex) {
        self.index_of[node] = Some(self.next_index);
        self.lowlink[node] = self.next_index;
        self.next_index += 1;
        self.stack.push(node);
        self.on_stack[node] = true;
    }

    fn close_component(&mut self, root: NodeIndex, graph: &CallGraph) {
        let mut members = Vec::new();
        while let Some(node) = self.stack.pop() {
            self.on_stack[node] = false;
            members.push(node);
            if node == root {
                break;
            }
        }
        // Popping yields innermost-first; declaration order reads better in
        // logs and makes the output deterministic.
        members.reverse();

        // A single procedure that calls itself is recursive too, and the
        // component structure alone does not say so.
        let recursive = members.len() > 1
            || graph.callees(root).any(|callee| callee == root);

        let at = self.components.len();
        for member in &members {
            self.owner[*member] = at;
        }
        self.components.push(Component { members, recursive });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qed_ir::Procname;

    fn condense(source: &str) -> (CallGraph, Condensation) {
        let module = qed_textual::parse_module(source).expect("test IR should parse");
        let graph = CallGraph::build([&module]);
        let condensation = Condensation::of(&graph);
        (graph, condensation)
    }

    fn name(text: &str) -> Procname {
        Procname::simple(qed_ir::Symbol::from(text))
    }

    /// Build IR for `f -> [callees]` pairs, so the tests read as graphs.
    fn program(edges: &[(&str, &[&str])]) -> String {
        let mut out = String::from(".language = c\n");
        for (from, tos) in edges {
            out.push_str(&format!("define {from}() : void !1:1 {{\n  #entry [start]:\n"));
            for to in *tos {
                out.push_str(&format!("    call {to}() : void !2:5\n"));
            }
            out.push_str("    ret\n}\n");
        }
        out
    }

    #[test]
    fn a_chain_condenses_to_singletons_callees_first() {
        let (graph, scc) = condense(&program(&[("a", &["b"]), ("b", &["c"]), ("c", &[])]));

        assert_eq!(scc.len(), 3);
        assert!(scc.components().iter().all(Component::is_singleton));
        assert!(scc.components().iter().all(|c| !c.recursive));

        // Reverse topological: c before b before a.
        let order: Vec<Procname> = scc
            .components()
            .iter()
            .map(|c| graph.name(c.members[0]))
            .collect();
        assert_eq!(order, [name("c"), name("b"), name("a")]);
    }

    #[test]
    fn mutual_recursion_becomes_one_component() {
        let (graph, scc) = condense(&program(&[("a", &["b"]), ("b", &["a"]), ("main", &["a"])]));

        let cycle = scc
            .components()
            .iter()
            .find(|c| c.members.len() == 2)
            .expect("a and b should share a component");
        assert!(cycle.recursive);

        let mut names: Vec<Procname> = cycle.members.iter().map(|m| graph.name(*m)).collect();
        names.sort();
        let mut expected = vec![name("a"), name("b")];
        expected.sort();
        assert_eq!(names, expected);
    }

    #[test]
    fn direct_self_recursion_is_marked_recursive() {
        let (_graph, scc) = condense(&program(&[("loop", &["loop"])]));
        assert_eq!(scc.len(), 1);
        assert!(scc.components()[0].is_singleton());
        assert!(
            scc.components()[0].recursive,
            "a self-call is recursion even though the component has one member"
        );
    }

    #[test]
    fn dependencies_always_point_backwards() {
        // This is the property scheduling relies on: everything a component
        // needs has already been processed.
        let (_graph, scc) = condense(&program(&[
            ("a", &["b", "c"]),
            ("b", &["d"]),
            ("c", &["d"]),
            ("d", &[]),
        ]));
        for at in 0..scc.len() {
            for dep in scc.depends_on(at) {
                assert!(dep < at, "component {at} depends on later component {dep}");
            }
        }
    }

    #[test]
    fn a_long_chain_does_not_overflow_the_stack() {
        // The recursive formulation dies here. 20k is comfortably past the
        // default stack for a recursive Tarjan and cheap for this one.
        let mut edges: Vec<(String, Vec<String>)> = Vec::new();
        for at in 0..20_000 {
            let callees = if at + 1 < 20_000 {
                vec![format!("f{}", at + 1)]
            } else {
                vec![]
            };
            edges.push((format!("f{at}"), callees));
        }
        let borrowed: Vec<(&str, Vec<&str>)> = edges
            .iter()
            .map(|(f, cs)| (f.as_str(), cs.iter().map(String::as_str).collect()))
            .collect();
        let pairs: Vec<(&str, &[&str])> =
            borrowed.iter().map(|(f, cs)| (*f, cs.as_slice())).collect();

        let (_graph, scc) = condense(&program(&pairs));
        assert_eq!(scc.len(), 20_000);
    }
}
