//! Domain combinators.
//!
//! Most checkers should be *assembled* from these rather than written. Each one
//! carries its lattice structure with it, so a domain built out of combinators
//! satisfies the laws in [`AbstractDomain`] by construction — which is most of
//! why the trait formulation is worth having.
//!
//! Maps and sets are backed by `imbl`'s HAMTs. Abstract states are cloned and
//! joined constantly, and structural sharing is the difference between a
//! framework that runs and one that spends its time copying `BTreeMap`s.

use crate::domain::{AbstractDomain, HasTop, LatticeValue};
use imbl::{HashMap, HashSet};
use std::fmt::Debug;
use std::fmt;
use std::hash::Hash;

// ---------------------------------------------------------------------- Lifted

/// Adds a fresh bottom below `T`, for a `T` that has no natural least element.
#[derive(Clone, PartialEq, Eq)]
pub enum Lifted<T> {
    Bottom,
    Value(T),
}

impl<T: LatticeValue> AbstractDomain for Lifted<T> {
    fn bottom() -> Self {
        Lifted::Bottom
    }

    fn is_bottom(&self) -> bool {
        matches!(self, Lifted::Bottom)
    }
}

impl<T: LatticeValue> LatticeValue for Lifted<T> {
    fn leq(&self, rhs: &Self) -> bool {
        match (self, rhs) {
            (Lifted::Bottom, _) => true,
            (_, Lifted::Bottom) => false,
            (Lifted::Value(a), Lifted::Value(b)) => a.leq(b),
        }
    }

    fn join(&self, rhs: &Self) -> Self {
        match (self, rhs) {
            (Lifted::Bottom, other) | (other, Lifted::Bottom) => other.clone(),
            (Lifted::Value(a), Lifted::Value(b)) => Lifted::Value(a.join(b)),
        }
    }

    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        match (prev, next) {
            (Lifted::Bottom, other) | (other, Lifted::Bottom) => other.clone(),
            (Lifted::Value(a), Lifted::Value(b)) => Lifted::Value(T::widen(a, b, num_iters)),
        }
    }
}

// ------------------------------------------------------------------------ Pair

/// Two domains tracked side by side, ordered componentwise.
#[derive(Clone, PartialEq, Eq)]
pub struct Pair<A, B> {
    pub first: A,
    pub second: B,
}

impl<A, B> Pair<A, B> {
    pub fn new(first: A, second: B) -> Self {
        Pair { first, second }
    }
}

impl<A: AbstractDomain, B: AbstractDomain> AbstractDomain for Pair<A, B> {
    fn bottom() -> Self {
        Pair::new(A::bottom(), B::bottom())
    }

    fn is_bottom(&self) -> bool {
        self.first.is_bottom() && self.second.is_bottom()
    }
}

impl<A: LatticeValue, B: LatticeValue> LatticeValue for Pair<A, B> {
    fn leq(&self, rhs: &Self) -> bool {
        self.first.leq(&rhs.first) && self.second.leq(&rhs.second)
    }

    fn join(&self, rhs: &Self) -> Self {
        Pair::new(self.first.join(&rhs.first), self.second.join(&rhs.second))
    }

    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        Pair::new(
            A::widen(&prev.first, &next.first, num_iters),
            B::widen(&prev.second, &next.second, num_iters),
        )
    }
}

// ------------------------------------------------------------------- MapDomain

/// A map from keys to abstract values, ordered pointwise.
///
/// **A missing key means bottom**, so the empty map is the least element and
/// growing the map grows the state. That is the right reading for
/// "environment of things we know something about": before a variable is
/// assigned, we know nothing *because no state reaches here*, not because the
/// variable could be anything.
///
/// For the opposite reading — a missing key means top, and the empty map is
/// the *greatest* element — use [`InvertedMap`].
#[derive(Clone, PartialEq, Eq)]
pub struct MapDomain<K: Eq + Hash + Clone, V> {
    entries: HashMap<K, V>,
}

impl<K: Eq + Hash + Clone + Debug + Send + Sync, V: LatticeValue> MapDomain<K, V> {
    pub fn empty() -> Self {
        MapDomain {
            entries: HashMap::new(),
        }
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }

    /// Replace the binding for `key`.
    pub fn insert(&self, key: K, value: V) -> Self {
        MapDomain {
            entries: self.entries.update(key, value),
        }
    }

    pub fn remove(&self, key: &K) -> Self {
        MapDomain {
            entries: self.entries.without(key),
        }
    }

