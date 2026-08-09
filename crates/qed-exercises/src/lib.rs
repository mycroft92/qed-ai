//! Checker exercises.
//!
//! Six checkers to write, in order. Each module states a defect, asks you to
//! specify the framework before writing any code, and leaves the framework
//! itself as `todo!()`. A test file per exercise says when you are done.
//!
//! ```text
//!   cargo test -p qed-exercises --test e1_missing_return
//! ```
//!
//! Every test fails until the exercise is finished; that is the point. They are
//! written in textual IR rather than compiled from C, so they say exactly what
//! they mean and do not move when the frontend changes.
//!
//! # How to work one
//!
//! **Write the framework down before you write Rust.** Each module has a block
//! of questions in its doc comment — carrier, order, join, direction, transfer
//! function, boundary condition, reporting rule. Fill those in as prose first.
//! Nearly every wrong checker is a wrong answer to one of those seven, and
//! finding it in a sentence is faster than finding it in a fixpoint.
//!
//! Then the code, then the tests, then read the hints if you are stuck. The
//! hints are ordered from a nudge to nearly the answer.
//!
//! # Order, and what each one is for
//!
//! | | Exercise | Teaches |
//! |---|---|---|
//! | 1 | [`e1_missing_return`] | The invariant map and reachability. Almost no domain. |
//! | 2 | [`e2_uninitialized`] | **Must**-analysis: `InvertedSet`, intersection at joins. The mirror of liveness. |
//! | 3 | [`e3_unused_parameter`] | Composing checkers — reuse an analysis rather than write one. |
//! | 4 | [`e4_constant_condition`] | Reusing a value domain, and reporting at a `prune`. |
//! | 5 | [`e5_divide_by_zero`] | Intervals, and widening where it actually matters. |
//! | 6 | [`e6_array_bounds`] | Where non-relational domains run out. You are meant to hit a wall. |
//!
//! Do 1–3 before returning to the reading list. They cover may versus must,
//! forward versus backward, and reuse, which is most of what the first chapters
//! are about.
//!
//! # What happens after
//!
//! A finished exercise is not a shipped checker: it still needs a soundness
//! declaration that is honest, an issue type, traces worth reading, recorded
//! approximations, and tests for the cases where it must stay quiet. That part
//! is a conversation, not an exercise.

pub mod e1_missing_return;
pub mod e2_uninitialized;
pub mod e3_unused_parameter;
pub mod e4_constant_condition;
pub mod e5_divide_by_zero;
pub mod e6_array_bounds;
