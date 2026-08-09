//! Who calls whom.
//!
//! The call graph is what turns a pile of procedures into an order. Its edges
//! come from one place — `Instr::Call` — and the only interesting question is
//! what to do when the callee is not a name.
//!
//! # Unresolved calls are recorded, not dropped
//!
//! `callee` is an expression, so a call through a function pointer, a virtual
//! dispatch, or a closure has no statically known target. Those become
//! [`CallSite::Unresolved`] rather than vanishing. A checker that assumes an
//! unresolved call does nothing is unsound, and the graph is where that fact
//! has to survive — by the time scheduling has finished, the information is
//! gone.

use qed_ir::{Const, Exp, Instr, Module, Procdesc, Procname};
use std::collections::{BTreeSet, HashMap, HashSet};
use tracing::{debug, warn};

/// A procedure in the graph, identified by index.
pub type NodeIndex = usize;

/// What a call site resolved to.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum CallSite {
    /// A direct call to a named procedure.
    Direct(Procname),
    /// A call whose target is not statically known: a function pointer, a
    /// virtual dispatch, or a closure invocation.
    Unresolved,
}

/// The call graph over every procedure the run knows about.
#[derive(Debug, Default)]
pub struct CallGraph {
    /// Procedures, in a stable order. Index is the node id.
    procs: Vec<Procname>,
    index: HashMap<Procname, NodeIndex>,
    /// `callees[i]` are the procedures `procs[i]` calls, deduplicated.
    callees: Vec<BTreeSet<NodeIndex>>,
    /// The same edges reversed. Incremental analysis walks *up* the graph —
    /// a changed procedure invalidates its callers, not its callees — so this
    /// direction is as load-bearing as the forward one.
    callers: Vec<BTreeSet<NodeIndex>>,
    /// Callees named but not defined anywhere in the run — an external
    /// library, or a translation unit that was not captured.
    external: Vec<BTreeSet<Procname>>,
    /// Procedures with at least one call through an expression.
    unresolved: HashSet<NodeIndex>,
    /// Procedures that have a body. A declaration is a graph node — something
    /// calls it — but nothing schedules it.
    defined: Vec<bool>,
    /// Procedures whose body came from a model rather than from the program.
    ///
    /// Kept so that findings inside a model can be suppressed, so a caller's
    /// finding can record `ModelUsed`, and so `MissingSummary` is not reported
    /// for something deliberately described. See `docs/MODELS.md`.
    modelled: HashSet<Procname>,
}