    /// Join `value` into the existing binding rather than replacing it.
    pub fn weak_update(&self, key: K, value: V) -> Self {
        let merged = match self.entries.get(&key) {
            Some(existing) => existing.join(&value),
            None => value,
        };
        self.insert(key, merged)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter()
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.keys()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Apply `f` to every binding, dropping those it maps to `None`.
    pub fn map_values(&self, mut f: impl FnMut(&K, &V) -> Option<V>) -> Self {
        let mut out = HashMap::new();
        for (key, value) in self.entries.iter() {
            if let Some(mapped) = f(key, value) {
                out.insert(key.clone(), mapped);
            }
        }
        MapDomain { entries: out }
    }

    fn combine(&self, rhs: &Self, mut f: impl FnMut(&V, &V) -> V) -> Self {
        let mut out = self.entries.clone();
        for (key, value) in rhs.entries.iter() {
            let merged = match self.entries.get(key) {
                Some(existing) => f(existing, value),
                None => value.clone(),
            };
            out.insert(key.clone(), merged);
        }
        MapDomain { entries: out }
    }
}

impl<K, V> AbstractDomain for MapDomain<K, V>
where
    K: Eq + Hash + Clone + Debug + Send + Sync,
    V: LatticeValue,
{
    fn bottom() -> Self {
        MapDomain::empty()
    }

    fn is_bottom(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<K, V> LatticeValue for MapDomain<K, V>
where
    K: Eq + Hash + Clone + Debug + Send + Sync,
    V: LatticeValue,
{
    fn leq(&self, rhs: &Self) -> bool {
        // Absent on the left is bottom, which is below anything on the right.
        self.entries.iter().all(|(key, value)| match rhs.entries.get(key) {
            Some(other) => value.leq(other),
            None => false,
        })
    }

    fn join(&self, rhs: &Self) -> Self {
        self.combine(rhs, |a, b| a.join(b))
    }

    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        prev.combine(next, |a, b| V::widen(a, b, num_iters))
    }

    fn narrow(prev: &Self, next: &Self) -> Self {
        prev.combine(next, |a, b| V::narrow(a, b))
    }
}

// ---------------------------------------------------------------- InvertedMap

/// A map where a **missing key means top**, so the empty map is the greatest
/// element and *removing* a binding loses information.
///
/// This is the reading for "constraints we have collected". Liveness, taint,
/// and must-alias analyses want it; may-analyses generally want
/// [`MapDomain`].
#[derive(Clone, PartialEq, Eq)]
pub struct InvertedMap<K: Eq + Hash + Clone, V> {
    entries: HashMap<K, V>,
}

impl<K: Eq + Hash + Clone + Debug + Send + Sync, V: LatticeValue> InvertedMap<K, V> {
    /// The greatest element: no constraints recorded at all.
    pub fn top() -> Self {
        InvertedMap {
            entries: HashMap::new(),
        }
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }

    pub fn insert(&self, key: K, value: V) -> Self {
        InvertedMap {
            entries: self.entries.update(key, value),
        }
    }

    pub fn remove(&self, key: &K) -> Self {
        InvertedMap {
            entries: self.entries.without(key),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn combine(&self, rhs: &Self, mut f: impl FnMut(&V, &V) -> V) -> Self {
        // A key present in only one side is unconstrained on the other, so it
        // is unconstrained in the result.
        let mut out = HashMap::new();
        for (key, value) in self.entries.iter() {
            if let Some(other) = rhs.entries.get(key) {
                out.insert(key.clone(), f(value, other));
            }
        }
        InvertedMap { entries: out }
    }
}

/// Note the absence of an `AbstractDomain` impl. This lattice has **no least
/// element**: the more keys are constrained the smaller the element, and there
/// is no most-constrained map. Wrap it in [`Lifted`] to get one — which is what
/// the scalar domains do, and what makes "unreachable" distinguishable from
/// "nothing is known".
impl<K, V> LatticeValue for InvertedMap<K, V>
where
    K: Eq + Hash + Clone + Debug + Send + Sync,
    V: LatticeValue,
{
    fn leq(&self, rhs: &Self) -> bool {
        // More constraints is smaller: `rhs`'s keys must all be present here.
        rhs.entries.iter().all(|(key, other)| match self.entries.get(key) {
            Some(value) => value.leq(other),
            None => false,
        })
    }

    fn join(&self, rhs: &Self) -> Self {
        self.combine(rhs, |a, b| a.join(b))
    }

    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        prev.combine(next, |a, b| V::widen(a, b, num_iters))
    }

    fn narrow(prev: &Self, next: &Self) -> Self {
        prev.combine(next, |a, b| V::narrow(a, b))
    }
}

impl<K, V> HasTop for InvertedMap<K, V>
where
    K: Eq + Hash + Clone + Debug + Send + Sync,
    V: LatticeValue,
{
    fn top() -> Self {
        InvertedMap::top()
    }
}

// ------------------------------------------------------------------ FiniteSet

/// A set ordered by inclusion: bottom is empty, join is union.
///
/// The may-reading — "any of these might hold".
#[derive(Clone, PartialEq, Eq)]
pub struct FiniteSet<T: Eq + Hash + Clone> {
    items: HashSet<T>,
}

impl<T: Eq + Hash + Clone + Debug + Send + Sync> FiniteSet<T> {
    pub fn empty() -> Self {
        FiniteSet {
            items: HashSet::new(),
        }
    }

    pub fn singleton(item: T) -> Self {
        FiniteSet::empty().insert(item)
    }

    pub fn insert(&self, item: T) -> Self {
        FiniteSet {
            items: self.items.update(item),
        }
    }

    pub fn remove(&self, item: &T) -> Self {
        FiniteSet {
            items: self.items.without(item),
        }
    }

    pub fn contains(&self, item: &T) -> bool {
        self.items.contains(item)
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl<T: Eq + Hash + Clone + Debug + Send + Sync> AbstractDomain for FiniteSet<T> {
    fn bottom() -> Self {
        FiniteSet::empty()
    }

    fn is_bottom(&self) -> bool {
        self.items.is_empty()
    }
}

impl<T: Eq + Hash + Clone + Debug + Send + Sync> LatticeValue for FiniteSet<T> {
    fn leq(&self, rhs: &Self) -> bool {
        self.items.is_subset(&rhs.items)
    }

    fn join(&self, rhs: &Self) -> Self {
        FiniteSet {
            items: self.items.clone().union(rhs.items.clone()),
        }
    }

    /// Sets over a key space bounded by the program are of finite height, so
    /// joining terminates and no real widening is needed.
    fn widen(prev: &Self, next: &Self, _num_iters: u32) -> Self {
        LatticeValue::join(prev, next)
    }
}

// ---------------------------------------------------------------- InvertedSet

/// A set ordered by *reverse* inclusion: join is intersection, and a larger
/// set is a smaller lattice element.
///
/// The must-reading — "all of these definitely hold". Definite-assignment and
/// must-alias analyses want this.
#[derive(Clone, PartialEq, Eq)]
pub struct InvertedSet<T: Eq + Hash + Clone> {
    items: HashSet<T>,
}

impl<T: Eq + Hash + Clone + Debug + Send + Sync> InvertedSet<T> {
    /// The greatest element: nothing is known to hold.
    pub fn top() -> Self {
        InvertedSet {
            items: HashSet::new(),
        }
    }

    pub fn insert(&self, item: T) -> Self {
        InvertedSet {
            items: self.items.update(item),
        }
    }

    pub fn remove(&self, item: &T) -> Self {
        InvertedSet {
            items: self.items.without(item),
        }
    }

    pub fn contains(&self, item: &T) -> bool {
        self.items.contains(item)
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether nothing is known to hold — i.e. this is the greatest element.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// No `AbstractDomain` impl, for the same reason as [`InvertedMap`]: reverse
/// inclusion has a greatest element but no least one.
impl<T: Eq + Hash + Clone + Debug + Send + Sync> LatticeValue for InvertedSet<T> {
    fn leq(&self, rhs: &Self) -> bool {
        rhs.items.is_subset(&self.items)
    }

    fn join(&self, rhs: &Self) -> Self {
        InvertedSet {
            items: self.items.clone().intersection(rhs.items.clone()),
        }
    }

    fn widen(prev: &Self, next: &Self, _num_iters: u32) -> Self {
        LatticeValue::join(prev, next)
    }
}

// ------------------------------------------------------------------- Flat

/// The flat lattice over `T`: bottom, one incomparable element per value, top.
///
/// The shape of constant propagation, nullness, and any other "exactly one
/// thing, or we do not know" property.
#[derive(Clone, PartialEq, Eq)]
pub enum Flat<T> {
    Bottom,
    Value(T),
    Top,
}

impl<T: Clone + PartialEq + Debug + Send + Sync> Flat<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Flat::Value(v) => Some(v),
            _ => None,
        }
    }
}

impl<T: Clone + PartialEq + Debug + Send + Sync> AbstractDomain for Flat<T> {
    fn bottom() -> Self {
        Flat::Bottom
    }

    fn is_bottom(&self) -> bool {
        matches!(self, Flat::Bottom)
    }
}

impl<T: Clone + PartialEq + Debug + Send + Sync> LatticeValue for Flat<T> {
    fn leq(&self, rhs: &Self) -> bool {
        match (self, rhs) {
            (Flat::Bottom, _) | (_, Flat::Top) => true,
            (Flat::Top, _) | (_, Flat::Bottom) => false,
            (Flat::Value(a), Flat::Value(b)) => a == b,
        }
    }

    fn join(&self, rhs: &Self) -> Self {
        match (self, rhs) {
            (Flat::Bottom, other) | (other, Flat::Bottom) => other.clone(),
            (Flat::Top, _) | (_, Flat::Top) => Flat::Top,
            (Flat::Value(a), Flat::Value(b)) if a == b => Flat::Value(a.clone()),
            _ => Flat::Top,
        }
    }

    /// Height three: joining already terminates.
    fn widen(prev: &Self, next: &Self, _num_iters: u32) -> Self {
        LatticeValue::join(prev, next)
    }
}

impl<T: Clone + PartialEq + Debug + Send + Sync> HasTop for Flat<T> {
    fn top() -> Self {
        Flat::Top
    }

    fn is_top(&self) -> bool {
        matches!(self, Flat::Top)
    }
}

// ------------------------------------------------------------------ BooleanAnd

/// `false ⊑ true`, join is conjunction — "holds on every path here".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BooleanAnd(pub bool);

impl AbstractDomain for BooleanAnd {
    fn bottom() -> Self {
        BooleanAnd(true)
    }
    fn is_bottom(&self) -> bool {
        self.0
    }
}

impl LatticeValue for BooleanAnd {
    fn leq(&self, rhs: &Self) -> bool {
        self.0 >= rhs.0
    }
    fn join(&self, rhs: &Self) -> Self {
        BooleanAnd(self.0 && rhs.0)
    }
    fn widen(prev: &Self, next: &Self, _n: u32) -> Self {
        LatticeValue::join(prev, next)
    }
}

/// `false ⊑ true`, join is disjunction — "holds on some path here".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BooleanOr(pub bool);

impl AbstractDomain for BooleanOr {
    fn bottom() -> Self {
        BooleanOr(false)
    }
    fn is_bottom(&self) -> bool {
        !self.0
    }
}

impl LatticeValue for BooleanOr {
    fn leq(&self, rhs: &Self) -> bool {
        self.0 <= rhs.0
    }
    fn join(&self, rhs: &Self) -> Self {
        BooleanOr(self.0 || rhs.0)
    }
    fn widen(prev: &Self, next: &Self, _n: u32) -> Self {
        LatticeValue::join(prev, next)
    }
}


// ------------------------------------------------------------------- printing
//
// The derived `Debug` for these prints `FiniteSet { items: {&x} }` — the
// wrapper's name, repeated on every line of a per-instruction trace, around the
// one part anybody wanted. These impls print the *value*: `{&x, &p}`, `⊥`,
// `{x ↦ 1}`. Cheaper to read in a log, in a test failure, and in an assertion
// message.
//
// Collections are **sorted** before printing. `imbl`'s hash maps and sets do
// not iterate in a stable order, so an unsorted dump differs between runs of
// the same analysis over the same program — which makes two traces impossible
// to diff, and that is usually exactly what someone is trying to do with them.

fn sorted<I: Iterator<Item = String>>(items: I) -> Vec<String> {
    let mut out: Vec<String> = items.collect();
    out.sort();
    out
}

impl<T: fmt::Debug> fmt::Debug for Lifted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Lifted::Bottom => f.write_str("⊥"),
            Lifted::Value(inner) => inner.fmt(f),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Flat<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Flat::Bottom => f.write_str("⊥"),
            Flat::Top => f.write_str("⊤"),
            Flat::Value(inner) => inner.fmt(f),
        }
    }
}

impl<A: fmt::Debug, B: fmt::Debug> fmt::Debug for Pair<A, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({:?}, {:?})", self.first, self.second)
    }
}

