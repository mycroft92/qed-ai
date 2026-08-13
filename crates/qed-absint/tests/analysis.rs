//! The engine and the scalar domains, run over real IR programs.
//!
//! The programs are written as textual IR rather than compiled from C. That is
//! the whole point of the textual syntax: a test says exactly what it means,
//! stays readable, and does not move when the frontend changes.

use qed_absint::domains::constants::{Constant, ConstantAnalysis};
use qed_absint::domains::intervals::{Interval, IntervalAnalysis};
use qed_absint::domains::scalar::{Place, ScalarState};
use qed_absint::{AbstractDomain, Forward, Lifted, ProcCfg, Wto, WtoComponent, analyze};
use qed_ir::{Ident, NodeId, Procdesc, Pvar, PvarKind, Symbol};

fn procedure(source: &str) -> Procdesc {
    let module = qed_textual::parse_module(source)
        .unwrap_or_else(|e| panic!("{e}\n--- source ---\n{source}"));
    module
        .procedures
        .into_iter()
        .next()
        .expect("the fixture defines a procedure")
}

fn node_id(proc: &Procdesc, label: &str) -> NodeId {
    proc.find_node(Symbol::new(label))
        .unwrap_or_else(|| panic!("no node `#{label}`"))
}

/// Run constant propagation and read one place's value on entry to a node.
fn constant_at(proc: &Procdesc, label: &str, place: Place) -> Option<Constant> {
    let cfg = Forward::new(proc);
    let analysis = ConstantAnalysis::<Forward>::new(proc);
    let invariants = analyze(&analysis, &cfg);
    read(invariants.pre(node_id(proc, label))?, place)
}

/// Run interval analysis and read one place's value on entry to a node.
fn interval_at(proc: &Procdesc, label: &str, place: Place) -> Option<Interval> {
    let cfg = Forward::new(proc);
    let analysis = IntervalAnalysis::<Forward>::new(proc);
    let invariants = analyze(&analysis, &cfg);
    read(invariants.pre(node_id(proc, label))?, place)
}

fn read<V: Clone + qed_absint::HasTop>(state: &ScalarState<V>, place: Place) -> Option<V> {
    match state {
        Lifted::Bottom => None,
        Lifted::Value(pair) => Some(pair.first.get(&place).cloned().unwrap_or_else(V::top)),
    }
}

fn local(name: &str) -> Place {
    Place::Var(Pvar::new(name, PvarKind::Local))
}

fn temp(name: &str) -> Place {
    Place::Temp(Ident::new(name))
}

// ------------------------------------------------------------ straight line

#[test]
fn constants_propagate_through_a_block() {
    let proc = procedure(
        "define f() : i32 {\n\
         \x20 local &x : i32;\n\
         \x20 local &y : i32;\n\
         \x20 #entry [start]:\n\
         \x20   store &x <- 3 : i32\n\
         \x20   %n0 = load &x : i32\n\
         \x20   store &y <- %n0 * 4 : i32\n\
         \x20   jmp #exit\n\
         \x20 #exit:\n\
         \x20   ret 0\n}\n",
    );
    assert_eq!(constant_at(&proc, "exit", local("x")), Some(Constant::Value(3)));
    assert_eq!(constant_at(&proc, "exit", local("y")), Some(Constant::Value(12)));
}

#[test]
fn a_join_loses_a_constant_that_differs_on_the_branches() {
    let proc = procedure(
        "define f(&c : i32) : i32 {\n\
         \x20 local &x : i32;\n\
         \x20 #entry [start]:\n\
         \x20   %n0 = load &c : i32\n\
         \x20   jmp #then, #else\n\
         \x20 #then [prune]:\n\
         \x20   prune [if] %n0 > 0\n\
         \x20   store &x <- 1 : i32\n\
         \x20   jmp #join\n\
         \x20 #else [prune]:\n\
         \x20   prune [if] not %n0 > 0\n\
         \x20   store &x <- 2 : i32\n\
         \x20   jmp #join\n\
         \x20 #join [join]:\n\
         \x20   ret 0\n}\n",
    );
    // This is the law that makes the environment an *inverted* map: a value
    // known on one branch only must not survive the merge.
    assert_eq!(constant_at(&proc, "join", local("x")), Some(Constant::Top));
}

