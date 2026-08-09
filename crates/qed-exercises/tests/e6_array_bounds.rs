//! Exercise 6. Two tests are `#[ignore]`d and cannot be passed with a
//! non-relational domain. That is the lesson, not a defect in the exercise.
//!
//!   cargo test -p qed-exercises --test e6_array_bounds
//!   cargo test -p qed-exercises --test e6_array_bounds -- --ignored

mod common;

use common::{quiet, reported};
use qed_exercises::e6_array_bounds::ArrayBounds as C;

#[test]
fn a_constant_index_past_the_end_is_reported() {
    reported::<C>(
        r#"
.language = c
define f() : i32 !1:1 {
  local &a : [4 x i32];

  #entry [start]:
    var_begin &a : [4 x i32] !2:7
    %n0 = load &a[7] : i32 !3:10
    ret %n0
}
"#,
        &["f"],
    );
}

#[test]
fn a_negative_constant_index_is_reported() {
    reported::<C>(
        r#"
.language = c
define f() : i32 !1:1 {
  local &a : [4 x i32];

  #entry [start]:
    var_begin &a : [4 x i32] !2:7
    %n0 = load &a[0 - 1] : i32 !3:10
    ret %n0
}
"#,
        &["f"],
    );
}

#[test]
fn a_store_out_of_bounds_is_reported_too() {
    reported::<C>(
        r#"
.language = c
define f() : void !1:1 {
  local &a : [4 x i32];

  #entry [start]:
    var_begin &a : [4 x i32] !2:7
    store &a[9] <- 1 : i32 !3:3
    ret
}
"#,
        &["f"],
    );
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn an_index_inside_the_array_is_fine() {
    quiet::<C>(
        r#"
.language = c
define f() : i32 !1:1 {
  local &a : [4 x i32];

  #entry [start]:
    var_begin &a : [4 x i32] !2:7
    %n0 = load &a[3] : i32 !3:10
    ret %n0
}
"#,
    );
}

#[test]
fn an_index_from_a_parameter_is_unknown_not_wrong() {
    quiet::<C>(
        r#"
.language = c
define f(&i : i32) : i32 !1:1 {
  local &a : [4 x i32];

  #entry [start]:
    var_begin &a : [4 x i32] !2:7
    %n0 = load &i : i32 !3:12
    %n1 = load &a[%n0] : i32 !3:10
    ret %n1
}
"#,
    );
}

#[test]
fn a_pointer_has_no_length_so_nothing_can_be_said() {
    // Not a gap in the checker or the IR. C simply does not carry it.
    quiet::<C>(
        r#"
.language = c
define f(&p : *i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &p : *i32 !2:10
    %n1 = load %n0[99] : i32 !2:10
    ret %n1
}
"#,
    );
}

#[test]
#[ignore = "needs a relational domain: the fact is i < n. See MATH.md 6"]
fn a_loop_bounded_by_the_length_is_safe() {
    quiet::<C>(
        r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  local &a : [16 x i32];
  local &i : i32;

  #entry [start]:
    var_begin &a : [16 x i32] !2:7
    var_begin &i : i32 !3:7
    store &i <- 0 : i32 !3:11
    jmp #head

  #head [join]:
    %n0 = load &i : i32 !4:10
    %n1 = load &n : i32 !4:14
    jmp #body, #exit

  #body [prune]:
    prune [for] %n0 < %n1 !4:10
    store &a[%n0] <- 0 : i32 !5:5
    store &i <- %n0 + 1 : i32 !4:20
    jmp #head

  #exit [prune]:
    prune [for] not %n0 < %n1 !4:10
    ret 0
}
"#,
    );
}

#[test]
#[ignore = "needs a relational domain: the fact is j <= i. See MATH.md 6"]
fn an_index_derived_from_a_bounded_one_is_safe() {
    quiet::<C>(
        r#"
.language = c
define f() : i32 !1:1 {
  local &a : [8 x i32];
  local &i : i32;
  local &j : i32;

  #entry [start]:
    var_begin &a : [8 x i32] !2:7
    var_begin &i : i32 !3:7
    var_begin &j : i32 !4:7
    store &i <- 0 : i32 !3:11
    jmp #head

  #head [join]:
    %n0 = load &i : i32 !5:10
    jmp #body, #exit

  #body [prune]:
    prune [for] %n0 < 8 !5:10
    store &j <- %n0 : i32 !6:5
    %n1 = load &j : i32 !7:12
    store &a[%n1] <- 0 : i32 !7:5
    store &i <- %n0 + 1 : i32 !5:16
    jmp #head

  #exit [prune]:
    prune [for] not %n0 < 8 !5:10
    ret 0
}
"#,
    );
}