impl<T: Eq + Hash + Clone + fmt::Debug> fmt::Debug for FiniteSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{{{}}}",
            sorted(self.items.iter().map(|item| format!("{item:?}"))).join(", ")
        )
    }
}

/// Ordered by *reverse* inclusion, so the marker says which reading applies —
/// `⊓{a, b}` is "both of these definitely hold", not "one of these may".
impl<T: Eq + Hash + Clone + fmt::Debug> fmt::Debug for InvertedSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "⊓{{{}}}",
            sorted(self.items.iter().map(|item| format!("{item:?}"))).join(", ")
        )
    }
}

impl<K: Eq + Hash + Clone + fmt::Debug, V: fmt::Debug> fmt::Debug for MapDomain<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{{{}}}",
            sorted(
                self.entries
                    .iter()
                    .map(|(key, value)| format!("{key:?} ↦ {value:?}"))
            )
            .join(", ")
        )
    }
}

/// A missing key means top here, so an empty map is *no constraints at all*
/// rather than nothing known — worth distinguishing at a glance.
impl<K: Eq + Hash + Clone + fmt::Debug, V: fmt::Debug> fmt::Debug for InvertedMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.entries.is_empty() {
            return f.write_str("⊤{}");
        }
        write!(
            f,
            "⊤{{{}}}",
            sorted(
                self.entries
                    .iter()
                    .map(|(key, value)| format!("{key:?} ↦ {value:?}"))
            )
            .join(", ")
        )
    }
}

