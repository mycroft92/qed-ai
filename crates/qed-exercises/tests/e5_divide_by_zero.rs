//! Exercise 5. One test is `#[ignore]`d — it is the wall.
//!
//!   cargo test -p qed-exercises --test e5_divide_by_zero
//!   cargo test -p qed-exercises --test e5_divide_by_zero -- --ignored

mod common;

use common::{quiet, reported};
use qed_exercises::e5_divide_by_zero::DivideByZero as C;

#[test]
fn division_by_a_literal_zero_is_reported() {
    reported::<C>(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    ret %n0 / 0
}
"#,
        &["f"],
    );
}

#[test]
fn division_by_a_variable_known_to_be_zero_is_reported() {
    reported::<C>(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  local &d : i32;

  #entry [start]:
    var_begin &d : i32 !2:7
    store &d <- 0 : i32 !2:11
    %n0 = load &a : i32 !3:10
    %n1 = load &d : i32 !3:14
    ret %n0 / %n1
}
"#,
        &["f"],
    );
}

#[test]
fn remainder_by_zero_is_the_same_defect() {
    reported::<C>(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    ret %n0 % 0
}
"#,
        &["f"],
    );
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn division_by_an_unknown_parameter_is_not_reported() {
    // "May be zero" is every division in the codebase. See MATH.md §5.
    quiet::<C>(
        r#"
.language = c
define f(&a : i32, &d : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    %n1 = load &d : i32 !2:14
    ret %n0 / %n1
}
"#,
    );
}

#[test]
fn division_by_a_nonzero_constant_is_fine() {
    quiet::<C>(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    ret %n0 / 2
}
"#,
    );
}

#[test]
fn a_guarded_division_is_safe() {
    // Only the prune makes this safe. If your domain does not refine on
    // prunes, this fails — and that is worth discovering here.
    quiet::<C>(
        r#"
.language = c
define f(&a : i32, &d : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &d : i32 !2:7
    jmp #safe, #zero

  #safe [prune]:
    prune [if] not %n0 == 0 !2:7
    %n1 = load &a : i32 !3:12
    %n2 = load &d : i32 !3:16
    ret %n1 / %n2

  #zero [prune]:
    prune [if] %n0 == 0 !2:7
    ret 0
}
"#,
    );
}

#[test]
#[ignore = "needs a widening that preserves the lower bound; see MATH.md 5"]
fn a_loop_counter_starting_at_one_never_reaches_zero() {
    // i starts at 1 and only increases, so 100 / i is safe. Whether you report
    // depends entirely on what your widening does to [1, 1] ⊔ [1, 2].
    quiet::<C>(
        r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  local &i : i32;
  local &total : i32;

  #entry [start]:
    var_begin &i : i32 !2:7
    var_begin &total : i32 !3:7
    store &i <- 1 : i32 !2:11
    store &total <- 0 : i32 !3:15
    jmp #head

  #head [join]:
    %n0 = load &i : i32 !4:10
    %n1 = load &n : i32 !4:14
    jmp #body, #exit

  #body [prune]:
    prune [for] %n0 < %n1 !4:10
    %n2 = load &total : i32 !5:5
    %n3 = load &i : i32 !5:19
    store &total <- %n2 + 100 / %n3 : i32 !5:5
    store &i <- %n0 + 1 : i32 !4:20
    jmp #head

  #exit [prune]:
    prune [for] not %n0 < %n1 !4:10
    %n4 = load &total : i32 !7:10
    ret %n4
}
"#,
    );
}
