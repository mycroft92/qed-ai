//! Divide-by-zero tests, written directly in textual IR.

use qed_checkers::Checker;
use qed_checkers::divide_by_zero::DivideByZero;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

fn findings(source: &str) -> Vec<(String, u32)> {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    let errors: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(errors.is_empty(), "ill-formed IR:\n  {}", errors.join("\n  "));

    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    for proc in &module.procedures {
        if proc.attrs.is_defined {
            DivideByZero.analyze(proc, &summaries, &mut log);
        }
    }
    let mut out: Vec<(String, u32)> = log
        .issues()
        .iter()
        .map(|i| (i.issue_type.id.to_string(), i.loc.line))
        .collect();
    out.sort();
    out
}

#[test]
fn a_constant_zero_divisor_is_definite() {
    assert_eq!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &d : i32;

  #entry [start]:
    var_begin &d : i32 !2:7
    store &d <- 0 : i32 !2:11
    %n0 = load &d : i32 !3:14
    ret 100 / %n0
}
"#
        ),
        vec![("divide-by-zero".to_string(), 3)]
    );
}

#[test]
fn an_unknown_divisor_that_is_not_a_parameter_is_a_maybe() {
    // A value the analysis cannot bound reads as ⊤, and ⊤ may be zero. It comes
    // from a call here, not from a parameter, so no caller can be blamed.
    assert_eq!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    %n0 = call rand() : i32 !2:14
    ret 100 / %n0
}
"#
        ),
        vec![("maybe-divide-by-zero".to_string(), 2)]
    );
}

#[test]
fn a_division_by_a_parameter_is_latent_not_reported_where_it_is() {
    // `100 / n` for an unconstrained formal is a requirement on the callers,
    // not a finding in `f`: nothing here is wrong until someone passes zero.
    assert_eq!(
        findings(
            r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &n : i32 !2:14
    ret 100 / %n0
}
"#
        ),
        vec![]
    );
}

const DIVIDER: &str = r#"
.language = c
define divide(&n : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &n : i32 !2:14
    ret 100 / %n0
}
"#;

#[test]
fn a_caller_that_passes_zero_makes_it_manifest() {
    let source = format!(
        r#"{DIVIDER}
define g() : i32 !10:1 {{
  #entry [start]:
    %r = call divide(0 : i32) : i32 !11:10
    ret %r
}}
"#
    );
    assert_eq!(
        findings(&source),
        vec![("divide-by-zero".to_string(), 11)]
    );
}

#[test]
fn a_caller_that_passes_something_unknown_is_not_blamed() {
    // Passing a value nothing is known about is not passing zero. It is the
    // caller's own parameter, so the requirement moves up a level instead.
    let source = format!(
        r#"{DIVIDER}
define g(&m : i32) : i32 !10:1 {{
  #entry [start]:
    %m0 = load &m : i32 !11:17
    %r = call divide(%m0 : i32) : i32 !11:10
    ret %r
}}
"#
    );
    assert_eq!(findings(&source), vec![]);
}

#[test]
fn a_requirement_travels_up_to_the_caller_that_passes_zero() {
    let source = format!(
        r#"{DIVIDER}
define mid(&m : i32) : i32 !10:1 {{
  #entry [start]:
    %m0 = load &m : i32 !11:17
    %r = call divide(%m0 : i32) : i32 !11:10
    ret %r
}}
define top() : i32 !20:1 {{
  #entry [start]:
    %r = call mid(0 : i32) : i32 !21:10
    ret %r
}}
"#
    );
    assert_eq!(findings(&source), vec![("divide-by-zero".to_string(), 21)]);
}

#[test]
fn a_guard_in_the_callee_removes_the_requirement() {
    let source = r#"
.language = c
define divide(&n : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &n : i32 !2:7
    jmp #ok, #bad
  #ok [prune]:
    prune [if] (%n0 != 0)
    ret 100 / %n0
  #bad [prune]:
    prune [if] not (%n0 != 0)
    ret 0
}
define g() : i32 !10:1 {
  #entry [start]:
    %r = call divide(0 : i32) : i32 !11:10
    ret %r
}
"#;
    assert_eq!(findings(source), vec![]);
}

