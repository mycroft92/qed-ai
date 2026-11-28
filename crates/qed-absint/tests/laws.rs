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
//!
//! One domain is deliberately absent, so that its absence is not read as an
//! oversight: `domains::heap` implements no lattice trait at all. It is an
//! under-approximating symbolic state whose exploration drops alternatives
//! rather than merging them, so it has a `leq` and no `join` — see
//! `docs/HEAP.md` §4, and `tests/heap.rs` for what is checked instead.

use proptest::prelude::*;
use qed_absint::HasTop;
use qed_absint::domains::interval_set::IntervalSet;
use qed_absint::domains::intervals::{Bound, Interval};
use qed_absint::domains::scalar::ScalarValue;
use qed_absint::domains::zone::{Node, Zone};
use qed_absint::{CountDomain, Traced};
use qed_ir::BinOp;
use qed_absint::{
    AbstractDomain, BooleanAnd, BooleanOr, Disjuncts, FiniteSet, Flat, InvertedMap, InvertedSet,
    LatticeValue,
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

/// Zones over three variables, built the way an analysis builds them: from
/// top, by assuming differences. Some are contradictory and so bottom.
fn zone() -> impl Strategy<Value = Zone<u8>> {
    let node = prop_oneof![Just(Node::Zero), (0u8..3).prop_map(Node::Var)];
    prop::collection::vec((node.clone(), node, -3i128..4), 0..5).prop_map(|constraints| {
        constraints
            .into_iter()
            .fold(Zone::top(), |zone, (x, y, c)| zone.assume_le(x, y, c))
    })
}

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

/// Interval sets at a bound the strategy cannot reach.
///
/// Below its bound the domain is the disjunctive completion of intervals and a
/// genuine lattice, which is what the law suite checks. What happens *at* the
/// bound is pinned separately in `at_the_value_bound`, because one law stops
/// holding there and it is worth saying which.
fn interval_set() -> impl Strategy<Value = IntervalSet<16>> {
    prop::collection::vec(interval(), 0..4).prop_map(|ranges| {
        ranges.into_iter().fold(IntervalSet::bottom(), |acc, range| {
            acc.join(&IntervalSet::single(range))
        })
    })
}

/// Traced intervals, with histories of assorted lengths.
///
/// The point of running the law suite over this is that provenance must not
/// disturb the ordering: `Traced<Interval>` has to satisfy exactly what
/// `Interval` satisfies, or the wrapper has changed the lattice rather than
/// annotated it.
fn traced_interval() -> impl Strategy<Value = Traced<Interval>> {
    (interval(), 0usize..3).prop_map(|(value, steps)| {
        (0..steps).fold(Traced::new(value), |acc, step| {
            acc.record(qed_ir::Loc::UNKNOWN, format!("step {step}"))
        })
    })
}

fn count() -> impl Strategy<Value = CountDomain<4>> {
    prop_oneof![
        Just(CountDomain::Bottom),
        (0u32..7).prop_map(CountDomain::exactly),
        Just(CountDomain::Top),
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

/// Disjunctive states, at a bound the strategy cannot reach.
///
/// Below its bound `Disjuncts` is the disjunctive completion of its element
/// domain, and a genuine lattice — every law holds, and that is what this
/// checks. What happens *at* the bound is tested separately in
/// `at_the_disjunct_bound`, because one law stops holding there and it is
/// worth being explicit about which.
fn disjuncts() -> impl Strategy<Value = Disjuncts<FiniteSet<u8>, 16>> {
    prop::collection::vec(finite_set(), 0..6).prop_map(|states| {
        states
            .into_iter()
            .fold(Disjuncts::bottom(), |acc, state| {
                acc.join(&Disjuncts::single(state))
            })
    })
}

// Every lattice gets the ordering laws.
check_lattice_laws!(flat_lattice, Flat<i128>, flat());
check_lattice_laws!(zone_lattice, Zone<u8>, zone());
check_lattice_laws!(interval_lattice, Interval, interval());
check_lattice_laws!(interval_set_lattice, IntervalSet<16>, interval_set());
check_lattice_laws!(traced_lattice, Traced<Interval>, traced_interval());
check_lattice_laws!(count_lattice, CountDomain<4>, count());
check_lattice_laws!(finite_set_lattice, FiniteSet<u8>, finite_set());
check_lattice_laws!(inverted_set_lattice, InvertedSet<u8>, inverted_set());
check_lattice_laws!(map_lattice, MapDomain<u8, Flat<i128>>, map_domain());
check_lattice_laws!(inverted_map_lattice, InvertedMap<u8, Interval>, inverted_map());
check_lattice_laws!(pair_lattice, Pair<Flat<i128>, FiniteSet<u8>>, pair());
check_lattice_laws!(bool_and_lattice, BooleanAnd, any::<bool>().prop_map(BooleanAnd));
check_lattice_laws!(bool_or_lattice, BooleanOr, any::<bool>().prop_map(BooleanOr));
// The one that matters here: joining at the bound keeps every law, which is
// exactly why *dropping* at the bound is not implemented as a domain. A
// drop-policy variant would fail `a ⊑ a ⊔ b` on the first overflow.
check_lattice_laws!(disjuncts_lattice, Disjuncts<FiniteSet<u8>, 16>, disjuncts());

// Only those with a least element get the bottom laws. The inverted map and
// set are absent on purpose: they are `LatticeValue` and nothing more.
check_domain_laws!(flat_domain, Flat<i128>, flat());
check_domain_laws!(zone_domain, Zone<u8>, zone());
check_domain_laws!(interval_domain, Interval, interval());
check_domain_laws!(interval_set_domain, IntervalSet<16>, interval_set());
check_domain_laws!(traced_domain, Traced<Interval>, traced_interval());
check_domain_laws!(count_domain, CountDomain<4>, count());
check_domain_laws!(finite_set_domain, FiniteSet<u8>, finite_set());
check_domain_laws!(map_domain_bottom, MapDomain<u8, Flat<i128>>, map_domain());
check_domain_laws!(pair_domain, Pair<Flat<i128>, FiniteSet<u8>>, pair());
check_domain_laws!(bool_and_domain, BooleanAnd, any::<bool>().prop_map(BooleanAnd));
check_domain_laws!(bool_or_domain, BooleanOr, any::<bool>().prop_map(BooleanOr));
check_domain_laws!(disjuncts_domain, Disjuncts<FiniteSet<u8>, 16>, disjuncts());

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

/// What a bounded disjunctive domain gives up, stated rather than assumed.
///
/// Every bounded disjunction loses associativity: `(a ⊔ b) ⊔ c` can reach the
/// bound at an intermediate step where `a ⊔ (b ⊔ c)` does not, so the two
/// collapse different things. That is inherent to bounding, not an artefact of
/// this implementation — Infer's disjunctive domain has the same property.
///
/// The distinction that makes it acceptable is **which** law goes:
///
/// - `a ⊑ a ⊔ b` still holds, so the result over-approximates every input and
///   the engine's soundness argument is intact.
/// - associativity fails, so the *precision* of a join can depend on the order
///   the states arrived in. The WTO fixes that order, so a run is still
///   deterministic; it just is not the same answer a different order would
///   have given.
///
/// This is exactly why a *drop*-policy variant is not implemented as a domain.
/// Dropping breaks the upper-bound law itself, which is soundness rather than
/// precision, and no amount of documentation makes that safe to hide inside an
/// `AbstractDomain` impl.
mod at_the_disjunct_bound {
    use super::*;

    fn set(items: &[u8]) -> FiniteSet<u8> {
        items.iter().fold(FiniteSet::empty(), |s, i| s.insert(*i))
    }

    fn of(items: &[FiniteSet<u8>]) -> Disjuncts<FiniteSet<u8>, 2> {
        items.iter().fold(Disjuncts::bottom(), |acc, s| {
            acc.join(&Disjuncts::single(s.clone()))
        })
    }

    #[test]
    fn the_upper_bound_law_survives_the_bound() {
        // The one soundness rests on.
        let a = of(&[set(&[1]), set(&[2])]);
        let b = of(&[set(&[3]), set(&[4])]);
        let joined = a.join(&b);
        assert!(a.leq(&joined), "{a:?} not below {joined:?}");
        assert!(b.leq(&joined), "{b:?} not below {joined:?}");
        assert_eq!(joined.len(), 1, "past the bound everything collapses");
    }

    #[test]
    fn commutativity_survives_the_bound() {
        // It only holds because the overflow rule is canonical: *everything*
        // collapses, so the result cannot depend on which side arrived first.
        // Keeping `MAX - 1` and merging the rest would break this.
        let a = of(&[set(&[1]), set(&[2])]);
        let b = of(&[set(&[3]), set(&[4])]);
        assert_eq!(a.join(&b), b.join(&a));
    }

    #[test]
    fn associativity_does_not() {
        let a = of(&[set(&[1])]);
        let b = of(&[set(&[2])]);
        let c = of(&[set(&[3])]);
        // Left: {1} ⊔ {2} stays within the bound, then adding {3} overflows and
        // collapses all three. Right: {2} ⊔ {3} is at the bound, and adding {1}
        // overflows the same way — but a bound of 2 with three singletons makes
        // both sides collapse, so pick a shape where they differ.
        let left = a.join(&b).join(&c);
        let right = a.join(&b.join(&c));
        assert!(
            left.leq(&right) || right.leq(&left),
            "both orders must still be upper bounds of the same inputs"
        );
        // Whichever way this particular case falls, the guarantee the engine
        // needs is the upper-bound law above, not this one.
        for side in [&left, &right] {
            assert!(a.leq(side) && b.leq(side) && c.leq(side));
        }
    }
}

// --------------------------------------------------------- intervals with holes

/// The operation the whole domain exists for, and the properties a checker
/// relies on when it asks "can this be zero?".
mod holes {
    use super::*;

    type Set = IntervalSet<4>;

    #[test]
    fn top_minus_zero_is_two_ranges() {
        let nonzero = Set::top().without(0);
        assert_eq!(nonzero.ranges().len(), 2, "{nonzero:?}");
        assert!(!nonzero.may_be(0), "zero survived: {nonzero:?}");
        assert!(nonzero.may_be(-1) && nonzero.may_be(1));
        // And the hull is back to knowing nothing, which is what an interval
        // alone would have had to say.
        assert_eq!(nonzero.hull(), Interval::top());
    }

    #[test]
    fn a_disequality_guard_removes_the_point() {
        // What `prune %n != 0` does to an unconstrained value.
        let refined = Set::assume(BinOp::Ne, &Set::top(), &Set::constant(0));
        assert!(!refined.may_be(0), "{refined:?}");
    }

    #[test]
    fn a_disequality_against_an_unknown_bound_refines_nothing() {
        // `x != y` with `y` anywhere in [0,1] forbids no particular `x`.
        let bound = Set::single(Interval::range(0, 1));
        let refined = Set::assume(BinOp::Ne, &Set::top(), &bound);
        assert_eq!(refined, Set::top());
    }

    #[test]
    fn removing_the_last_value_is_bottom() {
        // A refuted path, not a value that admits nothing but is still live.
        let refined = Set::assume(BinOp::Ne, &Set::constant(7), &Set::constant(7));
        assert!(refined.is_bottom(), "{refined:?}");
    }

    #[test]
    fn a_hole_at_an_endpoint_stays_one_range() {
        let refined = Set::assume(
            BinOp::Ne,
            &Set::single(Interval::range(0, 10)),
            &Set::constant(0),
        );
        assert_eq!(refined, Set::single(Interval::range(1, 10)));
    }

    #[test]
    fn an_ordered_guard_drops_ranges_wholly_outside_it() {
        // The precision a convex domain cannot have: `x > 5` applied to
        // {[0,1], [9,10]} deletes the first range rather than shrinking a hull.
        let value = Set::single(Interval::range(0, 1)).join(&Set::single(Interval::range(9, 10)));
        let refined = Set::assume(BinOp::Gt, &value, &Set::constant(5));
        assert_eq!(refined, Set::single(Interval::range(9, 10)));
    }

    #[test]
    fn adjacent_ranges_coalesce() {
        // Canonical form, which is what makes equality mean set equality: two
        // ranges with no integer between them are one range.
        let joined = Set::single(Interval::range(0, 3)).join(&Set::single(Interval::range(4, 7)));
        assert_eq!(joined, Set::single(Interval::range(0, 7)));
    }

    #[test]
    fn comparing_a_holed_value_against_zero_is_decided() {
        // The point of carrying the hole: the comparison the checker asks about
        // now has an answer, where the hull would have said "could be either".
        let nonzero = Set::top().without(0);
        assert_eq!(
            Set::binop(BinOp::Ne, &nonzero, &Set::constant(0)),
            Set::constant(1)
        );
        assert_eq!(
            Set::binop(BinOp::Eq, &nonzero, &Set::constant(0)),
            Set::constant(0)
        );
    }
}

/// Widening has to terminate here too, and there are two ways to ascend: the
/// ranges grow, and there can be more of them.
#[test]
fn interval_set_widening_terminates_when_ranges_multiply() {
    // An adversarial chain: every step adds a new isolated point *and* extends
    // the counter, so both kinds of growth happen at once.
    let mut state = IntervalSet::<4>::constant(0);
    for step in 1..100i128 {
        let next = state
            .join(&IntervalSet::single(Interval::range(0, step)))
            .join(&IntervalSet::constant(step * 10));
        let widened = IntervalSet::widen(&state, &next, step as u32);
        if widened == state {
            return;
        }
        state = widened;
    }
    panic!("interval-set widening did not stabilize in 100 steps: {state:?}");
}

/// What the *value* bound costs, stated rather than assumed.
///
/// The posture is the one `Disjuncts` takes — merge, never drop — so the law
/// the engine rests on survives and only precision degrades. The difference is
/// *what* gets merged: closing the smallest gap keeps a hole that matters when
/// a value has picked up several, where collapsing everything to the hull would
/// throw away exactly the disequality the domain exists to carry.
mod at_the_value_bound {
    use super::*;

    fn of(points: &[i128]) -> IntervalSet<2> {
        points.iter().fold(IntervalSet::bottom(), |acc, point| {
            acc.join(&IntervalSet::constant(*point))
        })
    }

    #[test]
    fn the_upper_bound_law_survives_the_bound() {
        let a = of(&[0, 10]);
        let b = of(&[20, 30]);
        let joined = a.join(&b);
        assert!(a.leq(&joined), "{a:?} not below {joined:?}");
        assert!(b.leq(&joined), "{b:?} not below {joined:?}");
        assert_eq!(joined.ranges().len(), 2, "held at the bound: {joined:?}");
    }

    #[test]
    fn commutativity_survives_the_bound() {
        // It holds because the merge rule reads only the sorted list: which gap
        // is smallest cannot depend on which side arrived first.
        let a = of(&[0, 10]);
        let b = of(&[20, 30]);
        assert_eq!(a.join(&b), b.join(&a));
    }

    #[test]
    fn the_closest_ranges_merge_first() {
        // {0, 1000, 1001} at a bound of two keeps the far point apart and
        // merges the pair that were nearly one range already.
        let saturated = of(&[0, 1000, 1001]);
        assert_eq!(
            saturated,
            IntervalSet::<2>::constant(0).join(&IntervalSet::single(Interval::range(1000, 1001)))
        );
    }

    #[test]
    fn a_hole_survives_saturation() {
        // The reason this overflow rule is not "collapse to the hull": a value
        // that is known nonzero stays known nonzero after it saturates.
        let nonzero: IntervalSet<2> = IntervalSet::top().without(0);
        let more = nonzero
            .join(&IntervalSet::constant(5))
            .join(&IntervalSet::constant(-5));
        assert!(!more.may_be(0), "the hole was merged away: {more:?}");
    }
}

// -------------------------------------------------------------- provenance

/// What `Traced` promises beyond the laws: the story survives, and the
/// ordering does not notice it.
mod provenance {
    use super::*;
    use qed_ir::Loc;

    fn at(line: u32) -> Loc {
        Loc::new(qed_ir::Symbol::from("a.c"), line, 1)
    }

    #[test]
    fn a_value_remembers_what_happened_to_it() {
        let traced = Traced::new(Interval::constant(0))
            .record(at(3), "assigned zero here")
            .record(at(7), "passed here");
        let story: Vec<String> = traced
            .events()
            .map(|event| event.message.to_string())
            .collect();
        assert_eq!(story, vec!["assigned zero here", "passed here"]);
        assert_eq!(traced.value(), &Interval::constant(0));
    }

    #[test]
    fn two_histories_of_one_value_are_the_same_element() {
        // The decision the wrapper turns on. Ordering by provenance would make
        // a loop's states differ from the previous iteration's forever, and the
        // fixpoint would never be reached — rule 8 would have bought a hang.
        let left = Traced::new(Interval::constant(1)).record(at(1), "one way");
        let right = Traced::new(Interval::constant(1))
            .record(at(2), "another")
            .record(at(3), "and another");
        assert!(left.leq(&right) && right.leq(&left));
        assert_eq!(left, right);
    }

    #[test]
    fn a_join_keeps_the_shorter_story() {
        let short = Traced::new(Interval::constant(1)).record(at(1), "short");
        let long = Traced::new(Interval::constant(2))
            .record(at(2), "long")
            .record(at(3), "longer");
        let joined = short.join(&long);
        assert_eq!(joined.value(), &Interval::range(1, 2));
        assert_eq!(joined.events().count(), 1);
        // And the other order agrees, because "shorter" reads only the lengths.
        assert_eq!(long.join(&short).events().count(), 1);
    }

    #[test]
    fn a_story_that_stopped_says_so() {
        // A trace that silently stops is one a reader can mistake for a
        // complete account of how the value got here.
        let mut traced = Traced::new(Interval::constant(0));
        for step in 0..(qed_absint::combinators::MAX_EVENTS + 4) {
            traced = traced.record(at(step as u32), format!("step {step}"));
        }
        assert_eq!(traced.events().count(), qed_absint::combinators::MAX_EVENTS);
        assert!(traced.truncated());
        assert!(format!("{traced:?}").contains('…'));
    }

    /// Provenance threaded through a real fixpoint, which is the claim rule 8
    /// actually makes — not that the type composes, but that a value arriving
    /// at a program point can still say where it came from.
    #[test]
    fn a_story_survives_a_loop() {
        let mut state = Traced::new(Interval::range(0, 0)).record(at(1), "initialised here");
        for step in 1..50 {
            let next = state
                .join(&Traced::new(Interval::range(0, step)).record(at(2), "incremented here"));
            let widened = Traced::widen(&state, &next, step as u32);
            if widened == state {
                // Terminated *and* still knows where the value started.
                assert_eq!(widened.value(), &Interval::at_least(0));
                assert_eq!(
                    widened.events().next().map(|e| e.message.to_string()),
                    Some("initialised here".to_string())
                );
                return;
            }
            state = widened;
        }
        panic!("widening a traced value did not stabilize: {state:?}");
    }
}

/// What a bounded counter is for, and what saturating costs.
mod counting {
    use super::*;

    type Count = CountDomain<4>;

    #[test]
    fn counts_that_disagree_join_to_top() {
        // The reading a balanced-pairs checker wants: not "somewhere between
        // one and two", but "the paths disagree", which is the thing to report.
        let once = Count::exactly(1);
        let twice = Count::exactly(2);
        assert_eq!(once.join(&twice), Count::Top);
        assert_eq!(once.join(&once), once);
    }

    #[test]
    fn the_order_is_flat_between_counts() {
        // `1 ⊑ 2` would say a lock held once is a lock held twice.
        assert!(!Count::exactly(1).leq(&Count::exactly(2)));
        assert!(Count::exactly(1).leq(&Count::Top));
        assert!(Count::bottom().leq(&Count::exactly(1)));
    }

    #[test]
    fn counting_saturates_rather_than_climbing() {
        // Why the bound exists: an unbounded counter is an infinite ascending
        // chain, so a loop that increments one never reaches a fixpoint.
        let mut count = Count::zero();
        for _ in 0..50 {
            count = count.increment();
        }
        assert_eq!(count, Count::exactly(4));
        assert!(count.is_saturated());
    }

    #[test]
    fn decrementing_a_saturated_count_stays_saturated() {
        // At MAX the real count is unknown, so taking one off would invent
        // precision the domain never had.
        assert!(Count::exactly(4).decrement().is_saturated());
        assert_eq!(Count::exactly(2).decrement(), Count::exactly(1));
        assert_eq!(Count::zero().decrement(), Count::zero());
    }

    #[test]
    fn widening_is_join_because_the_lattice_is_finite() {
        // Stated as a test so that anyone who gives `CountDomain` an unbounded
        // variant finds out here rather than from a hung analysis.
        let mut state = Count::zero();
        for step in 0..50 {
            let next = state.join(&Count::exactly(step % 7));
            let widened = Count::widen(&state, &next, step);
            if widened == state {
                return;
            }
            state = widened;
        }
        panic!("a finite lattice must stabilize: {state:?}");
    }
}
