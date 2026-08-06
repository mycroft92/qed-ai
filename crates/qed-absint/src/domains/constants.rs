//! Constant propagation.
//!
//! The simplest useful instantiation of [`ScalarAnalysis`]: the flat lattice
//! over integers, where a place is either a known constant or unknown.
//!
//! Height three, so joining already terminates and `widen` has nothing to do.
//! That makes it the right domain to shake out a fixpoint engine with —
//! anything that fails here is an engine bug rather than a widening bug.

use crate::combinators::Flat;
use crate::domain::AbstractDomain;
use crate::domains::scalar::{ScalarAnalysis, ScalarState, ScalarValue};
use qed_ir::{BinOp, UnOp};

/// A place's value: unreachable, exactly one integer, or unknown.
pub type Constant = Flat<i128>;

/// Constant propagation over a CFG view `C`.
pub type ConstantAnalysis<C> = ScalarAnalysis<C, Constant>;

/// The analysis state of constant propagation.
pub type ConstantState = ScalarState<Constant>;

impl ScalarValue for Constant {
    fn constant(value: i128) -> Self {
        Flat::Value(value)
    }

    fn as_constant(&self) -> Option<i128> {
        match self {
            Flat::Value(value) => Some(*value),
            _ => None,
        }
    }

    fn may_be(&self, wanted: i128) -> bool {
        match self {
            Flat::Bottom => false,
            Flat::Value(value) => *value == wanted,
            Flat::Top => true,
        }
    }

    fn binop(op: BinOp, lhs: &Self, rhs: &Self) -> Self {
        if lhs.is_bottom() || rhs.is_bottom() {
            return Flat::Bottom;
        }
        let (Some(a), Some(b)) = (lhs.as_constant(), rhs.as_constant()) else {
            return Flat::Top;
        };
        let result = match op {
            BinOp::Add => a.checked_add(b),
            BinOp::Sub => a.checked_sub(b),
            BinOp::Mul => a.checked_mul(b),
            // Division by zero has no value, and the *analysis* must not
            // invent one. Top is the honest answer; deciding it is a bug is a
            // checker's job, not the domain's.
            BinOp::Div => a.checked_div(b),
            BinOp::Rem => a.checked_rem(b),
            BinOp::Shl => u32::try_from(b).ok().and_then(|s| a.checked_shl(s)),
            BinOp::Shr => u32::try_from(b).ok().and_then(|s| a.checked_shr(s)),
            BinOp::BAnd => Some(a & b),
            BinOp::BOr => Some(a | b),
            BinOp::BXor => Some(a ^ b),
            BinOp::Eq => Some((a == b) as i128),
            BinOp::Ne => Some((a != b) as i128),
            BinOp::Lt => Some((a < b) as i128),
            BinOp::Le => Some((a <= b) as i128),
            BinOp::Gt => Some((a > b) as i128),
            BinOp::Ge => Some((a >= b) as i128),
        };
        match result {
            Some(value) => Flat::Value(value),
            None => Flat::Top,
        }
    }

    fn unop(op: UnOp, operand: &Self) -> Self {
        if operand.is_bottom() {
            return Flat::Bottom;
        }
        let Some(value) = operand.as_constant() else {
            return Flat::Top;
        };
        let result = match op {
            UnOp::Neg => value.checked_neg(),
            UnOp::BNot => Some(!value),
            UnOp::LNot => Some((value == 0) as i128),
        };
        match result {
            Some(value) => Flat::Value(value),
            None => Flat::Top,
        }
    }

    /// The flat lattice can only learn something from an equality, and only
    /// when the other side is itself known.
    fn assume(op: BinOp, value: &Self, bound: &Self) -> Self {
        match (op, bound.as_constant()) {
            (BinOp::Eq, Some(constant)) => {
                if value.may_be(constant) {
                    Flat::Value(constant)
                } else {
                    Flat::Bottom
                }
            }
            (BinOp::Ne, Some(constant)) => {
                if value.as_constant() == Some(constant) {
                    Flat::Bottom
                } else {
                    value.clone()
                }
            }
            _ => value.clone(),
        }
    }
}
