//! The heap domain finding bugs: `docs/HEAP.md` §8 steps 3 and 4.
//!
//! Step 3 closes on `use-after-free` firing intraprocedurally with a trace
//! reading *allocated here → freed here → used here*. Step 4 closes on the same
//! bug found with the `free` and the use in different procedures, the finding
//! labelled latent or manifest. Programs are textual IR, per CLAUDE.md.

use qed_absint::domains::heap::{
    AllocKind, Callees, Fault, FaultKind, HeapAnalysis, HeapSummary, InvalidReason, Portable,
};
use qed_absint::domains::interval_set::{IntervalSet, VALUE_BOUND};
use qed_absint::explore::{Budgets, Exploration, explore};
use qed_ir::{Module, Procdesc, Procname};
use std::collections::HashMap;
use std::sync::Arc;

type V = IntervalSet<VALUE_BOUND>;

fn module(source: &str) -> Vec<Procdesc> {
    qed_textual::parse_module(source)
        .unwrap_or_else(|e| panic!("{e}\n--- source ---\n{source}"))
        .procedures
}

struct Known(HashMap<Procname, Arc<HeapSummary>>);

impl Callees for Known {
    fn summary(&self, callee: &Procname) -> Option<Arc<HeapSummary>> {
        self.0.get(callee).cloned()
    }
}

/// Analyze every procedure in definition order, callees first, so each caller
/// sees its callees' summaries. Returns the exploration of the last one.
fn analyze(source: &str) -> (Exploration<V>, HashMap<Procname, Arc<HeapSummary>>) {
    let procs = module(source);
    let mut known: HashMap<Procname, Arc<HeapSummary>> = HashMap::new();
    let mut last = None;
    for proc in &procs {
        let analysis = HeapAnalysis::<V, Known>::with_callees(Known(known.clone()));
        let exploration = explore(proc, &analysis, Budgets::default());
        known.insert(
            proc.name(),
            Arc::new(HeapSummary::from_exploration(proc, &exploration)),
        );
        last = Some(exploration);
    }
    (last.expect("a procedure"), known)
}

fn kinds(exploration: &Exploration<V>) -> Vec<FaultKind> {
    let mut out: Vec<FaultKind> = exploration.faults.iter().map(|l| l.fault.kind).collect();
    out.sort_by_key(|k| format!("{k:?}"));
    out.dedup();
    out
}

fn fault_of(exploration: &Exploration<V>, kind: FaultKind) -> &Fault {
    &exploration
        .faults
        .iter()
        .find(|l| l.fault.kind == kind)
        .unwrap_or_else(|| panic!("no {kind:?} in {:?}", kinds(exploration)))
        .fault
}

// ------------------------------------------------------------------ step 3

/// `p = malloc(); if (p) { free(p); *p; }`
const USE_AFTER_FREE: &str = "\
define f() : i32 {
  local &p : *i32;
  #entry [start]:
    var_begin &p : *i32 !2:3
    %n0 = call __qed_alloc() : *i32 !3:7
    store &p <- %n0 : *i32 !3:5
    %n1 = load &p : *i32 !4:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !4:7
    call __qed_free(%n1 : *i32) : void !5:5
    %n2 = load &p : *i32 !6:11
    %n3 = load %n2 : i32 !6:10
    ret %n3
  #fail [prune]:
    prune [if] not %n1 !4:7
    ret 0
}
";

#[test]
fn use_after_free_fires_with_the_trace_allocated_freed_used() {
    let (exploration, _) = analyze(USE_AFTER_FREE);
    assert_eq!(kinds(&exploration), vec![FaultKind::UseAfterFree]);

    let fault = fault_of(&exploration, FaultKind::UseAfterFree);
    assert_eq!(fault.at.line, 6, "reported at the use");
    assert_eq!(fault.reason, Some(InvalidReason::Freed));
    let story: Vec<(u32, &str)> = fault
        .events
        .iter()
        .map(|e| (e.loc.line, &*e.message))
        .collect();
    // Oldest first, and the whole of step 3's closing criterion: the release
    // kept the allocation's history, so the trace reads allocated → freed, and
    // the use is the fault's own location.
    assert_eq!(story, vec![(3, "allocated here"), (5, "freed here")]);
}

