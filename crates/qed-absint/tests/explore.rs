//! Bounded exploration: the engine for the heap domain.
//!
//! `docs/HEAP.md` §8 step 2 closes on two tests, and they are the first two
//! here: a two-branch procedure keeps both states apart, and a budget test
//! shows states being *dropped* rather than joined. The rest pin the behaviour
//! those depend on.

use qed_absint::domains::heap::{HeapAnalysis, HeapState};
use qed_absint::domains::interval_set::{IntervalSet, VALUE_BOUND};
use qed_absint::domains::scalar::ScalarValue;
use qed_absint::explore::{Budget, Budgets, Exploration, ExitKind, explore, explore_observed};
use qed_ir::Procdesc;

type V = IntervalSet<VALUE_BOUND>;

fn procedure(source: &str) -> Procdesc {
    qed_textual::parse_module(source)
        .unwrap_or_else(|e| panic!("{e}\n--- source ---\n{source}"))
        .procedures
        .into_iter()
        .next()
        .expect("the fixture defines a procedure")
}

fn run(source: &str, budgets: Budgets) -> Exploration<V> {
    explore(&procedure(source), &HeapAnalysis::<V>::new(), budgets)
}

/// What each exit returned, as the literal the path condition pins it to.
fn returned(exploration: &Exploration<V>) -> Vec<Option<i128>> {
    let mut out: Vec<_> = exploration
        .exits
        .iter()
        .map(|exit| {
            exit.returned
                .and_then(|value| exit.state.constraint(value).as_constant())
        })
        .collect();
    out.sort();
    out
}

/// `if (c) x = 1; else x = 2; return x;`
const TWO_BRANCHES: &str = "\
define f(&c : i32) : i32 {
  local &x : i32;
  #entry [start]:
    %n0 = load &c : i32
    jmp #then, #else
  #then [prune]:
    prune [if] %n0
    store &x <- 1 : i32
    jmp #join
  #else [prune]:
    prune [if] not %n0
    store &x <- 2 : i32
    jmp #join
  #join [join]:
    %n1 = load &x : i32
    ret %n1
}
";

// ------------------------------------------------- the tests the step closes on

#[test]
fn a_two_branch_procedure_keeps_both_states_apart() {
    let exploration = run(TWO_BRANCHES, Budgets::default());

    // A join would give one exit returning ⊤. Two exits, each pinned to its own
    // arm's value, is the whole claim.
    assert_eq!(exploration.exits.len(), 2);
    assert_eq!(returned(&exploration), vec![Some(1), Some(2)]);
    assert!(exploration.complete(), "{:?}", exploration.truncations);
    assert!(exploration.exits.iter().all(|e| e.kind == ExitKind::Return));
}

#[test]
fn past_the_budget_states_are_dropped_not_joined() {
    // Three sequential diamonds: eight paths reach the exit.
    let mut body = String::from("define f(&a : i32, &b : i32, &c : i32) : i32 {\n  #n0 [start]:\n");
    body.push_str("    %a = load &a : i32\n    jmp #at, #af\n");
    for (name, next) in [("a", "b"), ("b", "c")] {
        body.push_str(&format!(
            "  #{name}t [prune]:\n    prune [if] %{name}\n    jmp #{name}j\n\
               #{name}f [prune]:\n    prune [if] not %{name}\n    jmp #{name}j\n\
               #{name}j [join]:\n    %{next} = load &{next} : i32\n    jmp #{next}t, #{next}f\n"
        ));
    }
    body.push_str(
        "  #ct [prune]:\n    prune [if] %c\n    jmp #cj\n\
           #cf [prune]:\n    prune [if] not %c\n    jmp #cj\n\
           #cj [join]:\n    ret 0\n}\n",
    );

    let full = run(&body, Budgets { paths: 100, unroll: 3 });
    assert!(full.complete());
    assert_eq!(full.exits.len(), 8);

    // The join node sees 2, then 4, then 8 arrivals. Capping admission at 3
    // must cut some off and say where.
    let capped = run(&body, Budgets { paths: 3, unroll: 3 });
    assert!(!capped.complete());
    assert!(capped.exits.len() < 8);
    assert!(
        capped
            .truncations
            .iter()
            .any(|t| t.budget == Budget::Paths && t.dropped > 0),
        "{:?}",
        capped.truncations
    );
    // Dropped, not merged: every surviving exit is still one concrete arm,
    // never a state that stands for two.
    assert!(returned(&capped).iter().all(|r| r == &Some(0)));
}