// ----------------------------------------------------------------- Disjuncts

/// A bounded set of alternative states, kept apart instead of merged.
///
/// # Why not joining is the point
///
/// Merging at a control-flow join is what creates most false positives, and it
/// does so by inventing paths the program cannot take:
///
/// ```c
/// if (cond) { var = 5; }
/// ...
/// if (cond) { x = var + 5; }   // no execution reads an unassigned var
/// ```
///
/// One state per program point cannot record that the two `cond`s are the same
/// value, so the merged state admits *¬cond then cond* and the checker
/// reports. Keeping the two states apart records it for free: in the disjunct
/// that took the `else`, a scalar domain knows `cond == 0`, and the second
/// `prune` refutes that disjunct outright.
///
/// This is Astrée's trace partitioning and Infer Pulse's disjuncts, and it is
/// the mechanism every mature analyzer uses for the same reason.
///
/// **Disjuncts alone prove nothing.** They only keep the *opportunity* to
/// refute; something has to do the refuting, which means running a scalar
/// domain alongside so `prune` can reach ⊥. Wrapping a domain in `Disjuncts`
/// and changing nothing else buys precision only where the wrapped domain can
/// already contradict itself.
///
/// # The bound, and what happens at it
///
/// `MAX` caps the number of alternatives; past it, the excess is **joined**.
/// That keeps every lattice law intact — the result is still an upper bound of
/// its inputs — so this is the *sound*, over-approximating posture, and
/// precision degrades gracefully into the single-state behaviour it replaces.
///
/// The other posture, *dropping* the excess, is deliberately not implemented
/// here. Dropping breaks `a ⊑ a ⊔ b`, so the result would not be a lattice at
/// all, and the engine's termination and soundness both rest on that law.
/// Under-approximate exploration is a different execution strategy rather than
/// a different domain, and belongs at a layer where it can say so.
///
/// # Representation
///
/// The states are kept as an **antichain**: no disjunct is `⊑` another, since
/// a subsumed alternative admits nothing new and only costs iterations. That
/// keeps the set small without a bound being reached in the common case.
#[derive(Clone)]
pub struct Disjuncts<D, const MAX: usize> {
    /// Never contains a bottom element, and never two comparable ones.
    states: Vec<D>,
}