#[test]
fn freeing_twice_is_a_double_free_not_a_use() {
    let source = "\
define f() : i32 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !2:7
    call __qed_free(%n0 : *i32) : void !3:3
    call __qed_free(%n0 : *i32) : void !4:3
    ret 0
  #fail [prune]:
    prune [if] not %n0 !2:7
    ret 1
}
";
    let (exploration, _) = analyze(source);
    assert_eq!(kinds(&exploration), vec![FaultKind::DoubleFree]);
    assert_eq!(fault_of(&exploration, FaultKind::DoubleFree).at.line, 4);
}

#[test]
fn free_of_null_is_a_no_op() {
    let source = "\
define f() : i32 {
  #entry [start]:
    call __qed_free(0 : *i32) : void !2:3
    ret 0
}
";
    let (exploration, _) = analyze(source);
    assert!(exploration.faults.is_empty(), "{:?}", exploration.faults);
    assert_eq!(exploration.exits.len(), 1);
}

#[test]
fn an_unchecked_allocation_is_a_null_dereference_on_the_path_where_it_failed() {
    let source = "\
define f() : i32 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    store %n0 <- 1 : i32 !3:3
    ret 0
}
";
    let (exploration, _) = analyze(source);
    assert_eq!(kinds(&exploration), vec![FaultKind::NullDereference]);
    assert_eq!(
        fault_of(&exploration, FaultKind::NullDereference).reason,
        Some(InvalidReason::AllocationFailed)
    );
    // The path where the allocation succeeded goes on.
    assert_eq!(exploration.exits.len(), 1);
}

#[test]
fn a_checked_allocation_is_clean() {
    let source = "\
define f() : i32 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !2:7
    store %n0 <- 1 : i32 !3:3
    ret 0
  #fail [prune]:
    prune [if] not %n0 !2:7
    ret 1
}
";
    let (exploration, _) = analyze(source);
    assert!(exploration.faults.is_empty(), "{:?}", exploration.faults);
}

#[test]
fn a_pointer_to_a_variable_that_left_scope_is_dangling() {
    let source = "\
define f() : i32 {
  local &p : *i32;
  local &x : i32;
  #entry [start]:
    var_begin &p : *i32 !2:3
    var_begin &x : i32 !3:3
    store &x <- 5 : i32 !3:7
    store &p <- &x : *i32 !4:5
    exit_scope &x !5:3
    %n0 = load &p : *i32 !6:11
    %n1 = load %n0 : i32 !6:10
    ret %n1
}
";
    let (exploration, _) = analyze(source);
    assert_eq!(kinds(&exploration), vec![FaultKind::UseAfterScope]);
}

#[test]
fn a_constant_non_zero_address_is_reported_as_what_it_is() {
    let source = "\
define f() : i32 {
  #entry [start]:
    %n0 = load 4096 : i32 !2:10
    ret %n0
}
";
    let (exploration, _) = analyze(source);
    let fault = fault_of(&exploration, FaultKind::ConstantAddress);
    assert_eq!(fault.constant, Some(4096));
}

#[test]
fn a_known_null_is_a_null_dereference_with_no_allocation_in_sight() {
    let source = "\
define f() : i32 {
  local &p : *i32;
  #entry [start]:
    var_begin &p : *i32 !2:3
    store &p <- 0 : *i32 !2:10
    %n0 = load &p : *i32 !3:11
    %n1 = load %n0 : i32 !3:10
    ret %n1
}
";
    let (exploration, _) = analyze(source);
    let fault = fault_of(&exploration, FaultKind::NullDereference);
    assert_eq!(fault.reason, None);
}

#[test]
fn a_field_of_a_local_struct_nobody_wrote_is_uninitialized_but_a_written_one_is_not() {
    // `struct s v; v.a = 1; return v.a + v.b;`
    let source = "\
define f() : i32 {
  local &v : s;
  #entry [start]:
    var_begin &v : s !2:3
    store &v.s.a <- 1 : i32 !3:3
    %n0 = load &v.s.a : i32 !4:10
    %n1 = load &v.s.b : i32 !4:18
    ret (%n0 + %n1)
}
";
    let (exploration, _) = analyze(source);
    let uninit: Vec<u32> = exploration
        .faults
        .iter()
        .filter(|l| l.fault.kind == FaultKind::UninitializedRead)
        .map(|l| l.fault.at.line)
        .collect();
    assert_eq!(uninit, vec![4], "only `v.b` was never written");
    assert_eq!(
        exploration
            .faults
            .iter()
            .filter(|l| l.fault.kind == FaultKind::UninitializedRead)
            .count(),
        1
    );
}