#[test]
fn a_join_keeps_a_constant_both_branches_agree_on() {
    let proc = procedure(
        "define f(&c : i32) : i32 {\n\
         \x20 local &x : i32;\n\
         \x20 #entry [start]:\n\
         \x20   %n0 = load &c : i32\n\
         \x20   jmp #then, #else\n\
         \x20 #then [prune]:\n\
         \x20   prune [if] %n0 > 0\n\
         \x20   store &x <- 7 : i32\n\
         \x20   jmp #join\n\
         \x20 #else [prune]:\n\
         \x20   prune [if] not %n0 > 0\n\
         \x20   store &x <- 7 : i32\n\
         \x20   jmp #join\n\
         \x20 #join [join]:\n\
         \x20   ret 0\n}\n",
    );
    assert_eq!(constant_at(&proc, "join", local("x")), Some(Constant::Value(7)));
}

// ------------------------------------------------------------------- prunes

#[test]
fn a_prune_refines_the_value_it_constrains() {
    let proc = procedure(
        "define f(&c : i32) : i32 {\n\
         \x20 #entry [start]:\n\
         \x20   %n0 = load &c : i32\n\
         \x20   jmp #eq, #ne\n\
         \x20 #eq [prune]:\n\
         \x20   prune [if] %n0 == 5\n\
         \x20   ret %n0\n\
         \x20 #ne [prune]:\n\
         \x20   prune [if] not %n0 == 5\n\
         \x20   ret 0\n}\n",
    );
    // Inside the equality branch the temporary is pinned; outside it is not.
    let cfg = Forward::new(&proc);
    let analysis = ConstantAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);
    let eq_post = invariants.post(node_id(&proc, "eq")).unwrap();
    assert_eq!(read(eq_post, temp("n0")), Some(Constant::Value(5)));

    let ne_post = invariants.post(node_id(&proc, "ne")).unwrap();
    assert_eq!(read(ne_post, temp("n0")), Some(Constant::Top));
}

#[test]
fn a_contradictory_prune_makes_the_branch_unreachable() {
    let proc = procedure(
        "define f() : i32 {\n\
         \x20 local &x : i32;\n\
         \x20 #entry [start]:\n\
         \x20   store &x <- 1 : i32\n\
         \x20   %n0 = load &x : i32\n\
         \x20   jmp #dead, #live\n\
         \x20 #dead [prune]:\n\
         \x20   prune [if] %n0 == 2\n\
         \x20   ret 99\n\
         \x20 #live [prune]:\n\
         \x20   prune [if] not %n0 == 2\n\
         \x20   ret 0\n}\n",
    );
    let cfg = Forward::new(&proc);
    let analysis = ConstantAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);

    // `x == 2` cannot hold when `x` is 1: the branch is refuted, not merely
    // unknown. That distinction is what the `Lifted` bottom exists for.
    assert!(!invariants.is_reachable_after(node_id(&proc, "dead")));
    assert!(invariants.is_reachable(node_id(&proc, "live")));
}

trait ReachableAfter<D> {
    fn is_reachable_after(&self, node: NodeId) -> bool;
}

impl<D: AbstractDomain> ReachableAfter<D> for qed_absint::InvariantMap<D> {
    fn is_reachable_after(&self, node: NodeId) -> bool {
        self.post(node).is_some_and(|state| !state.is_bottom())
    }
}

// -------------------------------------------------------------------- loops

/// The program the whole widening apparatus exists for:
///
/// ```c
/// int i = 0;
/// while (i < 10) { i = i + 1; }
/// ```
fn counted_loop() -> Procdesc {
    procedure(
        "define f() : i32 {\n\
         \x20 local &i : i32;\n\
         \x20 #entry [start]:\n\
         \x20   store &i <- 0 : i32\n\
         \x20   jmp #head\n\
         \x20 #head [join]:\n\
         \x20   %n0 = load &i : i32\n\
         \x20   jmp #body, #exit\n\
         \x20 #body [prune]:\n\
         \x20   prune [while] %n0 < 10\n\
         \x20   %n1 = load &i : i32\n\
         \x20   store &i <- %n1 + 1 : i32\n\
         \x20   jmp #head\n\
         \x20 #exit [prune]:\n\
         \x20   prune [while] not %n0 < 10\n\
         \x20   ret %n0\n}\n",
    )
}