/// Equality is over the *set*, not the vector.
///
/// Derived `PartialEq` would compare element by element in order, so `{A, B}`
/// and `{B, A}` would differ — and `join` builds its result by extending one
/// side with the other, so commutativity would fail for no reason but
/// bookkeeping. For a normalized antichain, mutual `⊑` is exactly set equality.
impl<D: AbstractDomain, const MAX: usize> PartialEq for Disjuncts<D, MAX> {
    fn eq(&self, other: &Self) -> bool {
        let covered = |a: &[D], b: &[D]| a.iter().all(|x| b.iter().any(|y| x.leq(y)));
        covered(&self.states, &other.states) && covered(&other.states, &self.states)
    }
}

impl<D: AbstractDomain, const MAX: usize> Eq for Disjuncts<D, MAX> {}

impl<D: AbstractDomain, const MAX: usize> Disjuncts<D, MAX> {
    /// Exactly one alternative.
    pub fn single(state: D) -> Self {
        if state.is_bottom() {
            return Disjuncts { states: Vec::new() };
        }
        Disjuncts {
            states: vec![state],
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &D> {
        self.states.iter()
    }

    /// How many alternatives are being tracked.
    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    /// Whether the bound has been reached, so alternatives are being merged.
    ///
    /// Worth reporting on a finding: past the bound this is an ordinary
    /// single-state analysis again, and a reader deserves to know which they
    /// are looking at.
    pub fn saturated(&self) -> bool {
        self.states.len() >= MAX
    }

    /// Apply a transfer function to every alternative independently.
    ///
    /// This is how disjunctive execution works with the *existing* transfer
    /// trait: alternatives arise at joins rather than from instructions, so an
    /// instruction is simply run in each.
    pub fn map(&self, f: impl Fn(&D) -> D) -> Self {
        Disjuncts::normalize(self.states.iter().map(f).collect())
    }

    /// Drop bottoms and subsumed alternatives, then enforce the bound.
    fn normalize(mut states: Vec<D>) -> Self {
        states.retain(|state| !state.is_bottom());

        // Keep an antichain. Quadratic in the number of disjuncts, which is
        // bounded by `MAX` and small — a hash-based shortcut would cost more
        // than it saves at these sizes.
        let mut kept: Vec<D> = Vec::with_capacity(states.len());
        for state in states {
            if kept.iter().any(|other| state.leq(other)) {
                continue; // says nothing new
            }
            kept.retain(|other| !other.leq(&state));
            kept.push(state);
        }

        // Past the bound, merge rather than discard: joining keeps the result
        // an upper bound of every input, which is what makes this a lattice at
        // all; discarding would not.
        //
        // Everything collapses, not just the excess. Keeping `MAX - 1` and
        // merging the rest would be more precise and would depend on *which*
        // states arrived first, so `a ⊔ b` and `b ⊔ a` could differ in more
        // than order. A canonical rule costs precision exactly at the bound —
        // where the analysis has already conceded — and buys a `join` that
        // means one thing.
        if kept.len() > MAX {
            if let Some(merged) = kept.into_iter().reduce(|a, b| a.join(&b)) {
                return Disjuncts {
                    states: vec![merged],
                };
            }
            return Disjuncts { states: Vec::new() };
        }
        Disjuncts { states: kept }
    }
}

impl<D: AbstractDomain, const MAX: usize> AbstractDomain for Disjuncts<D, MAX> {
    /// No alternatives at all: control does not reach here.
    fn bottom() -> Self {
        Disjuncts { states: Vec::new() }
    }

    fn is_bottom(&self) -> bool {
        self.states.is_empty()
    }
}

impl<D: AbstractDomain, const MAX: usize> LatticeValue for Disjuncts<D, MAX> {
    /// Every alternative here is admitted by some alternative there.
    fn leq(&self, rhs: &Self) -> bool {
        self.states
            .iter()
            .all(|state| rhs.states.iter().any(|other| state.leq(other)))
    }

    /// Union, then normalize. The union is what keeps the alternatives apart;
    /// the bound is what stops them multiplying.
    fn join(&self, rhs: &Self) -> Self {
        let mut states = self.states.clone();
        states.extend(rhs.states.iter().cloned());
        Disjuncts::normalize(states)
    }

    /// Widening has to terminate, and a set of alternatives can grow in two
    /// ways: the alternatives themselves can ascend, and there can be more of
    /// them. Both need stopping.
    ///
    /// The count is bounded by `MAX`, so it can only increase finitely often.
    /// While it is still increasing, widening the *elements* would be
    /// comparing alternatives that do not correspond, so this collapses to a
    /// single state and widens that — giving up disjunction at that point
    /// rather than risking a chain that never stabilizes. Once the count has
    /// settled, alternatives are widened pairwise and termination follows from
    /// `D`'s own widening.
    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        if prev.states.len() != next.states.len() {
            let collapse = |d: &Self| d.states.iter().cloned().reduce(|a, b| a.join(&b));
            return match (collapse(prev), collapse(next)) {
                (Some(a), Some(b)) => Disjuncts::single(D::widen(&a, &b, num_iters)),
                (None, Some(b)) => Disjuncts::single(b),
                (Some(a), None) => Disjuncts::single(a),
                (None, None) => Disjuncts::bottom(),
            };
        }
        Disjuncts::normalize(
            prev.states
                .iter()
                .zip(&next.states)
                .map(|(a, b)| D::widen(a, b, num_iters))
                .collect(),
        )
    }
}

impl<D: fmt::Debug, const MAX: usize> fmt::Debug for Disjuncts<D, MAX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.states.is_empty() {
            return f.write_str("⊥");
        }
        f.write_str("{")?;
        for (index, state) in self.states.iter().enumerate() {
            if index > 0 {
                f.write_str(" ∨ ")?;
            }
            write!(f, "{state:?}")?;
        }
        f.write_str("}")
    }
}

