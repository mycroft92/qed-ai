//! Constant-condition tests, written directly in textual IR.
//!
//! Half of these assert *silence*. That is deliberate: the specification is
//! satisfied by a great deal of ordinary code — `while (1)`, short circuits,
//! anything a compiler generated — and what makes this checker usable is
//! everything it declines to say.

use qed_checkers::Checker;
use qed_checkers::constant_condition::ConstantCondition;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// The findings, as `(line, message)`.
fn findings(source: &str) -> Vec<(u32, String)> {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    let errors: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(
        errors.is_empty(),
        "test IR is ill-formed:\n  {}",
        errors.join("\n  ")
    );

    let mut log = IssueLog::new();
    for proc in &module.procedures {
        ConstantCondition.analyze(proc, &SummaryStore::new(), &mut log);
    }
    log.issues()
        .iter()
        .map(|issue| (issue.loc.line, issue.message.clone()))
        .collect()
}

#[test]
fn a_condition_refuted_by_an_earlier_guard_is_always_false() {
    // The case the whole checker is for, and the one that needs a value domain
    // with holes: after `x != 0`, `x == 0` is decided.
    let found = findings(
        r#"
.language = c
define f(&x : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &x : i32 !2:7
    jmp #outer, #skip

  #outer [prune]:
    prune [if] %n0 != 0 !2:7
    %n1 = load &x : i32 !3:9
    jmp #inner, #done

  #inner [prune]:
    prune [if] %n1 == 0 !3:9
    ret 1

  #done [prune]:
    prune [if] not %n1 == 0 !3:9
    ret 2

  #skip [prune]:
    prune [if] not %n0 != 0 !2:7
    ret 3
}
"#,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, 3);
    assert!(found[0].1.contains("always false"), "{found:?}");
}

#[test]
fn a_condition_implied_by_an_earlier_guard_is_always_true() {
    let found = findings(
        r#"
.language = c
define f(&x : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &x : i32 !2:7
    jmp #outer, #skip

  #outer [prune]:
    prune [if] %n0 > 10 !2:7
    %n1 = load &x : i32 !3:9
    jmp #inner, #done

  #inner [prune]:
    prune [if] %n1 > 0 !3:9
    ret 1

  #done [prune]:
    prune [if] not %n1 > 0 !3:9
    ret 2

  #skip [prune]:
    prune [if] not %n0 > 10 !2:7
    ret 3
}
"#,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].1.contains("always true"), "{found:?}");
}

#[test]
fn both_arms_of_one_condition_are_one_finding() {
    // Each `if` lowers to two prunes at the same source location, and they
    // agree about the condition. Reporting the condition rather than the arm
    // is what lets the log fold them into the one finding a reader expects.
    let found = findings(
        r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 5 : i32 !2:11
    %n0 = load &x : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 == 0 !3:7
    ret 1

  #else [prune]:
    prune [if] not %n0 == 0 !3:7
    ret 2
}
"#,
    );
    assert_eq!(found.len(), 1, "one condition, one finding: {found:?}");
}

#[test]
fn an_ordinary_unknown_condition_is_silent() {
    assert!(
        findings(
            r#"
.language = c
define f(&x : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &x : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 > 0 !2:7
    ret 1

  #else [prune]:
    prune [if] not %n0 > 0 !2:7
    ret 2
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_literal_condition_is_not_a_discovery() {
    // `while (1)`. Constant by construction and deliberate: the analysis
    // contributed nothing, and the reader already knows.
    assert!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    jmp #body, #exit

  #body [prune]:
    prune [while] 1 !2:10
    ret 1

  #exit [prune]:
    prune [while] not 1 !2:10
    ret 0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_short_circuit_is_not_a_condition_anybody_wrote() {
    // `&&` and `||` lower to prunes the programmer never sees. Reporting one
    // is reporting on the lowering.
    assert!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !2:11
    %n0 = load &x : i32 !3:7
    jmp #rhs, #short

  #rhs [prune]:
    prune [bool] %n0 != 0 !3:7
    ret 1

  #short [prune]:
    prune [bool] not %n0 != 0 !3:7
    ret 0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn an_unreachable_branch_makes_no_claim() {
    // Inside a branch the analysis already refuted, every condition is
    // vacuously constant. Saying so would be reporting on code that cannot
    // run, which is the false-positive shape this project cares most about.
    assert!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !2:11
    %n0 = load &x : i32 !3:7
    jmp #dead, #live

  #dead [prune]:
    prune [if] %n0 == 2 !3:7
    %n1 = load &x : i32 !4:9
    jmp #inner, #other

  #inner [prune]:
    prune [if] %n1 == 1 !4:9
    ret 1

  #other [prune]:
    prune [if] not %n1 == 1 !4:9
    ret 2

  #live [prune]:
    prune [if] not %n0 == 2 !3:7
    ret 0
}
"#
        )
        .iter()
        .all(|(line, _)| *line != 4),
        "nothing inside the refuted branch should be reported"
    );
}
