//! The heap checker, written directly in textual IR.
//!
//! Intrinsics (`__qed_alloc` and friends) are called by name here, since the
//! C library models that wrap them are loaded by the CLI and tested there. What
//! these pin is the checker: which issue type a fault becomes, where it is
//! anchored, what the trace says, and what it leaves for its callers.
//!
//! The interprocedural cases are the point: the bug is in the *composition* of
//! two procedures, neither of which is wrong alone.

use qed_checkers::Checker;
use qed_checkers::heap::Heap;
use qed_ir::Module;
use qed_report::{Approximation, Issue, IssueLog, Soundness};
use qed_summaries::{ProcId, SummaryStore};

struct Run {
    issues: Vec<Issue>,
    summaries: SummaryStore,
}

impl Run {
    /// `(issue type, procedure, line)`, sorted, so a test asserts a set.
    fn found(&self) -> Vec<(String, String, u32)> {
        let mut out: Vec<_> = self
            .issues
            .iter()
            .map(|i| (i.issue_type.id.to_string(), i.procedure.to_string(), i.loc.line))
            .collect();
        out.sort();
        out
    }

    fn of(&self, id: &str) -> Vec<&Issue> {
        self.issues.iter().filter(|i| i.issue_type.id == id).collect()
    }
}

fn analyze(source: &str) -> Run {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    let errors: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(errors.is_empty(), "test IR is ill-formed:\n  {}", errors.join("\n  "));

    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    in_order(&module, &summaries, &mut log);
    Run {
        issues: log.issues().into_iter().cloned().collect(),
        summaries,
    }
}

/// Callees before callers, as the driver does. Two passes settle the acyclic
/// fixtures below: the first the leaves, the second their callers.
fn in_order(module: &Module, summaries: &SummaryStore, log: &mut IssueLog) {
    for round in 0..2 {
        let mut round_log = IssueLog::new();
        for proc in &module.procedures {
            if proc.attrs.is_defined {
                Heap.analyze(proc, summaries, &mut round_log);
            }
        }
        if round == 1 {
            for issue in round_log.issues() {
                log.report(issue.clone());
            }
        }
    }
}

fn found(source: &str) -> Vec<(String, String, u32)> {
    analyze(source).found()
}

fn at(id: &str, procedure: &str, line: u32) -> (String, String, u32) {
    (id.to_string(), procedure.to_string(), line)
}

// ---------------------------------------------- null, the old checker's cases

