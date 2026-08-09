//! Exercise 4.
//!
//!   cargo test -p qed-exercises --test e4_constant_condition

mod common;

use common::{quiet, reported};
use qed_exercises::e4_constant_condition::ConstantCondition as C;

#[test]
fn an_if_on_a_constant_zero_is_reported() {
    reported::<C>(
        r#"
.language = c
define f() : i32 !1:1 {
  local &flag : i32;

  #entry [start]:
    var_begin &flag : i32 !2:7
    store &flag <- 0 : i32 !2:14
    %n0 = load &flag : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    ret 1

  #else [prune]:
    prune [if] not %n0 !3:7
    ret 2
}
"#,
        &["f"],
    );
}

#[test]
fn a_constant_condition_is_reported_once_not_twice() {
    // One source-level `if` lowers to two prunes, in two nodes, both constant.
    // A reader should see one finding.
    let found = common::findings::<C>(
        r#"
.language = c
define f() : i32 !1:1 {
  local &flag : i32;

  #entry [start]:
    var_begin &flag : i32 !2:7
    store &flag <- 1 : i32 !2:14
    %n0 = load &flag : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    ret 1

  #else [prune]:
    prune [if] not %n0 !3:7
    ret 2
}
"#,
    );
    assert_eq!(found.len(), 1, "one source branch, one finding: {found:?}");
}

// -- must stay quiet ---------------------------------------------------------

#[test]
fn a_condition_on_a_parameter_is_not_constant() {
    quiet::<C>(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &c : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !2:7
    ret 1

  #else [prune]:
    prune [if] not %n0 !2:7
    ret 2
}
"#,
    );
}

#[test]
fn while_true_is_idiomatic_not_a_bug() {
    quiet::<C>(
        r#"
.language = c
define f() : void !1:1 {
  #entry [start]:
    jmp #head

  #head [join]:
    jmp #body, #exit

  #body [prune]:
    prune [while] 1 !2:10
    jmp #head

  #exit [prune]:
    prune [while] not 1 !2:10
    ret
}
"#,
    );
}

#[test]
fn a_short_circuit_prune_is_compiler_generated_control_flow() {
    // `a && b` lowers to prunes of kind `bool`. Nobody wrote those, and the
    // second operand's guard is constant whenever the first is.
    quiet::<C>(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  local &and_0 : i32;

  #entry [start]:
    var_begin &and_0 : i32 !2:7
    store &and_0 <- 1 : i32 !2:7
    %n0 = load &and_0 : i32 !2:7
    jmp #rhs, #short

  #rhs [prune]:
    prune [bool] %n0 !2:7
    %n1 = load &a : i32 !2:12
    store &and_0 <- %n1 : i32 !2:12
    jmp #join

  #short [prune]:
    prune [bool] not %n0 !2:7
    jmp #join

  #join [join]:
    %n2 = load &and_0 : i32 !2:7
    ret %n2
}
"#,
    );
}

#[test]
fn a_condition_that_differs_between_paths_is_not_constant() {
    quiet::<C>(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &flag : i32;

  #entry [start]:
    var_begin &flag : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #a, #b

  #a [prune]:
    prune [if] %n0 !3:7
    store &flag <- 0 : i32 !4:5
    jmp #join

  #b [prune]:
    prune [if] not %n0 !3:7
    store &flag <- 1 : i32 !6:5
    jmp #join

  #join [join]:
    %n1 = load &flag : i32 !8:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n1 !8:7
    ret 1

  #else [prune]:
    prune [if] not %n1 !8:7
    ret 2
}
"#,
    );
}