// ------------------------------------------------------------- what it relies on

#[test]
fn a_prune_that_cannot_hold_ends_the_path() {
    // `x == 0` then `x == 1` on the same cell: the second prune refutes.
    let source = "\
define f() : i32 {
  local &x : i32;
  #entry [start]:
    store &x <- 0 : i32
    %n0 = load &x : i32
    jmp #t, #e
  #t [prune]:
    prune [if] (%n0 == 1)
    ret 1
  #e [prune]:
    prune [if] not (%n0 == 1)
    ret 2
}
";
    let exploration = run(source, Budgets::default());
    assert_eq!(returned(&exploration), vec![Some(2)]);
    assert_eq!(exploration.refuted, 1);
}

#[test]
fn a_bare_truthiness_test_is_recorded_so_a_later_test_contradicts_it() {
    // `if (c) {...} if (c) {...}`: the arm that took `not c` knows `c == 0`, so
    // the second `prune c` refutes it. The heap's `assume` once checked the
    // value and recorded nothing, as the scalar domain's had.
    let source = "\
define f(&c : i32) : i32 {
  #entry [start]:
    %n0 = load &c : i32
    jmp #a, #b
  #a [prune]:
    prune [if] %n0
    jmp #mid
  #b [prune]:
    prune [if] not %n0
    jmp #mid
  #mid [join]:
    %n1 = load &c : i32
    jmp #x, #y
  #x [prune]:
    prune [if] %n1
    ret 1
  #y [prune]:
    prune [if] not %n1
    ret 2
}
";
    let exploration = run(source, Budgets::default());
    // Two feasible paths, not four: (c, c) and (not c, not c).
    assert_eq!(exploration.exits.len(), 2);
    assert_eq!(returned(&exploration), vec![Some(1), Some(2)]);
    assert_eq!(exploration.refuted, 2);
}

#[test]
fn a_loop_whose_state_does_not_change_ends_by_subsumption_not_by_budget() {
    // Nothing in the body changes what is known, apart from the guard's own
    // refinement, so the second arrival at the head is covered by the first.
    // No budget is spent and nothing is reported as cut, because nothing was.
    let source = "\
define f(&n : i32) : i32 {
  #entry [start]:
    jmp #head
  #head [join]:
    %n0 = load &n : i32
    jmp #body, #out
  #body [prune]:
    prune [if] (%n0 != 0)
    jmp #head
  #out [prune]:
    prune [if] not (%n0 != 0)
    ret 0
}
";
    let exploration = run(source, Budgets::default());
    assert!(exploration.complete(), "{:?}", exploration.truncations);
    assert!(exploration.subsumed >= 1);
    assert_eq!(exploration.exits.len(), 1);
}

#[test]
fn a_loop_that_is_not_counted_is_unrolled_to_the_budget_and_the_cut_is_reported() {
    // `i` takes a new value every iteration, so no state covers the next and
    // only the unrolling limit stops it. The bound is read from a variable, so
    // the loop is not a counted one and there is no summary to leave it by.
    let source = "\
define f(&m : i32) : i32 {
  local &i : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    %n1 = load &m : i32
    jmp #body, #out
  #body [prune]:
    prune [if] (%n0 < %n1)
    store &i <- (%n0 + 1) : i32
    jmp #head
  #out [prune]:
    prune [if] not (%n0 < %n1)
    ret %n0
}
";
    let exploration = run(source, Budgets { paths: 100, unroll: 3 });

    // It terminates, which is the point: no widening, and a finite answer.
    assert!(
        exploration
            .truncations
            .iter()
            .any(|t| t.budget == Budget::Unroll && t.dropped > 0),
        "a loop cut at its unrolling limit must say so: {:?}",
        exploration.truncations
    );
    assert!(exploration.summarized.is_empty());
}