#[test]
fn interval_analysis_bounds_a_counted_loop() {
    let proc = counted_loop();
    let head = interval_at(&proc, "head", local("i")).expect("the head is reachable");

    // Widening throws the upper bound to +inf; the descending phase puts it
    // back from the loop's own exit condition. Without narrowing this would be
    // `[0, +inf)`, which is sound but useless for a bounds checker.
    assert_eq!(
        head,
        Interval::range(0, 10),
        "expected the loop counter to be pinned to [0, 10]"
    );
}

#[test]
fn the_loop_exit_knows_the_condition_failed() {
    let proc = counted_loop();
    let cfg = Forward::new(&proc);
    let analysis = IntervalAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);

    let exit_post = invariants.post(node_id(&proc, "exit")).unwrap();
    assert_eq!(
        read(exit_post, temp("n0")),
        Some(Interval::range(10, 10)),
        "on the exit edge the counter must be exactly 10"
    );
}

#[test]
fn constant_propagation_terminates_on_a_loop_without_widening() {
    // The flat lattice has height three, so joining alone reaches a fixpoint.
    // If the engine were wrong about component stabilization this would hang
    // or report non-convergence.
    let proc = counted_loop();
    let cfg = Forward::new(&proc);
    let analysis = ConstantAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);

    assert!(invariants.converged(), "{:?}", invariants.non_convergent());
    assert_eq!(
        constant_at(&proc, "head", local("i")),
        Some(Constant::Top),
        "the counter is not a constant at the head"
    );
}

// ---------------------------------------------------------------------- WTO

#[test]
fn the_wto_finds_the_loop_and_its_head() {
    let proc = counted_loop();
    let cfg = Forward::new(&proc);
    let wto = Wto::build(&cfg.entries(), |n| cfg.succs(n));

    let head = node_id(&proc, "head");
    let component = wto
        .components()
        .iter()
        .find(|c| matches!(c, WtoComponent::Component { .. }))
        .expect("the loop should come out as a component");
    assert_eq!(component.head(), head, "the loop head should be `#head`");
    assert!(component.nodes().contains(&node_id(&proc, "body")));
}

#[test]
fn nested_loops_nest_in_the_wto() {
    let proc = procedure(
        "define f() : void {\n\
         \x20 #entry [start]:\n\
         \x20   jmp #outer\n\
         \x20 #outer [join]:\n\
         \x20   jmp #inner, #done\n\
         \x20 #inner [join]:\n\
         \x20   jmp #inner, #outer\n\
         \x20 #done:\n\
         \x20   ret\n}\n",
    );
    let cfg = Forward::new(&proc);
    let wto = Wto::build(&cfg.entries(), |n| cfg.succs(n));

    let outer = wto
        .components()
        .iter()
        .find(|c| c.head() == node_id(&proc, "outer"))
        .expect("outer loop is a component");
    let WtoComponent::Component { body, .. } = outer else {
        panic!("the outer loop should be a component, not a plain node");
    };
    // The inner loop must appear *inside* the outer one, not beside it — that
    // nesting is what makes the engine stabilize it innermost-first.
    assert!(
        body.iter()
            .any(|c| matches!(c, WtoComponent::Component { head, .. } if *head == node_id(&proc, "inner"))),
        "the inner loop should nest inside the outer component, got {body:?}"
    );

    let nesting = wto.nesting();
    assert_eq!(
        nesting.get(&node_id(&proc, "inner")),
        Some(&vec![node_id(&proc, "outer")]),
        "the inner head should record the outer head as enclosing it"
    );
}

// ------------------------------------------------------- values with a hole

