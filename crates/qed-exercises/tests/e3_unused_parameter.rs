//! Exercise 3. Reuse liveness; do not write an analysis.
//!
//!   cargo test -p qed-exercises --test e3_unused_parameter

mod common;

use common::{quiet, reported};
use qed_exercises::e3_unused_parameter::UnusedParameter as C;

#[test]
fn a_parameter_never_mentioned_is_reported() {
    reported::<C>(
        r#"
.language = c
define f(&used : i32, &ignored : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &used : i32 !2:10
    ret %n0
}
"#,
        &["f"],
    );
}

#[test]
fn a_parameter_overwritten_before_any_read_is_unused() {
    // `g` reads the storage, but the caller's argument was overwritten first,
    // so the value passed in is dead. This is the case that distinguishes
    // LiveIn from LiveOut, and getting it wrong means you picked the wrong
    // program point.
    reported::<C>(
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
        &["f"],
    );
}

#[test]
fn several_unused_parameters_are_each_reported() {
    let found = common::findings::<C>(
        r#"
.language = c
define f(&a : i32, &b : i32, &c : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &b : i32 !2:10
    ret %n0
}
"#,
    );
    assert_eq!(found.len(), 2, "a and c are unused: {found:?}");
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn a_parameter_that_is_read_is_used() {
    quiet::<C>(
        r#"
.language = c
define f(&p : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &p : i32 !2:10
    ret %n0
}
"#,
    );
}

#[test]
fn a_parameter_read_on_one_branch_only_is_used() {
    quiet::<C>(
        r#"
.language = c
define f(&c : i32, &p : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &c : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !2:7
    %n1 = load &p : i32 !3:12
    ret %n1

  #else [prune]:
    prune [if] not %n0 !2:7
    ret 0
}
"#,
    );
}

#[test]
fn a_parameter_whose_address_escapes_is_used() {
    quiet::<C>(
        r#"
.language = c
declare g(&p0 : *i32) : void !1:1
define f(&p : i32) : void !2:1 {
  #entry [start]:
    call g(&p : *i32) : void !3:5
    ret
}
"#,
    );
}

#[test]
fn a_local_is_not_a_parameter() {
    quiet::<C>(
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
}

/// Passes before you write anything: the harness — like the real driver —
/// never calls a checker on a procedure with no body. Kept because it records
/// the requirement, not because it tests your code.
#[test]
fn a_declaration_with_no_body_is_not_reported() {
    // It reads nothing because there is nothing to read. Reporting every
    // extern declaration's parameters would be noise, not a finding.
    quiet::<C>(
        r#"
.language = c
declare f(&a : i32, &b : i32) : i32 !1:1
"#,
    );
}