/// How hard to work: the disjunct bound, as a preset.
///
/// The cost of disjunctive analysis is roughly linear in the bound — every
/// alternative pays for every instruction of every iteration — so this is the
/// main dial between a checker that runs in CI on every push and one that runs
/// nightly.
///
/// The numbers are starting points to be replaced by measurement, not claims.
/// `benchmarks/` is where that measurement belongs.
///
/// This bounds **paths**, and it is not the only disjunction budget: a value
/// can also be a union of ranges, bounded by
/// [`VALUE_BOUND`](crate::domains::interval_set::VALUE_BOUND). Keeping them
/// separate is deliberate — see that module for why spending path alternatives
/// on a disequality would make an existing checker worse.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Effort {
    /// Enough to separate the arms of a couple of nested conditionals, which
    /// is where most correlated-condition false positives come from.
    #[default]
    Low,
    /// Deeper branch structure, at a cost most CI budgets still tolerate.
    High,
    /// For a nightly run, or for one procedure under `--explain`.
    Exhaustive,
}

impl Effort {
    pub const LOW: usize = 10;
    pub const HIGH: usize = 100;
    pub const EXHAUSTIVE: usize = 1000;

    pub fn bound(self) -> usize {
        match self {
            Effort::Low => Self::LOW,
            Effort::High => Self::HIGH,
            Effort::Exhaustive => Self::EXHAUSTIVE,
        }
    }

    pub fn parse(text: &str) -> Option<Effort> {
        match text {
            "low" => Some(Effort::Low),
            "high" => Some(Effort::High),
            "exhaustive" => Some(Effort::Exhaustive),
            _ => None,
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Effort::Low => "low",
            Effort::High => "high",
            Effort::Exhaustive => "exhaustive",
        })
    }
}

// ------------------------------------------------------------------- Traced

/// Something that happened to a value, and where.
///
/// The provenance element. `Loc` and a message, and nothing else: this crate
/// sits below `qed-report`, so it cannot borrow that crate's `TraceStep` — and
/// should not, since a step in a *report* carries a procedure name and a
/// nesting depth that a domain has no business knowing. A checker converts
/// these into report steps when it reports, which is the one place both types
/// are in scope.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Event {
    pub loc: qed_ir::Loc,
    /// `Arc<str>` rather than `String`: abstract states are cloned on every
    /// join, and the message is written once and copied thereafter.
    pub message: std::sync::Arc<str>,
}

impl Event {
    pub fn new(loc: qed_ir::Loc, message: impl AsRef<str>) -> Event {
        Event {
            loc,
            message: std::sync::Arc::from(message.as_ref()),
        }
    }
}

