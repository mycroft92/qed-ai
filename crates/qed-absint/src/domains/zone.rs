//! Zones: what is known about how variables relate by difference.
//!
//! Intervals say what each variable can be; they cannot say that `i` is below
//! `n`. A zone keeps constraints of the form `x - y <= c`, so after `i < n` it
//! holds `i - n <= -1` whatever `n` and `i` are, and the bound survives a join,
//! a loop, and a call that passes `n` as the length. That is the fact a buffer
//! check needs: `a[i]` against a length `n`.
//!
//! # The representation
//!
//! A difference-bound matrix, stored sparsely. A [`Node`] is a variable or the
//! special [`Node::Zero`], so a bound on one variable (`x <= 5`) is the
//! difference `x - 0 <= 5` and needs no second mechanism. A missing constraint
//! is an infinite bound.
//!
//! # Closure, and why `==` closes
//!
//! Constraints imply others: `x - y <= 1` and `y - z <= 2` give `x - z <= 3`.
//! The *closed* form lists every implied constraint, and is the only form in
//! which `leq` is a lookup and a join is a pointwise maximum. It is also
//! canonical, so two zones that mean the same set of states have the same closed
//! form; [`PartialEq`] compares closed forms for that reason, and the lattice
//! laws (antisymmetry in particular) hold.
//!
//! One thing is deliberately *not* closed: the result of [`widen`]. Widening
//! drops the constraints that grew, and closing what is left would re-derive
//! some of them with looser bounds, which can lengthen the chain forever. So a
//! widened zone is stored as the surviving constraints, and every operation that
//! reads it closes a copy first.
//!
//! [`widen`]: LatticeValue::widen
//!
//! # Cost
//!
//! Closing is Floyd–Warshall over the variables a zone mentions, cubic in that
//! number. Zones here describe the handful of values a procedure compares, not
//! its whole memory; a caller that lets the count grow should [`limit`] it.
//!
//! [`limit`]: Zone::limit
//!
//! # What it cannot say
//!
//! Only differences. `x + y <= c` is not expressible (that is an octagon), and
//! neither is `x * y`. An assignment from an expression the zone cannot read
//! forgets the target, which is sound and loses what it knew.

use crate::domain::{AbstractDomain, HasTop, LatticeValue};
use imbl::OrdMap;
use std::fmt::Debug;

/// A variable, or the constant zero.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Node<K> {
    /// The value 0. A bound on one variable is a difference against it.
    Zero,
    Var(K),
}

type Edges<K> = OrdMap<(Node<K>, Node<K>), i128>;

/// A set of states described by constraints `x - y <= c`.
#[derive(Clone, Debug)]
pub enum Zone<K: Ord + Copy + Debug> {
    /// No state: some chain of constraints sums to less than zero.
    Bottom,
    /// The states satisfying every listed constraint. `(x, y) -> c` is
    /// `x - y <= c`. May be unclosed; see the module docs.
    Bounds(Edges<K>),
}

impl<K: Ord + Copy + Debug> Zone<K> {
    /// Nothing known.
    pub fn top() -> Self {
        Zone::Bounds(Edges::new())
    }

    /// Every constraint the listed ones imply, or `Bottom` if they contradict.
    fn closed(&self) -> Zone<K> {
        let Zone::Bounds(edges) = self else {
            return Zone::Bottom;
        };
        let mut nodes: Vec<Node<K>> = edges.keys().flat_map(|(x, y)| [*x, *y]).collect();
        nodes.sort();
        nodes.dedup();
        let n = nodes.len();
        let index = |node: &Node<K>| nodes.binary_search(node).unwrap_or(0);
        let mut d: Vec<Vec<Option<i128>>> = vec![vec![None; n]; n];
        for (i, row) in d.iter_mut().enumerate() {
            row[i] = Some(0);
        }
        for ((x, y), c) in edges.iter() {
            let (i, j) = (index(x), index(y));
            if d[i][j].is_none_or(|old| *c < old) {
                d[i][j] = Some(*c);
            }
        }
        for k in 0..n {
            for i in 0..n {
                let Some(ik) = d[i][k] else { continue };
                for j in 0..n {
                    let Some(kj) = d[k][j] else { continue };
                    // An overflowing sum is a bound too large to be useful.
                    let Some(through) = ik.checked_add(kj) else {
                        continue;
                    };
                    if d[i][j].is_none_or(|old| through < old) {
                        d[i][j] = Some(through);
                    }
                }
            }
        }
        if (0..n).any(|i| d[i][i].is_some_and(|c| c < 0)) {
            return Zone::Bottom;
        }
        let mut out = Edges::new();
        for i in 0..n {
            for j in 0..n {
                if i != j
                    && let Some(c) = d[i][j]
                {
                    out.insert((nodes[i], nodes[j]), c);
                }
            }
        }
        Zone::Bounds(out)
    }

