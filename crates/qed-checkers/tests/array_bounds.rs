//! Array-bounds tests, written directly in textual IR.

use qed_checkers::Checker;
use qed_checkers::array_bounds::ArrayBounds;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// The findings, as `(issue type, line)`.
fn findings(source: &str) -> Vec<(String, u32)> {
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
        ArrayBounds.analyze(proc, &SummaryStore::new(), &mut log);
    }
    log.issues()
        .iter()
        .map(|issue| (issue.issue_type.id.to_string(), issue.loc.line))
        .collect()
}

#[test]
fn a_constant_index_past_the_end_is_certain() {
    assert_eq!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &xs : [4]i32;

  #entry [start]:
    var_begin &xs : [4]i32 !2:7
    %n0 = load &xs[4] : i32 !3:10
    ret %n0
}
"#
        ),
        vec![("array-bounds".to_string(), 3)]
    );
}

#[test]
fn a_negative_constant_index_is_certain() {
    assert_eq!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &xs : [4]i32;

  #entry [start]:
    var_begin &xs : [4]i32 !2:7
    %n0 = load &xs[-1] : i32 !3:10
    ret %n0
}
"#
        ),
        vec![("array-bounds".to_string(), 3)]
    );
}

#[test]
fn an_index_in_range_is_silent() {
    assert!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &xs : [4]i32;

  #entry [start]:
    var_begin &xs : [4]i32 !2:7
    %n0 = load &xs[3] : i32 !3:10
    ret %n0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_write_out_of_bounds_is_found_too() {
    // The store side. A checker that only walked loads would be silent on half
    // the defect class, and the dangerous half.
    assert_eq!(
        findings(
            r#"
.language = c
define f() : void !1:1 {
  local &xs : [2]i32;

  #entry [start]:
    var_begin &xs : [2]i32 !2:7
    store &xs[5] <- 1 : i32 !3:3
    ret
}
"#
        ),
        vec![("array-bounds".to_string(), 3)]
    );
}

#[test]
fn a_guarded_index_is_silent() {
    // `if (i >= 0 && i < 4) xs[i]`, as the two prunes it lowers to. This is the
    // case that decides whether the checker is usable: correctly guarded code
    // must not report.
    assert!(
        findings(
            r#"
.language = c
define f(&i : i32) : i32 !1:1 {
  local &xs : [4]i32;

  #entry [start]:
    var_begin &xs : [4]i32 !2:7
    %n0 = load &i : i32 !3:7
    jmp #lower, #out

  #lower [prune]:
    prune [if] %n0 >= 0 !3:7
    jmp #upper, #out

  #upper [prune]:
    prune [if] %n0 < 4 !3:16
    %n1 = load &xs[%n0] : i32 !4:12
    ret %n1

  #out [prune]:
    ret 0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn an_unconstrained_index_is_only_a_maybe() {
    assert_eq!(
        findings(
            r#"
.language = c
define f(&i : i32) : i32 !1:1 {
  local &xs : [4]i32;

  #entry [start]:
    var_begin &xs : [4]i32 !2:7
    %n0 = load &i : i32 !3:7
    %n1 = load &xs[%n0] : i32 !3:10
    ret %n1
}
"#
        ),
        vec![("maybe-array-bounds".to_string(), 3)]
    );
}

#[test]
fn an_array_reached_through_a_pointer_has_no_length_to_exceed() {
    // `int *xs` carries no length in its type, so there is nothing to compare
    // against and nothing is reported. This is the half of the defect class
    // that waits on symbolic values — see the module docs — and it is silence
    // by design rather than by accident.
    assert!(
        findings(
            r#"
.language = c
define f(&xs : *i32, &i : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &xs : *i32 !2:10
    %n1 = load &i : i32 !2:13
    %n2 = load %n0[%n1] : i32 !2:10
    ret %n2
}
"#
        )
        .is_empty()
    );
}

#[test]
fn an_index_in_the_returned_expression_is_checked() {
    // `return xs[4]` puts the access in the terminator, not in an instruction.
    assert_eq!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &xs : [4]i32;

  #entry [start]:
    var_begin &xs : [4]i32 !2:7
    ret &xs[9]
}
"#
        ),
        vec![("array-bounds".to_string(), 2)]
    );
}
