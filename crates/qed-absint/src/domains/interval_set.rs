//! Intervals with holes: the value domain that can represent `x != 0`.
//!
//! An [`Interval`] is convex, and `⊤ ∖ {0}` is not. That is not a corner case:
//! `if (d != 0)` is *the* way C guards a division, and a domain that cannot
//! express the consequence of the guard reports on the guarded code. It is why
//! `maybe-divide-by-zero` shipped off by default.
//!
//! An [`IntervalSet`] is a union of at most `MAX` disjoint ranges, so the guard
//! lands as `[-∞,-1] ∪ [1,+∞]` and the division that follows is understood.
//!
//! # Two budgets, deliberately
//!
//! There is already a bound on disjunction in this crate:
//! [`Effort`](crate::combinators::Effort), the number of *paths*
//! [`Disjuncts`](crate::combinators::Disjuncts) keeps apart. This is a second
//! one, and it is separate on purpose.
//!
//! The alternative design — have `assume` return several successor *states*, so
//! `d != 0` forks the path into `d < 0` and `d > 0` — would have spent the path
//! budget on a fact about one variable. A procedure with a handful of
//! disequality guards would exhaust it, and the path separation that
//! `divide-by-zero` depends on for its *other* precision would collapse
//! silently: an existing checker made worse by a feature meant to improve it.
//!
//! Keeping the disjunction inside the value means the two never compete. A
//! value carries at most `MAX` ranges no matter how many paths reach it, and a
//! path costs the same whether the values on it have holes or not.
//!
//! The bounds also want different numbers for different reasons. The path bound
//! is a cost dial — every alternative re-executes every instruction — and is
//! set in the hundreds. The value bound is a *representation* choice: real
//! guards produce two ranges, occasionally three, and a value that has
//! accumulated more holes than that is one where the hull loses almost nothing.
//! Four is generous; it is not a dial anyone should have to turn, which is why
//! it is a constant here rather than an option on the command line.
//!
//! # What happens at the bound
//!
//! The excess is **merged**, smallest gap first: `{[0,0], [2,2], [9,9]}` at a
//! bound of two becomes `{[0,2], [9,9]}`. Merging only ever admits more
//! concrete values, so the result stays an upper bound of its inputs and every
//! law the engine rests on survives — the same posture `Disjuncts` takes, and
//! for the same reason.
//!
//! One law degrades at the bound, and only there: `join` stops being exactly
//! associative, because an intermediate merge can lose the gap that would have
//! decided a later one. `Disjuncts` avoids this by collapsing everything at the
//! bound to one state; here that would throw away the hole that is the entire
//! point, in exactly the programs that saturate. Merging the smallest gap keeps
//! `x != 0` representable in a value that has picked up other constraints,
//! which is worth an equality that only differs above the bound and only in how
//! much precision is retained.

use crate::domain::{AbstractDomain, HasTop, LatticeValue};
use crate::domains::intervals::{Bound, Interval};
use crate::domains::scalar::{ScalarAnalysis, ScalarState, ScalarValue};
use qed_ir::{BinOp, UnOp};
use std::fmt;

/// How many disjoint ranges one value may carry.
///
/// See the module docs: this is the *value* budget, and it is not the path
/// budget in [`Effort`](crate::combinators::Effort). Two guards leave two
/// ranges; four leaves room for a second constraint on top of one.
pub const VALUE_BOUND: usize = 4;

/// A union of disjoint integer ranges, ordered and separated.
///
/// The invariant, established by the private `normalize` that every
/// constructor funnels through: ranges are non-empty, sorted by lower bound, and
/// separated by a non-empty gap — so no two are overlapping *or adjacent*, and
/// `{[0,0], [1,1]}` is stored as `{[0,1]}`.
///
/// Adjacency merging is what makes the representation canonical, and canonical
/// is what makes `PartialEq` mean set equality. Without it two elements
/// denoting the same set of integers would be mutually `⊑` and yet unequal,
/// which is the antisymmetry law failing.
#[derive(Clone, PartialEq, Eq)]
pub struct IntervalSet<const MAX: usize> {
    /// Empty means bottom. Never contains `Interval::Bottom`.
    ranges: Vec<Interval>,
}

/// The instantiation checkers use.
pub type Intervals = IntervalSet<VALUE_BOUND>;

