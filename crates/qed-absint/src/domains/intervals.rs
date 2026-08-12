//! Interval analysis.
//!
//! The other instantiation of [`ScalarAnalysis`], and the one that actually
//! needs widening: the lattice has infinite height, so a loop counter would
//! climb `[0,0] ⊑ [0,1] ⊑ [0,2] ⊑ …` forever if the engine only ever joined.
//!
//! `widen` is what stops that. Any bound that moved is thrown out to infinity
//! at once, which terminates in one step. The `narrow` that follows then
//! recovers the upper bound from the loop's own exit condition, which is why
//! the engine's descending phase is worth having.

use crate::domain::{AbstractDomain, HasTop, LatticeValue};
use crate::domains::scalar::{ScalarAnalysis, ScalarState, ScalarValue};
use qed_ir::{BinOp, UnOp};
use std::cmp::{max, min};

/// One end of an interval.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Bound {
    NegInf,
    Finite(i128),
    PosInf,
}

impl Bound {
    fn add(self, rhs: Bound) -> Bound {
        match (self, rhs) {
            // `-∞ + ∞` cannot arise from a real interval, but be explicit
            // rather than rely on that.
            (Bound::NegInf, Bound::PosInf) | (Bound::PosInf, Bound::NegInf) => Bound::PosInf,
            (Bound::NegInf, _) | (_, Bound::NegInf) => Bound::NegInf,
            (Bound::PosInf, _) | (_, Bound::PosInf) => Bound::PosInf,
            (Bound::Finite(a), Bound::Finite(b)) => match a.checked_add(b) {
                Some(value) => Bound::Finite(value),
                None => Bound::PosInf,
            },
        }
    }

    fn negate(self) -> Bound {
        match self {
            Bound::NegInf => Bound::PosInf,
            Bound::PosInf => Bound::NegInf,
            Bound::Finite(value) => match value.checked_neg() {
                Some(value) => Bound::Finite(value),
                None => Bound::NegInf,
            },
        }
    }

    fn finite(self) -> Option<i128> {
        match self {
            Bound::Finite(value) => Some(value),
            _ => None,
        }
    }
}

/// A closed integer range, or the empty set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Interval {
    /// The empty set — no concrete value at all.
    Bottom,
    Range { lo: Bound, hi: Bound },
}

impl Interval {
    pub fn range(lo: i128, hi: i128) -> Interval {
        if lo > hi {
            return Interval::Bottom;
        }
        Interval::Range {
            lo: Bound::Finite(lo),
            hi: Bound::Finite(hi),
        }
    }

    pub fn at_least(lo: i128) -> Interval {
        Interval::Range {
            lo: Bound::Finite(lo),
            hi: Bound::PosInf,
        }
    }

    pub fn at_most(hi: i128) -> Interval {
        Interval::Range {
            lo: Bound::NegInf,
            hi: Bound::Finite(hi),
        }
    }

    pub fn bounds(&self) -> Option<(Bound, Bound)> {
        match self {
            Interval::Bottom => None,
            Interval::Range { lo, hi } => Some((*lo, *hi)),
        }
    }

    /// Normalize an inverted range to the empty set.
    fn make(lo: Bound, hi: Bound) -> Interval {
        if lo > hi {
            Interval::Bottom
        } else {
            Interval::Range { lo, hi }
        }
    }

    fn meet(self, rhs: Interval) -> Interval {
        match (self.bounds(), rhs.bounds()) {
            (Some((a_lo, a_hi)), Some((b_lo, b_hi))) => {
                Interval::make(max(a_lo, b_lo), min(a_hi, b_hi))
            }
            _ => Interval::Bottom,
        }
    }
}

impl AbstractDomain for Interval {
    fn bottom() -> Self {
        Interval::Bottom
    }

    fn is_bottom(&self) -> bool {
        matches!(self, Interval::Bottom)
    }
}