impl CallGraph {
    /// Build the graph over every procedure in `modules`.
    ///
    /// Procedures are keyed by `Procname`, so two translation units defining
    /// the same name collapse into one node. That is right for C's external
    /// linkage and wrong for `static` functions — which is a known gap, and
    /// the reason `Procname` will eventually need translation-unit identity.
    /// See `docs/DRIVER.md`.
    pub fn build<'a>(modules: impl IntoIterator<Item = &'a Module>) -> CallGraph {
        CallGraph::build_with_models(modules, std::iter::empty())
    }

    /// Build over the program's own units plus a set of model units.
    ///
    /// Precedence is `docs/MODELS.md` §4: **a real definition always wins**. A
    /// model describes a procedure the analysis base does not define, so a
    /// program that defines `malloc` gets its own, and the model is recorded as
    /// shadowed rather than silently merged.
    pub fn build_with_models<'a>(
        modules: impl IntoIterator<Item = &'a Module>,
        models: impl IntoIterator<Item = &'a Module>,
    ) -> CallGraph {
        let mut graph = CallGraph::default();
        let program: Vec<&Module> = modules.into_iter().collect();
        let models: Vec<&Module> = models.into_iter().collect();

        // Which procedures the program defines for itself. Anything here beats
        // a model of the same name.
        let defined_by_program: HashSet<Procname> = program
            .iter()
            .flat_map(|module| module.procedures.iter())
            .filter(|proc| proc.attrs.is_defined)
            .map(|proc| proc.name())
            .collect();

        for module in &models {
            for proc in &module.procedures {
                if defined_by_program.contains(&proc.name()) {
                    debug!(
                        procedure = %proc.name(),
                        "model shadowed by a definition in the analysis base"
                    );
                    continue;
                }
                graph.modelled.insert(proc.name());
            }
        }

        graph.build_into(program.into_iter().chain(models));
        graph
    }

    fn build_into<'a>(&mut self, modules: impl IntoIterator<Item = &'a Module>) {
        let graph = self;

        // Two passes: every procedure becomes a node before any edge is added,
        // so an edge never has to create the node it points at and ordering
        // between modules cannot change the result.
        let modules: Vec<&Module> = modules.into_iter().collect();
        for module in &modules {
            for proc in &module.procedures {
                graph.intern(proc.name(), proc.attrs.is_defined);
            }
            for decl in &module.declarations {
                graph.intern(decl.name, false);
            }
        }
        for module in &modules {
            for proc in &module.procedures {
                graph.add_edges(proc);
            }
        }

        debug!(
            procedures = graph.procs.len(),
            defined = graph.defined.iter().filter(|d| **d).count(),
            edges = graph.callees.iter().map(BTreeSet::len).sum::<usize>(),
            unresolved = graph.unresolved.len(),
            modelled = graph.modelled.len(),
            "call graph built"
        );
    }

    /// Whether this procedure's body came from a model.
    pub fn is_modelled(&self, node: NodeIndex) -> bool {
        self.modelled.contains(&self.procs[node])
    }

    /// The statically known callees of `node` that are described by a model.
    ///
    /// What a finding in `node` rests on, and the source of its
    /// [`ModelUsed`](qed_report::Approximation::ModelUsed) approximations.
    pub fn modelled_callees(&self, node: NodeIndex) -> Vec<Procname> {
        let mut out: Vec<Procname> = self
            .callees(node)
            .map(|callee| self.procs[callee])
            .filter(|name| self.modelled.contains(name))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn intern(&mut self, name: Procname, defined: bool) -> NodeIndex {
        if let Some(at) = self.index.get(&name) {
            // A later definition upgrades an earlier declaration.
            self.defined[*at] |= defined;
            return *at;
        }
        let at = self.procs.len();
        self.procs.push(name);
        self.index.insert(name, at);
        self.callees.push(BTreeSet::new());
        self.callers.push(BTreeSet::new());
        self.external.push(BTreeSet::new());
        self.defined.push(defined);
        at
    }

    fn add_edges(&mut self, proc: &Procdesc) {
        let Some(&from) = self.index.get(&proc.name()) else {
            return;
        };
        for node in proc.nodes() {
            for instr in &node.instrs {
                let Instr::Call { callee, .. } = instr else {
                    continue;
                };
                match callee {
                    Exp::Const(Const::Fun(name)) => match self.index.get(name) {
                        Some(&to) => {
                            self.callees[from].insert(to);
                            self.callers[to].insert(from);
                        }
                        None => {
                            self.external[from].insert(*name);
                        }
                    },
                    Exp::Closure { name, .. } => {
                        // A closure literal in callee position names its body,
                        // so this one *is* resolved.
                        let to = self.intern(*name, false);
                        self.callees[from].insert(to);
                        self.callers[to].insert(from);
                    }
                    _ => {
                        self.unresolved.insert(from);
                    }
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.procs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.procs.is_empty()
    }

    pub fn name(&self, node: NodeIndex) -> Procname {
        self.procs[node]
    }

    pub fn node(&self, name: Procname) -> Option<NodeIndex> {
        self.index.get(&name).copied()
    }

    pub fn callees(&self, node: NodeIndex) -> impl Iterator<Item = NodeIndex> + '_ {
        self.callees[node].iter().copied()
    }

    /// The procedures that call `node`.
    ///
    /// This is the direction incremental analysis walks: when a procedure's
    /// summary changes, everything that reads that summary has to be looked at
    /// again. Note it is *statically known* callers only — a caller that
    /// reaches `node` through a function pointer is not here, which is why
    /// [`has_unresolved_calls`](Self::has_unresolved_calls) has to be
    /// consulted before concluding that nothing else is affected.
    pub fn callers(&self, node: NodeIndex) -> impl Iterator<Item = NodeIndex> + '_ {
        self.callers[node].iter().copied()
    }

    /// Every procedure that reaches `node` by any chain of calls, `node`
    /// excluded unless it is part of a cycle that reaches itself.
    ///
    /// The transitive closure of [`callers`](Self::callers), which is the
    /// worst case an incremental run has to consider when a summary changes
    /// and nothing prunes the walk.
    pub fn transitive_callers(&self, node: NodeIndex) -> BTreeSet<NodeIndex> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<NodeIndex> = self.callers(node).collect();
        while let Some(at) = stack.pop() {
            if seen.insert(at) {
                stack.extend(self.callers(at));
            }
        }
        seen
    }

    /// Whether this procedure has a body in the analyzed set.
    pub fn is_defined(&self, node: NodeIndex) -> bool {
        self.defined[node]
    }

    /// Whether this procedure calls anything the graph could not resolve.
    ///
    /// A checker producing a summary for such a procedure must account for an
    /// unknown callee, or declare itself [`Soundness::Degraded`].
    ///
    /// [`Soundness::Degraded`]: qed_report::Soundness::Degraded
    pub fn has_unresolved_calls(&self, node: NodeIndex) -> bool {
        self.unresolved.contains(&node)
    }

    /// Named callees with no definition anywhere in the run.
    pub fn external_callees(&self, node: NodeIndex) -> impl Iterator<Item = Procname> + '_ {
        self.external[node].iter().copied()
    }

    pub fn nodes(&self) -> impl Iterator<Item = NodeIndex> {
        0..self.procs.len()
    }

    /// Warn once about the shape of the graph, for a log a user can act on.
    pub fn report_gaps(&self) {
        let undefined: Vec<Procname> = self
            .nodes()
            .filter(|n| !self.is_defined(*n))
            .map(|n| self.name(n))
            .collect();
        if !undefined.is_empty() {
            debug!(
                count = undefined.len(),
                "procedures called but not defined in this run"
            );
        }
        let unresolved = self.unresolved.len();
        if unresolved > 0 {
            warn!(
                procedures = unresolved,
                "procedures contain calls whose target is not statically known; \
                 summaries for these rest on an unknown callee"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_of(source: &str) -> CallGraph {
        let module = qed_textual::parse_module(source).expect("test IR should parse");
        CallGraph::build([&module])
    }

    fn name(text: &str) -> Procname {
        Procname::simple(qed_ir::Symbol::from(text))
    }

    #[test]
    fn edges_are_navigable_in_both_directions() {
        let graph = graph_of(
            r#"
.language = c
define leaf() : void !1:1 {
  #entry [start]:
    ret
}
define middle() : void !5:1 {
  #entry [start]:
    call leaf() : void !6:5
    ret
}
define top() : void !10:1 {
  #entry [start]:
    call middle() : void !11:5
    ret
}
"#,
        );
        let leaf = graph.node(name("leaf")).unwrap();
        let middle = graph.node(name("middle")).unwrap();
        let top = graph.node(name("top")).unwrap();

        assert_eq!(graph.callers(leaf).collect::<Vec<_>>(), [middle]);
        assert_eq!(graph.callers(top).count(), 0);
        assert_eq!(
            graph.transitive_callers(leaf).into_iter().collect::<Vec<_>>(),
            [middle, top],
            "a change in leaf can reach top"
        );
    }

    #[test]
    fn transitive_callers_terminates_on_a_cycle() {
        let graph = graph_of(
            r#"
.language = c
define a() : void !1:1 {
  #entry [start]:
    call b() : void !2:5
    ret
}
define b() : void !5:1 {
  #entry [start]:
    call a() : void !6:5
    ret
}
"#,
        );
        let a = graph.node(name("a")).unwrap();
        assert_eq!(graph.transitive_callers(a).len(), 2);
    }

    #[test]
    fn direct_calls_become_edges() {
        let graph = graph_of(
            r#"
.language = c
define callee() : void !1:1 {
  #entry [start]:
    ret
}
define caller() : void !5:1 {
  #entry [start]:
    call callee() : void !6:5
    ret
}
"#,
        );
        let caller = graph.node(name("caller")).unwrap();
        let callee = graph.node(name("callee")).unwrap();
        assert_eq!(graph.callees(caller).collect::<Vec<_>>(), [callee]);
        assert_eq!(graph.callees(callee).count(), 0);
    }

    #[test]
    fn a_repeated_call_is_one_edge() {
        let graph = graph_of(
            r#"
.language = c
define callee() : void !1:1 {
  #entry [start]:
    ret
}
define caller() : void !5:1 {
  #entry [start]:
    call callee() : void !6:5
    call callee() : void !7:5
    ret
}
"#,
        );
        let caller = graph.node(name("caller")).unwrap();
        assert_eq!(graph.callees(caller).count(), 1);
    }

    #[test]
    fn an_undefined_callee_is_external_not_an_edge() {
        let graph = graph_of(
            r#"
.language = c
declare malloc(&p0 : u64) : *void !1:1
define caller() : *void !2:1 {
  #entry [start]:
    %n0 = call malloc(8 : u64) : *void !3:5
    ret %n0
}
"#,
        );
        let caller = graph.node(name("caller")).unwrap();
        let malloc = graph.node(name("malloc")).unwrap();
        // `malloc` is declared, so it is a node and an ordinary edge; it just
        // has no body to schedule.
        assert!(!graph.is_defined(malloc));
        assert_eq!(graph.callees(caller).collect::<Vec<_>>(), [malloc]);
    }

    #[test]
    fn an_indirect_call_is_recorded_as_unresolved() {
        let graph = graph_of(
            r#"
.language = c
define caller(&f : *void) : void !1:1 {
  #entry [start]:
    %n0 = load &f : *void !2:5
    call [indirect] %n0() : void !2:5
    ret
}
"#,
        );
        let caller = graph.node(name("caller")).unwrap();
        assert!(graph.has_unresolved_calls(caller));
        assert_eq!(graph.callees(caller).count(), 0);
    }
}