#[test]
fn a_local_null_dereference_is_reported() {
    let run = found(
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
    assert_eq!(run, [at("null-dereference", "f", 4)]);
}

#[test]
fn a_pointer_of_unknown_provenance_is_not_reported() {
    // A formal could be anything. It is an obligation on the caller, recorded
    // in the summary, and not a finding.
    let run = analyze(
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
    assert!(run.found().is_empty(), "{:?}", run.found());
    let summary = run
        .summaries
        .get::<Heap>(&ProcId::of(qed_ir::Procname::simple("f")))
        .expect("a summary is left even when nothing is reported");
    assert!(!summary.specs.is_empty());
}

#[test]
fn a_pointer_reassigned_before_the_dereference_is_not_reported() {
    let run = found(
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
    assert!(run.is_empty(), "{run:?}");
}

#[test]
fn null_on_one_path_is_reported_because_that_path_exists() {
    // The previous checker reported only what was null on *every* path, and
    // called anything less a maybe not worth a reader's time. This one reports
    // paths, and the path through `then` really exists: it is a bug on that
    // path, which is what the finding says. (The old test asserted silence.)
    let run = found(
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
    assert_eq!(run, [at("null-dereference", "f", 9)]);
}

#[test]
fn a_procedure_returning_null_says_so_in_its_summary() {
    let run = analyze(
        r#"
.language = c
define returns_null() : *i32 !1:1 {
  #entry [start]:
    ret null
}
"#,
    );
    let summary = run
        .summaries
        .get::<Heap>(&ProcId::of(qed_ir::Procname::simple("returns_null")))
        .unwrap();
    assert_eq!(summary.specs.len(), 1);
    let spec = &summary.specs[0];
    let ret = spec.ret.expect("a value-returning exit");
    let range = spec.post.ranges.iter().find(|r| r.value == ret).unwrap();
    assert_eq!(range.ranges, vec![(Some(0), Some(0))]);
}

#[test]
fn a_null_returned_by_a_callee_is_caught_in_the_caller() {
    let run = found(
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
    assert_eq!(run, [at("null-dereference", "read_config", 7)]);
}

#[test]
fn fixing_the_callee_silences_the_caller() {
    // The shape the incremental test relies on: the caller's text is untouched
    // and its finding goes away because its callee's summary changed.
    let run = found(
        r#"
.language = c
define get_config() : *i32 !1:1 {
  local &fallback : i32;
  #entry [start]:
    var_begin &fallback : i32 !2:7
    store &fallback <- 1 : i32 !2:20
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
    assert!(run.is_empty(), "{run:?}");
}

#[test]
fn a_store_through_a_null_pointer_is_reported() {
    let run = found(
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
    assert_eq!(run, [at("null-dereference", "f", 4)]);
}

// ----------------------------------------------------------- use after free

const FREE_THEN_USE: &str = r#"
.language = c
define f() : i32 !1:1 {
  local &p : *i32;
  #entry [start]:
    var_begin &p : *i32 !2:3
    %n0 = call __qed_alloc() : *i32 !3:7
    store &p <- %n0 : *i32 !3:5
    %n1 = load &p : *i32 !4:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !4:7
    call __qed_free(%n1 : *i32) : void !5:5
    %n2 = load &p : *i32 !6:11
    %n3 = load %n2 : i32 !6:10
    ret %n3
  #fail [prune]:
    prune [if] not %n1 !4:7
    ret 0
}
"#;

#[test]
fn use_after_free_is_reported_with_allocated_freed_used() {
    let run = analyze(FREE_THEN_USE);
    assert_eq!(run.found(), [at("use-after-free", "f", 6)]);

    let steps: Vec<(u32, &str)> = run.of("use-after-free")[0]
        .trace
        .iter()
        .map(|s| (s.loc.line, s.message.as_str()))
        .collect();
    assert_eq!(
        steps,
        [(3, "allocated here"), (5, "freed here"), (6, "used here")]
    );
}

#[test]
fn a_free_in_another_procedure_is_the_same_bug() {
    let run = found(
        r#"
.language = c
define release(&q : *i32) : void !1:1 {
  #entry [start]:
    %q0 = load &q : *i32 !2:8
    call __qed_free(%q0 : *i32) : void !2:3
    ret
}
define f() : i32 !5:1 {
  local &p : *i32;
  #entry [start]:
    var_begin &p : *i32 !6:3
    %n0 = call __qed_alloc() : *i32 !7:7
    store &p <- %n0 : *i32 !7:5
    %n1 = load &p : *i32 !8:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !8:7
    %n2 = load &p : *i32 !9:11
    call release(%n2 : *i32) : void !9:3
    %n3 = load &p : *i32 !10:11
    %n4 = load %n3 : i32 !10:10
    ret %n4
  #fail [prune]:
    prune [if] not %n1 !8:7
    ret 0
}
"#,
    );
    assert_eq!(run, [at("use-after-free", "f", 10)]);
}

#[test]
fn releasing_twice_is_reported_once_per_site() {
    let run = found(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !2:7
    call __qed_free(%n0 : *i32) : void !3:3
    call __qed_free(%n0 : *i32) : void !4:3
    ret 0
  #fail [prune]:
    prune [if] not %n0 !2:7
    ret 1
}
"#,
    );
    assert_eq!(run, [at("use-after-free", "f", 4)]);
}

// --------------------------------------------------------- null from alloc

#[test]
fn an_unchecked_allocation_is_its_own_issue_type() {
    let run = analyze(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    store %n0 <- 1 : i32 !3:3
    ret 0
}
"#,
    );
    // (The allocation that succeeded is never released, which is a leak too.)
    assert_eq!(run.of("unchecked-allocation").len(), 1);
    assert_eq!(run.of("unchecked-allocation")[0].loc.line, 3);
    // Distinct from `null-dereference` so it can be switched off alone.
    assert!(run.of("null-dereference").is_empty());
}

#[test]
fn a_call_that_does_not_return_makes_the_null_check_before_it_a_check() {
    // `if (p == NULL) { exit(1); }` then `*p`: the null path ends at the call.
    // Without that, the analysis carries on with `p` still null and reports a
    // dereference no execution reaches (found by Juliet, where every allocation
    // is guarded this way).
    let source = |flags: &str| {
        format!(
            r#"
.language = c
declare exit(&status : i32) : void !0:0
define f() : i32 !1:1 {{
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !3:7
    store %n0 <- 1 : i32 !4:3
    call __qed_free(%n0 : *i32) : void !5:3
    ret 0
  #fail [prune]:
    prune [if] not %n0 !3:7
    call {flags}exit(1 : i32) : void !6:3
    store %n0 <- 2 : i32 !7:3
    ret 1
}}
"#
        )
    };
    assert!(
        found(&source("[noreturn] ")).is_empty(),
        "the path through exit(1) ends there"
    );
    // The same IR without the flag does continue, which is how the test knows
    // the flag is what ended it.
    assert!(!found(&source("")).is_empty());
}

#[test]
fn a_null_pointer_does_not_turn_the_integer_zero_into_a_pointer() {
    // `char *p = NULL; int j = 0; j = j + 1; if (j < 1) { *p = 1; }`. The two
    // zeros are one shared literal, and marking it a pointer (because it was
    // stored into `p`) made `j + 1` pointer arithmetic, so `j < 1` could hold
    // and a loop `for (j = 0; j < 1; j++)` ran twice. Found by Juliet CWE415
    // variant 17, where it surfaced as a double free that is not there.
    let found = found(
        r#"
.language = c
define f() : i32 !1:1 {
  local &p : *i32;
  local &j : i32;
  #entry [start]:
    store &p <- 0 : *i32 !2:3
    store &j <- 0 : i32 !3:3
    %n0 = load &j : i32 !4:3
    store &j <- %n0 + 1 : i32 !4:3
    %n1 = load &j : i32 !5:7
    jmp #then, #else
  #then [prune]:
    prune [if] %n1 < 1 !5:7
    %n2 = load &p : *i32 !6:6
    store %n2 <- 1 : i32 !6:3
    ret 1
  #else [prune]:
    prune [if] not %n1 < 1 !5:7
    ret 0
}
"#,
    );
    assert!(found.is_empty(), "j is 1 here, so the branch is dead: {found:?}");
}

#[test]
fn an_allocation_failure_reaches_a_callee_that_dereferences_its_argument() {
    let run = found(
        r#"
.language = c
define deref(&q : *i32) : i32 !1:1 {
  #entry [start]:
    %q0 = load &q : *i32 !2:12
    %q1 = load %q0 : i32 !2:11
    ret %q1
}
define caller() : i32 !5:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !6:7
    %n1 = call deref(%n0 : *i32) : i32 !7:10
    ret %n1
}
"#,
    );
    assert!(run.contains(&at("unchecked-allocation", "caller", 7)), "{run:?}");
    assert!(!run.iter().any(|(id, _, _)| id == "null-dereference"));
}

// ------------------------------------------------------------------- leaks

#[test]
fn an_allocation_that_is_never_released_is_a_leak() {
    let run = analyze(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !2:7
    store %n0 <- 1 : i32 !3:3
    ret 0
  #fail [prune]:
    prune [if] not %n0 !2:7
    ret 1
}
"#,
    );
    assert_eq!(run.found(), [at("memory-leak", "f", 2)]);
    let message = &run.of("memory-leak")[0].message;
    assert!(!message.contains("allocation failed"), "{message}");
}

#[test]
fn released_returned_and_stored_allocations_do_not_leak() {
    let run = found(
        r#"
.language = c
global @global : *i32
define released() : i32 !1:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !2:7
    call __qed_free(%n0 : *i32) : void !3:3
    ret 0
  #fail [prune]:
    prune [if] not %n0 !2:7
    ret 1
}
define returned() : *i32 !6:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !7:7
    ret %n0
}
define stored() : void !10:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !11:7
    store @global <- %n0 : *i32 !12:3
    ret
}
define via_parameter(&out : **i32) : void !15:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !16:7
    %n1 = load &out : **i32 !17:4
    store %n1 <- %n0 : *i32 !17:3
    ret
}
"#,
    );
    // `released` and `returned`/`stored`/`via_parameter` hold the allocation
    // somewhere the rest of the program can see, or let go of it.
    let leaks: Vec<_> = run.iter().filter(|(id, _, _)| id == "memory-leak").collect();
    assert!(leaks.is_empty(), "{leaks:?}");
}

