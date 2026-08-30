//! The heap domain, run over real IR programs.
//!
//! `docs/HEAP.md` §8 step 1 — the graph, the stack, and attributes, with no
//! calls and no exploration engine. There is no engine to run these through
//! yet (that is step 2), so [`walk`] executes a named path itself: for
//! straight-line code that is the whole story, and for a branch it is one
//! choice of path, which is what an under-approximating exploration will hand
//! to the same transfer function.
//!
//! Programs are written as textual IR rather than compiled from C, per
//! CLAUDE.md's testing rules. Compiling C to test a domain is an integration
//! test.

use qed_absint::domains::constants::{Constant, ConstantAnalysis};
use qed_absint::domains::heap::{AttrKey, HeapAnalysis, HeapState};
use qed_absint::domains::interval_set::{IntervalSet, VALUE_BOUND};
use qed_absint::domains::scalar::{Place, ScalarValue};
use qed_absint::{Forward, Lifted, analyze};
use qed_ir::{Ident, Procdesc, Pvar, Symbol};

/// The path condition's value. The domain that made `divide-by-zero` work is
/// the one that will make `null-dereference` work: `IntervalSet` keeps
/// `x != 0` as `[-∞,-1] ∪ [1,+∞]` instead of collapsing to ⊤.
type V = IntervalSet<VALUE_BOUND>;
type State = HeapState<V>;

fn procedure(source: &str) -> Procdesc {
    let module = qed_textual::parse_module(source)
        .unwrap_or_else(|e| panic!("{e}\n--- source ---\n{source}"));
    module
        .procedures
        .into_iter()
        .next()
        .expect("the fixture defines a procedure")
}

/// Execute the instructions of the named nodes, in order, from the empty state.
///
/// `None` means a `prune` refuted the path.
fn walk(analysis: &HeapAnalysis<V>, proc: &Procdesc, path: &[&str]) -> Option<State> {
    walk_from(analysis, State::new(), proc, path)
}

fn walk_from(
    analysis: &HeapAnalysis<V>,
    mut state: State,
    proc: &Procdesc,
    path: &[&str],
) -> Option<State> {
    for label in path {
        let node = proc
            .find_node(Symbol::new(label))
            .unwrap_or_else(|| panic!("no node `#{label}`"));
        for instr in &proc.node(node).instrs {
            state = analysis.exec_instr(state, instr)?;
        }
    }
    Some(state)
}

/// Run a fixture's `#entry` and hand back the state.
fn run(source: &str) -> (Procdesc, State) {
    let proc = procedure(source);
    let analysis = HeapAnalysis::<V>::new();
    let state = walk(&analysis, &proc, &["entry"]).expect("the path is not refuted");
    (proc, state)
}

/// The literal a temporary holds, if the path condition pins it to one.
fn temp(state: &State, name: &str) -> Option<i128> {
    let value = state.binding(Place::Temp(Ident::new(name)))?;
    state.constraint(value).as_constant()
}

/// What constant propagation makes of the same temporary — the contrast that
/// says what the graph bought.
fn constant_temp(proc: &Procdesc, node: &str, name: &str) -> Option<Constant> {
    let cfg = Forward::new(proc);
    let analysis = ConstantAnalysis::<Forward>::new(proc);
    let invariants = analyze(&analysis, &cfg);
    let id = proc.find_node(Symbol::new(node))?;
    match invariants.post(id)? {
        Lifted::Bottom => None,
        Lifted::Value(pair) => Some(
            pair.first
                .get(&Place::Temp(Ident::new(name)))
                .cloned()
                .unwrap_or(Constant::Top),
        ),
    }
}

// ------------------------------------------------- the test the step closes on

/// `int x; int *p = &x; *p = 1; return x;`
///
/// `docs/HEAP.md` §2.3 nominates this as the first test to write, because it is
/// a one-line demonstration of something the previous domains could not
/// structurally do. The second assertion is the half that makes it a
/// demonstration rather than an achievement: constant propagation's escape
/// pre-pass drops `x` the moment `&x` is taken, and it answers ⊤ forever.
#[test]
fn a_store_through_a_pointer_reaches_the_variable() {
    let source = "\
define f() : i32 {
  local &x : i32;
  local &p : *i32;
  #entry [start]:
    store &p <- &x : *i32
    %n0 = load &p : *i32
    store %n0 <- 1 : i32
    %n1 = load &x : i32
    ret %n1
}
";
    let (proc, state) = run(source);
    assert_eq!(temp(&state, "n1"), Some(1));
    assert_eq!(
        constant_temp(&proc, "entry", "n1"),
        Some(Constant::Top),
        "constant propagation cannot track a variable whose address is taken"
    );
}

