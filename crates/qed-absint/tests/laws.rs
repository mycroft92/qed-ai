//! The lattice laws, property-tested against every domain in the crate.
//!
//! This is most of why the trait formulation earns its keep: the laws are
//! written once and every domain gets them. A domain that violates them does
//! not merely give odd answers — it makes the engine unsound (a `join` that is
//! not an upper bound loses states) or non-terminating (a `widen` that does not
//! force stabilization).
//!
//! **Add a new domain to these lists the day it is written.** Discovering a
//! broken `widen` from a hung fixpoint costs an afternoon; this costs a line.

use proptest::prelude::*;
use qed_absint::domains::intervals::{Bound, Interval};
use qed_absint::{
    AbstractDomain, BooleanAnd, BooleanOr, FiniteSet, Flat, InvertedMap, InvertedSet, LatticeValue,
    MapDomain, Pair,
};

/// Generate the law suite for one domain.
macro_rules! check_lattice_laws {
    ($name:ident, $ty:ty, $strategy:expr) => {
        mod $name {
            use super::*;

            proptest! {
                #[test]
                fn leq_is_reflexive(a in $strategy) {
                    prop_assert!(a.leq(&a));
                }

                #[test]
                fn leq_is_transitive(a in $strategy, b in $strategy, c in $strategy) {
                    if a.leq(&b) && b.leq(&c) {
                        prop_assert!(a.leq(&c), "{a:?} ⊑ {b:?} ⊑ {c:?} but not {a:?} ⊑ {c:?}");
                    }
                }

                #[test]
                fn leq_is_antisymmetric(a in $strategy, b in $strategy) {
                    if a.leq(&b) && b.leq(&a) {
                        prop_assert_eq!(&a, &b, "mutually ⊑ but not equal");
                    }
                }


                #[test]
                fn join_is_an_upper_bound(a in $strategy, b in $strategy) {
                    let joined = a.join(&b);
                    prop_assert!(a.leq(&joined), "{a:?} not below {a:?} ⊔ {b:?} = {joined:?}");
                    prop_assert!(b.leq(&joined), "{b:?} not below {a:?} ⊔ {b:?} = {joined:?}");
                }

                #[test]
                fn join_is_commutative(a in $strategy, b in $strategy) {
                    prop_assert_eq!(a.join(&b), b.join(&a));
                }

                #[test]
                fn join_is_associative(a in $strategy, b in $strategy, c in $strategy) {
                    prop_assert_eq!(a.join(&b).join(&c), a.join(&b.join(&c)));
                }

                #[test]
                fn join_is_idempotent(a in $strategy) {
                    prop_assert_eq!(a.join(&a), a.clone());
                }


                // The law the engine's termination rests on. A `widen` that is
                // not an upper bound loses states; one that never reaches a
                // fixpoint hangs the analysis.
                #[test]
                fn widen_is_an_upper_bound(a in $strategy, b in $strategy) {
                    let widened = <$ty as LatticeValue>::widen(&a, &b, 3);
                    prop_assert!(a.leq(&widened), "{a:?} not below widen({a:?}, {b:?}) = {widened:?}");
                    prop_assert!(b.leq(&widened), "{b:?} not below widen({a:?}, {b:?}) = {widened:?}");
                }

                // Narrowing is only constrained on a *descending* step, which
                // is the only situation the engine uses it in: after widening
                // overshot, `next` is what the program actually computed and is
                // below the widened `prev`. The operator must land between them
                // — recovering precision without dropping reachable states.
                #[test]
                fn narrow_lands_between_its_inputs(a in $strategy, b in $strategy) {
                    if b.leq(&a) {
                        let narrowed = <$ty as LatticeValue>::narrow(&a, &b);
                        prop_assert!(
                            b.leq(&narrowed),
                            "narrow({a:?}, {b:?}) = {narrowed:?} dropped below {b:?}"
                        );
                        prop_assert!(
                            narrowed.leq(&a),
                            "narrow({a:?}, {b:?}) = {narrowed:?} rose above {a:?}"
                        );
                    }
                }
            }
        }
    };
}

/// The extra laws a lattice with a least element must satisfy. Kept separate
/// because `InvertedMap` and `InvertedSet` have no bottom at all — a fact the
/// property tests discovered by failing on an earlier design that pretended
/// otherwise.
macro_rules! check_domain_laws {
    ($name:ident, $ty:ty, $strategy:expr) => {
        mod $name {
            use super::*;

            proptest! {
                #[test]
                fn bottom_is_least(a in $strategy) {
                    let bottom = <$ty as AbstractDomain>::bottom();
                    prop_assert!(bottom.leq(&a), "bottom {bottom:?} is not below {a:?}");
                }

                #[test]
                fn is_bottom_agrees_with_bottom(a in $strategy) {
                    let bottom = <$ty as AbstractDomain>::bottom();
                    prop_assert_eq!(a.is_bottom(), a == bottom);
                }

                #[test]
                fn join_absorbs_bottom(a in $strategy) {
                    let bottom = <$ty as AbstractDomain>::bottom();
                    prop_assert_eq!(a.join(&bottom), a.clone());
                }
            }
        }
    };
}

// ------------------------------------------------------------------ strategies

fn flat() -> impl Strategy<Value = Flat<i128>> {
    prop_oneof![
        Just(Flat::Bottom),
        (-4i128..4).prop_map(Flat::Value),
        Just(Flat::Top),
    ]
}