#[test]
fn a_leak_that_needs_an_allocation_to_fail_says_so() {
    let run = analyze(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    %n0 = call __qed_alloc() : *i32 !2:7
    jmp #a, #b
  #a [prune]:
    prune [if] %n0 !2:7
    %n1 = call __qed_alloc() : *i32 !3:7
    jmp #c, #d
  #b [prune]:
    prune [if] not %n0 !2:7
    ret 1
  #c [prune]:
    prune [if] %n1 !3:7
    call __qed_free(%n0 : *i32) : void !4:3
    call __qed_free(%n1 : *i32) : void !5:3
    ret 0
  #d [prune]:
    prune [if] not %n1 !3:7
    ret 2
}
"#,
    );
    // The first allocation leaks only on the path where the second failed.
    let leaks = run.of("memory-leak");
    assert_eq!(leaks.len(), 1);
    assert!(leaks[0].message.contains("an allocation failed"), "{}", leaks[0].message);
}

#[test]
fn an_unclosed_handle_is_a_resource_leak_not_a_memory_leak() {
    let run = found(
        r#"
.language = c
define f() : i32 !1:1 {
  #entry [start]:
    %n0 = call __qed_open() : *i32 !2:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !2:7
    ret 0
  #fail [prune]:
    prune [if] not %n0 !2:7
    ret 1
}
"#,
    );
    assert_eq!(run, [at("resource-leak", "f", 2)]);
}