#[test]
fn the_finding_at_the_call_ends_at_the_division() {
    let source = format!(
        r#"{DIVIDER}
define g() : i32 !10:1 {{
  #entry [start]:
    %r = call divide(0 : i32) : i32 !11:10
    ret %r
}}
"#
    );
    let module = qed_textual::parse_module(&source).unwrap();
    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    for proc in &module.procedures {
        DivideByZero.analyze(proc, &summaries, &mut log);
    }
    let issue = &log.issues()[0];
    assert!(issue.message.contains("passes zero to `divide`"), "{}", issue.message);
    assert_eq!(issue.trace.len(), 2);
    assert_eq!(issue.trace[1].loc.line, 2, "the last step is the division");
}

#[test]
fn a_divisor_assigned_differently_on_two_branches_is_not_reported() {
    // The test this checker exists to pass, and the reason it runs under
    // `Disjunctive`. Merged, `d` joins to ⊤ — the interval domain has no
    // element for "1 or 2" that excludes zero without also being a range — and
    // a merged analysis reports. Kept apart, each alternative knows what its
    // own path stored.
    assert!(
        findings(
            r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &d : i32;

  #entry [start]:
    var_begin &d : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    store &d <- 1 : i32 !3:16
    jmp #join

  #else [prune]:
    prune [if] not %n0 !3:7
    store &d <- 2 : i32 !4:16
    jmp #join

  #join [join]:
    %n1 = load &d : i32 !6:14
    ret 100 / %n1
}
"#
        )
        .is_empty(),
        "neither branch stores zero, so nothing should be reported"
    );
}

#[test]
fn an_ordered_guard_is_understood() {
    // `if (n > 0) { ... / n }`. An interval *can* represent this: the prune
    // narrows `n` to [1, ∞), which excludes zero.
    assert!(
        findings(
            r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &n : i32 !2:7
    jmp #safe, #zero

  #safe [prune]:
    prune [if] %n0 > 0 !2:7
    ret 100 / %n0

  #zero [prune]:
    prune [if] not %n0 > 0 !2:7
    ret 0
}
"#
        )
        .is_empty(),
        "the guard rules zero out"
    );
}

#[test]
fn remainder_is_the_same_defect() {
    // `a % 0` is undefined for the same reason as `a / 0`. Splitting them into
    // two issue types would make a reader triage one bug twice.
    assert_eq!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  local &d : i32;

  #entry [start]:
    var_begin &d : i32 !2:7
    store &d <- 0 : i32 !2:11
    %n0 = load &d : i32 !3:14
    ret 100 % %n0
}
"#
        ),
        vec![("divide-by-zero".to_string(), 3)]
    );
}

#[test]
fn a_nonzero_constant_divisor_is_silent() {
    assert!(
        findings(
            r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    ret 100 / 4
}
"#
        )
        .is_empty()
    );
}

#[test]
fn a_disequality_guard_is_understood() {
    // `if (d != 0) { ... / d }` is *the* idiom for guarding a division, and a
    // single interval cannot express its consequence: ⊤ minus {0} is not an
    // interval, so the prune refined nothing and the division still looked
    // unsafe. This test was `#[ignore]`d for exactly that reason.
    //
    // The divisor domain is now a union of ranges, so the guard lands as
    // [-∞,-1] ∪ [1,+∞] and zero is genuinely ruled out. The unbounded case is
    // the one that matters: `!= 0` already worked when zero sat at an endpoint
    // of a bounded range, which is why nothing else here changed.
    assert!(
        findings(
            r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &n : i32 !2:7
    jmp #safe, #zero

  #safe [prune]:
    prune [if] %n0 != 0 !2:7
    ret 100 / %n0

  #zero [prune]:
    prune [if] not %n0 != 0 !2:7
    ret 0
}
"#
        )
        .is_empty(),
        "the guard should rule zero out, and cannot with intervals alone"
    );
}
