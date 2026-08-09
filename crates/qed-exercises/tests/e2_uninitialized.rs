//! Exercise 2. Six of the eleven say "stay quiet" — read those first.
//!
//!   cargo test -p qed-exercises --test e2_uninitialized

mod common;

use common::{quiet, reported};
use qed_exercises::e2_uninitialized::UninitializedRead as C;

#[test]
fn a_local_read_before_any_write_is_reported() {
    reported::<C>(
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
        &["f"],
    );
}

#[test]
fn assigned_on_one_branch_only_is_not_assigned() {
    // The whole point of *must*. If your join is union, this passes silently
    // and the checker is wrong.
    reported::<C>(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    store &x <- 1 : i32 !4:5
    jmp #join

  #else [prune]:
    prune [if] not %n0 !3:7
    jmp #join

  #join [join]:
    %n1 = load &x : i32 !7:10
    ret %n1
}
"#,
        &["f"],
    );
}

#[test]
fn a_self_referential_first_assignment_reads_the_uninitialised_value() {
    // `x = x + 1` where x was never assigned: the read happens first.
    reported::<C>(
        r#"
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
"#,
        &["f"],
    );
}

#[test]
fn a_variable_reentering_scope_is_uninitialised_again() {
    // `var_begin` inside a loop body: the assignment from the previous
    // iteration does not carry over, because the variable is a new one.
    reported::<C>(
        r#"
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
    store &acc <- %n1 : i32 !5:5
    exit_scope &tmp !6:3
    jmp #head

  #exit [prune]:
    prune [while] not %n0 !3:10
    %n2 = load &acc : i32 !8:10
    ret %n2
}
"#,
        &["f"],
    );
}

#[test]
fn a_store_through_a_pointer_does_not_count_as_assigning_anything() {
    // `store %p <- 1` writes *something*. A must-set may not grow on a maybe.
    reported::<C>(
        r#"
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
"#,
        &["f"],
    );
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn a_local_assigned_before_the_read_is_fine() {
    quiet::<C>(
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
}

#[test]
fn assigned_on_every_branch_is_assigned() {
    quiet::<C>(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    store &x <- 1 : i32 !4:5
    jmp #join

  #else [prune]:
    prune [if] not %n0 !3:7
    store &x <- 2 : i32 !6:5
    jmp #join

  #join [join]:
    %n1 = load &x : i32 !8:10
    ret %n1
}
"#,
    );
}

#[test]
fn a_formal_arrives_assigned() {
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
fn a_global_is_assigned_by_someone_else() {
    quiet::<C>(
        r#"
.language = c
global @g : i32

define f() : i32 !1:1 {
  #entry [start]:
    %n0 = load @g : i32 !2:10
    ret %n0
}
"#,
    );
}

#[test]
fn a_variable_a_callee_may_have_assigned_is_not_reported() {
    // `&x` reaches a call before the read. The callee may have written it, and
    // a checker that reports here will be wrong on most real code that uses
    // out-parameters. Decide which side of "must" this falls on and defend it.
    quiet::<C>(
        r#"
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
"#,
    );
}

#[test]
fn reading_through_a_pointer_is_not_a_variable_read() {
    quiet::<C>(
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
}
