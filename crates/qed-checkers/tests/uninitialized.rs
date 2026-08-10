//! Uninitialized-read tests, written directly in textual IR.
//!
//! CLAUDE.md rule 3: checker tests are written in the IR, not by compiling
//! source, so they say exactly what they mean and do not move when the frontend
//! changes how it lowers an `if`.

use qed_checkers::Checker;
use qed_checkers::uninitialized::Uninitialized;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// Every finding as `(issue-type id, line)`.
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

    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    for proc in &module.procedures {
        if proc.attrs.is_defined {
            Uninitialized.analyze(proc, &summaries, &mut log);
        }
    }
    let mut out: Vec<(String, u32)> = log
        .issues()
        .iter()
        .map(|issue| (issue.issue_type.id.to_string(), issue.loc.line))
        .collect();
    out.sort();
    out
}

fn definite(source: &str) -> Vec<u32> {
    findings(source)
        .into_iter()
        .filter(|(id, _)| id == "uninitialized-read")
        .map(|(_, line)| line)
        .collect()
}

fn maybe(source: &str) -> Vec<u32> {
    findings(source)
        .into_iter()
        .filter(|(id, _)| id == "maybe-uninitialized-read")
        .map(|(_, line)| line)
        .collect()
}

// -- the definite bucket: no path assigns it ---------------------------------

#[test]
fn a_local_read_before_any_write_is_definite() {
    let source = r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &x : i32 !3:10
    ret %n0
}
"#;
    assert_eq!(definite(source), vec![3]);
    assert!(maybe(source).is_empty());
}

#[test]
fn a_self_referential_first_assignment_reads_the_indeterminate_value() {
    // `x = x + 1` where x was never assigned. The read is a separate `Load`
    // earlier in the node, so the IR has already ordered them.
    let source = r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &x : i32 !3:9
    store &x <- %n0 + 1 : i32 !3:5
    %n1 = load &x : i32 !4:10
    ret %n1
}
"#;
    assert_eq!(definite(source), vec![3], "the first read is the defect");
    assert!(maybe(source).is_empty(), "the second read is assigned");
}

// -- the maybe bucket: some paths assign it, some do not ---------------------

#[test]
fn assigned_on_one_branch_only_is_a_maybe_not_a_definite() {
    // The distinction the split exists for. *Some* path assigns it, so this is
    // not the "nothing could have written it" case — and if the two branches
    // turn out to be correlated it is a false positive, which is exactly what
    // the weaker issue type is admitting.
    let source = r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    store &x <- 5 : i32 !3:16
    jmp #join

  #else [prune]:
    prune [if] not %n0 !3:7
    jmp #join

  #join [join]:
    %n1 = load &x : i32 !5:10
    ret %n1
}
"#;
    assert_eq!(maybe(source), vec![5]);
    assert!(
        definite(source).is_empty(),
        "a path assigns it, so this is not the definite bucket"
    );
}

#[test]
fn the_correlated_condition_case_lands_in_maybe() {
    // ```c
    // if (cond) { var = 5; }
    // if (cond) { x = var + 5; }   // no execution reads an unassigned var
    // ```
    //
    // Note the two conditions are *different* SSA temporaries — `%n0` and
    // `%n1` — both loaded from `&c`. Nothing in this domain can relate them,
    // which is why the finding belongs in the bucket that says so rather than
    // in the one that claims certainty. Deciding it needs path conditions.
    let source = r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &var : i32;

  #entry [start]:
    var_begin &var : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then1, #else1

  #then1 [prune]:
    prune [if] %n0 !3:7
    store &var <- 5 : i32 !3:16
    jmp #join1

  #else1 [prune]:
    prune [if] not %n0 !3:7
    jmp #join1

  #join1 [join]:
    %n1 = load &c : i32 !5:7
    jmp #then2, #else2

  #then2 [prune]:
    prune [if] %n1 !5:7
    %n2 = load &var : i32 !5:20
    jmp #join2

  #else2 [prune]:
    prune [if] not %n1 !5:7
    jmp #join2

  #join2 [join]:
    ret 0
}
"#;
    assert_eq!(maybe(source), vec![5]);
    assert!(definite(source).is_empty());
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn assigned_on_every_branch_is_assigned() {
    let source = r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    store &x <- 5 : i32 !3:16
    jmp #join

  #else [prune]:
    prune [if] not %n0 !3:7
    store &x <- 7 : i32 !4:16
    jmp #join

  #join [join]:
    %n1 = load &x : i32 !5:10
    ret %n1
}
"#;
    assert!(findings(source).is_empty(), "{:?}", findings(source));
}