/// `for (i = 0; i < BOUND; i += STEP) { <body> }` then `ret i`.
fn counting_loop(bound: i32, step: i32, body: &str) -> String {
    format!(
        "\
define f() : i32 {{
  local &i : i32;
  local &a : [8]i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < {bound})
{body}
    store &i <- (%n0 + {step}) : i32
    jmp #head
  #out [prune]:
    prune [for] not (%n0 < {bound})
    %n9 = load &i : i32
    ret %n9
}}
"
    )
}

#[test]
fn a_counting_loop_is_left_at_its_exit_value_and_the_summary_is_reported() {
    let exploration = run(&counting_loop(100, 1, "    store &a <- 0 : i32"), Budgets::default());

    // Where it used to end in nothing, it now reaches the return, with the
    // counter the guard failed at.
    assert_eq!(returned(&exploration), [Some(100)]);
    assert_eq!(exploration.summarized.len(), 1);
    assert_eq!(exploration.summarized[0].count, 1);
    assert!(
        exploration.truncations.is_empty(),
        "nothing was cut: {:?}",
        exploration.truncations
    );
}

#[test]
fn the_exit_value_overshoots_a_step_that_does_not_divide_the_bound() {
    let exploration = run(&counting_loop(100, 3, "    store &a <- 0 : i32"), Budgets::default());
    assert_eq!(returned(&exploration), [Some(102)]);
}

#[test]
fn a_loop_that_runs_fewer_times_than_the_bound_is_not_summarized() {
    // Three iterations fit in the unrolling, so the loop is simply run: exact,
    // and nothing to report.
    let exploration = run(&counting_loop(3, 1, "    store &a <- 0 : i32"), Budgets::default());
    assert_eq!(returned(&exploration), [Some(3)]);
    assert!(exploration.summarized.is_empty());
}

#[test]
fn a_loop_that_calls_something_is_still_cut() {
    // A call may write anything, so there is no list of places to forget.
    let exploration = run(&counting_loop(100, 1, "    call work() : void"), Budgets::default());
    assert!(exploration.exits.is_empty());
    assert!(exploration.summarized.is_empty());
    assert!(exploration.truncations.iter().any(|t| t.budget == Budget::Unroll));
}

#[test]
fn a_variable_the_loop_fills_is_initialized_after_it() {
    use qed_absint::domains::heap::FaultKind;
    // The loop writes `a`; reading it afterwards must not be reported as a read
    // of something never written, which is what forgetting without marking the
    // cell written would produce.
    let source = counting_loop(100, 1, "    store &a <- 0 : i32").replace(
        "    %n9 = load &i : i32\n    ret %n9",
        "    %n8 = load &a : i32\n    ret %n8",
    );
    let exploration = run(&source, Budgets::default());
    assert_eq!(exploration.summarized.len(), 1);
    assert!(
        exploration
            .faults
            .iter()
            .all(|l| l.fault.kind != FaultKind::UninitializedRead),
        "{:?}",
        exploration.faults
    );
}

/// `if (FLAG) return 1; return 0;` where `FLAG` is a global.
const BRANCH_ON_GLOBAL: &str = "\
define f() : i32 {
  #entry [start]:
    %n0 = load @FLAG : i32
    jmp #then, #else
  #then [prune]:
    prune [if] %n0
    ret 1
  #else [prune]:
    prune [if] not %n0
    ret 0
}
";

#[test]
fn a_global_nothing_is_known_about_forks_on_a_test_of_it() {
    let exploration = run(BRANCH_ON_GLOBAL, Budgets::default());
    assert_eq!(returned(&exploration), [Some(0), Some(1)]);
}

#[test]
fn a_constant_global_decides_the_branch_it_guards() {
    use qed_ir::{Pvar, PvarKind};
    // `static const int FLAG = 0;` — the dead arm is refuted, not explored, so
    // whatever it would have reported never is.
    let constants = [(Pvar::new("FLAG", PvarKind::Global), 0)].into_iter().collect();
    let analysis = HeapAnalysis::<V>::new().with_constants(constants);
    let exploration = explore(&procedure(BRANCH_ON_GLOBAL), &analysis, Budgets::default());
    assert_eq!(returned(&exploration), [Some(0)]);
}