#[test]
fn an_allocation_kept_behind_a_pointer_plus_offset_is_still_reachable() {
    // `s = sh + header; return s;` — the length-prefixed buffer idiom. The
    // derived pointer is a new value and must still keep `sh` alive.
    let run = found(
        r#"
.language = c
define f() : *i8 !1:1 {
  local &sh : *i8;
  #entry [start]:
    var_begin &sh : *i8 !2:3
    %n0 = call __qed_alloc() : *i8 !3:8
    store &sh <- %n0 : *i8 !3:6
    %n1 = load &sh : *i8 !4:12
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !4:12
    %n2 = load &sh : *i8 !5:11
    ret (%n2 + 8)
  #fail [prune]:
    prune [if] not %n1 !4:12
    ret null
}
"#,
    );
    assert!(run.is_empty(), "{run:?}");
}

#[test]
fn an_allocation_stored_at_an_unknown_index_is_not_called_leaked() {
    // `tokens[elements] = alloc()`, freed later through a different symbolic
    // index. The two are never unified, so reporting would be our own error.
    let run = found(
        r#"
.language = c
define f(&i : i32) : i32 !1:1 {
  local &arr : *i32;
  #entry [start]:
    var_begin &arr : *i32 !2:3
    %a = call __qed_alloc() : *i32 !3:8
    %idx = load &i : i32 !4:3
    store (%a[%idx]) <- %a : *i32 !4:3
    ret 0
}
"#,
    );
    let leaks: Vec<_> = run.iter().filter(|(id, _, _)| id == "memory-leak").collect();
    assert!(leaks.is_empty(), "{leaks:?}");
}