impl<const MAX: usize> IntervalSet<MAX> {
    /// Exactly one range, or bottom if it is empty.
    pub fn single(range: Interval) -> Self {
        IntervalSet {
            ranges: match range {
                Interval::Bottom => Vec::new(),
                range => vec![range],
            },
        }
    }

    pub fn ranges(&self) -> &[Interval] {
        &self.ranges
    }

    /// The smallest interval containing everything this admits.
    ///
    /// What the domain degrades to, and the right thing to hand to an operation
    /// that has no rule for holes.
    pub fn hull(&self) -> Interval {
        self.ranges
            .iter()
            .fold(Interval::Bottom, |acc, range| acc.join(range))
    }

    /// Whether the bound has been reached, so ranges are being merged.
    pub fn saturated(&self) -> bool {
        self.ranges.len() >= Self::cap()
    }

    /// `MAX`, floored at one. A set that may hold no ranges at all could not
    /// represent a non-empty value, and the merge loop below would not
    /// terminate.
    const fn cap() -> usize {
        if MAX == 0 { 1 } else { MAX }
    }

    /// Sort, coalesce, and enforce the bound.
    ///
    /// Everything that builds an `IntervalSet` goes through here, so the
    /// invariant holds by construction rather than by discipline.
    fn normalize(mut ranges: Vec<Interval>) -> Self {
        ranges.retain(|range| !range.is_bottom());
        ranges.sort_by_key(|range| range.bounds().expect("bottoms were dropped"));

        // Coalesce overlapping and adjacent ranges. `[0,3]` and `[4,7]` are
        // adjacent over the integers and describe one range, not two.
        let mut merged: Vec<Interval> = Vec::with_capacity(ranges.len());
        for range in ranges {
            let (lo, hi) = range.bounds().expect("bottoms were dropped");
            match merged.last_mut() {
                Some(last) => {
                    let (last_lo, last_hi) = last.bounds().expect("only ranges are pushed");
                    if lo <= increment(last_hi) {
                        *last = Interval::Range {
                            lo: last_lo,
                            hi: std::cmp::max(last_hi, hi),
                        };
                    } else {
                        merged.push(range);
                    }
                }
                None => merged.push(range),
            }
        }

        // Past the bound, close the smallest gap and try again. Which gap is
        // smallest is a function of the sorted list alone, so the result does
        // not depend on the order the ranges arrived in — `join` stays
        // commutative even here.
        while merged.len() > Self::cap() {
            let victim = smallest_gap(&merged);
            let (lo, _) = merged[victim].bounds().expect("only ranges are stored");
            let (_, hi) = merged[victim + 1].bounds().expect("only ranges are stored");
            merged[victim] = Interval::Range { lo, hi };
            merged.remove(victim + 1);
        }

        IntervalSet { ranges: merged }
    }

    /// The greatest lower bound: everything both admit.
    pub fn meet(&self, rhs: &Self) -> Self {
        Self::normalize(
            self.ranges
                .iter()
                .flat_map(|a| rhs.ranges.iter().map(move |b| meet_ranges(*a, *b)))
                .collect(),
        )
    }

    /// Everything this admits except `point` — the operation an interval cannot
    /// perform, and the reason this domain exists.
    pub fn without(&self, point: i128) -> Self {
        Self::normalize(
            self.ranges
                .iter()
                .flat_map(|range| punch(*range, point))
                .collect(),
        )
    }

    /// Apply a rule for single ranges across the whole set.
    ///
    /// Sound for any `f` that over-approximates its inputs: every concrete pair
    /// lies in some pair of ranges, so the union of the results covers every
    /// concrete result.
    fn lift2(&self, rhs: &Self, f: impl Fn(Interval, Interval) -> Interval) -> Self {
        Self::normalize(
            self.ranges
                .iter()
                .flat_map(|a| rhs.ranges.iter().map(|b| f(*a, *b)))
                .collect(),
        )
    }
}

impl<const MAX: usize> AbstractDomain for IntervalSet<MAX> {
    fn bottom() -> Self {
        IntervalSet { ranges: Vec::new() }
    }

    fn is_bottom(&self) -> bool {
        self.ranges.is_empty()
    }
}

