//! Loop-shape recognition: which loops are counted, and what they do.
//!
//! Written in textual IR, as every checker test is. Each fixture is one
//! procedure with one loop (two, for the nested case); the assertions are about
//! the recognized shape or, for a loop that must *not* be recognized, the
//! reason it was turned away.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::loops::{CountedLoop, LoopShapes, Rejection, analyze};
use qed_absint::wto::Wto;
use qed_ir::{BinOp, NodeId, Procdesc};

fn shapes(source: &str) -> (Procdesc, LoopShapes) {
    let proc = qed_textual::parse_module(source)
        .unwrap_or_else(|e| panic!("{e}\n--- source ---\n{source}"))
        .procedures
        .into_iter()
        .next()
        .expect("the fixture defines a procedure");
    let cfg = Forward::new(&proc);
    let wto = Wto::build(&cfg.entries(), |node| cfg.succs(node));
    let shapes = analyze(&proc, &wto);
    (proc, shapes)
}

fn only_counted(source: &str) -> CountedLoop {
    let (_, shapes) = shapes(source);
    assert!(
        shapes.rejected.is_empty(),
        "rejected: {:?}",
        shapes.rejected
    );
    assert_eq!(shapes.counted.len(), 1);
    shapes.counted.into_iter().next().unwrap()
}

fn only_rejected(source: &str) -> Rejection {
    let (_, shapes) = shapes(source);
    assert!(shapes.counted.is_empty(), "counted: {:?}", shapes.counted);
    assert_eq!(shapes.rejected.len(), 1);
    shapes.rejected[0].1
}

/// `for (i = 0; i < 100; i++) a[i] = 0;`, with the guard and step spliced in.
fn counting(guard: &str, negated_guard: &str, step: &str) -> String {
    format!(
        "\
define f() : void {{
  local &i : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] ({guard})
    %n1 = load &i : i32
    store @a[%n1] <- 0 : i32
    jmp #step
  #out [prune]:
    prune [for] not ({negated_guard})
    jmp #after
  #step:
    %n2 = load &i : i32
    store &i <- {step} : i32
    jmp #head
  #after [join]:
    ret
}}"
    )
}

fn counting_up() -> String {
    counting("%n0 < 100", "%n0 < 100", "(%n2 + 1)")
}

#[test]
fn a_for_loop_is_counted() {
    let l = only_counted(&counting_up());
    assert_eq!(l.guard, BinOp::Lt);
    assert_eq!(l.bound, 100);
    assert_eq!(l.step, 1);
    assert_eq!(l.counter.name.as_str(), "i");
    // The body stores into the global array and nowhere else: an element of a
    // named variable is a write of that variable, not of a pointer's target.
    assert!(l.writes.is_exact());
    let names: Vec<_> = l.writes.pvars.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["a"]);
}

#[test]
fn the_exit_value_is_the_bound_for_a_unit_step() {
    let l = only_counted(&counting_up());
    assert_eq!(l.exit_value(0), Some(100));
    assert_eq!(l.exit_value(3), Some(100));
    assert_eq!(l.remaining(0), Some(100));
    assert_eq!(l.remaining(97), Some(3));
}

#[test]
fn a_counter_already_past_the_bound_does_not_move() {
    let l = only_counted(&counting_up());
    assert_eq!(l.exit_value(100), Some(100));
    assert_eq!(l.exit_value(250), Some(250));
    assert_eq!(l.remaining(250), Some(0));
}

#[test]
fn a_step_of_three_overshoots_to_the_first_value_past_the_bound() {
    let l = only_counted(&counting("%n0 < 100", "%n0 < 100", "(%n2 + 3)"));
    assert_eq!(l.step, 3);
    // 0, 3, ..., 99 run; 102 is the first value that fails.
    assert_eq!(l.exit_value(0), Some(102));
    assert_eq!(l.remaining(0), Some(34));
}

#[test]
fn less_or_equal_includes_the_bound() {
    let l = only_counted(&counting("%n0 <= 10", "%n0 <= 10", "(%n2 + 1)"));
    assert_eq!(l.guard, BinOp::Le);
    assert_eq!(l.exit_value(0), Some(11));
}