// -------------------------------------------------------- stack addresses

#[test]
fn returning_the_address_of_a_local_is_reported() {
    let run = found(
        r#"
.language = c
define f() : *i32 !1:1 {
  local &x : i32;
  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !2:11
    exit_scope &x !3:3
    ret &x
}
"#,
    );
    assert_eq!(run, [at("stack-address-escape", "f", 3)]);
}

// --------------------------------------------------------- uninitialized

#[test]
fn a_plain_local_is_left_to_the_uninitialized_checker() {
    let run = found(
        r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;
  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &x : i32 !3:10
    ret %n0
}
"#,
    );
    assert!(run.is_empty(), "{run:?}");
}

#[test]
fn an_unwritten_field_is_reported_here() {
    let run = found(
        r#"
.language = c
define f() : i32 !1:1 {
  local &v : s;
  #entry [start]:
    var_begin &v : s !2:3
    store &v.s.a <- 1 : i32 !3:3
    %n0 = load &v.s.a : i32 !4:10
    %n1 = load &v.s.b : i32 !4:18
    ret (%n0 + %n1)
}
"#,
    );
    assert_eq!(run, [at("uninitialized-memory-read", "f", 4)]);
}

// ----------------------------------------------------------------- budgets

#[test]
fn a_search_that_hit_a_budget_says_so_on_its_findings() {
    // A loop whose state changes every iteration, so only the unrolling limit
    // stops it, and whose bound is not a constant, so it cannot be left by
    // summary. The null dereference before it is still real.
    let run = analyze(
        r#"
.language = c
define f(&m : i32) : i32 !1:1 {
  local &i : i32;
  #entry [start]:
    var_begin &i : i32 !2:3
    store &i <- 0 : i32 !2:7
    %p = call __qed_alloc() : *i32 !3:7
    store %p <- 1 : i32 !4:3
    jmp #head
  #head [join]:
    %n0 = load &i : i32 !5:10
    %n1 = load &m : i32 !5:10
    jmp #body, #out
  #body [prune]:
    prune [if] (%n0 < %n1)
    store &i <- (%n0 + 1) : i32 !5:20
    jmp #head
  #out [prune]:
    prune [if] not (%n0 < %n1)
    ret 0
}
"#,
    );
    let issue = &run.of("unchecked-allocation")[0];
    assert!(
        issue
            .approximations
            .iter()
            .any(|a| matches!(a, Approximation::SearchTruncated { budget, .. } if budget == "unroll")),
        "{:?}",
        issue.approximations
    );
}

const LOOP_100: &str = r#"
  #head [join]:
    %n0 = load &i : i32 !5:10
    jmp #body, #out
  #body [prune]:
    prune [if] (%n0 < 100)
    store &i <- (%n0 + 1) : i32 !5:20
    jmp #head
"#;

#[test]
fn a_finding_before_a_summarized_loop_does_not_rest_on_it() {
    // A counting loop to 100 is far past the unrolling limit, so it is left by
    // summary. The null dereference *before* it ends the path where it happens,
    // so the witness never reaches the loop: it is a real path, and claiming
    // otherwise is the procedure-wide labelling this replaced.
    let run = analyze(&format!(
        r#"
.language = c
define f() : i32 !1:1 {{
  local &i : i32;
  #entry [start]:
    var_begin &i : i32 !2:3
    store &i <- 0 : i32 !2:7
    %p = call __qed_alloc() : *i32 !3:7
    store %p <- 1 : i32 !4:3
    jmp #head
{LOOP_100}
  #out [prune]:
    prune [if] not (%n0 < 100)
    ret 0
}}
"#
    ));
    let issue = &run.of("unchecked-allocation")[0];
    assert!(
        !issue
            .approximations
            .iter()
            .any(|a| matches!(a, Approximation::WidenedLoop { .. })),
        "{:?}",
        issue.approximations
    );
    assert_eq!(issue.soundness, Soundness::BoundedComplete);
}

