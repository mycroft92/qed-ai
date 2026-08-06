//! The abstract domain interface.
//!
//! A domain is a lattice of *properties*: each element stands for a set of
//! concrete program states, ordered by how many states it admits. Larger
//! elements admit more states, so they say less.
//!
//! The interface comes in two pieces, and the split is load-bearing.
//! [`LatticeValue`] is the ordering — `leq`, `join`, `widen`, `narrow` — which
//! is all a value stored *inside* another domain has to have.
//! [`AbstractDomain`] adds a least element, which is what lets the engine say
//! "control never reaches here".
//!
//! Not every useful lattice has a bottom. An [`InvertedMap`] of collected
//! constraints has no least element at all — the more you constrain, the
//! smaller you get, and there is no most-constrained map. Forcing such a type
//! to invent a bottom produces a lattice whose laws quietly fail; the fix is to
//! implement only `LatticeValue` and wrap it in [`Lifted`] when a bottom is
//! needed. Both of QED's scalar domains are built exactly that way.
//!
//! [`InvertedMap`]: crate::combinators::InvertedMap
//! [`Lifted`]: crate::combinators::Lifted

use std::fmt::Debug;

/// The ordering of a lattice: everything except a least element.
///
/// # What implementors must guarantee
///
/// These are not style rules. The engine's soundness and termination rest on
/// them, and `tests/laws.rs` property-tests every one against every domain in
/// the crate.
///
/// 1. `leq` is a partial order: reflexive, transitive, and antisymmetric with
///    respect to `PartialEq`.
/// 2. `join` is a least upper bound: `a ⊑ a ⊔ b` and `b ⊑ a ⊔ b`, and it is
///    commutative, associative, and idempotent.
/// 3. `widen` is an upper bound — `prev ⊑ widen(prev, next, _)` and
///    `next ⊑ widen(prev, next, _)` — **and** every ascending chain fed
///    through it stabilizes in finitely many steps.
/// 4. `narrow` stays within its inputs: it may recover precision inside `prev`
///    but must not descend below the computed `next`.
///
/// The third is the one that is easy to get wrong, and the only one whose
/// failure shows up as a hung analyzer rather than a wrong answer. A domain of
/// unbounded height whose `widen` is just a `join` turns termination into a
/// hope.
pub trait LatticeValue: Clone + PartialEq + Debug + Send + Sync {
    /// `self ⊑ rhs` — every concrete state this admits, `rhs` admits too.
    fn leq(&self, rhs: &Self) -> bool;

    /// The least upper bound. Used where control flow merges.
    fn join(&self, rhs: &Self) -> Self;

    /// An upper bound chosen to force termination, applied at loop heads once
    /// the widening delay is exhausted.
    ///
    /// `num_iters` counts iterations of the enclosing component, so a domain
    /// can widen gently at first and aggressively later. Most ignore it.
    ///
    /// The default is `join`, which is correct **only** for a lattice of finite
    /// height. Override it for anything else.
    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        let _ = num_iters;
        prev.join(next)
    }

    /// The descending-phase counterpart of `widen`: recover precision that
    /// widening gave away, without going below the fixpoint.
    ///
    /// Returning `next` is correct whenever the engine bounds the descending
    /// phase — which it does — so the default suits most domains.
    fn narrow(prev: &Self, next: &Self) -> Self {
        let _ = prev;
        next.clone()
    }
}

/// A lattice with a least element, and so usable as an analysis state.
///
/// `bottom` means *unreachable*: the property satisfied by no concrete state.
/// The engine reads it that way — a node whose state is bottom is not visited,
/// and an instruction that returns bottom stops the rest of its block.
pub trait AbstractDomain: LatticeValue {
    fn bottom() -> Self;

    /// Whether this is the least element. Provided separately because most
    /// domains answer far more cheaply than by comparing against `bottom()`.
    fn is_bottom(&self) -> bool {
        *self == Self::bottom()
    }
}

/// A lattice with a greatest element.
///
/// Deliberately separate from [`AbstractDomain`]: a map over an unbounded key
/// space has no finite `top`, and forcing every domain to invent one produces
/// exactly the kind of lie that is hard to find later.
pub trait HasTop: LatticeValue {
    fn top() -> Self;

    fn is_top(&self) -> bool {
        *self == Self::top()
    }
}

/// The join of an iterator of elements, or `bottom` if it is empty.
pub fn join_all<D: AbstractDomain>(mut items: impl Iterator<Item = D>) -> D {
    match items.next() {
        None => D::bottom(),
        Some(first) => items.fold(first, |acc, item| acc.join(&item)),
    }
}