// ------------------------------------------------------------------ step 4

/// The free and the use are in different procedures.
const SPLIT: &str = "\
define release(&q : *i32) : void {
  #entry [start]:
    %q0 = load &q : *i32 !2:8
    call __qed_free(%q0 : *i32) : void !2:3
    ret
}
define f() : i32 {
  local &p : *i32;
  #entry [start]:
    var_begin &p : *i32 !6:3
    %n0 = call __qed_alloc() : *i32 !7:7
    store &p <- %n0 : *i32 !7:5
    %n1 = load &p : *i32 !8:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !8:7
    %n2 = load &p : *i32 !9:11
    call release(%n2 : *i32) : void !9:3
    %n3 = load &p : *i32 !10:11
    %n4 = load %n3 : i32 !10:10
    ret %n4
  #fail [prune]:
    prune [if] not %n1 !8:7
    ret 0
}
";

#[test]
fn the_same_bug_is_found_with_the_free_in_another_procedure() {
    let (exploration, known) = analyze(SPLIT);
    assert_eq!(kinds(&exploration), vec![FaultKind::UseAfterFree]);

    let fault = fault_of(&exploration, FaultKind::UseAfterFree);
    assert_eq!(fault.at.line, 10, "reported where it is used");
    // The history crossed the call: the callee's release is what the attribute
    // remembers.
    assert!(
        fault.events.iter().any(|e| e.loc.line == 2),
        "the free happened in `release`, at line 2: {:?}",
        fault.events
    );

    // `release` itself is clean: its parameter might be anything, and freeing
    // it only demands that it be valid.
    let release = &known[&Procname::simple("release")];
    assert!(!release.specs.is_empty());
}

#[test]
fn a_callee_that_dereferences_its_parameter_is_latent_until_a_caller_passes_null() {
    let source = "\
define deref(&q : *i32) : i32 {
  #entry [start]:
    %q0 = load &q : *i32 !2:12
    %q1 = load %q0 : i32 !2:11
    ret %q1
}
define caller_ok() : i32 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !6:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !6:7
    %n1 = call deref(%n0 : *i32) : i32 !7:10
    ret %n1
  #fail [prune]:
    prune [if] not %n0 !6:7
    ret 0
}
define caller_bad() : i32 {
  #entry [start]:
    %n0 = call deref(0 : *i32) : i32 !12:10
    ret %n0
}
";
    let procs = module(source);
    let mut known = HashMap::new();
    let mut results = Vec::new();
    for proc in &procs {
        let analysis = HeapAnalysis::<V, Known>::with_callees(Known(known.clone()));
        let exploration = explore(proc, &analysis, Budgets::default());
        known.insert(
            proc.name(),
            Arc::new(HeapSummary::from_exploration(proc, &exploration)),
        );
        results.push((proc.name(), exploration));
    }

    // `deref` alone finds nothing: the pointer came from the caller.
    assert!(results[0].1.faults.is_empty(), "{:?}", results[0].1.faults);
    // A caller that checked first is fine.
    assert!(results[1].1.faults.is_empty(), "{:?}", results[1].1.faults);
    // A caller that passes null makes it manifest, at the call, naming the
    // callee that dereferenced.
    assert_eq!(kinds(&results[2].1), vec![FaultKind::NullDereference]);
    let fault = fault_of(&results[2].1, FaultKind::NullDereference);
    assert_eq!(fault.at.line, 12);
    assert_eq!(fault.via, Some(Procname::simple("deref")));
    assert!(fault.via_events.iter().any(|e| e.loc.line == 2));
}