    /// Add `x - y <= c`.
    pub fn assume_le(&self, x: Node<K>, y: Node<K>, c: i128) -> Zone<K> {
        let Zone::Bounds(edges) = self.closed() else {
            return Zone::Bottom;
        };
        if x == y {
            return if c < 0 { Zone::Bottom } else { Zone::Bounds(edges) };
        }
        let keep = edges.get(&(x, y)).is_none_or(|old| c < *old);
        let mut edges = edges;
        if keep {
            edges.insert((x, y), c);
        }
        Zone::Bounds(edges).closed()
    }

    /// Add `x <= c`.
    pub fn assume_upper(&self, x: K, c: i128) -> Zone<K> {
        self.assume_le(Node::Var(x), Node::Zero, c)
    }

    /// Add `x >= c`.
    pub fn assume_lower(&self, x: K, c: i128) -> Zone<K> {
        match c.checked_neg() {
            Some(neg) => self.assume_le(Node::Zero, Node::Var(x), neg),
            None => self.clone(),
        }
    }

    /// Forget everything about `x`. Closes first, so what `x` implied about the
    /// others is kept.
    pub fn forget(&self, x: K) -> Zone<K> {
        match self.closed() {
            Zone::Bottom => Zone::Bottom,
            Zone::Bounds(edges) => Zone::Bounds(
                edges
                    .into_iter()
                    .filter(|((a, b), _)| *a != Node::Var(x) && *b != Node::Var(x))
                    .collect(),
            ),
        }
    }

    /// `x := c`.
    pub fn assign_const(&self, x: K, c: i128) -> Zone<K> {
        self.forget(x).assume_upper(x, c).assume_lower(x, c)
    }

    /// `x := y + c`. With `x == y` this is an increment, which shifts every
    /// constraint on `x` instead of forgetting them.
    pub fn assign_offset(&self, x: K, y: K, c: i128) -> Zone<K> {
        if x == y {
            return self.shift(x, c);
        }
        self.forget(x)
            .assume_le(Node::Var(x), Node::Var(y), c)
            .assume_le(
                Node::Var(y),
                Node::Var(x),
                c.checked_neg().unwrap_or(i128::MAX),
            )
    }

    /// `x := x + c`.
    fn shift(&self, x: K, c: i128) -> Zone<K> {
        let Zone::Bounds(edges) = self.closed() else {
            return Zone::Bottom;
        };
        let me = Node::Var(x);
        let mut out = Edges::new();
        for ((a, b), d) in edges.into_iter() {
            // `a - b <= d` with `x` renamed to `x + c`: a constraint on `x - b`
            // loosens by `c`, on `a - x` tightens by it.
            let moved = if a == me && b != me {
                d.checked_add(c)
            } else if b == me && a != me {
                d.checked_sub(c)
            } else {
                Some(d)
            };
            if let Some(moved) = moved {
                out.insert((a, b), moved);
            }
        }
        Zone::Bounds(out)
    }

    /// The tightest known `x - y <= c`, if any.
    pub fn upper_diff(&self, x: Node<K>, y: Node<K>) -> Option<i128> {
        match self.closed() {
            Zone::Bottom => None,
            Zone::Bounds(edges) => edges.get(&(x, y)).copied(),
        }
    }

    /// What is known about `x` alone: `(lowest, highest)`, each absent when
    /// unbounded. `None` for an empty zone.
    pub fn bounds(&self, x: K) -> Option<(Option<i128>, Option<i128>)> {
        match self.closed() {
            Zone::Bottom => None,
            Zone::Bounds(edges) => {
                let hi = edges.get(&(Node::Var(x), Node::Zero)).copied();
                let lo = edges
                    .get(&(Node::Zero, Node::Var(x)))
                    .and_then(|c| c.checked_neg());
                Some((lo, hi))
            }
        }
    }