impl LatticeValue for Interval {
    fn leq(&self, rhs: &Self) -> bool {
        match (self.bounds(), rhs.bounds()) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some((a_lo, a_hi)), Some((b_lo, b_hi))) => b_lo <= a_lo && a_hi <= b_hi,
        }
    }

    fn join(&self, rhs: &Self) -> Self {
        match (self.bounds(), rhs.bounds()) {
            (None, _) => *rhs,
            (_, None) => *self,
            (Some((a_lo, a_hi)), Some((b_lo, b_hi))) => Interval::Range {
                lo: min(a_lo, b_lo),
                hi: max(a_hi, b_hi),
            },
        }
    }

    /// Throw any bound that moved out to infinity.
    ///
    /// Blunt on purpose: the lattice has infinite height, and a widening that
    /// tries to be clever about *how far* to jump can be fed an input that
    /// makes it climb forever. One step to infinity always terminates, and the
    /// engine's descending phase is where the precision comes back.
    fn widen(prev: &Self, next: &Self, _num_iters: u32) -> Self {
        match (prev.bounds(), next.bounds()) {
            (None, _) => *next,
            (_, None) => *prev,
            (Some((p_lo, p_hi)), Some((n_lo, n_hi))) => Interval::Range {
                lo: if n_lo < p_lo { Bound::NegInf } else { p_lo },
                hi: if n_hi > p_hi { Bound::PosInf } else { p_hi },
            },
        }
    }

    /// Put back a bound that widening sent to infinity, when the newly
    /// computed value has a finite one. Never touches a bound that was already
    /// finite, so it cannot descend below the fixpoint.
    fn narrow(prev: &Self, next: &Self) -> Self {
        match (prev.bounds(), next.bounds()) {
            (None, _) | (_, None) => Interval::Bottom,
            (Some((p_lo, p_hi)), Some((n_lo, n_hi))) => Interval::make(
                if p_lo == Bound::NegInf { n_lo } else { p_lo },
                if p_hi == Bound::PosInf { n_hi } else { p_hi },
            ),
        }
    }
}

impl HasTop for Interval {
    fn top() -> Self {
        Interval::Range {
            lo: Bound::NegInf,
            hi: Bound::PosInf,
        }
    }
}

impl ScalarValue for Interval {
    fn constant(value: i128) -> Self {
        Interval::range(value, value)
    }

    fn as_constant(&self) -> Option<i128> {
        let (lo, hi) = self.bounds()?;
        match (lo.finite(), hi.finite()) {
            (Some(a), Some(b)) if a == b => Some(a),
            _ => None,
        }
    }

    fn may_be(&self, wanted: i128) -> bool {
        match self.bounds() {
            None => false,
            Some((lo, hi)) => lo <= Bound::Finite(wanted) && Bound::Finite(wanted) <= hi,
        }
    }

    fn may_be_nonzero(&self) -> bool {
        match self.bounds() {
            None => false,
            Some((lo, hi)) => lo != Bound::Finite(0) || hi != Bound::Finite(0),
        }
    }