#[test]
fn counting_down_is_recognized() {
    let l = only_counted(&counting("%n0 > 0", "%n0 > 0", "(%n2 - 1)"));
    assert_eq!(l.guard, BinOp::Gt);
    assert_eq!(l.step, -1);
    assert_eq!(l.exit_value(10), Some(0));
    assert_eq!(l.remaining(10), Some(10));
}

#[test]
fn a_guard_written_the_other_way_round_is_the_same_loop() {
    let l = only_counted(&counting("100 > %n0", "100 > %n0", "(%n2 + 1)"));
    assert_eq!(l.guard, BinOp::Lt);
    assert_eq!(l.bound, 100);
}

#[test]
fn a_not_equal_guard_the_step_jumps_over_never_ends() {
    let l = only_counted(&counting("%n0 != 10", "%n0 != 10", "(%n2 + 1)"));
    assert_eq!(l.exit_value(0), Some(10));
    assert_eq!(l.exit_value(11), None, "already past it: it would wrap");
}

#[test]
fn a_step_away_from_the_bound_is_rejected() {
    let why = only_rejected(&counting("%n0 < 100", "%n0 < 100", "(%n2 - 1)"));
    assert_eq!(why, Rejection::NotTerminating);
}

#[test]
fn a_step_that_is_not_a_constant_is_rejected() {
    let why = only_rejected(&counting("%n0 < 100", "%n0 < 100", "(%n2 + %n2)"));
    assert_eq!(why, Rejection::NoStep);
}

#[test]
fn a_bound_that_is_not_a_constant_is_rejected() {
    let why = only_rejected(&counting("%n0 < %n1", "%n0 < %n1", "(%n2 + 1)"));
    assert_eq!(why, Rejection::GuardNotCounter);
}

#[test]
fn a_bound_at_the_top_of_the_type_may_wrap() {
    let why = only_rejected(&counting(
        "%n0 < 2147483647",
        "%n0 < 2147483647",
        "(%n2 + 5)",
    ));
    assert_eq!(why, Rejection::MayWrap);
}

#[test]
fn a_loop_with_a_break_has_a_second_exit() {
    let source = "\
define f(&c : i32) : void {
  local &i : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
    %n1 = load &c : i32
    jmp #brk, #step
  #brk [prune]:
    prune [if] %n1
    jmp #after
  #step [prune]:
    prune [if] not %n1
    %n2 = load &i : i32
    store &i <- (%n2 + 1) : i32
    jmp #head
  #out [prune]:
    prune [for] not (%n0 < 100)
    jmp #after
  #after [join]:
    ret
}";
    assert_eq!(only_rejected(source), Rejection::SecondExit);
}

#[test]
fn a_return_inside_the_loop_is_a_second_exit() {
    let source = "\
define f(&c : i32) : i32 {
  local &i : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
    %n1 = load &c : i32
    jmp #early, #step
  #early [prune]:
    prune [if] %n1
    ret 1
  #step [prune]:
    prune [if] not %n1
    %n2 = load &i : i32
    store &i <- (%n2 + 1) : i32
    jmp #head
  #out [prune]:
    prune [for] not (%n0 < 100)
    jmp #after
  #after [join]:
    ret 0
}";
    assert_eq!(only_rejected(source), Rejection::SecondExit);
}

#[test]
fn passing_the_counters_address_to_a_call_is_an_escape() {
    let source = "\
define f() : void {
  local &i : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
    call bump(&i : *i32) : void
    jmp #step
  #out [prune]:
    prune [for] not (%n0 < 100)
    jmp #after
  #step:
    %n2 = load &i : i32
    store &i <- (%n2 + 1) : i32
    jmp #head
  #after [join]:
    ret
}";
    assert_eq!(only_rejected(source), Rejection::CounterEscapes);
}

#[test]
fn a_counter_stored_twice_has_no_single_step() {
    let source = "\
define f() : void {
  local &i : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
    %n1 = load &i : i32
    store &i <- (%n1 + 1) : i32
    jmp #step
  #out [prune]:
    prune [for] not (%n0 < 100)
    jmp #after
  #step:
    %n2 = load &i : i32
    store &i <- (%n2 + 1) : i32
    jmp #head
  #after [join]:
    ret
}";
    assert_eq!(only_rejected(source), Rejection::NoStep);
}