fn bound() -> impl Strategy<Value = Bound> {
    prop_oneof![
        Just(Bound::NegInf),
        (-6i128..6).prop_map(Bound::Finite),
        Just(Bound::PosInf),
    ]
}

fn interval() -> impl Strategy<Value = Interval> {
    prop_oneof![
        Just(Interval::Bottom),
        (bound(), bound()).prop_map(|(lo, hi)| {
            if lo > hi {
                Interval::Bottom
            } else {
                Interval::Range { lo, hi }
            }
        }),
    ]
}

fn finite_set() -> impl Strategy<Value = FiniteSet<u8>> {
    prop::collection::vec(0u8..5, 0..4)
        .prop_map(|items| items.into_iter().fold(FiniteSet::empty(), |s, i| s.insert(i)))
}

fn inverted_set() -> impl Strategy<Value = InvertedSet<u8>> {
    prop::collection::vec(0u8..5, 0..4)
        .prop_map(|items| items.into_iter().fold(InvertedSet::top(), |s, i| s.insert(i)))
}

fn map_domain() -> impl Strategy<Value = MapDomain<u8, Flat<i128>>> {
    prop::collection::vec((0u8..4, flat()), 0..4).prop_map(|entries| {
        entries
            .into_iter()
            .fold(MapDomain::empty(), |m, (k, v)| m.insert(k, v))
    })
}

fn inverted_map() -> impl Strategy<Value = InvertedMap<u8, Interval>> {
    prop::collection::vec((0u8..4, interval()), 0..4).prop_map(|entries| {
        entries
            .into_iter()
            .fold(InvertedMap::top(), |m, (k, v)| m.insert(k, v))
    })
}

fn pair() -> impl Strategy<Value = Pair<Flat<i128>, FiniteSet<u8>>> {
    (flat(), finite_set()).prop_map(|(a, b)| Pair::new(a, b))
}

// ---------------------------------------------------------------------- suites

// Every lattice gets the ordering laws.
check_lattice_laws!(flat_lattice, Flat<i128>, flat());
check_lattice_laws!(interval_lattice, Interval, interval());
check_lattice_laws!(finite_set_lattice, FiniteSet<u8>, finite_set());
check_lattice_laws!(inverted_set_lattice, InvertedSet<u8>, inverted_set());
check_lattice_laws!(map_lattice, MapDomain<u8, Flat<i128>>, map_domain());
check_lattice_laws!(inverted_map_lattice, InvertedMap<u8, Interval>, inverted_map());
check_lattice_laws!(pair_lattice, Pair<Flat<i128>, FiniteSet<u8>>, pair());
check_lattice_laws!(bool_and_lattice, BooleanAnd, any::<bool>().prop_map(BooleanAnd));
check_lattice_laws!(bool_or_lattice, BooleanOr, any::<bool>().prop_map(BooleanOr));

// Only those with a least element get the bottom laws. The inverted map and
// set are absent on purpose: they are `LatticeValue` and nothing more.
check_domain_laws!(flat_domain, Flat<i128>, flat());
check_domain_laws!(interval_domain, Interval, interval());
check_domain_laws!(finite_set_domain, FiniteSet<u8>, finite_set());
check_domain_laws!(map_domain_bottom, MapDomain<u8, Flat<i128>>, map_domain());
check_domain_laws!(pair_domain, Pair<Flat<i128>, FiniteSet<u8>>, pair());
check_domain_laws!(bool_and_domain, BooleanAnd, any::<bool>().prop_map(BooleanAnd));
check_domain_laws!(bool_or_domain, BooleanOr, any::<bool>().prop_map(BooleanOr));

// -------------------------------------------------------- termination of widen

/// The law a property test cannot express: fed a strictly ascending chain,
/// widening must reach a fixpoint in finitely many steps.
///
/// This is exactly the failure mode that turns into a hung analyzer rather than
/// a wrong answer, so it is worth testing directly on the one domain in the
/// crate with infinite height.
#[test]
fn interval_widening_terminates_on_an_ascending_chain() {
    // The shape of a loop counter: [0,0], [0,1], [0,2], ...
    let mut state = Interval::range(0, 0);
    for step in 1..100 {
        let next = state.join(&Interval::range(0, step));
        let widened = Interval::widen(&state, &next, step as u32);
        if widened == state {
            assert_eq!(
                widened,
                Interval::at_least(0),
                "the fixpoint should have thrown the moving bound to infinity"
            );
            return;
        }
        state = widened;
    }
    panic!("interval widening did not stabilize in 100 steps: {state:?}");
}

/// And the descending phase must put back what widening threw away, when the
/// program actually constrains it.
#[test]
fn interval_narrowing_recovers_a_bound() {
    let widened = Interval::at_least(0); // [0, +inf) after widening
    let computed = Interval::range(0, 10); // what the loop condition really allows
    assert_eq!(Interval::narrow(&widened, &computed), Interval::range(0, 10));
}

/// Narrowing must not touch a bound that was already finite — doing so would
/// descend below the fixpoint and drop reachable states.
#[test]
fn interval_narrowing_leaves_finite_bounds_alone() {
    let fixpoint = Interval::range(0, 10);
    let tighter = Interval::range(3, 4);
    assert_eq!(Interval::narrow(&fixpoint, &tighter), Interval::range(0, 10));
}