    fn binop(op: BinOp, lhs: &Self, rhs: &Self) -> Self {
        let (Some((a_lo, a_hi)), Some((b_lo, b_hi))) = (lhs.bounds(), rhs.bounds()) else {
            return Interval::Bottom;
        };
        match op {
            BinOp::Add => Interval::Range {
                lo: a_lo.add(b_lo),
                hi: a_hi.add(b_hi),
            },
            BinOp::Sub => Interval::Range {
                lo: a_lo.add(b_hi.negate()),
                hi: a_hi.add(b_lo.negate()),
            },
            // Multiplication needs the extremal-product rule, which only makes
            // sense with finite bounds. Anything else is top.
            BinOp::Mul => match (a_lo.finite(), a_hi.finite(), b_lo.finite(), b_hi.finite()) {
                (Some(al), Some(ah), Some(bl), Some(bh)) => {
                    let products = [
                        al.checked_mul(bl),
                        al.checked_mul(bh),
                        ah.checked_mul(bl),
                        ah.checked_mul(bh),
                    ];
                    if products.iter().any(Option::is_none) {
                        return Interval::top();
                    }
                    let values: Vec<i128> = products.into_iter().flatten().collect();
                    Interval::range(
                        *values.iter().min().expect("four products"),
                        *values.iter().max().expect("four products"),
                    )
                }
                _ => Interval::top(),
            },
            // Comparisons: decide them only when the ranges settle it.
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                compare(op, (a_lo, a_hi), (b_lo, b_hi))
            }
            // Division, remainder, and the bitwise operators want their own
            // rules; until then, saying nothing is the sound answer.
            _ => Interval::top(),
        }
    }

    fn unop(op: UnOp, operand: &Self) -> Self {
        let Some((lo, hi)) = operand.bounds() else {
            return Interval::Bottom;
        };
        match op {
            UnOp::Neg => Interval::make(hi.negate(), lo.negate()),
            UnOp::LNot => {
                let can_be_zero = operand.may_be(0);
                let can_be_nonzero = operand.may_be_nonzero();
                match (can_be_zero, can_be_nonzero) {
                    (true, false) => Interval::constant(1),
                    (false, true) => Interval::constant(0),
                    _ => Interval::range(0, 1),
                }
            }
            UnOp::BNot => Interval::top(),
        }
    }

    /// Intersect with the half-line the comparison allows.
    fn assume(op: BinOp, value: &Self, bound: &Self) -> Self {
        let Some((b_lo, b_hi)) = bound.bounds() else {
            return Interval::Bottom;
        };
        let constraint = match op {
            BinOp::Lt => Interval::make(Bound::NegInf, decrement(b_hi)),
            BinOp::Le => Interval::make(Bound::NegInf, b_hi),
            BinOp::Gt => Interval::make(increment(b_lo), Bound::PosInf),
            BinOp::Ge => Interval::make(b_lo, Bound::PosInf),
            BinOp::Eq => *bound,
            // `!=` only removes a point, and a convex domain cannot represent
            // the result unless the point is at one end. That is a limit of
            // this representation rather than an omission: a checker that needs
            // `x != 0` wants
            // [`IntervalSet`](crate::domains::interval_set::IntervalSet),
            // which is the same domain with holes allowed.
            _ => return *value,
        };
        value.meet(constraint)
    }
}

fn decrement(bound: Bound) -> Bound {
    match bound {
        Bound::Finite(value) => match value.checked_sub(1) {
            Some(value) => Bound::Finite(value),
            None => Bound::NegInf,
        },
        other => other,
    }
}

fn increment(bound: Bound) -> Bound {
    match bound {
        Bound::Finite(value) => match value.checked_add(1) {
            Some(value) => Bound::Finite(value),
            None => Bound::PosInf,
        },
        other => other,
    }
}

/// The abstract truth value of comparing two ranges.
fn compare(op: BinOp, lhs: (Bound, Bound), rhs: (Bound, Bound)) -> Interval {
    let (a_lo, a_hi) = lhs;
    let (b_lo, b_hi) = rhs;
    let definitely = match op {
        BinOp::Lt => a_hi < b_lo,
        BinOp::Le => a_hi <= b_lo,
        BinOp::Gt => a_lo > b_hi,
        BinOp::Ge => a_lo >= b_hi,
        BinOp::Eq => a_lo == a_hi && b_lo == b_hi && a_lo == b_lo,
        BinOp::Ne => a_hi < b_lo || a_lo > b_hi,
        _ => false,
    };
    let impossible = match op {
        BinOp::Lt => a_lo >= b_hi,
        BinOp::Le => a_lo > b_hi,
        BinOp::Gt => a_hi <= b_lo,
        BinOp::Ge => a_hi < b_lo,
        BinOp::Eq => a_hi < b_lo || a_lo > b_hi,
        BinOp::Ne => a_lo == a_hi && b_lo == b_hi && a_lo == b_lo,
        _ => false,
    };
    match (definitely, impossible) {
        (true, false) => Interval::constant(1),
        (false, true) => Interval::constant(0),
        _ => Interval::range(0, 1),
    }
}

/// Interval analysis over a CFG view `C`.
pub type IntervalAnalysis<C> = ScalarAnalysis<C, Interval>;

/// The analysis state of interval analysis.
pub type IntervalState = ScalarState<Interval>;