impl<const MAX: usize> LatticeValue for IntervalSet<MAX> {
    /// Every range here sits inside some range there.
    ///
    /// Sound because the ranges over there are separated by non-empty gaps: a
    /// contiguous range spanning two of them would contain a value from the gap
    /// between, which `rhs` does not admit. So containment in the union is
    /// containment in one member.
    fn leq(&self, rhs: &Self) -> bool {
        self.ranges
            .iter()
            .all(|range| rhs.ranges.iter().any(|other| range.leq(other)))
    }

    fn join(&self, rhs: &Self) -> Self {
        let mut ranges = self.ranges.clone();
        ranges.extend(rhs.ranges.iter().copied());
        Self::normalize(ranges)
    }

    /// A value can ascend in two ways here: the ranges themselves can grow, and
    /// there can be more of them. Both have to stop.
    ///
    /// When the counts differ the ranges do not correspond, so widening them
    /// pairwise would compare unrelated things and could climb forever. This
    /// gives up the holes at that point and widens the hulls, which terminates
    /// in one step — the same trade `Disjuncts::widen` makes. Once the count has
    /// settled, ranges widen pairwise and termination follows from `Interval`'s
    /// own widening.
    ///
    /// The count is bounded by `MAX`, so it can only settle finitely late.
    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        if prev.is_bottom() {
            return next.clone();
        }
        if next.is_bottom() {
            return prev.clone();
        }
        if prev.ranges.len() != next.ranges.len() {
            return Self::single(Interval::widen(&prev.hull(), &next.hull(), num_iters));
        }
        Self::normalize(
            prev.ranges
                .iter()
                .zip(&next.ranges)
                .map(|(a, b)| Interval::widen(a, b, num_iters))
                .collect(),
        )
    }

    /// Recover bounds widening threw to infinity, range by range.
    ///
    /// Only when the shapes line up: same number of ranges, and each computed
    /// range inside the widened range it is paired with. That condition is what
    /// makes the result provably legal — narrowing a pair keeps `prev`'s finite
    /// bounds and takes `next`'s where `prev` had infinity, so an aligned pair
    /// lands between the two, and a union of such pairs lands between the two
    /// unions.
    ///
    /// Unaligned, the correspondence is fiction: ranges that drifted past each
    /// other would narrow against the wrong partner and could drop states
    /// `next` still admits. `next` — what the program actually computed — is
    /// the answer there.
    fn narrow(prev: &Self, next: &Self) -> Self {
        let aligned = prev.ranges.len() == next.ranges.len()
            && prev.ranges.iter().zip(&next.ranges).all(|(a, b)| b.leq(a));
        if !aligned {
            return next.clone();
        }
        Self::normalize(
            prev.ranges
                .iter()
                .zip(&next.ranges)
                .map(|(a, b)| Interval::narrow(a, b))
                .collect(),
        )
    }
}

impl<const MAX: usize> HasTop for IntervalSet<MAX> {
    fn top() -> Self {
        IntervalSet::single(Interval::top())
    }
}

impl<const MAX: usize> ScalarValue for IntervalSet<MAX> {
    fn constant(value: i128) -> Self {
        IntervalSet::single(Interval::constant(value))
    }

    fn as_constant(&self) -> Option<i128> {
        match self.ranges.as_slice() {
            [only] => only.as_constant(),
            _ => None,
        }
    }

    fn may_be(&self, wanted: i128) -> bool {
        self.ranges.iter().any(|range| range.may_be(wanted))
    }

    fn may_be_nonzero(&self) -> bool {
        self.ranges.iter().any(|range| range.may_be_nonzero())
    }

    fn binop(op: BinOp, lhs: &Self, rhs: &Self) -> Self {
        lhs.lift2(rhs, |a, b| Interval::binop(op, &a, &b))
    }

    /// Per range, which is where the holes pay off: `¬x` for
    /// `x ∈ [-∞,-1] ∪ [1,+∞]` is exactly `0`, while the hull `[-∞,+∞]` would
    /// only manage `[0,1]`.
    fn unop(op: UnOp, operand: &Self) -> Self {
        Self::normalize(
            operand
                .ranges
                .iter()
                .map(|range| Interval::unop(op, range))
                .collect(),
        )
    }