#[test]
fn a_demand_composes_through_a_caller_that_forwards_its_parameter() {
    // wrapper(p) calls deref(p); top passes null to wrapper. The obligation
    // travels two levels: deref requires p valid, wrapper therefore does, and
    // top breaks it.
    let source = "\
define deref(&q : *i32) : i32 {
  #entry [start]:
    %q0 = load &q : *i32 !2:12
    %q1 = load %q0 : i32 !2:11
    ret %q1
}
define wrapper(&w : *i32) : i32 {
  #entry [start]:
    %w0 = load &w : *i32 !6:14
    %w1 = call deref(%w0 : *i32) : i32 !6:10
    ret %w1
}
define top() : i32 {
  #entry [start]:
    %n0 = call wrapper(0 : *i32) : i32 !10:10
    ret %n0
}
";
    let procs = module(source);
    let mut known = HashMap::new();
    let mut last = None;
    for proc in &procs {
        let analysis = HeapAnalysis::<V, Known>::with_callees(Known(known.clone()));
        let exploration = explore(proc, &analysis, Budgets::default());
        known.insert(
            proc.name(),
            Arc::new(HeapSummary::from_exploration(proc, &exploration)),
        );
        last = Some(exploration);
    }
    let exploration = last.unwrap();
    assert_eq!(kinds(&exploration), vec![FaultKind::NullDereference]);
    let fault = fault_of(&exploration, FaultKind::NullDereference);
    assert_eq!(fault.at.line, 10);
    assert_eq!(fault.via, Some(Procname::simple("wrapper")));
}

#[test]
fn an_allocation_returned_from_a_wrapper_is_still_ours_to_free() {
    let source = "\
define make() : *i32 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:10
    ret %n0
}
define f() : i32 {
  #entry [start]:
    %n0 = call make() : *i32 !6:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !6:7
    call __qed_free(%n0 : *i32) : void !7:3
    %n1 = load %n0 : i32 !8:10
    ret %n1
  #fail [prune]:
    prune [if] not %n0 !6:7
    ret 0
}
";
    let (exploration, _) = analyze(source);
    assert_eq!(kinds(&exploration), vec![FaultKind::UseAfterFree]);
}

#[test]
fn a_callee_that_initializes_through_its_parameter_clears_uninitialized() {
    let source = "\
define fill(&q : *i32) : void {
  #entry [start]:
    %q0 = load &q : *i32 !2:3
    store %q0 <- 1 : i32 !2:3
    ret
}
define f() : i32 {
  local &x : i32;
  #entry [start]:
    var_begin &x : i32 !6:3
    call fill(&x : *i32) : void !7:3
    %n0 = load &x : i32 !8:10
    ret %n0
}
";
    let (exploration, _) = analyze(source);
    assert!(
        exploration
            .faults
            .iter()
            .all(|l| l.fault.kind != FaultKind::UninitializedRead),
        "{:?}",
        exploration.faults
    );
}

#[test]
fn an_unknown_callee_forgets_what_it_could_have_written() {
    // `x = 0; mystery(&x); *(int**)x` must not report a null dereference: the
    // callee may have stored anything in `x`.
    let source = "\
define f() : i32 {
  local &x : i32;
  #entry [start]:
    var_begin &x : i32 !2:3
    store &x <- 0 : i32 !2:7
    call mystery(&x : *i32) : void !3:3
    %n0 = load &x : i32 !4:10
    %n1 = load %n0 : i32 !4:9
    ret %n1
}
";
    let (exploration, _) = analyze(source);
    assert!(exploration.faults.is_empty(), "{:?}", exploration.faults);
}

// ----------------------------------------------------------------- the wire

#[test]
fn a_summary_survives_serialization_and_compares_equal() {
    let (_, known) = analyze(SPLIT);
    let release = &known[&Procname::simple("release")];
    let text = serde_json::to_string(&**release).unwrap();
    let back: HeapSummary = serde_json::from_str(&text).unwrap();
    assert_eq!(&back, &**release);
}

#[test]
fn summaries_are_the_same_across_independent_runs() {
    // The cache's "did this change?" question is a comparison of these, so two
    // analyses of the same procedure must produce identical bytes.
    let a = analyze(SPLIT).1;
    let b = analyze(SPLIT).1;
    for name in ["release", "f"] {
        let key = Procname::simple(name);
        assert_eq!(
            serde_json::to_string(&*a[&key]).unwrap(),
            serde_json::to_string(&*b[&key]).unwrap(),
            "{name}"
        );
    }
}

#[allow(dead_code)]
fn _uses(_: AllocKind, _: Module, _: &dyn Fn() -> Option<V>) {
    let _ = <V as Portable>::to_ranges;
}