#[test]
fn a_finding_after_a_summarized_loop_says_so_and_is_not_a_real_path() {
    // The same loop, now between the allocation and the dereference. The path
    // that fails the allocation, summarizes the loop and then dereferences is a
    // path in an over-approximation of the loop, and the finding says so.
    let run = analyze(&format!(
        r#"
.language = c
define f() : i32 !1:1 {{
  local &i : i32;
  #entry [start]:
    var_begin &i : i32 !2:3
    store &i <- 0 : i32 !2:7
    %p = call __qed_alloc() : *i32 !3:7
    jmp #head
{LOOP_100}
  #out [prune]:
    prune [if] not (%n0 < 100)
    store %p <- 1 : i32 !6:3
    ret 0
}}
"#
    ));
    let issue = &run.of("unchecked-allocation")[0];
    assert!(
        issue
            .approximations
            .iter()
            .any(|a| matches!(a, Approximation::WidenedLoop { .. })),
        "{:?}",
        issue.approximations
    );
    assert_eq!(issue.soundness, Soundness::Heuristic);
    assert!(
        !issue
            .approximations
            .iter()
            .any(|a| matches!(a, Approximation::SearchTruncated { .. })),
        "nothing was cut: {:?}",
        issue.approximations
    );
}

#[test]
fn a_callee_summary_that_left_a_loop_by_summary_marks_the_callers_finding() {
    // `make` allocates and then runs a loop past the unrolling limit, so the
    // spec that returns the possibly-null pointer was derived from a path
    // through a summarized loop. `f` dereferences what it returns. `f` itself
    // has no loop, so nothing in its own search crossed an abstraction; the
    // label has to come across the call.
    let run = analyze(&format!(
        r#"
.language = c
define make() : *i32 !1:1 {{
  local &i : i32;
  #entry [start]:
    var_begin &i : i32 !2:3
    store &i <- 0 : i32 !2:7
    %p = call __qed_alloc() : *i32 !3:7
    jmp #head
{LOOP_100}
  #out [prune]:
    prune [if] not (%n0 < 100)
    ret %p
}}
define f() : i32 !10:1 {{
  #entry [start]:
    %q = call make() : *i32 !11:7
    store %q <- 1 : i32 !12:3
    ret 0
}}
"#
    ));
    let issue = run
        .of("unchecked-allocation")
        .into_iter()
        .find(|i| i.loc.line >= 10) // reported in `f`, not in `make`
        .expect("a finding in f");
    assert!(
        issue
            .approximations
            .iter()
            .any(|a| matches!(a, Approximation::AbstractedCallee { callee } if callee == "make")),
        "{:?}",
        issue.approximations
    );
    assert_eq!(issue.soundness, Soundness::Heuristic);
}

/// A callee that frees `arr[2]` releases the caller's `arr[2]`.
const FREE_ELEMENT: &str = r#"
.language = c
define release(&arr : **i32) : void !1:1 {
  #entry [start]:
    %a0 = load &arr : **i32 !2:8
    %a1 = load %a0[2] : *i32 !2:8
    call __qed_free(%a1 : *i32) : void !2:3
    ret
}
define f() : i32 !5:1 {
  local &p : *i32;
  local &arr : [5]*i32;
  #entry [start]:
    var_begin &p : *i32 !6:3
    var_begin &arr : [5]*i32 !6:4
    %n0 = call __qed_alloc() : *i32 !7:7
    store &p <- %n0 : *i32 !7:5
    %n1 = load &p : *i32 !8:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !8:7
    %n2 = load &p : *i32 !9:11
    store &arr[2] <- %n2 : *i32 !9:3
    call release(&arr : **i32) : void !10:3
    __AFTER__
    ret 0
  #fail [prune]:
    prune [if] not %n1 !8:7
    ret 0
}
"#;