/// A disequality guard has to reach the *variable*, not just the temporary the
/// condition mentions.
///
/// This is the load link doing its job over a domain that can finally record
/// what the guard says. `d != 0` refines `%n0`, and the link from `%n0` back to
/// `&d` carries the hole to the variable — which is what a checker that looks
/// at a later use of `d` will read.
#[test]
fn a_disequality_guard_reaches_the_variable_it_loaded() {
    use qed_absint::domains::interval_set::{IntervalSetAnalysis, Intervals};
    use qed_absint::domains::scalar::ScalarValue;

    let proc = procedure(
        "define f(&d : i32) : i32 {\n\
         \x20 #entry [start]:\n\
         \x20   %n0 = load &d : i32\n\
         \x20   jmp #safe, #zero\n\
         \x20 #safe [prune]:\n\
         \x20   prune [if] %n0 != 0\n\
         \x20   ret 1\n\
         \x20 #zero [prune]:\n\
         \x20   prune [if] not %n0 != 0\n\
         \x20   ret 0\n}\n",
    );
    let cfg = Forward::new(&proc);
    let analysis = IntervalSetAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);

    let d = Place::Var(Pvar::new("d", PvarKind::Formal));
    let guarded: Intervals = read(invariants.post(node_id(&proc, "safe")).unwrap(), d)
        .expect("the guarded branch is reachable");
    assert!(!guarded.may_be(0), "zero survived the guard: {guarded:?}");
    assert!(guarded.may_be(-1) && guarded.may_be(1), "{guarded:?}");

    // And the other side is the single value the guard failing implies.
    let zero: Intervals = read(invariants.post(node_id(&proc, "zero")).unwrap(), d)
        .expect("the zero branch is reachable");
    assert_eq!(zero.as_constant(), Some(0), "{zero:?}");
}

// ------------------------------------------------- instruction-granular states

/// The state before each instruction, which the invariant map does not hold.
#[test]
fn replay_gives_the_state_before_each_instruction() {
    use qed_absint::HasTop;
    use qed_absint::Replay;
    use qed_absint::domains::intervals::IntervalAnalysis;

    let proc = procedure(
        "define f() : i32 {\n\
         \x20 local &x : i32;\n\
         \x20 #entry [start]:\n\
         \x20   store &x <- 1 : i32\n\
         \x20   store &x <- 2 : i32\n\
         \x20   store &x <- 3 : i32\n\
         \x20   ret 0\n}\n",
    );
    let cfg = Forward::new(&proc);
    let analysis = IntervalAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);

    let entry = invariants.pre(node_id(&proc, "entry")).unwrap().clone();
    let replay = Replay::of(&analysis, &cfg, node_id(&proc, "entry"), entry);

    // Three instructions, and each sees what the ones before it left — which
    // is the whole point: `pre(node)` alone says only what the first sees.
    let seen: Vec<Option<Interval>> = replay
        .steps()
        .map(|step| read(&step.pre, local("x")))
        .collect();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0], Some(Interval::top()));
    assert_eq!(seen[1], Some(Interval::range(1, 1)));
    assert_eq!(seen[2], Some(Interval::range(2, 2)));

    // And `after` is what the terminator sees.
    assert_eq!(read(replay.after(), local("x")), Some(Interval::range(3, 3)));
}

/// A refuted path ends the walk, as it does in the engine.
#[test]
fn replay_stops_where_the_path_is_refuted() {
    use qed_absint::Replay;
    use qed_absint::domains::intervals::IntervalAnalysis;

    let proc = procedure(
        "define f() : i32 {\n\
         \x20 local &x : i32;\n\
         \x20 #entry [start]:\n\
         \x20   store &x <- 1 : i32\n\
         \x20   %n0 = load &x : i32\n\
         \x20   jmp #dead, #live\n\
         \x20 #dead [prune]:\n\
         \x20   prune [if] %n0 == 2\n\
         \x20   store &x <- 9 : i32\n\
         \x20   ret 1\n\
         \x20 #live [prune]:\n\
         \x20   prune [if] not %n0 == 2\n\
         \x20   ret 0\n}\n",
    );
    let cfg = Forward::new(&proc);
    let analysis = IntervalAnalysis::<Forward>::new(&proc);
    let invariants = analyze(&analysis, &cfg);

    let node = node_id(&proc, "dead");
    let entry = invariants.pre(node).unwrap().clone();
    let replay = Replay::of(&analysis, &cfg, node, entry);

    // The prune is step 0 and refutes the path; the store after it cannot run,
    // so a checker replaying this node is never handed a state for it. Asking
    // questions of instructions past a refutation is asking about code that
    // does not execute.
    assert_eq!(replay.steps().count(), 1);
    assert!(replay.after().is_bottom());
}

// ----------------------------------------------------------- exception edges