#[test]
fn two_pointers_to_one_variable_are_the_same_cell() {
    let source = "\
define f() : i32 {
  local &x : i32;
  local &p : *i32;
  local &q : *i32;
  #entry [start]:
    store &p <- &x : *i32
    store &q <- &x : *i32
    %n0 = load &p : *i32
    store %n0 <- 1 : i32
    %n1 = load &q : *i32
    store %n1 <- 2 : i32
    %n2 = load %n0 : i32
    ret %n2
}
";
    let (_, state) = run(source);
    // A write through `q` is visible through `p`. Nothing declares the two
    // aliases; they are the same address because both loads landed on it.
    assert_eq!(temp(&state, "n2"), Some(2));
}

// ------------------------------------------------------------------- fields

#[test]
fn a_field_is_a_cell_of_its_own() {
    let source = "\
type Point { x : i32; y : i32; }

define f(&p : *Point) : i32 {
  #entry [start]:
    %n0 = load &p : *Point
    store %n0.Point.x <- 3 : i32
    store %n0.Point.y <- 4 : i32
    %n1 = load %n0.Point.x : i32
    ret %n1
}
";
    let (_, state) = run(source);
    assert_eq!(temp(&state, "n1"), Some(3), "writing y must not disturb x");
}

/// `Access::Field` carries the [`TypeName`](qed_ir::TypeName) because
/// `Exp::Lfield` does. Dropping it would merge these two writes, and reading a
/// struct through a differently-shaped pointer is precisely the C idiom where
/// keeping them apart matters.
#[test]
fn two_layouts_over_one_address_keep_their_fields_apart() {
    let source = "\
type A { v : i32; }
type B { v : i32; }

define f(&p : *A) : i32 {
  #entry [start]:
    %n0 = load &p : *A
    store %n0.A.v <- 1 : i32
    store %n0.B.v <- 2 : i32
    %n1 = load %n0.A.v : i32
    ret %n1
}
";
    let (_, state) = run(source);
    assert_eq!(temp(&state, "n1"), Some(1));
}

#[test]
fn two_levels_of_indirection() {
    let source = "\
type Node { next : *Node; val : i32; }

define f(&head : *Node) : i32 {
  #entry [start]:
    %n0 = load &head : *Node
    %n1 = load %n0.Node.next : *Node
    store %n1.Node.val <- 7 : i32
    %n2 = load %n0.Node.next : *Node
    %n3 = load %n2.Node.val : i32
    ret %n3
}
";
    let (_, state) = run(source);
    // Nothing was known about `head`; both edges were invented on the way
    // through, and the second walk down finds the ones the first left.
    assert_eq!(temp(&state, "n3"), Some(7));
}

// ------------------------------------------------------------------ indices

#[test]
fn constant_indices_name_the_same_element() {
    let source = "\
define f(&xs : *[4]i32) : i32 {
  #entry [start]:
    %n0 = load &xs : *[4]i32
    store %n0[0] <- 1 : i32
    store %n0[1] <- 2 : i32
    %n1 = load %n0[0] : i32
    ret %n1
}
";
    let (_, state) = run(source);
    assert_eq!(temp(&state, "n1"), Some(1));
}

/// An index nothing is known about gets an edge of its own. Deciding that it
/// *is* `xs[0]` wants the solver design rule 4 permits outside the fixpoint;
/// until then the write goes elsewhere and the old value survives, which
/// forgoes precision and states nothing false.
#[test]
fn a_symbolic_index_does_not_disturb_a_constant_one() {
    let source = "\
define f(&xs : *[4]i32, &k : i32) : i32 {
  #entry [start]:
    %n0 = load &xs : *[4]i32
    %n1 = load &k : i32
    store %n0[0] <- 1 : i32
    store %n0[%n1] <- 9 : i32
    %n2 = load %n0[0] : i32
    ret %n2
}
";
    let (_, state) = run(source);
    assert_eq!(temp(&state, "n2"), Some(1));
}

