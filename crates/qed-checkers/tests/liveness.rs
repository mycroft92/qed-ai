//! Liveness tests, written directly in textual IR.
//!
//! CLAUDE.md rule 3: checker tests are written in the IR, not by compiling
//! source. These stay valid when the Clang plugin changes how it lowers a
//! `for` loop, and they say exactly what they mean. Compiling C to test a
//! domain is an integration test and lives in `qed-cli`.

use qed_checkers::Checker;
use qed_checkers::liveness::Liveness;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// Run liveness over every procedure in a module and return the reported
/// `(procedure, line)` pairs.
fn dead_stores(source: &str) -> Vec<(String, u32)> {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    let errors: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(errors.is_empty(), "test IR is ill-formed:\n  {}", errors.join("\n  "));

    let mut log = IssueLog::new();
    for proc in &module.procedures {
        Liveness.analyze(proc, &SummaryStore::new(), &mut log);
    }
    log.issues()
        .iter()
        .map(|issue| (issue.procedure.to_string(), issue.loc.line))
        .collect()
}

#[test]
fn a_store_never_read_is_dead() {
    let found = dead_stores(
        r#"
.language = c
define f() : void !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    ret
}
"#,
    );
    assert_eq!(found, [("f".to_string(), 3)]);
}

#[test]
fn a_store_that_is_read_is_live() {
    let found = dead_stores(
        r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    %n0 = load &x : i32 !4:10
    ret %n0
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn an_overwritten_store_is_dead_and_the_last_one_is_not() {
    let found = dead_stores(
        r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    store &x <- 2 : i32 !4:5
    %n0 = load &x : i32 !5:10
    ret %n0
}
"#,
    );
    assert_eq!(found, [("f".to_string(), 3)]);
}

#[test]
fn a_self_referential_store_reads_before_it_writes() {
    // `x = x + 1` kills and generates `x`. Killing before generating is what
    // keeps this live; the other order would call it dead.
    let found = dead_stores(
        r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 0 : i32 !3:5
    %n0 = load &x : i32 !4:9
    store &x <- %n0 + 1 : i32 !4:5
    %n1 = load &x : i32 !5:10
    ret %n1
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_variable_whose_address_escapes_is_never_dead() {
    // `&x` reaches a call, so anything may read through the pointer later.
    // Reporting the store would be a false positive.
    let found = dead_stores(
        r#"
.language = c
declare use(&p0 : *i32) : void !1:1
define f() : void !2:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !3:7
    store &x <- 1 : i32 !4:5
    call use(&x : *i32) : void !5:5
    ret
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_store_read_on_only_one_branch_is_live() {
    // Liveness is a may-analysis: one path reading `x` is enough.
    let found = dead_stores(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    %n0 = load &c : i32 !4:9
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !4:9
    %n1 = load &x : i32 !5:12
    ret %n1

  #else [prune]:
    prune [if] not %n0 !4:9
    ret 0
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_store_read_on_no_branch_is_dead() {
    let found = dead_stores(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    %n0 = load &c : i32 !4:9
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !4:9
    ret 1

  #else [prune]:
    prune [if] not %n0 !4:9
    ret 0
}
"#,
    );
    assert_eq!(found, [("f".to_string(), 3)]);
}

#[test]
fn a_value_carried_around_a_loop_is_live() {
    // The read at the top of the body is reached from the store at the bottom
    // only by going around the back edge. A forward-only reading of the CFG
    // would miss it; the fixpoint does not.
    let found = dead_stores(
        r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  local &i : i32;
  local &sum : i32;

  #entry [start]:
    var_begin &i : i32 !2:7
    var_begin &sum : i32 !3:7
    store &i <- 0 : i32 !4:5
    store &sum <- 0 : i32 !5:5
    jmp #head

  #head [join]:
    %n0 = load &i : i32 !6:10
    %n1 = load &n : i32 !6:14
    jmp #body, #exit

  #body [prune]:
    prune [while] %n0 < %n1 !6:10
    %n2 = load &sum : i32 !7:11
    %n3 = load &i : i32 !7:17
    store &sum <- %n2 + %n3 : i32 !7:5
    store &i <- %n0 + 1 : i32 !8:5
    jmp #head

  #exit [prune]:
    prune [while] not %n0 < %n1 !6:10
    %n4 = load &sum : i32 !10:10
    ret %n4
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_store_just_before_the_variable_leaves_scope_is_dead() {
    // This is the case that only works if `Metadata` is handled: without
    // `var_end`, nothing says the variable stops being readable here.
    let found = dead_stores(
        r#"
.language = c
define f() : void !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    var_end &x !4:3
    ret
}
"#,
    );
    assert_eq!(found, [("f".to_string(), 3)]);
}

#[test]
fn a_store_to_a_global_is_never_reported() {
    // A global outlives the procedure, so a caller may read it afterwards.
    let found = dead_stores(
        r#"
.language = c
global @g : i32

define f() : void !1:1 {
  #entry [start]:
    store @g <- 1 : i32 !2:5
    ret
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn a_store_through_a_pointer_kills_nothing() {
    // `store %p <- 1` may write anywhere. It must not be treated as killing
    // some variable, and it must not itself be reported.
    let found = dead_stores(
        r#"
.language = c
define f(&p : *i32) : void !1:1 {
  #entry [start]:
    %n0 = load &p : *i32 !2:5
    store %n0 <- 1 : i32 !2:5
    ret
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn the_finding_carries_a_trace_and_a_soundness() {
    let module = qed_textual::parse_module(
        r#"
.language = c
define f() : void !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    ret
}
"#,
    )
    .unwrap();

    let mut log = IssueLog::new();
    Liveness.analyze(&module.procedures[0], &SummaryStore::new(), &mut log);

    let issues = log.issues();
    assert_eq!(issues.len(), 1);
    let issue = issues[0];

    assert_eq!(issue.checker, "liveness");
    assert_eq!(issue.issue_type.id, "dead-store");
    assert_eq!(issue.soundness, qed_report::Soundness::Sound);
    assert_eq!(issue.artifacts, ["default"]);

    // Declaration then the store: a trace that says only "dead store here" is
    // not actionable, which is the whole point of rule 8.
    assert_eq!(issue.trace.len(), 2);
    assert_eq!(issue.trace[0].loc.line, 2);
    assert_eq!(issue.trace[1].loc.line, 3);
}

#[test]
fn a_store_read_back_through_an_alias_is_live() {
    // int x; int *p = &x; x = 5; return *p;
    //
    // The read of `x` happens at `load %n1`, which mentions no variable at
    // all — so `gen` sees nothing, and a naive analysis calls the store dead.
    // `alias_read` is what makes the analysis itself get this right, rather
    // than the reporting rule papering over it.
    let found = dead_stores(
        r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;
  local &p : *i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    var_begin &p : *i32 !3:8
    store &p <- &x : *i32 !3:12
    store &x <- 5 : i32 !4:5
    %n0 = load &p : *i32 !5:11
    %n1 = load %n0 : i32 !5:10
    ret %n1
}
"#,
    );
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}

#[test]
fn an_escaping_variable_is_still_killed_by_a_direct_store() {
    // `p = 1` overwrites the caller's argument before `g` can observe it, so
    // the *parameter* is genuinely unused. Liveness must say so: a direct
    // store kills even when the address escapes, because the store really does
    // overwrite the variable. Suppressing that kill would make `live_in`
    // useless to the checkers built on it.
    let module = qed_textual::parse_module(
        r#"
.language = c
declare g(&p0 : *i32) : void !1:1
define f(&p : i32) : void !2:1 {
  #entry [start]:
    store &p <- 1 : i32 !3:5
    call g(&p : *i32) : void !4:5
    ret
}
"#,
    )
    .unwrap();

    let proc = &module.procedures[0];
    let live = qed_checkers::liveness::live_in(proc).expect("liveness converges");

    let at_entry = live.get(&proc.start()).expect("the entry node is reachable");
    let qed_absint::combinators::Lifted::Value(set) = at_entry else {
        panic!("the entry state should be reachable, not bottom");
    };

    let p = qed_ir::Pvar::formal(qed_ir::Symbol::from("p"));
    assert!(
        !set.contains(&p),
        "`p` is overwritten before any read, so the incoming argument is dead"
    );
}

#[test]
fn an_escaping_variable_read_later_stays_live() {
    // The companion to the test above: same shape, but the store comes after
    // the call rather than before it, so the escaped read does keep it live.
    let module = qed_textual::parse_module(
        r#"
.language = c
declare g(&p0 : *i32) : void !1:1
define f(&p : i32) : void !2:1 {
  #entry [start]:
    call g(&p : *i32) : void !3:5
    ret
}
"#,
    )
    .unwrap();

    let proc = &module.procedures[0];
    let live = qed_checkers::liveness::live_in(proc).expect("liveness converges");

    let at_entry = live.get(&proc.start()).expect("the entry node is reachable");
    let qed_absint::combinators::Lifted::Value(set) = at_entry else {
        panic!("the entry state should be reachable, not bottom");
    };

    let p = qed_ir::Pvar::formal(qed_ir::Symbol::from("p"));
    assert!(
        set.contains(&p),
        "`g` may read `p` through the pointer, so it is live on entry"
    );
}