#[test]
fn a_use_after_free_after_a_fill_loop_is_still_found() {
    use qed_absint::domains::heap::FaultKind;
    // `data = malloc(...); for (i = 0; i < 100; i++) data[i] = 5; free(data);
    // data[0] = 1;` — the shape most of Juliet's CWE416 cases have. The loop is
    // 100 iterations against an unrolling of 3, so before loops were summarized
    // nothing after it was reached.
    let source = "\
define f() : void {
  local &i : i32;
  local &data : *i32;
  #entry [start]:
    store &i <- 0 : i32
    %p = call __qed_alloc(400 : u64) : *i32
    store &data <- %p : *i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
    %n1 = load &data : *i32
    %n3 = load &i : i32
    store %n1[%n3] <- 5 : i32
    store &i <- (%n0 + 1) : i32
    jmp #head
  #out [prune]:
    prune [for] not (%n0 < 100)
    %n4 = load &data : *i32
    call __qed_free(%n4 : *i32) : void
    %n5 = load &data : *i32
    store %n5[0] <- 1 : i32
    ret
}
";
    let exploration = run(source, Budgets::default());
    assert_eq!(exploration.summarized.len(), 1);
    assert!(
        exploration
            .faults
            .iter()
            .any(|l| l.fault.kind == FaultKind::UseAfterFree),
        "{:?}",
        exploration.faults
    );
}

#[test]
fn a_loop_that_stores_a_pointer_is_not_summarized() {
    // Forgetting the only reference to an allocation would invent a leak.
    let source = "\
define f() : i32 {
  local &i : i32;
  local &p : *i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
    %n1 = call malloc(4 : u64) : *i8
    store &p <- %n1 : *i8
    store &i <- (%n0 + 1) : i32
    jmp #head
  #out [prune]:
    prune [for] not (%n0 < 100)
    ret 0
}
";
    let exploration = run(source, Budgets::default());
    assert!(exploration.summarized.is_empty());
    assert!(exploration.exits.is_empty());
}

#[test]
fn an_observer_sees_the_state_before_each_instruction() {
    let proc = procedure(TWO_BRANCHES);
    let mut seen = Vec::new();
    explore_observed(
        &proc,
        &HeapAnalysis::<V>::new(),
        HeapState::new(),
        Budgets::default(),
        |step| seen.push((step.node, step.index)),
    );
    // entry(1) + then(2) + else(2) + join(2): one visit per instruction per path.
    assert_eq!(seen.len(), 1 + 2 + 2 + 1 + 1);
}

#[test]
fn exploration_is_deterministic() {
    let a = run(TWO_BRANCHES, Budgets::default());
    let b = run(TWO_BRANCHES, Budgets::default());
    let shape = |e: &Exploration<V>| {
        e.exits
            .iter()
            .map(|x| (x.node, x.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&a), shape(&b));
}

#[test]
fn a_call_that_is_not_understood_does_not_unsettle_a_constant_global() {
    use qed_ir::{Pvar, PvarKind};
    // `if (FLAG) ...; mystery(); if (FLAG) ...` — what the first test decided,
    // the second must agree with, whatever `mystery` is.
    let source = "\
define f() : i32 {
  #entry [start]:
    %n0 = load @FLAG : i32
    jmp #then, #else
  #then [prune]:
    prune [if] %n0
    ret 1
  #else [prune]:
    prune [if] not %n0
    call mystery() : void
    %n1 = load @FLAG : i32
    jmp #again, #done
  #again [prune]:
    prune [if] %n1
    ret 2
  #done [prune]:
    prune [if] not %n1
    ret 3
}
";
    let constants = [(Pvar::new("FLAG", PvarKind::Global), 0)].into_iter().collect();
    let analysis = HeapAnalysis::<V>::new().with_constants(constants);
    let exploration = explore(&procedure(source), &analysis, Budgets::default());
    assert_eq!(returned(&exploration), [Some(3)]);
}
