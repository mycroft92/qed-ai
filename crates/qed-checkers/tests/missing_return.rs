//! Missing-return tests, written directly in textual IR.
//!
//! CLAUDE.md rule 3: checker tests are written in the IR, not by compiling
//! source, so they say exactly what they mean and do not move when the frontend
//! changes how it lowers a `for` loop.

use qed_checkers::Checker;
use qed_checkers::missing_return::MissingReturn;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// Run the checker over every defined procedure and return `(procedure, line)`.
fn findings(source: &str) -> Vec<(String, u32)> {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    let errors: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(errors.is_empty(), "test IR is ill-formed:\n  {}", errors.join("\n  "));

    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    for proc in &module.procedures {
        if proc.attrs.is_defined {
            MissingReturn.analyze(proc, &summaries, &mut log);
        }
    }
    let mut out: Vec<(String, u32)> = log
        .issues()
        .iter()
        .map(|issue| (issue.procedure.to_string(), issue.loc.line))
        .collect();
    out.sort();
    out
}

fn quiet(source: &str) {
    let found = findings(source);
    assert!(found.is_empty(), "expected no findings, got {found:?}");
}

fn reported(source: &str, expected: &[&str]) {
    let found = findings(source);
    let mut names: Vec<String> = found.iter().map(|(name, _)| name.clone()).collect();
    names.dedup();
    let want: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
    assert_eq!(names, want, "\nreported: {found:?}");
}

#[test]
fn a_value_returning_procedure_that_falls_off_the_end_is_reported() {
    reported(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  local &b : i32;

  #entry [start]:
    var_begin &b : i32 !2:7
    %n0 = load &a : i32 !2:11
    store &b <- %n0 + 1 : i32 !2:11
    exit_scope &b !4:1
    unreachable
}
"#,
        &["f"],
    );
}

#[test]
fn one_branch_returning_is_not_enough() {
    reported(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !2:7
    ret 1

  #else [prune]:
    prune [if] not %n0 !2:7
    unreachable
}
"#,
        &["f"],
    );
}

#[test]
fn a_loop_that_can_exit_without_returning_is_reported() {
    reported(
        r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  local &i : i32;

  #entry [start]:
    var_begin &i : i32 !2:7
    store &i <- 0 : i32 !2:11
    jmp #head

  #head [join]:
    %n0 = load &i : i32 !3:10
    %n1 = load &n : i32 !3:14
    jmp #body, #exit

  #body [prune]:
    prune [while] %n0 < %n1 !3:10
    store &i <- %n0 + 1 : i32 !4:5
    jmp #head

  #exit [prune]:
    prune [while] not %n0 < %n1 !3:10
    unreachable
}
"#,
        &["f"],
    );
}

#[test]
fn each_defective_procedure_is_reported_once() {
    let found = findings(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    unreachable
}
define g() : i32 !5:1 {
  #entry [start]:
    unreachable
}
"#,
    );
    assert_eq!(found.len(), 2, "one per procedure: {found:?}");
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn a_procedure_that_always_returns_is_not_reported() {
    quiet(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    ret %n0
}
"#,
    );
}

#[test]
fn a_void_procedure_falling_off_the_end_is_correct_c() {
    quiet(
        r#"
.language = c
define f() : void !1:1 {
  #entry [start]:
    unreachable
}
"#,
    );
}

#[test]
fn every_branch_returning_is_fine() {
    quiet(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &c : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !2:7
    ret 1

  #else [prune]:
    prune [if] not %n0 !2:7
    ret 2
}
"#,
    );
}

#[test]
fn an_unreachable_after_a_refuted_prune_is_not_a_defect() {
    // Both prunes cannot hold, so the node holding `unreachable` is dead code.
    // Reporting it is a false positive, and this is the test that makes the
    // exercise about reachability rather than about grepping for a terminator.
    quiet(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    jmp #live, #dead

  #live [prune]:
    prune [if] 1 !2:7
    ret 1

  #dead [prune]:
    prune [if] 0 !2:7
    unreachable
}
"#,
    );
}

/// Passes before you write anything: the harness — like the real driver —
/// never calls a checker on a procedure with no body. Kept because it records
/// the requirement, not because it tests your code.
#[test]
fn a_declaration_with_no_body_is_not_reported() {
    quiet(
        r#"
.language = c
declare f(&a : i32) : i32 !1:1
"#,
    );
}