#[test]
fn a_call_in_the_body_is_recorded_as_a_write_of_anything() {
    let source = "\
define f() : void {
  local &i : i32;
  local &sum : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 10)
    call work() : void
    store &sum <- 1 : i32
    jmp #step
  #out [prune]:
    prune [for] not (%n0 < 10)
    jmp #after
  #step:
    %n2 = load &i : i32
    store &i <- (%n2 + 1) : i32
    jmp #head
  #after [join]:
    ret
}";
    let l = only_counted(source);
    assert!(l.writes.calls);
    assert!(!l.writes.is_exact());
    assert!(!l.writes.indirect);
    let names: Vec<_> = l.writes.pvars.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["sum"], "the counter itself is not a write");
}

#[test]
fn a_loop_nested_in_a_loop_is_judged_separately() {
    let source = "\
define f() : void {
  local &i : i32;
  local &j : i32;
  local &s : i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #ohead
  #ohead [join]:
    %n0 = load &i : i32
    jmp #obody, #oout
  #obody [prune]:
    prune [for] (%n0 < 4)
    store &j <- 0 : i32
    jmp #ihead
  #ihead [join]:
    %n1 = load &j : i32
    jmp #ibody, #iout
  #ibody [prune]:
    prune [for] (%n1 < 8)
    store &s <- 1 : i32
    %n3 = load &j : i32
    store &j <- (%n3 + 1) : i32
    jmp #ihead
  #iout [prune]:
    prune [for] not (%n1 < 8)
    %n4 = load &i : i32
    store &i <- (%n4 + 1) : i32
    jmp #ohead
  #oout [prune]:
    prune [for] not (%n0 < 4)
    ret
}";
    let (proc, shapes) = shapes(source);
    assert!(shapes.rejected.is_empty(), "{:?}", shapes.rejected);
    assert_eq!(shapes.counted.len(), 2);

    let name = |id: NodeId| proc.node(id).label.as_str().to_string();
    let outer = shapes
        .counted
        .iter()
        .find(|l| name(l.head) == "ohead")
        .unwrap();
    let inner = shapes
        .counted
        .iter()
        .find(|l| name(l.head) == "ihead")
        .unwrap();

    assert_eq!((outer.bound, inner.bound), (4, 8));
    assert!(inner.nodes.is_subset(&outer.nodes));
    // The outer loop's writes include the inner loop's: its counter and `s`.
    let outer_writes: Vec<_> = outer.writes.pvars.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(outer_writes, ["j", "s"]);
    let inner_writes: Vec<_> = inner.writes.pvars.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(inner_writes, ["s"]);
}

/// `int *data = ...; for (i = 0; i < 100; i++) <store>;`, the store spliced in.
fn filling(store: &str) -> String {
    format!(
        "\
define f() : void {{
  local &i : i32;
  local &data : *i32;
  #entry [start]:
    store &i <- 0 : i32
    jmp #head
  #head [join]:
    %n0 = load &i : i32
    jmp #body, #out
  #body [prune]:
    prune [for] (%n0 < 100)
{store}
    jmp #step
  #out [prune]:
    prune [for] not (%n0 < 100)
    jmp #after
  #step:
    %n2 = load &i : i32
    store &i <- (%n2 + 1) : i32
    jmp #head
  #after [join]:
    ret
}}"
    )
}

#[test]
fn a_store_through_an_unchanging_pointer_is_a_write_of_its_pointee() {
    let l = only_counted(&filling(
        "    %n1 = load &data : *i32\n    %n3 = load &i : i32\n    store %n1[%n3] <- 5 : i32",
    ));
    assert!(l.writes.is_exact(), "{:?}", l.writes);
    let through: Vec<_> = l.writes.through.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(through, ["data"]);
    assert!(l.writes.pvars.is_empty());
}

#[test]
fn a_pointer_the_loop_moves_is_not_one_pointee() {
    let l = only_counted(&filling(
        "    %n1 = load &data : *i32\n    store %n1[0] <- 5 : i32\n    store &data <- (%n1 + 4) : *i32",
    ));
    assert!(l.writes.indirect, "{:?}", l.writes);
    assert!(!l.writes.is_exact());
}

#[test]
fn a_store_through_a_computed_address_is_indirect() {
    let l = only_counted(&filling("    store (%n0 + 8)[0] <- 5 : i32"));
    assert!(l.writes.indirect);
    assert!(l.writes.through.is_empty());
}