/// The other half of [`Access::Index`]: two *different* abstract values name
/// the same element when the path condition pins both to the same constant.
///
/// Without this the literal cache would hide the question — `xs[0]` written
/// twice is one value and resolves trivially. Here the index is a variable a
/// `prune` has pinned, which is the case the scan in `graph::resolve_index`
/// exists for and the only one it decides.
///
/// [`Access::Index`]: qed_absint::domains::heap::Access::Index
#[test]
fn a_pinned_index_resolves_to_the_element_it_names() {
    let source = "\
define f(&xs : *[4]i32, &k : i32) : i32 {
  #entry [start]:
    %n0 = load &xs : *[4]i32
    %n1 = load &k : i32
    jmp #body, #done
  #body [prune]:
    prune [if] %n1 == 0
    store %n0[%n1] <- 5 : i32
    %n2 = load %n0[0] : i32
    ret %n2
  #done [prune]:
    prune [if] not %n1 == 0
    ret 0
}
";
    let proc = procedure(source);
    let analysis = HeapAnalysis::<V>::new();
    let state = walk(&analysis, &proc, &["entry", "body"]).expect("the path is feasible");
    assert_eq!(temp(&state, "n2"), Some(5));
}

// ------------------------------------------------------- the path condition

/// What `domains::scalar`'s `LoadLinks` set exists to do, obtained here by not
/// needing it: the temporary and the variable's cell hold the *same* abstract
/// value, so refining one refines both.
#[test]
fn a_prune_refines_the_variable_the_temporary_was_loaded_from() {
    let source = "\
define f(&i : i32) : i32 {
  #entry [start]:
    %n0 = load &i : i32
    jmp #body, #done
  #body [prune]:
    prune [if] %n0 < 10
    %n1 = load &i : i32
    ret %n1
  #done [prune]:
    prune [if] not %n0 < 10
    ret 0
}
";
    let proc = procedure(source);
    let analysis = HeapAnalysis::<V>::new();
    let state = walk(&analysis, &proc, &["entry", "body"]).expect("the path is feasible");

    // `%n1` was loaded *after* the prune, from the variable rather than from
    // the temporary the prune mentioned.
    let value = state
        .binding(Place::Temp(Ident::new("n1")))
        .expect("n1 is bound");
    let known = state.constraint(value);
    assert!(known.may_be(9), "9 is still possible: {known:?}");
    assert!(
        !known.may_be(10),
        "10 was ruled out by the prune: {known:?}"
    );
}

#[test]
fn a_store_ends_the_sharing_a_load_created() {
    let source = "\
define f(&i : i32) : i32 {
  #entry [start]:
    %n0 = load &i : i32
    jmp #body, #done
  #body [prune]:
    prune [if] %n0 < 10
    store &i <- 100 : i32
    %n1 = load &i : i32
    ret %n1
  #done [prune]:
    prune [if] not %n0 < 10
    ret 0
}
";
    let proc = procedure(source);
    let analysis = HeapAnalysis::<V>::new();
    let state = walk(&analysis, &proc, &["entry", "body"]).expect("the path is feasible");
    // The store put a different value in the cell, which is exactly what
    // killing a load link was for — and here it happens by construction.
    assert_eq!(temp(&state, "n1"), Some(100));
}

#[test]
fn a_prune_that_cannot_hold_refutes_the_path() {
    let source = "\
define f() : i32 {
  local &x : i32;
  #entry [start]:
    store &x <- 5 : i32
    %n0 = load &x : i32
    jmp #body
  #body [prune]:
    prune [if] %n0 > 10
    ret 1
}
";
    let proc = procedure(source);
    let analysis = HeapAnalysis::<V>::new();
    assert!(walk(&analysis, &proc, &["entry", "body"]).is_none());
}

// ---------------------------------------------------------------- attributes

