//! Unused-parameter tests, written directly in textual IR.
//!
//! The checker is one set membership against the liveness invariant map, so
//! what is worth testing is not the arithmetic — it is *which* set, and which
//! things count as parameters.

use qed_checkers::Checker;
use qed_checkers::unused_parameter::UnusedParameter;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// The parameters reported, as `(procedure, message)`.
fn unused(source: &str) -> Vec<(String, String)> {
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
        UnusedParameter.analyze(proc, &SummaryStore::new(), &mut log);
    }
    log.issues()
        .iter()
        .map(|issue| (issue.procedure.to_string(), issue.message.clone()))
        .collect()
}

#[test]
fn a_parameter_that_is_never_loaded_is_reported() {
    let found = unused(
        r#"
.language = c
define f(&used : i32, &ignored : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &used : i32 !2:10
    ret %n0
}
"#,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].1.contains("ignored"), "{found:?}");
}

#[test]
fn a_parameter_that_is_read_is_silent() {
    assert!(
        unused(
            r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    ret %n0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_parameter_overwritten_before_any_read_is_still_unused() {
    // The distinction the whole checker turns on. This is
    //
    //     void f(int p) { p = 1; g(&p); }
    //
    // where `g` reads the storage — so `p` is live *out* of the entry node —
    // but the value the caller passed is overwritten before anything reads it.
    // `LiveIn(entry)` is what says so; a checker reading `LiveOut` would call
    // this used and be silently wrong.
    let found = unused(
        r#"
.language = c
declare g(&p0 : *i32) : void
define f(&p : i32) : void !1:1 {
  #entry [start]:
    store &p <- 1 : i32 !2:3
    call g(&p : *i32) : void !3:3
    ret
}
"#,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].1.contains("`p`"), "{found:?}");
}

#[test]
fn a_parameter_read_through_its_address_is_used() {
    // The other side of the same coin: nothing overwrites `p` first, so the
    // callee may read what the caller passed. Liveness treats an escaping
    // variable as live, which is exactly right here.
    assert!(
        unused(
            r#"
.language = c
declare g(&p0 : *i32) : void
define f(&p : i32) : void !1:1 {
  #entry [start]:
    call g(&p : *i32) : void !2:3
    ret
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_parameter_read_on_only_one_path_is_used() {
    // Liveness is a *may* analysis: read on some path is read.
    assert!(
        unused(
            r#"
.language = c
define f(&c : i32, &p : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &c : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 != 0 !2:7
    %n1 = load &p : i32 !3:12
    ret %n1

  #else [prune]:
    prune [if] not %n0 != 0 !2:7
    ret 0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_local_is_not_a_parameter() {
    // A dead local is a dead store, which is a different checker's finding.
    assert!(
        unused(
            r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !2:11
    ret 0
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_procedure_with_no_parameters_is_silent() {
    assert!(
        unused(
            r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    ret 0
}
"#
        )
        .is_empty()
    );
}
