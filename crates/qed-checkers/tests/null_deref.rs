//! Null-dereference tests, written directly in textual IR.
//!
//! The interprocedural ones are the point: the bug exists in the *composition*
//! of two procedures, neither of which is wrong alone.

use qed_checkers::Checker;
use qed_checkers::null_deref::{NullDeref, NullReturn};
use qed_ir::Module;
use qed_report::IssueLog;
use qed_summaries::{ProcId, SummaryStore};

/// Analyze every procedure in dependency order and return `(procedure, line)`
/// for each finding, plus the summaries that were produced.
fn analyze(source: &str) -> (Vec<(String, u32)>, SummaryStore) {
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

    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    analyze_in_order(&module, &summaries, &mut log);

    let found = log
        .issues()
        .iter()
        .map(|issue| (issue.procedure.to_string(), issue.loc.line))
        .collect();
    (found, summaries)
}

/// Callees before callers, which is what the driver does for real. Here it is
/// spelled out so the test does not depend on `qed-driver`.
fn analyze_in_order(module: &Module, summaries: &SummaryStore, log: &mut IssueLog) {
    // Two passes is enough for the acyclic fixtures below: the first settles
    // the leaves, the second lets callers read them.
    for _ in 0..2 {
        for proc in &module.procedures {
            if proc.attrs.is_defined {
                NullDeref.analyze(proc, summaries, log);
            }
        }
    }
}

#[test]
fn a_local_null_dereference_is_reported() {
    let (found, _) = analyze(
        r#"
.language = c
define f() : i32 !1:1 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !2:8
    store &p <- null : *i32 !3:5
    %n0 = load &p : *i32 !4:11
    %n1 = load %n0 : i32 !4:10
    ret %n1
}
"#,
    );
    assert_eq!(found, [("f".to_string(), 4)]);
}

#[test]
fn a_pointer_of_unknown_provenance_is_not_reported() {
    // A formal could be anything. Reporting here would be the false positive
    // that gets a checker switched off.
    let (found, _) = analyze(
        r#"
.language = c
define f(&p : *i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &p : *i32 !2:11
    %n1 = load %n0 : i32 !2:10
    ret %n1
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_pointer_reassigned_before_the_dereference_is_not_reported() {
    let (found, _) = analyze(
        r#"
.language = c
declare allocate() : *i32 !1:1
define f() : i32 !2:1 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !3:8
    store &p <- null : *i32 !4:5
    %n0 = call allocate() : *i32 !5:9
    store &p <- %n0 : *i32 !5:5
    %n1 = load &p : *i32 !6:11
    %n2 = load %n1 : i32 !6:10
    ret %n2
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn null_on_only_one_path_is_not_reported() {
    // The checker reports what is null on *every* path. One branch leaving it
    // null is a maybe, and maybes are not worth a reader's time.
    let (found, _) = analyze(
        r#"
.language = c
declare allocate() : *i32 !1:1
define f(&c : i32) : i32 !2:1 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !3:8
    %n0 = load &c : i32 !4:9
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !4:9
    store &p <- null : *i32 !5:7
    jmp #join

  #else [prune]:
    prune [if] not %n0 !4:9
    %n1 = call allocate() : *i32 !7:11
    store &p <- %n1 : *i32 !7:7
    jmp #join

  #join [join]:
    %n2 = load &p : *i32 !9:11
    %n3 = load %n2 : i32 !9:10
    ret %n3
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_procedure_returning_null_says_so_in_its_summary() {
    let (_, summaries) = analyze(
        r#"
.language = c
define returns_null() : *i32 !1:1 {
  #entry [start]:
    ret null
}
define returns_something() : *i32 !5:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !6:7
    ret &x
}
"#,
    );

    let null = summaries
        .get::<NullDeref>(&ProcId::of(qed_ir::Procname::simple(qed_ir::Symbol::from(
            "returns_null",
        ))))
        .expect("a summary should have been left");
    assert_eq!(*null, NullReturn { always_null: true });

    let other = summaries
        .get::<NullDeref>(&ProcId::of(qed_ir::Procname::simple(qed_ir::Symbol::from(
            "returns_something",
        ))))
        .expect("a summary should have been left");
    assert_eq!(*other, NullReturn { always_null: false });
}

#[test]
fn a_null_returned_by_a_callee_is_caught_in_the_caller() {
    // The whole reason summaries exist. Neither procedure is wrong alone.
    let (found, _) = analyze(
        r#"
.language = c
define get_config() : *i32 !1:1 {
  #entry [start]:
    ret null
}
define read_config() : i32 !5:1 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !6:8
    %n0 = call get_config() : *i32 !6:14
    store &p <- %n0 : *i32 !6:8
    %n1 = load &p : *i32 !7:11
    %n2 = load %n1 : i32 !7:10
    ret %n2
}
"#,
    );
    assert_eq!(found, [("read_config".to_string(), 7)]);
}

#[test]
fn fixing_the_callee_silences_the_caller() {
    // The same program with the callee repaired. This is the shape the
    // incremental test relies on: the caller's text is untouched, and its
    // finding disappears because its callee's summary changed.
    let (found, _) = analyze(
        r#"
.language = c
define get_config() : *i32 !1:1 {
  local &fallback : i32;

  #entry [start]:
    var_begin &fallback : i32 !2:7
    ret &fallback
}
define read_config() : i32 !5:1 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !6:8
    %n0 = call get_config() : *i32 !6:14
    store &p <- %n0 : *i32 !6:8
    %n1 = load &p : *i32 !7:11
    %n2 = load %n1 : i32 !7:10
    ret %n2
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_store_through_a_null_pointer_is_reported() {
    let (found, _) = analyze(
        r#"
.language = c
define f() : void !1:1 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !2:8
    store &p <- null : *i32 !3:5
    %n0 = load &p : *i32 !4:6
    store %n0 <- 1 : i32 !4:5
    ret
}
"#,
    );
    assert_eq!(found, [("f".to_string(), 4)]);
}