    fn assume(op: BinOp, value: &Self, bound: &Self) -> Self {
        if bound.is_bottom() {
            return Self::bottom();
        }
        match op {
            // The case the domain was built for. A disequality against anything
            // less definite than a single value rules nothing out: `x != y`
            // with `y ∈ [0,1]` forbids no particular `x`.
            BinOp::Ne => match bound.as_constant() {
                Some(point) => value.without(point),
                None => value.clone(),
            },
            BinOp::Eq => value.meet(bound),
            // An ordered comparison constrains one end, and the constraint is
            // a half-line whatever shape the bound has — so it is taken from
            // the bound's hull and met with each range. A range wholly outside
            // it drops out, which is how a guard prunes alternatives that a
            // convex domain would have had to keep.
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let Some((b_lo, b_hi)) = bound.hull().bounds() else {
                    return Self::bottom();
                };
                let constraint = match op {
                    BinOp::Lt => make(Bound::NegInf, decrement(b_hi)),
                    BinOp::Le => make(Bound::NegInf, b_hi),
                    BinOp::Gt => make(increment(b_lo), Bound::PosInf),
                    _ => make(b_lo, Bound::PosInf),
                };
                value.meet(&IntervalSet::single(constraint))
            }
            _ => value.clone(),
        }
    }
}

/// `{[-∞,-1] ∪ [1,+∞]}`, rather than the derived spelling of a vector of
/// two-field structs. Abstract states are read in trace output and in findings;
/// a value nobody can read at a glance is a debugging tax on every checker
/// built on this domain.
impl<const MAX: usize> fmt::Debug for IntervalSet<MAX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ranges.is_empty() {
            return f.write_str("⊥");
        }
        for (index, range) in self.ranges.iter().enumerate() {
            if index > 0 {
                f.write_str(" ∪ ")?;
            }
            let (lo, hi) = range.bounds().expect("only ranges are stored");
            write!(f, "[{}, {}]", show(lo), show(hi))?;
        }
        Ok(())
    }
}

fn show(bound: Bound) -> String {
    match bound {
        Bound::NegInf => "-∞".to_string(),
        Bound::PosInf => "+∞".to_string(),
        Bound::Finite(value) => value.to_string(),
    }
}

/// The index of the range whose gap to its successor is smallest, leftmost on a
/// tie. Only called with at least two ranges.
///
/// After coalescing, every interior bound is finite — an infinite one can only
/// be the very first low or the very last high, since a range reaching infinity
/// would have swallowed its neighbour — so each gap is a real number.
fn smallest_gap(ranges: &[Interval]) -> usize {
    let gap = |index: usize| -> i128 {
        let (_, hi) = ranges[index].bounds().expect("only ranges are stored");
        let (lo, _) = ranges[index + 1].bounds().expect("only ranges are stored");
        match (hi, lo) {
            (Bound::Finite(hi), Bound::Finite(lo)) => lo.saturating_sub(hi),
            // Unreachable for a coalesced list; treat as the widest possible
            // gap rather than panicking on an invariant this function does not
            // own.
            _ => i128::MAX,
        }
    };
    (0..ranges.len() - 1)
        .min_by_key(|index| gap(*index))
        .expect("at least two ranges")
}

fn make(lo: Bound, hi: Bound) -> Interval {
    if lo > hi {
        Interval::Bottom
    } else {
        Interval::Range { lo, hi }
    }
}

fn meet_ranges(a: Interval, b: Interval) -> Interval {
    match (a.bounds(), b.bounds()) {
        (Some((a_lo, a_hi)), Some((b_lo, b_hi))) => {
            make(std::cmp::max(a_lo, b_lo), std::cmp::min(a_hi, b_hi))
        }
        _ => Interval::Bottom,
    }
}

/// `range ∖ {point}` — one range, or two when the point is interior.
fn punch(range: Interval, point: i128) -> Vec<Interval> {
    let Some((lo, hi)) = range.bounds() else {
        return Vec::new();
    };
    if !range.may_be(point) {
        return vec![range];
    }
    [
        make(lo, decrement(Bound::Finite(point))),
        make(increment(Bound::Finite(point)), hi),
    ]
    .into_iter()
    .filter(|piece| !piece.is_bottom())
    .collect()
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

/// Scalar analysis over interval sets.
pub type IntervalSetAnalysis<C> = ScalarAnalysis<C, Intervals>;

/// Its state.
pub type IntervalSetState = ScalarState<Intervals>;