/// How many events one value carries before it stops accumulating them.
///
/// The *origin* of a value is what a reader needs — where it was assigned,
/// where it was passed. The twentieth step of it being moved around is not, and
/// a value that has been through twenty steps in one procedure is being
/// reported on badly for other reasons.
pub const MAX_EVENTS: usize = 16;

/// A domain value that remembers how it got that way.
///
/// CLAUDE.md rule 8: *provenance is threaded by the domain from the start, not
/// reconstructed at report time.* A report saying "null here" without
/// "assigned here → passed here → dereferenced here" is not actionable, and the
/// reconstruction cannot be added later to a domain that did not carry it —
/// by then the intermediate states are gone.
///
/// # Provenance is carried, not ordered
///
/// This is the design decision the wrapper turns on, and it is deliberate:
/// **`leq` and `PartialEq` look only at the value.** Two values that agree and
/// differ in how they got there are the *same element of the lattice*.
///
/// The alternative — ordering by provenance too — does not work, and not
/// merely for elegance. Traces grow along a loop, so a state would differ from
/// the previous iteration's forever, the engine would never see a fixpoint, and
/// the analysis would not terminate. Rule 8 would have bought a hang.
///
/// Two consequences worth stating, because both are visible from outside:
///
/// - The engine stops when values stop changing, so **the trace kept is the
///   one that arrived first** at the fixpoint. Which that is depends on
///   iteration order, and the weak topological order fixes iteration order —
///   so a run is reproducible, which is what rule 4 requires. It is not
///   necessarily the trace a human would have chosen.
/// - `assert_eq!` on two `Traced` values ignores their traces. That is the
///   point, but it surprises the first person who writes such a test.
///
/// # What a join does with two stories
///
/// Keeps the **shorter** one. Two paths reach a join with different histories;
/// the value is the join of both, and the shortest witness is the most useful
/// explanation of it. Ties keep the left, which is what the traversal reached
/// first.
///
/// Concatenating instead is the obvious alternative and is worse: the trace
/// would grow without bound along any path through a loop, and it would
/// describe a route no single execution takes.
#[derive(Clone)]
pub struct Traced<D> {
    value: D,
    events: imbl::Vector<Event>,
    /// Whether events were dropped at [`MAX_EVENTS`]. A trace that silently
    /// stops is one a reader can misread as complete.
    truncated: bool,
}

impl<D> Traced<D> {
    /// A value with no history yet.
    pub fn new(value: D) -> Self {
        Traced {
            value,
            events: imbl::Vector::new(),
            truncated: false,
        }
    }

    pub fn value(&self) -> &D {
        &self.value
    }

    pub fn into_value(self) -> D {
        self.value
    }

    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }

    /// Whether the history is complete, or stopped at [`MAX_EVENTS`].
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Note something that happened to this value.
    pub fn record(&self, loc: qed_ir::Loc, message: impl AsRef<str>) -> Self
    where
        D: Clone,
    {
        if self.events.len() >= MAX_EVENTS {
            return Traced {
                value: self.value.clone(),
                events: self.events.clone(),
                truncated: true,
            };
        }
        let mut events = self.events.clone();
        events.push_back(Event::new(loc, message));
        Traced {
            value: self.value.clone(),
            events,
            truncated: self.truncated,
        }
    }

    /// Replace the value, keeping the history. What a transfer function does:
    /// the story so far still applies to what the instruction computed from it.
    pub fn with_value(&self, value: D) -> Self {
        Traced {
            value,
            events: self.events.clone(),
            truncated: self.truncated,
        }
    }
}

/// Equality is on the value alone. See the type docs: ordering by provenance
/// would make a loop's states differ forever and the fixpoint never converge.
impl<D: PartialEq> PartialEq for Traced<D> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<D: Eq> Eq for Traced<D> {}

impl<D: LatticeValue> LatticeValue for Traced<D> {
    fn leq(&self, rhs: &Self) -> bool {
        self.value.leq(&rhs.value)
    }

    fn join(&self, rhs: &Self) -> Self {
        Traced {
            value: self.value.join(&rhs.value),
            ..shorter_story(self, rhs)
        }
    }

    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self {
        Traced {
            value: D::widen(&prev.value, &next.value, num_iters),
            ..shorter_story(prev, next)
        }
    }

    fn narrow(prev: &Self, next: &Self) -> Self {
        Traced {
            value: D::narrow(&prev.value, &next.value),
            ..shorter_story(prev, next)
        }
    }
}

/// The shorter of two histories, left on a tie.
fn shorter_story<D: Clone>(left: &Traced<D>, right: &Traced<D>) -> Traced<D> {
    let keep = if right.events.len() < left.events.len() {
        right
    } else {
        left
    };
    Traced {
        value: keep.value.clone(),
        events: keep.events.clone(),
        truncated: keep.truncated,
    }
}

impl<D: AbstractDomain> AbstractDomain for Traced<D> {
    fn bottom() -> Self {
        Traced::new(D::bottom())
    }

    fn is_bottom(&self) -> bool {
        self.value.is_bottom()
    }
}