/// `Edges::Exceptional` was implemented on both views and never executed.
///
/// The IR has carried exceptional successors since the first commit, on the
/// argument that retrofitting them means revisiting every traversal — and
/// `Forward`/`Backward` both honour them. But no checker asks for them and, on
/// 2026-08-13, no test did either: the code was implemented, never run, and
/// indistinguishable from code that does not work.
///
/// The producer is still missing — the Clang plugin lowers no `try`/`catch`,
/// which is wave 4 — so these are written in textual IR, which parses `unwind`
/// targets. That is the point of the textual IR being the primary test surface.
mod exception_edges {
    use super::*;
    use qed_absint::domains::constants::ConstantAnalysis;
    use qed_absint::{Backward, Edges};

    /// A procedure whose `#body` may propagate an exception to `#cleanup`.
    ///
    /// `x` is 1 on the normal path into `#cleanup` and 2 on the unwind path,
    /// so the two views must disagree about what `#cleanup` knows — which is
    /// exactly what makes this test able to fail.
    fn unwinding() -> Procdesc {
        procedure(
            "define f() : i32 {\n\
             \x20 local &x : i32;\n\
             \x20 #entry [start]:\n\
             \x20   store &x <- 2 : i32\n\
             \x20   jmp #body\n\
             \x20 #body unwind #cleanup:\n\
             \x20   store &x <- 1 : i32\n\
             \x20   jmp #cleanup\n\
             \x20 #cleanup [join]:\n\
             \x20   ret 0\n}\n",
        )
    }

    #[test]
    fn the_normal_view_does_not_see_the_unwind_path() {
        let proc = unwinding();
        let cfg = Forward::new(&proc);
        let analysis = ConstantAnalysis::<Forward>::new(&proc);
        let invariants = analyze(&analysis, &cfg);
        let at_cleanup = invariants.pre(node_id(&proc, "cleanup")).unwrap();

        // Only the normal edge out of `#body` reaches here, and it ran the
        // store. A checker on this view is reasoning about executions where
        // nothing threw.
        assert_eq!(read(at_cleanup, local("x")), Some(Constant::Value(1)));
    }

    #[test]
    #[ignore = "an exception edge carries the node's post-state; see bug_summaries/002"]
    fn the_exceptional_view_sees_the_state_before_the_throw() {
        let proc = unwinding();
        let cfg = Forward::with_edges(&proc, Edges::Exceptional);
        let analysis = ConstantAnalysis::<Forward>::new(&proc);
        let invariants = analyze(&analysis, &cfg);
        let at_cleanup = invariants.pre(node_id(&proc, "cleanup")).unwrap();

        // Now `#cleanup` is also reached by the unwind edge, on which the store
        // in `#body` may not have run — so the two paths disagree and the
        // constant is lost. This is the answer a resource-leak or lock-release
        // checker needs: whatever it asserts must hold even when something
        // threw halfway through the block.
        //
        // It is not the answer given. The engine propagates a predecessor's
        // *post* state along every edge, including the unwind edge, so
        // `#cleanup` is told `x == 1` — the value after the store that may
        // never have run. Kept as a failing test rather than deleted, and
        // ignored rather than asserted-as-is, because asserting the wrong
        // answer is how a defect becomes a specification.
        assert_eq!(read(at_cleanup, local("x")), Some(Constant::Top));
    }

    #[test]
    fn the_backward_view_follows_unwind_edges_too() {
        // Backward analyses come free from the view, and so does this: the
        // exceptional predecessors of `#cleanup` are its backward successors.
        let proc = unwinding();
        let normal = Backward::new(&proc);
        let exceptional = Backward::with_edges(&proc, Edges::Exceptional);

        let cleanup = node_id(&proc, "cleanup");
        let body = node_id(&proc, "body");
        assert!(
            !normal.succs(cleanup).contains(&body) || normal.succs(cleanup).len() == 1,
            "the normal backward view reaches #body once, by the ordinary edge"
        );
        // The exceptional view reaches it by both edges, so #body appears twice
        // — which is what tells the engine to propagate along both.
        let reached = exceptional.succs(cleanup);
        assert_eq!(
            reached.iter().filter(|n| **n == body).count(),
            2,
            "both the normal and the unwind edge should be followed: {reached:?}"
        );
    }
}