    /// Whether `x - y <= c` is known to hold.
    pub fn entails_le(&self, x: Node<K>, y: Node<K>, c: i128) -> bool {
        match self.closed() {
            Zone::Bottom => true,
            Zone::Bounds(edges) => {
                x == y && c >= 0 || edges.get(&(x, y)).is_some_and(|known| *known <= c)
            }
        }
    }

    /// Keep constraints on at most `max` variables, forgetting the rest.
    ///
    /// Closing is cubic in the variables a zone mentions, and a procedure that
    /// compares many values would otherwise pay it on every join.
    pub fn limit(&self, max: usize) -> Zone<K> {
        let Zone::Bounds(edges) = self.closed() else {
            return Zone::Bottom;
        };
        let mut vars: Vec<K> = edges
            .keys()
            .flat_map(|(a, b)| [*a, *b])
            .filter_map(|node| match node {
                Node::Var(k) => Some(k),
                Node::Zero => None,
            })
            .collect();
        vars.sort();
        vars.dedup();
        if vars.len() <= max {
            return Zone::Bounds(edges);
        }
        vars[max..]
            .iter()
            .fold(Zone::Bounds(edges), |zone, var| zone.forget(*var))
    }

    /// How many constraints are listed.
    pub fn len(&self) -> usize {
        match self {
            Zone::Bottom => 0,
            Zone::Bounds(edges) => edges.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<K: Ord + Copy + Debug> PartialEq for Zone<K> {
    fn eq(&self, other: &Self) -> bool {
        match (self.closed(), other.closed()) {
            (Zone::Bottom, Zone::Bottom) => true,
            (Zone::Bounds(a), Zone::Bounds(b)) => a == b,
            _ => false,
        }
    }
}

impl<K: Ord + Copy + Debug + Send + Sync> LatticeValue for Zone<K> {
    fn leq(&self, rhs: &Self) -> bool {
        let Zone::Bounds(ours) = self.closed() else {
            return true;
        };
        match rhs.closed() {
            Zone::Bottom => false,
            Zone::Bounds(theirs) => theirs
                .iter()
                .all(|(edge, c)| ours.get(edge).is_some_and(|mine| mine <= c)),
        }
    }

    /// Pointwise maximum of the closed forms: a constraint survives only if both
    /// sides have it, at the looser of the two bounds.
    fn join(&self, rhs: &Self) -> Self {
        match (self.closed(), rhs.closed()) {
            (Zone::Bottom, other) | (other, Zone::Bottom) => other,
            (Zone::Bounds(a), Zone::Bounds(b)) => Zone::Bounds(
                a.into_iter()
                    .filter_map(|(edge, c)| b.get(&edge).map(|d| (edge, c.max(*d))))
                    .collect(),
            ),
        }
    }

    /// Keep the constraints of `prev` that `next` still satisfies at the same
    /// bound or tighter. Not closed afterwards; see the module docs.
    fn widen(prev: &Self, next: &Self, _num_iters: u32) -> Self {
        match (prev, next.closed()) {
            (Zone::Bottom, other) => other,
            (other, Zone::Bottom) => other.clone(),
            (Zone::Bounds(old), Zone::Bounds(new)) => Zone::Bounds(
                old.iter()
                    .filter(|(edge, c)| new.get(*edge).is_some_and(|n| n <= c))
                    .map(|(edge, c)| (*edge, *c))
                    .collect(),
            ),
        }
    }
}

impl<K: Ord + Copy + Debug + Send + Sync> AbstractDomain for Zone<K> {
    fn bottom() -> Self {
        Zone::Bottom
    }

    fn is_bottom(&self) -> bool {
        matches!(self.closed(), Zone::Bottom)
    }
}

impl<K: Ord + Copy + Debug + Send + Sync> HasTop for Zone<K> {
    fn top() -> Self {
        Zone::top()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Z = Zone<u8>;
    const I: u8 = 0;
    const N: u8 = 1;
    const M: u8 = 2;

    fn v(k: u8) -> Node<u8> {
        Node::Var(k)
    }

    #[test]
    fn a_comparison_is_remembered_as_a_difference() {
        let z = Z::top().assume_le(v(I), v(N), -1); // i < n
        assert!(z.entails_le(v(I), v(N), -1));
        assert!(!z.entails_le(v(N), v(I), 0));
    }

    #[test]
    fn constraints_compose() {
        let z = Z::top().assume_le(v(I), v(N), -1).assume_le(v(N), v(M), 0);
        assert!(z.entails_le(v(I), v(M), -1), "i < n <= m gives i < m");
    }

    #[test]
    fn a_contradiction_is_empty() {
        let z = Z::top().assume_le(v(I), v(N), -1).assume_le(v(N), v(I), 0);
        assert!(z.is_bottom());
    }

    #[test]
    fn bounds_on_one_variable_are_differences_with_zero() {
        let z = Z::top().assume_lower(I, 0).assume_upper(I, 7);
        assert_eq!(z.bounds(I), Some((Some(0), Some(7))));
        assert_eq!(z.bounds(N), Some((None, None)));
    }

    #[test]
    fn an_increment_shifts_what_was_known() {
        // i < n, then i := i + 1  gives  i <= n.
        let z = Z::top().assume_le(v(I), v(N), -1).assign_offset(I, I, 1);
        assert!(z.entails_le(v(I), v(N), 0));
        assert!(!z.entails_le(v(I), v(N), -1));
    }

    #[test]
    fn a_copy_relates_the_two() {
        let z = Z::top().assign_offset(I, N, 3); // i := n + 3
        assert!(z.entails_le(v(I), v(N), 3));
        assert!(z.entails_le(v(N), v(I), -3));
    }

    #[test]
    fn an_assignment_forgets_what_the_target_was() {
        let z = Z::top().assume_le(v(I), v(N), -1).assign_const(I, 5);
        assert_eq!(z.bounds(I), Some((Some(5), Some(5))));
        assert!(!z.entails_le(v(I), v(N), -1));
    }

    #[test]
    fn forgetting_keeps_what_it_implied_about_the_others() {
        // i < n and n < m, then forget n: i < m must remain.
        let z = Z::top()
            .assume_le(v(I), v(N), -1)
            .assume_le(v(N), v(M), -1)
            .forget(N);
        assert!(z.entails_le(v(I), v(M), -2));
    }

    #[test]
    fn a_join_keeps_only_what_both_sides_say() {
        let a = Z::top().assume_le(v(I), v(N), -1);
        let b = Z::top().assume_le(v(I), v(N), 0);
        let joined = a.join(&b);
        assert!(joined.entails_le(v(I), v(N), 0));
        assert!(!joined.entails_le(v(I), v(N), -1));
        let c = Z::top().assume_le(v(I), v(M), 0);
        assert!(a.join(&c).is_empty(), "no constraint is common");
    }

    #[test]
    fn the_loop_counter_stays_below_the_bound_through_widening() {
        // n >= 0; i := 0; while (i < n) i := i + 1.  At the head: 0 <= i and
        // i <= n, the second being a relation no interval holds. Without
        // `n >= 0` it would not be true: a negative n leaves i above it.
        let init = Z::top().assume_lower(N, 0).assign_const(I, 0);
        let body = |z: &Z| z.assume_le(v(I), v(N), -1).assign_offset(I, I, 1);
        let mut head = init.clone();
        for round in 0..6 {
            let next = init.join(&body(&head));
            let widened = Z::widen(&head, &next, round);
            if widened.leq(&head) && head.leq(&widened) {
                break;
            }
            head = widened;
        }
        assert_eq!(head.bounds(I).map(|(lo, _)| lo), Some(Some(0)));
        assert!(head.entails_le(v(I), v(N), 0), "i <= n holds at the head");
        // The exit test i >= n, with the invariant, pins i = n.
        let exit = head.assume_le(v(N), v(I), 0);
        assert!(exit.entails_le(v(I), v(N), 0) && exit.entails_le(v(N), v(I), 0));
    }

    #[test]
    fn limiting_forgets_extra_variables_and_stays_sound() {
        let z = Z::top()
            .assume_le(v(I), v(N), -1)
            .assume_le(v(N), v(M), -1);
        let small = z.limit(2);
        assert!(z.leq(&small), "a limited zone says less");
    }
}