impl<D: HasTop> HasTop for Traced<D> {
    fn top() -> Self {
        Traced::new(D::top())
    }
}

impl<D: fmt::Debug> fmt::Debug for Traced<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.value)?;
        if self.events.is_empty() {
            return Ok(());
        }
        // The story is what makes this type worth having, so the debug output
        // that gets pasted into a bug report shows it.
        write!(f, " ⟨")?;
        for (index, event) in self.events.iter().enumerate() {
            if index > 0 {
                write!(f, " → ")?;
            }
            write!(f, "{}: {}", event.loc, event.message)?;
        }
        if self.truncated {
            write!(f, " → …")?;
        }
        write!(f, "⟩")
    }
}

// --------------------------------------------------------------- CountDomain

/// A counter that stops counting at `MAX`.
///
/// "How many times has this happened on the way here" — locks taken, `malloc`
/// calls not yet freed, retries. The answer matters up to a point and then
/// stops mattering: what a checker asks is *zero, one, or more than one*, and
/// the difference between eleven and twelve decides nothing.
///
/// # Why a bound rather than a plain integer
///
/// A counter is an ascending chain with no top, so a loop that increments one
/// climbs forever and the fixpoint never terminates. The two ways out are a
/// widening that jumps to infinity — which is what [`Interval`] does — or a
/// finite lattice, which is this. Saturating at `MAX` makes the height
/// `MAX + 2`, so `widen` can be `join` and termination needs no argument.
///
/// [`Interval`]: crate::domains::intervals::Interval
///
/// # The order
///
/// ```text
///        Top          "some number, or several different ones"
///      / | | \
///     0  1  2  …  MAX (saturating)
///      \ | | /
///        Bottom       unreachable
/// ```
///
/// Flat, deliberately. `1 ⊑ 2` would say a lock held once is a lock held
/// twice, and a checker asking "is exactly one held here" would get the wrong
/// answer at every join. Two different counts join to `Top`, which reads as
/// "the paths disagree" — the thing worth reporting for a balanced-pairs check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CountDomain<const MAX: u32> {
    Bottom,
    /// Exactly this many, saturating at `MAX`.
    Exactly(u32),
    /// The paths that reach here disagree about how many.
    Top,
}

impl<const MAX: u32> CountDomain<MAX> {
    pub fn exactly(count: u32) -> Self {
        CountDomain::Exactly(count.min(MAX))
    }

    pub fn zero() -> Self {
        CountDomain::Exactly(0)
    }

    /// One more, saturating. Saturation is not an approximation the caller has
    /// to handle: at `MAX` the domain has already said "this many or more".
    pub fn increment(self) -> Self {
        match self {
            CountDomain::Exactly(n) => CountDomain::Exactly((n + 1).min(MAX)),
            other => other,
        }
    }

    /// One fewer, saturating at zero.
    ///
    /// Note that decrementing from `MAX` stays at `MAX`: once the count
    /// saturated, the real value is unknown and taking one off it would invent
    /// precision. A checker that needs exact counts past `MAX` needs a bigger
    /// `MAX`, not a cleverer decrement.
    pub fn decrement(self) -> Self {
        match self {
            CountDomain::Exactly(n) if n == MAX => CountDomain::Exactly(MAX),
            CountDomain::Exactly(n) => CountDomain::Exactly(n.saturating_sub(1)),
            other => other,
        }
    }

    /// The count, when every path agrees on it.
    pub fn as_exact(self) -> Option<u32> {
        match self {
            CountDomain::Exactly(n) => Some(n),
            _ => None,
        }
    }

    /// Whether the count saturated, so "this many" means "this many or more".
    pub fn is_saturated(self) -> bool {
        matches!(self, CountDomain::Exactly(n) if n == MAX)
    }
}

impl<const MAX: u32> AbstractDomain for CountDomain<MAX> {
    fn bottom() -> Self {
        CountDomain::Bottom
    }

    fn is_bottom(&self) -> bool {
        matches!(self, CountDomain::Bottom)
    }
}

impl<const MAX: u32> LatticeValue for CountDomain<MAX> {
    fn leq(&self, rhs: &Self) -> bool {
        match (self, rhs) {
            (CountDomain::Bottom, _) | (_, CountDomain::Top) => true,
            (CountDomain::Exactly(a), CountDomain::Exactly(b)) => a == b,
            _ => false,
        }
    }

    fn join(&self, rhs: &Self) -> Self {
        match (self, rhs) {
            (CountDomain::Bottom, other) | (other, CountDomain::Bottom) => *other,
            (CountDomain::Exactly(a), CountDomain::Exactly(b)) if a == b => *self,
            _ => CountDomain::Top,
        }
    }

    // `widen` is the default `join`, which is correct here and only here
    // because the lattice is finite: `MAX + 2` elements, so no chain ascends
    // for longer than that.
}

impl<const MAX: u32> HasTop for CountDomain<MAX> {
    fn top() -> Self {
        CountDomain::Top
    }
}