#[test]
fn a_formal_arrives_assigned() {
    let source = r#"
.language = c
define f(&p : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &p : i32 !2:10
    ret %n0
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn a_global_is_assigned_by_someone_else() {
    let source = r#"
.language = c
global @g : i32

define f() : i32 !1:1 {
  #entry [start]:
    %n0 = load @g : i32 !2:10
    ret %n0
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn a_callee_handed_the_address_may_have_assigned_it() {
    // The deliberate step off the safe side. Reporting here would fire on every
    // out-parameter in the codebase; deciding it needs a MOD summary, which in
    // the presence of pointers is a points-to question.
    let source = r#"
.language = c
declare init(&p0 : *i32) : void !1:1
define f() : i32 !2:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !3:7
    call init(&x : *i32) : void !4:5
    %n0 = load &x : i32 !5:10
    ret %n0
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn reading_through_a_pointer_is_not_a_variable_read() {
    let source = r#"
.language = c
define f(&p : *i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &p : *i32 !2:11
    %n1 = load %n0 : i32 !2:10
    ret %n1
}
"#;
    assert!(findings(source).is_empty());
}

// -- the traps ---------------------------------------------------------------

#[test]
fn a_store_through_a_pointer_assigns_nothing_a_must_set_can_use() {
    // `store %p <- 1` writes *something*, and there is no saying what. Neither
    // set may grow on a maybe — but the finding carries an approximation
    // saying so, because if `%p` did point at `x` this is a false positive.
    let source = r#"
.language = c
define f(&p : *i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &p : *i32 !3:5
    store %n0 <- 1 : i32 !3:5
    %n1 = load &x : i32 !4:10
    ret %n1
}
"#;
    assert_eq!(definite(source), vec![4]);

    let module = qed_textual::parse_module(source).unwrap();
    let mut log = IssueLog::new();
    let summaries = SummaryStore::new();
    Uninitialized.analyze(&module.procedures[0], &summaries, &mut log);
    assert!(
        !log.issues()[0].approximations.is_empty(),
        "a store through a computed address must be recorded on the finding"
    );
}

#[test]
fn a_variable_reentering_scope_is_uninitialised_again() {
    // `var_begin` inside a loop body. Without the kill, the previous
    // iteration's assignment carries round the back edge and the second time
    // through looks fine — a wrong answer the fixpoint converges on quietly.
    let source = r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  local &acc : i32;
  local &tmp : i32;

  #entry [start]:
    var_begin &acc : i32 !2:7
    store &acc <- 0 : i32 !2:13
    jmp #head

  #head [join]:
    %n0 = load &n : i32 !3:10
    jmp #body, #exit

  #body [prune]:
    prune [while] %n0 !3:10
    var_begin &tmp : i32 !4:9
    %n1 = load &tmp : i32 !5:11
    store &tmp <- 1 : i32 !5:5
    store &acc <- %n1 : i32 !5:5
    exit_scope &tmp !6:3
    jmp #head

  #exit [prune]:
    prune [while] not %n0 !3:10
    %n2 = load &acc : i32 !8:10
    ret %n2
}
"#;
    // `tmp` is assigned later in the body, so without the kill the back edge
    // would carry that round and the read would look assigned on iteration two.
    assert_eq!(definite(source), vec![5]);
    assert!(maybe(source).is_empty());
}