#[test]
fn a_local_begins_uninitialized_and_a_store_clears_it() {
    let source = "\
define f() : i32 {
  local &x : i32;
  #entry [start]:
    var_begin &x : i32
    ret 0
}
";
    let (proc, declared) = run(source);
    let address = declared
        .binding(Place::Var(Pvar::local("x")))
        .expect("the declaration bound an address");
    assert!(
        declared
            .attrs(address)
            .is_some_and(|a| a.has(AttrKey::Uninitialized)),
        "a variable with storage and no value yet"
    );

    let written = "\
define f() : i32 {
  local &x : i32;
  #entry [start]:
    var_begin &x : i32
    store &x <- 1 : i32
    ret 0
}
";
    let (_, written) = run(written);
    let address = written.binding(Place::Var(Pvar::local("x"))).unwrap();
    assert!(
        !written
            .attrs(address)
            .is_some_and(|a| a.has(AttrKey::Uninitialized)),
        "the store gave the cell contents"
    );
    let _ = proc;
}

/// The attribute goes on the address, which outlives the name. A pointer taken
/// before the scope ended still finds it — which is the mechanism
/// `stack-address-escape` will be built from, several steps from here.
#[test]
fn leaving_scope_invalidates_the_address_a_pointer_still_holds() {
    let source = "\
define f() : i32 {
  local &x : i32;
  local &p : *i32;
  #entry [start]:
    var_begin &x : i32
    store &p <- &x : *i32
    var_end &x
    %n0 = load &p : *i32
    ret 0
}
";
    let (_, state) = run(source);
    assert!(
        state.binding(Place::Var(Pvar::local("x"))).is_none(),
        "the name has stopped naming it"
    );
    let dangling = state
        .binding(Place::Temp(Ident::new("n0")))
        .expect("p still holds the address");
    let attrs = state.attrs(dangling).expect("and it is marked");
    assert!(attrs.has(AttrKey::Invalid));
}

// ------------------------------------------------------------------ ordering

/// Two runs of the same program number their values differently and are the
/// same state. This is the whole reason [`HeapState::leq`] canonicalizes.
#[test]
fn leq_sees_through_the_numbering() {
    let source = "\
type Point { x : i32; y : i32; }

define f(&p : *Point) : i32 {
  #entry [start]:
    %n0 = load &p : *Point
    store %n0.Point.x <- 3 : i32
    %n1 = load %n0.Point.y : i32
    ret %n1
}
";
    let proc = procedure(source);

    let first = walk(&HeapAnalysis::<V>::new(), &proc, &["entry"]).unwrap();

    let offset = HeapAnalysis::<V>::new();
    for _ in 0..7 {
        offset.fresh(); // start the numbering somewhere else
    }
    let second = walk(&offset, &proc, &["entry"]).unwrap();

    assert_ne!(first, second, "the numbering really does differ");
    assert_eq!(first.canonical(), second.canonical());
    assert!(first.leq(&second));
    assert!(second.leq(&first));
}

#[test]
fn a_more_constrained_state_is_below_the_one_it_came_from() {
    let source = "\
define f(&i : i32) : i32 {
  #entry [start]:
    %n0 = load &i : i32
    jmp #body, #done
  #body [prune]:
    prune [if] %n0 < 10
    ret %n0
  #done [prune]:
    prune [if] not %n0 < 10
    ret 0
}
";
    let proc = procedure(source);
    let analysis = HeapAnalysis::<V>::new();
    let entry = walk(&analysis, &proc, &["entry"]).unwrap();
    let pruned = walk_from(&analysis, entry.clone(), &proc, &["body"]).unwrap();

    assert!(pruned.leq(&entry), "the prune only added constraints");
    assert!(
        !entry.leq(&pruned),
        "and the unrefined state admits more than the refined one"
    );
    assert!(entry.leq(&entry), "reflexive");
}

/// Design rule 4: the same `Procdesc` must yield the same numbering, or a
/// summary cache cannot move between machines.
#[test]
fn numbering_is_reproducible() {
    let source = "\
type Node { next : *Node; val : i32; }

define f(&head : *Node) : i32 {
  #entry [start]:
    %n0 = load &head : *Node
    %n1 = load %n0.Node.next : *Node
    store %n1.Node.val <- 7 : i32
    %n2 = load %n1.Node.val : i32
    ret %n2
}
";
    let proc = procedure(source);
    let once = walk(&HeapAnalysis::<V>::new(), &proc, &["entry"]).unwrap();
    let twice = walk(&HeapAnalysis::<V>::new(), &proc, &["entry"]).unwrap();
    assert_eq!(once, twice, "not merely equal up to renaming — identical");
}