#[test]
fn a_callee_that_frees_an_array_element_releases_the_callers_element() {
    // Juliet's flow variant 66: the pointer is stored in `dataArray[2]` and
    // the sink frees `dataArray[2]`. The summary's `[2]` and the caller's `[2]`
    // are two different values both pinned to 2, and the callee's index is a
    // literal the callee made, so the precondition used to carry no range for it
    // and the lookup missed the caller's element.
    assert!(found(&FREE_ELEMENT.replace("__AFTER__", "")).is_empty());

    // And the free is the caller's free, not a no-op: using it afterwards is a
    // use-after-free.
    let used = FREE_ELEMENT.replace(
        "__AFTER__",
        "%n3 = load &p : *i32 !11:11\n    %n4 = load %n3 : i32 !11:10",
    );
    assert_eq!(found(&used), [at("use-after-free", "f", 11)]);
}

const FREE_FIELD_OF_COPY: &str = r#"
.language = c
type S {
  f : *i32;
}
define release(&s : S) : void !1:1 {
  #entry [start]:
    %a0 = load &s.S.f : *i32 !2:8
    call __qed_free(%a0 : *i32) : void !2:3
    ret
}
define f() : i32 !5:1 {
  local &p : *i32;
  local &s : S;
  #entry [start]:
    var_begin &p : *i32 !6:3
    var_begin &s : S !6:4
    %n0 = call __qed_alloc() : *i32 !7:7
    store &p <- %n0 : *i32 !7:5
    %n1 = load &p : *i32 !8:7
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n1 !8:7
    %n2 = load &p : *i32 !9:11
    store &s.S.f <- %n2 : *i32 !9:3
    %n3 = load &s : S !10:11
    call release(%n3 : S) : void !10:3
    __AFTER__
    ret 0
  #fail [prune]:
    prune [if] not %n1 !8:7
    ret 0
}
"#;

#[test]
fn a_callee_that_frees_a_field_of_its_struct_argument_frees_the_callers_field() {
    // Juliet's flow variant 67: the pointer is in `myStruct.structFirst`, the
    // struct is passed *by value*, and the sink frees the field of its copy.
    // The copy's fields hang off the callee's own formal cell, which a summary
    // does not export, so the caller's struct has to be recovered from the value
    // it passed.
    assert!(found(&FREE_FIELD_OF_COPY.replace("__AFTER__", "")).is_empty());
    let used = FREE_FIELD_OF_COPY.replace(
        "__AFTER__",
        "%n4 = load &p : *i32 !11:11\n    %n5 = load %n4 : i32 !11:10",
    );
    assert_eq!(found(&used), [at("use-after-free", "f", 11)]);
}

#[test]
fn a_callee_that_writes_its_copy_of_a_struct_does_not_write_the_callers() {
    // `s.f = NULL` in the callee changes the callee's copy only; the caller's
    // pointer is still live, and still leaks if nobody frees it.
    let source = FREE_FIELD_OF_COPY
        .replace(
            "call __qed_free(%a0 : *i32) : void !2:3",
            "store &s.S.f <- null : *i32 !2:3",
        )
        .replace("__AFTER__", "");
    let run = analyze(&source);
    assert_eq!(run.found().len(), 1, "{:?}", run.found());
    assert_eq!(run.found()[0].0, "memory-leak");
}

#[test]
fn copying_a_local_struct_into_a_global_is_not_leaking_its_address() {
    // cJSON: `global_error = local_error;`. The copy remembers the cell it was
    // read from so that a callee's field reads can be matched there, and that
    // memory must not look like a reference, or every such assignment is a
    // `stack-address-escape`.
    let found = found(
        r#"
.language = c
type S {
  f : *i32;
}
global @g : S
define f() : i32 !5:1 {
  local &s : S;
  #entry [start]:
    var_begin &s : S !6:3
    %n0 = load &s : S !7:3
    store @g <- %n0 : S !7:3
    ret 0
}
"#,
    );
    assert!(found.is_empty(), "{found:?}");
}
