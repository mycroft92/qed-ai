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
