//! The abstract heap: a memory graph, the stack that roots it, per-address
//! attributes, and a path condition over the values in it.
//!
//! Build-order step 7 and roadmap wave 1. `docs/HEAP.md` is the design note
//! this implements; read it first, and read its §8 for the order the pieces
//! land in. **This module is step 1 of that order** — the representation, and
//! the transfer function for `load`, `store`, `prune` and scope metadata. The
//! exploration engine that drives it is [`explore`](crate::explore) (step 2).
//! There is no allocation and so no `use-after-free` (step 3), and no
//! summaries or abduction (step 4).
//!
//! # What it buys on the first day
//!
//! ```text
//! int x; int *p = &x; *p = 1; return x;
//! ```
//!
//! The scalar domains cannot answer this and never could.
//! [`domains::scalar`](crate::domains::scalar) refuses to track any variable
//! whose address is taken, and says plainly that this is not an optimization —
//! it is what makes them sound with no alias analysis at all. The heap graph
//! *is* the alias analysis, so `x` is 1 here for the first time. `tests/heap.rs`
//! asserts both halves: the answer, and constant propagation's ⊤ beside it.
//!
//! # What it is not
//!
//! Not an [`AbstractDomain`](crate::AbstractDomain), and not a
//! [`LatticeValue`](crate::LatticeValue) either.
//!
//! `docs/HEAP.md` §3 sketched `Lifted<HeapState<V>>` with a `LatticeValue`
//! impl; that does not survive §4 of the same document, which decides that the
//! exploration engine **drops** excess states rather than joining them, and
//! instructs in as many words: *"Do not implement `join` speculatively.
//! Implement `leq`, run without a `join`."* `LatticeValue` requires a `join`.
//! Joining two memory graphs is genuinely hard — Infer avoided it for years —
//! and an invented one would be a law violation waiting for its first caller.
//!
//! So the interface is the honest shape of an under-approximating execution:
//!
//! - [`HeapState::leq`] is an inherent method, for dropping a state that adds
//!   nothing to one already explored;
//! - a refuted path is `None` out of [`HeapAnalysis::exec_instr`], not a
//!   `Lifted::Bottom` — so `Lifted` is not needed either;
//! - there is no `join`, and when something finally needs one, it will say what
//!   it needs.
//!
//! # The four components
//!
//! | | | reading |
//! |---|---|---|
//! | [`Stack`] | `Place → AbsVal` | `Var(p)` binds the **address** of `p`; `Temp(i)` binds the **value** in `i` |
//! | [`Graph`] | `AbsVal → Access → AbsVal` | what points at what — see [`graph`] |
//! | [`AttrMap`] | `AbsVal → Attrs` | what is known of an address — see [`attrs`] |
//! | [`PathCond`] | `AbsVal → V` | what is known of a value |
//!
//! The stack's split is read straight off the IR: [`Exp::Lvar`] denotes an
//! address and [`Exp::Var`] denotes a value, so evaluation is three lines and
//! nothing has to guess which it is holding.
//!
//! # One consequence worth seeing early
//!
//! `domains::scalar` carries a `LoadLinks` set — which temporaries still mirror
//! which variables — for one reason: `while (i < 10)` lowers to a load of `i`
//! into `%n0` and a `prune` on `%n0`, and without the link, refining `%n0`
//! teaches the analysis nothing about `i`.
//!
//! Here the link is unnecessary and cannot go stale. The load binds `%n0` to
//! the *same* [`AbsVal`] the cell of `i` holds, so refining it at the `prune`
//! refines the loop counter; and a later `store` to `i` puts a different
//! `AbsVal` in the cell, which is exactly what killing the link was for.
//!
//! [`Exp::Lvar`]: qed_ir::Exp::Lvar
//! [`Exp::Var`]: qed_ir::Exp::Var

pub mod absval;
pub mod attrs;
pub mod fault;
pub mod graph;
pub mod summary;

pub use absval::{AbsVal, AbsValGen};
pub use attrs::{AllocKind, Attr, AttrKey, Attrs, InvalidReason};
pub use fault::{Crossing, Fault, FaultKind};
pub use graph::{Access, Edges, Graph};
pub use summary::{Callees, HeapSummary, NoCallees, Portable, Spec};

use crate::combinators::InvertedMap;
use crate::domain::LatticeValue;
use crate::domains::scalar::{Place, ScalarValue};
use crate::loops::CountedLoop;
use qed_ir::{BinOp, Const, Exp, Instr, Loc, Metadata, Procname, Pvar, PvarKind, TyKind, UnOp};
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::marker::PhantomData;

/// What each place in scope holds.
///
/// `Var(p)` binds the *address* of `p` and `Temp(i)` the *value* in `i`,
/// because that is what those two IR expressions denote. [`Place`] is reused
/// rather than reinvented: it is the same key space the scalar domains use, and
/// a checker reading both should not need two vocabularies for one idea.
pub type Stack = imbl::HashMap<Place, AbsVal>;

/// What is known about each address.
pub type AttrMap = imbl::HashMap<AbsVal, Attrs>;

/// What is known about each value.
///
/// An [`InvertedMap`], so a missing key means *unconstrained* — the same
/// reading, and the same type, the scalar domains use for their environment.
/// Instantiating it over [`AbsVal`] keys instead of [`Place`] keys is the whole
/// of the reuse, and it is worth more than it looks: `IntervalSet` was built so
/// that `x != 0` stays `[-∞,-1] ∪ [1,+∞]` rather than collapsing to ⊤, and "is
/// this pointer possibly zero" is the entire null-dereference question.
///
/// What does *not* transfer is `ScalarAnalysis` itself — a transfer function
/// keyed on `Place` with the escape pre-pass baked into it, which is precisely
/// what this domain exists to replace.
pub type PathCond<V> = InvertedMap<AbsVal, V>;

// ------------------------------------------------------------------ HeapState

/// One symbolic state: a memory graph and everything known about it.
#[derive(Clone, PartialEq, Debug)]
pub struct HeapState<V: ScalarValue> {
    stack: Stack,
    graph: Graph,
    attrs: AttrMap,
    path: PathCond<V>,
    /// What the procedure has needed from its caller so far.
    provenance: Provenance,
    /// The abstractions this path has passed through, so a finding can say
    /// whether its witness is one real execution or rests on something coarser.
    /// Not part of what the state *means*: it is ignored by [`Self::leq_canonical`].
    crossed: imbl::OrdSet<Crossing>,
}

/// The precondition, built as execution discovers what it needed.
///
/// `docs/HEAP.md` §5. Execution proceeds over the post-state; when it reaches
/// for an edge that is not there it adds the edge to the current state *and*
/// records the same edge here, as what the caller must have supplied. The
/// precondition is finished when the procedure exits.
///
/// Only values the caller could have supplied are abducible: the cells of
/// formals and globals, and whatever is reached from them. An edge out of a
/// local variable that nothing wrote is an uninitialized read, not a demand on
/// the caller.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Provenance {
    /// The edges the caller must have provided.
    graph: Graph,
    /// Obligations: [`Attr::MustBeValid`] on values the procedure dereferenced.
    attrs: AttrMap,
    /// The cell of each formal or global the procedure touched.
    inputs: imbl::HashMap<Pvar, AbsVal>,
    /// Values that came from the caller rather than from this procedure.
    abducible: imbl::HashSet<AbsVal>,
    /// Addresses this procedure stored through. A caller needs to know which
    /// of its cells were written, so that "uninitialized" is cleared on them.
    written: imbl::HashSet<AbsVal>,
    /// Values this procedure has dereferenced without knowing they were
    /// non-null.
    ///
    /// Not a precondition, and kept out of the path condition on purpose.
    /// Following a pointer implies it is not null — the program would already
    /// have faulted — so a later `prune p == 0` is an infeasible path and must
    /// be refuted, or the summary would describe a run that cannot happen
    /// (*dereference, then null-check* is everywhere in C). But if the implied
    /// `p != 0` were written into the path condition it would become part of the
    /// spec's precondition, and a caller passing literal null would find the
    /// spec inapplicable instead of finding the bug.
    dereferenced: imbl::HashSet<AbsVal>,
    /// Values known to be pointers, from the types the IR carries on loads,
    /// stores, casts and calls.
    ///
    /// `BinOp` is untyped, so `p + 8` and `n + 8` look the same to the domain.
    /// They are not: a pointer plus an offset is non-null if the pointer was
    /// and points into whatever it did, while integer arithmetic is just
    /// arithmetic. The types are the only honest way to tell, and they are
    /// there to be read.
    pointers: imbl::HashSet<AbsVal>,
    /// For a value computed by a comparison, the comparison.
    ///
    /// `if (a == NULL || b == NULL)` is lowered through a temporary: the
    /// comparison is stored into a boolean and the boolean is what gets tested.
    /// Without this link the test narrows the boolean and nothing else, the
    /// fact that `b != NULL` never reaches the path condition, and a callee that
    /// guards its argument that way appears to dereference it unguarded — which
    /// is a false positive for every caller that passes a null it checked. The
    /// scalar domain's `LoadLinks` is the same repair for loads.
    comparisons: imbl::HashMap<AbsVal, (BinOp, AbsVal, AbsVal)>,
}

impl<V: ScalarValue> HeapState<V> {
    /// The state on entry to a procedure: nothing bound, nothing known.
    ///
    /// Formals and globals are deliberately absent rather than pre-bound. A
    /// cell materializes when the procedure first reaches for it
    /// ([`HeapAnalysis::access`]), which is the half of abduction that already
    /// works — step 4 adds the other half, recording the same edge into a
    /// precondition.
    pub fn new() -> HeapState<V> {
        HeapState {
            stack: Stack::new(),
            graph: Graph::new(),
            attrs: AttrMap::new(),
            path: PathCond::top(),
            provenance: Provenance::default(),
            crossed: imbl::OrdSet::new(),
        }
    }

    /// Record that this path passed through `crossing`.
    pub fn cross(&self, crossing: Crossing) -> HeapState<V> {
        HeapState {
            crossed: self.crossed.update(crossing),
            ..self.clone()
        }
    }

    /// Whether this state has passed through everything `prior` has, so that
    /// `prior` already stands for it as a witness.
    pub fn crossed_covers(&self, prior: &HeapState<V>) -> bool {
        prior.crossed.is_subset(&self.crossed)
    }

    /// The abstractions this path has passed through, in a fixed order.
    pub fn crossed(&self) -> Vec<Crossing> {
        self.crossed.iter().copied().collect()
    }

    // ------------------------------------------------------------ reading it

    /// What `place` holds, if it is bound.
    pub fn binding(&self, place: Place) -> Option<AbsVal> {
        self.stack.get(&place).copied()
    }

    /// Where `access` from `base` leads, if the edge has been materialized.
    pub fn target(&self, base: AbsVal, access: Access) -> Option<AbsVal> {
        self.graph.get(&base)?.get(&access).copied()
    }

    /// The edges out of `base`.
    pub fn edges(&self, base: AbsVal) -> Option<&Edges> {
        self.graph.get(&base)
    }

    /// What is known about the address `value`.
    pub fn attrs(&self, value: AbsVal) -> Option<&Attrs> {
        self.attrs.get(&value)
    }

    /// What is known about the value `value`; ⊤ if nothing is.
    pub fn constraint(&self, value: AbsVal) -> V {
        self.path.get(&value).cloned().unwrap_or_else(V::top)
    }

    pub fn stack_bindings(&self) -> impl Iterator<Item = (&Place, &AbsVal)> {
        self.stack.iter()
    }

    /// Every address with an edge out of it, and where the edges go.
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Every address with an attribute.
    pub fn attr_map(&self) -> &AttrMap {
        &self.attrs
    }

    /// Whether `value` came from the caller.
    pub fn is_abducible(&self, value: AbsVal) -> bool {
        self.provenance.abducible.contains(&value)
    }

    /// Every value the rest of the program can still reach when the procedure
    /// returns `returned`: through the return value, through any global, and
    /// through whatever the caller supplied.
    ///
    /// A formal's own cell is not among the roots — it is the procedure's
    /// frame, and a pointer left only there is gone when the frame is. This is
    /// the set an allocation must be in not to have leaked.
    pub fn escapes(&self, returned: Option<AbsVal>) -> std::collections::HashSet<AbsVal> {
        let frame: std::collections::HashSet<AbsVal> = self
            .provenance
            .inputs
            .iter()
            .filter(|(pvar, _)| pvar.kind == PvarKind::Formal)
            .map(|(_, address)| *address)
            .collect();

        let mut roots: Vec<AbsVal> = returned.into_iter().collect();
        roots.extend(self.stack.iter().filter_map(|(place, value)| match place {
            Place::Var(pvar) if pvar.kind == PvarKind::Global => Some(*value),
            _ => None,
        }));
        roots.extend(self.provenance.abducible.iter().filter(|v| !frame.contains(v)));
        // Storage kept in an array at an index this domain cannot pin down may
        // be released through a *different* symbolic index — `a[n] = malloc()`
        // here, `free(a[i])` in a cleanup loop — and two symbolic indices are
        // never unified. Reporting it as leaked would be a false positive of
        // our own making, so it counts as escaped. `HEAP.md` §7: arrays are
        // element-wise or nothing, and for leaks the cost is a missed finding
        // rather than a wrong one only if it is treated this way.
        for edges in self.graph.values() {
            for (access, target) in edges.iter() {
                if let Access::Index(index) = access
                    && self.constraint(*index).as_constant().is_none()
                {
                    roots.push(*target);
                }
            }
        }

        let mut seen: std::collections::HashSet<AbsVal> = std::collections::HashSet::new();
        let mut pending = roots;
        while let Some(next) = pending.pop() {
            if !seen.insert(next) {
                continue;
            }
            if let Some(edges) = self.graph.get(&next) {
                pending.extend(owned(edges));
            }
        }
        seen
    }

    /// Whether this procedure stored through `address`.
    pub fn was_written(&self, address: AbsVal) -> bool {
        self.provenance.written.contains(&address)
    }

    /// The obligations recorded so far, as the precondition's attributes.
    pub fn obligation(&self, value: AbsVal) -> Option<&Attrs> {
        self.provenance.attrs.get(&value)
    }

    /// Whether `a` and `b` are the same value because both are pinned to the
    /// same literal. The only index equality this domain decides — see
    /// [`Access::Index`].
    pub fn same_constant(&self, a: AbsVal, b: AbsVal) -> bool {
        match (
            self.constraint(a).as_constant(),
            self.constraint(b).as_constant(),
        ) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }

    // ------------------------------------------------------------ writing it

    /// Bind `place` to `value`, replacing any previous binding.
    pub fn bind(&self, place: Place, value: AbsVal) -> HeapState<V> {
        HeapState {
            stack: self.stack.update(place, value),
            ..self.clone()
        }
    }

    /// Drop `place` from the stack.
    ///
    /// The value it named survives, and must: a pointer to a variable that has
    /// left scope still has to find the [`Attr::Invalid`] on it. That is why
    /// attributes are keyed on [`AbsVal`] and not on [`Place`].
    pub fn unbind(&self, place: Place) -> HeapState<V> {
        HeapState {
            stack: self.stack.without(&place),
            ..self.clone()
        }
    }

    /// Point `base --access--> target`.
    ///
    /// A **strong** update, unconditionally, and that is a property of the
    /// posture rather than a shortcut: under-approximation allocates a fresh
    /// address for every allocation and summarizes nothing, so every address is
    /// a singleton and overwriting it is exact. A sound domain has to work for
    /// this — it is what recency abstraction is for — which is why
    /// `docs/HEAP.md` §10 can defer reading that paper.
    pub fn set_edge(&self, base: AbsVal, access: Access, target: AbsVal) -> HeapState<V> {
        let edges = self
            .graph
            .get(&base)
            .cloned()
            .unwrap_or_default()
            .update(access, target);
        HeapState {
            graph: self.graph.update(base, edges),
            ..self.clone()
        }
    }

    /// Record `attr` of the address `value`.
    pub fn set_attr(&self, value: AbsVal, attr: Attr) -> HeapState<V> {
        let attrs = self
            .attrs
            .get(&value)
            .cloned()
            .unwrap_or_default()
            .set(attr);
        HeapState {
            attrs: self.attrs.update(value, attrs),
            ..self.clone()
        }
    }

    /// Forget what was known under `key` about `value`.
    pub fn clear_attr(&self, value: AbsVal, key: AttrKey) -> HeapState<V> {
        let Some(attrs) = self.attrs.get(&value) else {
            return self.clone();
        };
        let attrs = attrs.remove(key);
        HeapState {
            attrs: if attrs.is_empty() {
                self.attrs.without(&value)
            } else {
                self.attrs.update(value, attrs)
            },
            ..self.clone()
        }
    }

    /// Remember the cell of a formal or global, so a summary can name it.
    fn input(&self, pvar: Pvar, address: AbsVal) -> HeapState<V> {
        HeapState {
            provenance: Provenance {
                inputs: self.provenance.inputs.update(pvar, address),
                abducible: self.provenance.abducible.update(address),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    /// Record that the caller must have supplied `base --access--> target`.
    fn demand_edge(&self, base: AbsVal, access: Access, target: AbsVal) -> HeapState<V> {
        let edges = self
            .provenance
            .graph
            .get(&base)
            .cloned()
            .unwrap_or_default()
            .update(access, target);
        HeapState {
            provenance: Provenance {
                graph: self.provenance.graph.update(base, edges),
                abducible: self.provenance.abducible.update(target),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    /// Record an obligation on the caller, unless one is already recorded.
    fn demand_valid(&self, value: AbsVal, obligation: Attr) -> HeapState<V> {
        if self
            .provenance
            .attrs
            .get(&value)
            .is_some_and(|attrs| attrs.has(AttrKey::MustBeValid))
        {
            return self.clone();
        }
        let attrs = self
            .provenance
            .attrs
            .get(&value)
            .cloned()
            .unwrap_or_default()
            .set(obligation);
        HeapState {
            provenance: Provenance {
                attrs: self.provenance.attrs.update(value, attrs),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    /// `value` has been followed as a pointer, so on any path that got here it
    /// is not null.
    fn mark_dereferenced(&self, value: AbsVal) -> HeapState<V> {
        HeapState {
            provenance: Provenance {
                dereferenced: self.provenance.dereferenced.update(value),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    fn mark_pointer(&self, value: AbsVal) -> HeapState<V> {
        if self.provenance.pointers.contains(&value) {
            return self.clone();
        }
        HeapState {
            provenance: Provenance {
                pointers: self.provenance.pointers.update(value),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    fn define_comparison(&self, value: AbsVal, op: BinOp, lhs: AbsVal, rhs: AbsVal) -> HeapState<V> {
        HeapState {
            provenance: Provenance {
                comparisons: self.provenance.comparisons.update(value, (op, lhs, rhs)),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    fn comparison(&self, value: AbsVal) -> Option<(BinOp, AbsVal, AbsVal)> {
        self.provenance.comparisons.get(&value).copied()
    }

    fn is_pointer(&self, value: AbsVal) -> bool {
        self.provenance.pointers.contains(&value)
    }

    fn mark_written(&self, address: AbsVal) -> HeapState<V> {
        HeapState {
            provenance: Provenance {
                written: self.provenance.written.update(address),
                ..self.provenance.clone()
            },
            ..self.clone()
        }
    }

    /// Forget the edges out of `address`: a callee we know nothing about may
    /// have overwritten any of them.
    fn forget_contents(&self, address: AbsVal) -> HeapState<V> {
        HeapState {
            graph: self.graph.without(&address),
            ..self.clone()
        }
    }

    /// Narrow what is known about `value` to `constraint`.
    pub fn constrain(&self, value: AbsVal, constraint: V) -> HeapState<V> {
        HeapState {
            path: self.path.insert(value, constraint),
            ..self.clone()
        }
    }

    // -------------------------------------------------------------- ordering

    /// `self ⊑ rhs` — every concrete state this admits, `rhs` admits too, so
    /// exploring `self` after `rhs` would find nothing new.
    ///
    /// # Which way each component points
    ///
    /// All four point the same way, which is worth stating because two of them
    /// look inverted from outside:
    ///
    /// - **graph** — an edge is a positive assertion: the cell at this address
    ///   exists and holds this. *More* edges describe more memory and so admit
    ///   fewer concrete heaps. `self` must have **at least** `rhs`'s edges.
    /// - **attributes** — a must-reading. `self` must record at least what
    ///   `rhs` records, and be at least as specific about it.
    /// - **path condition** — [`InvertedMap`]'s own ordering: more constraints
    ///   is smaller.
    /// - **stack** — `self` must agree with every binding `rhs` has. It may
    ///   bind more; a temporary `rhs` never computed constrains nothing.
    ///
    /// # Up to a renaming, and incompletely
    ///
    /// Two states can be identical but for the numbering of their abstract
    /// values, so both are first put into a
    /// [canonical numbering](Self::canonical) determined by shape. The honest
    /// check is a bisimulation — does a substitution exist making one graph a
    /// subgraph of the other — and Pulse does an isomorphism test here that is
    /// a known cost centre. Canonical numbering is the cheap, deterministic
    /// (rule 4), **incomplete** alternative: it answers "not ⊑" for some states
    /// that are, which costs exploration and never correctness. The three
    /// places it does so are listed on [`Self::canonical`].
    pub fn leq(&self, rhs: &HeapState<V>) -> bool {
        self.canonical().leq_canonical(&rhs.canonical())
    }

    /// [`leq`](Self::leq) for two states that are already
    /// [canonical](Self::canonical).
    ///
    /// Canonicalizing is the expensive half of the comparison, and an
    /// exploration compares each new state against many it has seen. Doing the
    /// renumbering once per state rather than once per pair is the difference
    /// between linear and quadratic work at a hundred paths per node.
    pub fn leq_canonical(&self, rhs: &HeapState<V>) -> bool {
        for (place, value) in rhs.stack.iter() {
            if self.stack.get(place) != Some(value) {
                return false;
            }
        }
        for (base, edges) in rhs.graph.iter() {
            let Some(ours) = self.graph.get(base) else {
                return false;
            };
            for (access, target) in edges.iter() {
                if ours.get(access) != Some(target) {
                    return false;
                }
            }
        }
        for (value, attrs) in rhs.attrs.iter() {
            let Some(ours) = self.attrs.get(value) else {
                return false;
            };
            for (key, attr) in attrs.iter() {
                match ours.get(*key) {
                    Some(ours) if ours.leq(attr) => {}
                    _ => return false,
                }
            }
        }
        // Two states with the same memory but different demands on the caller
        // are different specifications; dropping one for the other would lose a
        // summary disjunct.
        self.provenance == rhs.provenance && self.path.leq(&rhs.path)
    }

    /// This state with its abstract values renumbered by shape, so that two
    /// states differing only in numbering become equal.
    ///
    /// Values are numbered by a breadth-first walk from the stack roots, taken
    /// in [`Place`] order, following each address's edges in a sort order that
    /// does not depend on the old numbering.
    ///
    /// # Where it is incomplete, precisely
    ///
    /// 1. **An extra edge shifts the walk.** If one state has materialized a
    ///    field the other has not, the breadth-first order diverges at that
    ///    address and everything after it is numbered differently. So this
    ///    recognizes *equal up to renaming* reliably, and a strict `⊏` between
    ///    differently-shaped graphs mostly not.
    /// 2. **Unreachable values keep their original order.** An address no
    ///    longer reachable from the stack — a leaked allocation, a variable
    ///    that has left scope — has no shape to be numbered by, so it is
    ///    ordered by its original number, which is not renaming-invariant.
    /// 3. **A symbolic index is ordered by its original number.** A constant
    ///    index sorts by its constant and so is invariant; two unconstrained
    ///    ones are not.
    ///
    /// Each of the three can answer "not ⊑" where a complete check would answer
    /// "⊑". None of them can answer "⊑" wrongly.
    pub fn canonical(&self) -> HeapState<V> {
        let renaming = self.canonical_numbering();
        let rename = |value: &AbsVal| -> AbsVal { renaming.get(value).copied().unwrap_or(*value) };

        HeapState {
            stack: self
                .stack
                .iter()
                .map(|(place, value)| (*place, rename(value)))
                .collect(),
            graph: self
                .graph
                .iter()
                .map(|(base, edges)| {
                    let edges: Edges = edges
                        .iter()
                        .map(|(access, target)| (rename_access(*access, &rename), rename(target)))
                        .collect();
                    (rename(base), edges)
                })
                .collect(),
            attrs: self
                .attrs
                .iter()
                .map(|(value, attrs)| (rename(value), attrs.clone()))
                .collect(),
            path: self
                .path
                .iter()
                .fold(PathCond::top(), |acc, (value, constraint)| {
                    acc.insert(rename(value), constraint.clone())
                }),
            provenance: Provenance {
                graph: self
                    .provenance
                    .graph
                    .iter()
                    .map(|(base, edges)| {
                        let edges: Edges = edges
                            .iter()
                            .map(|(access, target)| {
                                (rename_access(*access, &rename), rename(target))
                            })
                            .collect();
                        (rename(base), edges)
                    })
                    .collect(),
                attrs: self
                    .provenance
                    .attrs
                    .iter()
                    .map(|(value, attrs)| (rename(value), attrs.clone()))
                    .collect(),
                inputs: self
                    .provenance
                    .inputs
                    .iter()
                    .map(|(pvar, value)| (*pvar, rename(value)))
                    .collect(),
                abducible: self.provenance.abducible.iter().map(&rename).collect(),
                written: self.provenance.written.iter().map(&rename).collect(),
                dereferenced: self.provenance.dereferenced.iter().map(&rename).collect(),
                pointers: self.provenance.pointers.iter().map(&rename).collect(),
                comparisons: self
                    .provenance
                    .comparisons
                    .iter()
                    .map(|(value, (op, lhs, rhs))| (rename(value), (*op, rename(lhs), rename(rhs))))
                    .collect(),
            },
            crossed: self.crossed.clone(),
        }
    }

    fn canonical_numbering(&self) -> HashMap<AbsVal, AbsVal> {
        let mut renaming = HashMap::new();
        let mut next = 0u32;

        let mut roots: Vec<(&Place, &AbsVal)> = self.stack.iter().collect();
        roots.sort_by_key(|(place, _)| **place);

        let mut queue: Vec<AbsVal> = Vec::new();
        for (_, value) in roots {
            if assign(*value, &mut renaming, &mut next) {
                queue.push(*value);
            }
        }

        let mut head = 0;
        while head < queue.len() {
            let base = queue[head];
            head += 1;
            let Some(edges) = self.graph.get(&base) else {
                continue;
            };
            let mut outgoing: Vec<(&Access, &AbsVal)> = edges.iter().collect();
            outgoing.sort_by_key(|(access, _)| self.access_order(**access));
            for (_, target) in outgoing {
                if assign(*target, &mut renaming, &mut next) {
                    queue.push(*target);
                }
            }
        }

        // Whatever the walk did not reach still has to be numbered, or the two
        // sides of a comparison would be renamed inconsistently. Original order
        // is all there is, and incompleteness (2) above is what it costs.
        let mut orphans: Vec<AbsVal> = self
            .graph
            .keys()
            .chain(self.attrs.keys())
            .chain(self.path.iter().map(|(value, _)| value))
            .chain(self.provenance.graph.keys())
            .chain(self.provenance.attrs.keys())
            .chain(self.provenance.inputs.values())
            .chain(self.provenance.abducible.iter())
            .chain(self.provenance.written.iter())
            .chain(self.provenance.dereferenced.iter())
            .chain(self.provenance.pointers.iter())
            .chain(self.provenance.comparisons.keys())
            .filter(|value| !renaming.contains_key(value))
            .copied()
            .collect();
        orphans.sort_unstable();
        orphans.dedup();
        for value in orphans {
            assign(value, &mut renaming, &mut next);
        }
        renaming
    }

    /// A sort key for an edge label that does not depend on the numbering,
    /// except where nothing else is available.
    fn access_order(&self, access: Access) -> (u8, u32, u32, i128, u32) {
        match access {
            Access::Field(ty, field) => (0, ty.0.index(), field.0.index(), 0, 0),
            Access::Deref => (1, 0, 0, 0, 0),
            Access::Origin => (4, 0, 0, 0, 0),
            Access::Copy => (5, 0, 0, 0, 0),
            Access::Index(index) => match self.constraint(index).as_constant() {
                Some(constant) => (2, 0, 0, constant, 0),
                None => (3, 0, 0, 0, index.index()),
            },
        }
    }
}

impl<V: ScalarValue> Default for HeapState<V> {
    fn default() -> Self {
        HeapState::new()
    }
}

/// Give `value` the next canonical number, reporting whether it was new.
fn assign(value: AbsVal, renaming: &mut HashMap<AbsVal, AbsVal>, next: &mut u32) -> bool {
    match renaming.entry(value) {
        Entry::Occupied(_) => false,
        Entry::Vacant(slot) => {
            slot.insert(AbsVal::from_index(*next));
            *next += 1;
            true
        }
    }
}

/// The values an integer type of this width and signedness can hold.
fn int_range(signed: bool, bits: u16) -> (i128, i128) {
    if bits <= 1 {
        return (0, 1);
    }
    let bits = u32::from(bits.min(64));
    if signed {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    }
}

/// The targets of an address's edges that it keeps alive. A [`Access::Copy`]
/// names where a value was read from; it is not a reference to it.
fn owned(edges: &graph::Edges) -> impl Iterator<Item = AbsVal> + '_ {
    edges
        .iter()
        .filter(|(access, _)| **access != Access::Copy)
        .map(|(_, target)| *target)
}

fn rename_access(access: Access, rename: &impl Fn(&AbsVal) -> AbsVal) -> Access {
    match access {
        Access::Index(index) => Access::Index(rename(&index)),
        other => other,
    }
}

// ----------------------------------------------------------------- StepResult

/// What one instruction did to one state.
///
/// A list of successors rather than one, because an allocation forks the path
/// and a summary application forks it once per disjunct. An empty list is a
/// path that ended, either refuted or faulted.
#[derive(Clone, Debug)]
pub struct StepResult<V: ScalarValue> {
    pub next: Vec<HeapState<V>>,
    /// Bugs found. A fatal one is why `next` is empty; a non-fatal one is
    /// reported and the path goes on.
    pub faults: Vec<Fault>,
}

impl<V: ScalarValue> Default for StepResult<V> {
    fn default() -> Self {
        StepResult {
            next: Vec::new(),
            faults: Vec::new(),
        }
    }
}

impl<V: ScalarValue> StepResult<V> {
    fn continuing(state: HeapState<V>, faults: Vec<Fault>) -> StepResult<V> {
        StepResult {
            next: vec![state],
            faults,
        }
    }

    fn faulted(faults: Vec<Fault>) -> StepResult<V> {
        StepResult {
            next: Vec::new(),
            faults,
        }
    }
}

// ------------------------------------------------------------------ Intrinsic

/// The tier-3 vocabulary of `docs/MODELS.md`: calls the heap domain gives a
/// meaning to, so that `malloc` can be written as ordinary IR that uses them.
///
/// The hard-coded surface is deliberately this small. Everything else is a
/// `.qed` model, which is editable without a release.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Intrinsic {
    /// `__qed_alloc(size)` — fresh storage with no contents, or null.
    Alloc,
    /// `__qed_open()` — a fresh resource handle, or null.
    Open,
    /// `__qed_free(p)` — release storage; a no-op on null.
    Free,
    /// `__qed_close(p)` — release a resource; null is a bug.
    Close,
    /// `__qed_init(p)` — the storage `p` points at now has contents.
    Init,
    /// `__qed_nondet()` — an unconstrained value.
    Nondet,
    /// `__qed_assume(cond)` — refine, with no source-level branch.
    Assume,
}

impl Intrinsic {
    /// The intrinsic a callee expression names, if it names one.
    ///
    /// An unrecognised `__qed_` name is *not* an intrinsic and falls through to
    /// the unknown-call path — `docs/MODELS.md` §3: a name this domain does not
    /// know degrades to "unknown call", never to an error, so one model body
    /// can serve domains that read different intrinsics.
    pub fn of(callee: &Exp) -> Option<Intrinsic> {
        let Exp::Const(Const::Fun(name)) = callee else {
            return None;
        };
        if name.class.is_some() {
            return None;
        }
        match name.name.as_str() {
            "__qed_alloc" => Some(Intrinsic::Alloc),
            "__qed_open" => Some(Intrinsic::Open),
            "__qed_free" => Some(Intrinsic::Free),
            "__qed_close" => Some(Intrinsic::Close),
            "__qed_init" => Some(Intrinsic::Init),
            "__qed_nondet" => Some(Intrinsic::Nondet),
            "__qed_assume" => Some(Intrinsic::Assume),
            _ => None,
        }
    }

    /// How many arguments the intrinsic reads. A call with fewer is malformed
    /// and treated as unknown rather than indexed out of bounds.
    pub fn arity(self) -> usize {
        match self {
            Intrinsic::Free | Intrinsic::Close | Intrinsic::Init | Intrinsic::Assume => 1,
            Intrinsic::Alloc | Intrinsic::Open | Intrinsic::Nondet => 0,
        }
    }
}

// --------------------------------------------------------------- HeapAnalysis

/// The abstract semantics of one procedure's instructions over a [`HeapState`].
///
/// Not a [`TransferFunctions`](crate::TransferFunctions) implementation, and
/// not by oversight: that trait's `Domain` must be an `AbstractDomain`, which
/// this deliberately is not (see the module docs). The engine meant to drive
/// these methods is [`explore`](crate::explore), `docs/HEAP.md` §8 step 2.
/// `tests/heap.rs` still walks a named path itself, which is the right tool
/// for a test that wants exactly one.
///
/// One instance per procedure analysis. It owns the [`AbsValGen`], so an
/// `AbsVal` means the same thing in every state the analysis holds at once.
pub struct HeapAnalysis<V, C = NoCallees> {
    generator: AbsValGen,
    /// Literals already given a value, so that two occurrences of `0` are the
    /// same abstract value.
    ///
    /// Not merely a saving. Sharing is what makes `p == NULL` on one line and
    /// `q == NULL` on another agree about the value they compare against, and
    /// what lets [`Access::Index`] resolve `a[1]` written in two places to one
    /// edge.
    literals: RefCell<HashMap<i128, AbsVal>>,
    /// The literals that were used as pointers. A separate value from the integer
    /// of the same number — see [`as_pointer`](Self::as_pointer).
    pointer_literals: RefCell<HashMap<i128, AbsVal>>,
    /// What each callee did to memory, when it is known.
    callees: C,
    /// Globals whose value never changes, and what it is. Reading one is
    /// reading that literal, not an unknown the caller supplied.
    constants: HashMap<Pvar, i128>,
    marker: PhantomData<fn() -> V>,
}

impl<V: Portable> Default for HeapAnalysis<V, NoCallees> {
    fn default() -> Self {
        HeapAnalysis::new()
    }
}

impl<V: Portable> HeapAnalysis<V, NoCallees> {
    pub fn new() -> HeapAnalysis<V, NoCallees> {
        HeapAnalysis::with_callees(NoCallees)
    }
}

impl<V: Portable, C: Callees> HeapAnalysis<V, C> {
    /// An analysis that applies `callees`' summaries at call sites.
    pub fn with_callees(callees: C) -> HeapAnalysis<V, C> {
        HeapAnalysis {
            generator: AbsValGen::new(),
            literals: RefCell::new(HashMap::new()),
            pointer_literals: RefCell::new(HashMap::new()),
            callees,
            constants: HashMap::new(),
            marker: PhantomData,
        }
    }

    /// The same analysis, knowing which globals are constants
    /// ([`qed_ir::global_constants`]).
    ///
    /// Without this `if (STATIC_CONST_FALSE)` forks, and the dead arm's defect
    /// is reported. With it the read is the literal and the guard refutes.
    pub fn with_constants(mut self, constants: HashMap<Pvar, i128>) -> Self {
        self.constants = constants;
        self
    }

    /// A value distinct from every other this analysis has produced.
    pub fn fresh(&self) -> AbsVal {
        self.generator.fresh()
    }

    /// How many abstract values this analysis has produced. A rough size of the
    /// symbolic state, and what a budget on it would read.
    pub fn allocated(&self) -> u32 {
        self.generator.count()
    }

    /// `value`, used as a pointer: marked so, and returned.
    ///
    /// A literal is shared by every expression that computes it, and that is
    /// what lets two `0`s agree. It is also why marking one as a pointer is
    /// wrong: `char *p = NULL; int j = 0;` would make the `0` in `j` a pointer,
    /// `j + 1` pointer arithmetic, and the loop `for (j = 0; j < 1; j++)` run
    /// twice. (Found by Juliet's `CWE415` variant 17: every `for (i = 0; i < 1;
    /// i++)` in a procedure that also wrote `NULL` was a second iteration.) So a
    /// literal used as a pointer becomes its own value, with the same constraint.
    fn as_pointer(&self, state: HeapState<V>, value: AbsVal) -> (HeapState<V>, AbsVal) {
        let literal = self
            .literals
            .borrow()
            .iter()
            .find(|(_, shared)| **shared == value)
            .map(|(literal, _)| *literal);
        match literal {
            None => (state.mark_pointer(value), value),
            Some(literal) => {
                let pointer = *self
                    .pointer_literals
                    .borrow_mut()
                    .entry(literal)
                    .or_insert_with(|| self.generator.fresh());
                (
                    state.constrain(pointer, V::constant(literal)).mark_pointer(pointer),
                    pointer,
                )
            }
        }
    }

    /// The value denoting the literal `literal`, constrained to it.
    pub fn literal(&self, state: HeapState<V>, literal: i128) -> (HeapState<V>, AbsVal) {
        let value = *self
            .literals
            .borrow_mut()
            .entry(literal)
            .or_insert_with(|| self.generator.fresh());
        // The constraint is recorded per state even though the value is shared:
        // a state is what carries what is known, and a caller holds several.
        (state.constrain(value, V::constant(literal)), value)
    }

    /// `state` as it is after a counted loop has run to its end, or `None` when
    /// that cannot be said safely. The flag says whether the loop was
    /// summarized; it is `false` when the counter was already at its exit
    /// value and the state comes back unchanged.
    ///
    /// The counter is set to the value at which the guard fails, and every
    /// variable the body writes, and everything it writes through an unchanging
    /// pointer, is forgotten ([`HeapState::forget_contents`]) and marked
    /// written. That over-approximates the loop: the body's
    /// stores are replaced by "something was stored here", which keeps the
    /// array initialized and loses what it holds.
    ///
    /// `None`, leaving the caller to cut the path as it would have, when:
    ///
    /// - the body calls something, or stores through an address it does not
    ///   keep fixed ([`Writes::is_exact`]): what it may have changed is not a
    ///   list of names;
    /// - the counter is not a known constant in `state`, so there is no exit
    ///   value to compute;
    /// - a variable to forget holds, or reaches, a pointer. Forgetting the only
    ///   reference to an allocation would make it a leak the program does not
    ///   have, and a pointer into it that survives elsewhere would read a stale
    ///   cell. Neither is worth the false report.
    ///
    /// Not checked: a pointer taken to an element of a forgotten array *before*
    /// the loop and read after it still sees the old cell.
    pub fn leave_loop(
        &self,
        state: &HeapState<V>,
        counted: &CountedLoop,
    ) -> Option<(HeapState<V>, bool)> {
        let counter = state.binding(Place::Var(counted.counter))?;
        let cell = state.target(counter, Access::Deref)?;
        let current = state.constraint(cell).as_constant()?;
        let exit = counted.exit_value(current)?;
        // The guard already fails: nothing is left to run, so nothing is
        // summarized and the state is exactly as it was.
        if exit == current {
            return Some((state.clone(), false));
        }
        if !counted.writes.is_exact() {
            return None;
        }

        let mut next = state.clone();
        for &pvar in &counted.writes.pvars {
            let (bound, address) = self.lookup(next, Place::Var(pvar));
            next = bound;
            if self
                .reachable(&next, &[address])
                .into_iter()
                .any(|value| next.is_pointer(value))
            {
                return None;
            }
            next = self
                .initialized(next.forget_contents(address), address)
                .mark_written(address);
        }

        // What an unchanging pointer points to. The same forgetting, applied to
        // the pointee: every alias of it shares the one value, so none keeps a
        // stale cell. A pointer the loop never read has no pointee yet, and
        // nothing was written through it.
        for &pvar in &counted.writes.through {
            let (bound, address) = self.lookup(next, Place::Var(pvar));
            next = bound;
            let Some(pointee) = next.target(address, Access::Deref) else {
                continue;
            };
            let inside = self.reachable(&next, &[pointee]);
            if inside[1..].iter().any(|value| next.is_pointer(*value)) {
                return None;
            }
            next = self
                .initialized(next.forget_contents(pointee), pointee)
                .mark_written(pointee);
        }

        let (next, value) = self.literal(next, exit);
        Some((
            next.set_edge(counter, Access::Deref, value)
                .mark_written(counter),
            true,
        ))
    }

    /// Follow `base --access-->`, materializing the edge if it is not there.
    ///
    /// Materializing rather than answering ⊤ is the point. The graph grows to
    /// describe whatever the execution actually touched, so dereferencing a
    /// parameter the caller supplied is an ordinary edge rather than a case in
    /// the transfer function.
    ///
    /// **This is half of bi-abduction.** `docs/HEAP.md` §5: on reaching for an
    /// edge that is not there, add it to the current state *and* record the
    /// same edge in the precondition, as what the caller must have supplied.
    /// Step 4 adds the second half, and it belongs here — this is the one place
    /// the analysis discovers it needed something it did not have.
    pub fn access(
        &self,
        state: HeapState<V>,
        base: AbsVal,
        access: Access,
    ) -> (HeapState<V>, AbsVal) {
        let access = match (access, state.edges(base)) {
            (Access::Index(index), Some(edges)) => {
                graph::resolve_index(edges, index, |a, b| state.same_constant(a, b))
            }
            (other, _) => other,
        };
        match state.target(base, access) {
            Some(target) => (state, target),
            None => {
                let target = self.generator.fresh();
                let abducing = state.is_abducible(base);
                let mut state = state.set_edge(base, access, target);
                if abducing {
                    // The other half of abduction: the caller must have
                    // supplied this edge, so the precondition says so.
                    state = state.demand_edge(base, access, target);
                }
                // The fields of a cell nothing has written are themselves
                // unwritten. Array elements are not: a loop that fills `a[i]`
                // for a symbolic `i` would otherwise leave every later `a[j]`
                // looking uninitialized, and the checker would report the
                // idiom it is least able to see through.
                if matches!(access, Access::Field(..))
                    && let Some(attr) = state
                        .attrs(base)
                        .and_then(|attrs| attrs.get(AttrKey::Uninitialized))
                        .cloned()
                {
                    state = state.set_attr(target, attr);
                }
                (state, target)
            }
        }
    }

    /// The abstract value of a pure expression, and the state its evaluation
    /// materialized.
    ///
    /// An address-forming expression evaluates to the address, an ordinary one
    /// to the value: the same [`AbsVal`] namespace, distinguished by nothing
    /// but where the result is used. See [`absval`] for why that conflation is
    /// deliberate.
    pub fn eval(&self, state: HeapState<V>, exp: &Exp) -> (HeapState<V>, AbsVal) {
        match exp {
            // `Var` denotes a value and `Lvar` an address; both are read
            // straight out of the stack, because the stack binds each place to
            // what its own IR expression denotes.
            Exp::Var(id) => self.lookup(state, Place::Temp(*id)),
            Exp::Lvar(pvar) => self.lookup(state, Place::Var(*pvar)),

            Exp::Const(Const::Int(value)) => self.literal(state, *value),
            // Null is the literal zero, and deliberately not an attribute of
            // its own: "is this pointer possibly zero" is a question about the
            // path condition, and `IntervalSet` was built to answer it.
            Exp::Const(Const::Null) => self.literal(state, 0),
            Exp::Const(_) => (state, self.generator.fresh()),

            Exp::Lfield(base, ty, field) => {
                let (state, base) = self.eval(state, base);
                self.access(state, base, Access::Field(*ty, *field))
            }
            Exp::Lindex(base, index) => {
                let (state, base) = self.eval(state, base);
                let (state, index) = self.eval(state, index);
                self.access(state, base, Access::Index(index))
            }

            // Arithmetic produces a fresh value carrying whatever the path
            // condition can compute about it. The *relation* to its operands is
            // not kept: `PathCond` is non-relational, so `v = a + b` is only
            // ever known as a range. Roadmap wave 3 is where that changes.
            Exp::UnOp(op, operand) => {
                let (state, operand) = self.eval(state, operand);
                let computed = V::unop(*op, &state.constraint(operand));
                self.derived(state, computed)
            }
            Exp::BinOp(op, lhs, rhs) => {
                let (state, lhs) = self.eval(state, lhs);
                let (state, rhs) = self.eval(state, rhs);
                // `p + n` and `p - n`, with exactly one side a pointer, is
                // pointer arithmetic: the result points into whatever `p` did,
                // is non-null if `p` was, and says nothing an interval could.
                let pointer = match (state.is_pointer(lhs), state.is_pointer(rhs), op) {
                    (true, false, BinOp::Add | BinOp::Sub) => Some(lhs),
                    (false, true, BinOp::Add) => Some(rhs),
                    _ => None,
                };
                match pointer {
                    Some(base) => {
                        let result = self.generator.fresh();
                        let constraint = if state.constraint(base).may_be(0) {
                            V::top()
                        } else {
                            V::assume(BinOp::Ne, &V::top(), &V::constant(0))
                        };
                        let state = state
                            .constrain(result, constraint)
                            .set_edge(result, Access::Origin, base)
                            .mark_pointer(result);
                        (state, result)
                    }
                    None => {
                        let computed =
                            V::binop(*op, &state.constraint(lhs), &state.constraint(rhs));
                        let (state, result) = self.derived(state, computed);
                        let is_comparison = matches!(
                            op,
                            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                        );
                        // A comparison that folded to a constant has nothing
                        // left to remember.
                        if is_comparison && state.constraint(result).as_constant().is_none() {
                            (state.define_comparison(result, *op, lhs, rhs), result)
                        } else {
                            (state, result)
                        }
                    }
                }
            }

            // A cast preserves the value unless it can lose bits. A pointer
            // cast in particular *must* preserve it — `(struct base *)derived`
            // is how half of C's polymorphism is written, and handing it a
            // fresh address would silently break every alias through it.
            Exp::Cast(ty, operand) => {
                let (state, value) = self.eval(state, operand);
                match ty.kind() {
                    // A narrowing cast keeps a value that already fits. Losing it
                    // here costs more than it looks: `return false;` is a cast
                    // of the literal zero to the boolean type, and a callee
                    // whose null case returns "unknown" instead of zero cannot
                    // be told apart from its other cases by anyone who tests the
                    // result.
                    TyKind::Int(int) if int.bits < 64 => {
                        let (lo, hi) = int_range(int.signed, int.bits);
                        let known = state.constraint(value);
                        let fits = !known.to_ranges().is_empty()
                            && known.to_ranges().iter().all(|(low, high)| {
                                matches!((low, high), (Some(low), Some(high)) if *low >= lo && *high <= hi)
                            });
                        if fits {
                            (state, value)
                        } else {
                            let narrowed = self.generator.fresh();
                            let range = V::from_ranges(&[(Some(lo), Some(hi))]);
                            (state.constrain(narrowed, range), narrowed)
                        }
                    }
                    TyKind::Ptr(_) => self.as_pointer(state, value),
                    _ => (state, value),
                }
            }

            // Sizeof, closures, exceptions: a value this domain knows nothing
            // about, which is what a fresh unconstrained one means.
            _ => (state, self.generator.fresh()),
        }
    }

    /// What `place` holds, materializing a binding if it has none.
    ///
    /// An unbound `Var(p)` is a formal, a global, or a local whose
    /// `VariableLifetimeBegins` the frontend did not emit. All three want a
    /// fresh address rather than a refusal.
    fn lookup(&self, state: HeapState<V>, place: Place) -> (HeapState<V>, AbsVal) {
        match state.binding(place) {
            Some(value) => (state, value),
            None => {
                let value = self.generator.fresh();
                let state = state.bind(place, value);
                // A formal's or a global's cell belongs to the caller's world,
                // not this procedure's. Remember it, so a summary can say which
                // variable it is talking about and so what hangs off it counts
                // as something the caller supplied.
                let state = match place {
                    Place::Var(pvar)
                        if matches!(pvar.kind, PvarKind::Formal | PvarKind::Global) =>
                    {
                        state.input(pvar, value)
                    }
                    _ => state,
                };
                // A constant global holds its value from the start. The edge is
                // put in the state only: it is not something the caller had to
                // supply, so it is not demanded in the precondition.
                if let Place::Var(pvar) = place
                    && let Some(&constant) = self.constants.get(&pvar)
                {
                    let (state, literal) = self.literal(state, constant);
                    return (state.set_edge(value, Access::Deref, literal), value);
                }
                (state, value)
            }
        }
    }

    /// Every value `value` was computed from, transitively.
    fn origins(&self, state: &HeapState<V>, value: AbsVal) -> Vec<AbsVal> {
        let mut out = Vec::new();
        let mut pending = vec![value];
        while let Some(next) = pending.pop() {
            if let Some(target) = state.target(next, Access::Origin)
                && !out.contains(&target)
            {
                out.push(target);
                pending.push(target);
            }
        }
        out
    }

    /// A fresh value standing for a computed result, constrained to what the
    /// scalar domain worked out about it.
    fn derived(&self, state: HeapState<V>, computed: V) -> (HeapState<V>, AbsVal) {
        // Pinning to a literal reuses the shared value for it, so two
        // expressions computing the same constant come out equal.
        if let Some(constant) = computed.as_constant() {
            return self.literal(state, constant);
        }
        let value = self.generator.fresh();
        (state.constrain(value, computed), value)
    }

    // ---------------------------------------------------------- instructions

    /// The abstract effect of one instruction on one state, as a single state.
    ///
    /// `None` means the path ended: a `prune` that cannot hold, or a fault.
    /// This is the right shape for a test that walks one named path. An
    /// instruction that forks the path (an allocation, which succeeds or does
    /// not) yields only its first outcome here; [`step`](Self::step) yields all
    /// of them, and is what the exploration engine calls.
    pub fn exec_instr(&self, state: HeapState<V>, instr: &Instr) -> Option<HeapState<V>> {
        self.step(state, instr).next.into_iter().next()
    }

    /// Everything one instruction can do to one state.
    ///
    /// Several successor states when the instruction forks the path, none when
    /// the path ends, and any faults found on the way. A fatal fault is why
    /// `next` is empty; a non-fatal one is reported and the path continues.
    pub fn step(&self, state: HeapState<V>, instr: &Instr) -> StepResult<V> {
        match instr {
            Instr::Load { id, exp, ty, loc } => {
                let (state, faults) = self.guard(state, exp, true, *loc);
                let Some(state) = state else {
                    return StepResult::faulted(faults);
                };
                let (state, address) = self.eval(state, exp);
                // A structure read whole is a copy, and what a callee does to
                // its copy's fields is a question about *these* fields. The
                // graph keeps fields on addresses, not on values, so the copy
                // remembers where it came from; a summary's precondition on the
                // formal's fields is then matched against that source. A fresh
                // value each time: the contents of the cell say nothing about
                // fields written one by one.
                if matches!(ty.kind(), TyKind::Struct(_)) {
                    let value = self.generator.fresh();
                    let state = state.set_edge(value, Access::Copy, address);
                    return StepResult::continuing(state.bind(Place::Temp(*id), value), faults);
                }
                let (state, value) = self.access(state, address, Access::Deref);
                let (state, value) = if matches!(ty.kind(), TyKind::Ptr(_)) {
                    self.as_pointer(state, value)
                } else {
                    (state, value)
                };
                StepResult::continuing(state.bind(Place::Temp(*id), value), faults)
            }

            Instr::Store { lhs, rhs, ty, loc } => {
                let (state, faults) = self.guard(state, lhs, false, *loc);
                let Some(state) = state else {
                    return StepResult::faulted(faults);
                };
                let (state, address) = self.eval(state, lhs);
                let (state, value) = self.eval(state, rhs);
                let (state, value) = if matches!(ty.kind(), TyKind::Ptr(_)) {
                    self.as_pointer(state, value)
                } else {
                    (state, value)
                };
                let state = state.set_edge(address, Access::Deref, value);
                let state = state.mark_written(address);
                // The cell has contents now, and so do the fields of a
                // structure written whole.
                StepResult::continuing(self.initialized(state, address), faults)
            }

            Instr::Prune {
                cond, true_branch, ..
            } => match self.assume(state, cond, *true_branch) {
                Some(state) => StepResult::continuing(state, Vec::new()),
                None => StepResult::default(),
            },

            Instr::Call {
                ret,
                ret_ty,
                callee,
                args,
                flags,
                loc,
                ..
            } => {
                let mut result = self.call(state, *ret, callee, args, *loc);
                // The path ends at a call that does not return (`exit`,
                // `abort`). Without this `if (p == NULL) { exit(1); }` is not a
                // null check: the analysis would carry on to the dereference
                // with `p` still null. Nothing is reported as leaked either —
                // the process is gone, and that is not a return.
                if flags.no_return {
                    result.next.clear();
                }
                // A pointer-typed result is a pointer, whatever produced it.
                if let (Some(id), TyKind::Ptr(_)) = (ret, ret_ty.kind()) {
                    result.next = result
                        .next
                        .into_iter()
                        .map(|next| match next.binding(Place::Temp(*id)) {
                            Some(value) => {
                                let (next, pointer) = self.as_pointer(next, value);
                                next.bind(Place::Temp(*id), pointer)
                            }
                            None => next,
                        })
                        .collect();
                }
                result
            }

            Instr::Metadata { md, loc } => {
                StepResult::continuing(self.exec_metadata(state, md, *loc), Vec::new())
            }
        }
    }

    /// Check every address `exp` dereferences, and, for a read, the cell it
    /// finally names.
    ///
    /// `None` for the state means a fatal fault ended the path.
    fn guard(
        &self,
        state: HeapState<V>,
        exp: &Exp,
        read: bool,
        loc: Loc,
    ) -> (Option<HeapState<V>>, Vec<Fault>) {
        let mut bases = Vec::new();
        let mut state = self.dereferenced(state, exp, &mut bases);
        for base in bases {
            match self.check_valid(state, base, loc, None) {
                Ok(next) => state = next,
                Err(fault) => return (None, vec![fault]),
            }
        }

        let (mut state, address) = self.eval(state, exp);
        let mut faults = Vec::new();
        if read
            && let Some(attr) = state
                .attrs(address)
                .and_then(|attrs| attrs.get(AttrKey::Uninitialized))
        {
            let mut fault = Fault::new(FaultKind::UninitializedRead, loc);
            fault.events = attr.events().into_iter().cloned().collect();
            faults.push(fault);
            // Once per path: the second read of the same cell is the same bug.
            state = state.clear_attr(address, AttrKey::Uninitialized);
        }
        (Some(state), faults)
    }

    /// The addresses an access through `exp` dereferences on the way.
    ///
    /// `p->f` dereferences `p`; `s.f` dereferences nothing, since `s` is a
    /// variable named directly. A value in address position is a pointer being
    /// followed, a variable in address position is just a name.
    fn dereferenced(
        &self,
        state: HeapState<V>,
        exp: &Exp,
        out: &mut Vec<AbsVal>,
    ) -> HeapState<V> {
        match exp {
            Exp::Lvar(_) => state,
            Exp::Lfield(base, ..) | Exp::Lindex(base, _) | Exp::Cast(_, base) => {
                self.dereferenced(state, base, out)
            }
            other => {
                let (state, value) = self.eval(state, other);
                out.push(value);
                state
            }
        }
    }

    /// Whether following `value` as a pointer is a bug, and if not, what the
    /// procedure has now demanded of its caller.
    ///
    /// The order is the order of certainty. An address known to be released or
    /// out of scope is a bug whatever else is true of it; one known to be
    /// exactly zero is the null dereference; and one the caller supplied and
    /// nothing is known about becomes an *obligation*, not a finding — the
    /// latent case, which a caller turns into a finding if it can violate it.
    ///
    /// `via` is set when the access is a callee's, being applied at a call
    /// site: the obligation then carries the callee's account of where it
    /// dereferenced.
    fn check_valid(
        &self,
        state: HeapState<V>,
        value: AbsVal,
        loc: Loc,
        via: Option<(&Procname, &Attr)>,
    ) -> Result<HeapState<V>, Fault> {
        let mut candidates = vec![value];
        candidates.extend(self.origins(&state, value));
        if let Some(attr) = candidates.iter().find_map(|candidate| {
            state
                .attrs(*candidate)
                .and_then(|attrs| attrs.get(AttrKey::Invalid))
        }) {
            let reason = attr.invalid_reason();
            let kind = match reason {
                Some(InvalidReason::GoneOutOfScope) => FaultKind::UseAfterScope,
                Some(InvalidReason::AllocationFailed) => FaultKind::NullDereference,
                _ => FaultKind::UseAfterFree,
            };
            let mut fault = Fault::new(kind, loc);
            fault.reason = reason;
            fault.events = attr.events().into_iter().cloned().collect();
            return Err(Self::through(fault, via));
        }
        if let Some(constant) = state.constraint(value).as_constant() {
            let mut fault = if constant == 0 {
                Fault::new(FaultKind::NullDereference, loc)
            } else {
                let mut fault = Fault::new(FaultKind::ConstantAddress, loc);
                fault.constant = Some(constant);
                fault
            };
            fault.events = Vec::new();
            // A null on a path where an allocation failed is, on that path, the
            // allocation failure's doing — often through a callee that returns
            // NULL when `malloc` does. Say so, and show the failure, so that
            // the finding can be told apart from a pointer that is null for a
            // reason of the program's own.
            if constant == 0 {
                let mut failures: Vec<_> = state
                    .attr_map()
                    .iter()
                    .filter_map(|(address, attrs)| {
                        let attr = attrs.get(AttrKey::Invalid)?;
                        (attr.invalid_reason() == Some(InvalidReason::AllocationFailed))
                            .then_some((address.index(), attr))
                    })
                    .collect();
                failures.sort_by_key(|(index, _)| *index);
                if let Some((_, attr)) = failures.first() {
                    fault.reason = Some(InvalidReason::AllocationFailed);
                    fault.events = attr.events().into_iter().cloned().collect();
                }
            }
            return Err(Self::through(fault, via));
        }
        // What the value was computed from is being followed too.
        let mut state = state;
        for candidate in candidates {
            state = state.mark_dereferenced(candidate);
            if state.is_abducible(candidate) {
                let obligation = match via {
                    Some((callee, inner)) => {
                        Attr::must_be_valid_via(loc, &callee.name.as_str(), &inner.events())
                    }
                    None => Attr::must_be_valid(loc),
                };
                state = state.demand_valid(candidate, obligation);
            }
        }
        Ok(state)
    }

    fn through(mut fault: Fault, via: Option<(&Procname, &Attr)>) -> Fault {
        if let Some((callee, inner)) = via {
            fault.via = Some(*callee);
            fault.via_events = inner.events().into_iter().cloned().collect();
        }
        fault
    }

    /// `address` and every field cell reachable from it have contents now.
    fn initialized(&self, state: HeapState<V>, address: AbsVal) -> HeapState<V> {
        let mut state = state;
        let mut pending = vec![address];
        let mut seen: Vec<AbsVal> = Vec::new();
        while let Some(next) = pending.pop() {
            if seen.contains(&next) {
                continue;
            }
            seen.push(next);
            state = state.clear_attr(next, AttrKey::Uninitialized);
            if let Some(edges) = state.edges(next) {
                for (access, target) in edges.iter() {
                    if matches!(access, Access::Field(..)) {
                        pending.push(*target);
                    }
                }
            }
        }
        state
    }

    /// Every value reachable from `roots` through the graph, roots included.
    fn reachable(&self, state: &HeapState<V>, roots: &[AbsVal]) -> Vec<AbsVal> {
        let mut seen: Vec<AbsVal> = Vec::new();
        let mut pending: Vec<AbsVal> = roots.to_vec();
        while let Some(next) = pending.pop() {
            if seen.contains(&next) {
                continue;
            }
            seen.push(next);
            if let Some(edges) = state.edges(next) {
                pending.extend(owned(edges));
            }
        }
        seen
    }

    // ------------------------------------------------------------------ calls

    fn call(
        &self,
        state: HeapState<V>,
        ret: Option<qed_ir::Ident>,
        callee: &Exp,
        args: &[(Exp, qed_ir::Ty)],
        loc: Loc,
    ) -> StepResult<V> {
        if let Some(which) = Intrinsic::of(callee)
            && which.arity() <= args.len()
        {
            return self.intrinsic(state, which, ret, args, loc);
        }
        if let Exp::Const(Const::Fun(name)) = callee
            && let Some(summary) = self.callees.summary(name)
            && !summary.specs.is_empty()
        {
            return self.apply(state, &summary, name, args, ret, loc);
        }
        StepResult::continuing(self.unknown_call(state, ret, args), Vec::new())
    }

    /// A callee with no body, no model and no summary.
    ///
    /// Not conservative, merely honest about what it cannot know: it may have
    /// written anything it was handed a pointer to, anything those point to, and
    /// any global. So the contents of all of those are forgotten (a later read
    /// finds an unconstrained value rather than a stale one — a stale one is a
    /// false positive waiting for a null), and the allocations among them are
    /// no longer ours to report as leaked, since it may have stored or freed
    /// them. What it cannot do, as far as this domain can tell, is *prove*
    /// anything, so nothing is added.
    fn unknown_call(
        &self,
        state: HeapState<V>,
        ret: Option<qed_ir::Ident>,
        args: &[(Exp, qed_ir::Ty)],
    ) -> HeapState<V> {
        let mut state = state;
        let mut roots = Vec::new();
        for (arg, _) in args {
            let (next, value) = self.eval(state, arg);
            state = next;
            roots.push(value);
        }
        let globals: Vec<AbsVal> = state
            .stack_bindings()
            .filter_map(|(place, value)| match place {
                // A constant is not one of the things a callee may have
                // overwritten, and forgetting it would turn the next read of
                // it back into an unknown.
                Place::Var(pvar)
                    if pvar.kind == PvarKind::Global && !self.constants.contains_key(pvar) =>
                {
                    Some(*value)
                }
                _ => None,
            })
            .collect();
        roots.extend(globals);

        for value in self.reachable(&state, &roots) {
            state = state
                .clear_attr(value, AttrKey::Allocated)
                .clear_attr(value, AttrKey::Uninitialized)
                .forget_contents(value);
        }
        match ret {
            Some(id) => state.bind(Place::Temp(id), self.generator.fresh()),
            None => state,
        }
    }

    fn intrinsic(
        &self,
        state: HeapState<V>,
        which: Intrinsic,
        ret: Option<qed_ir::Ident>,
        args: &[(Exp, qed_ir::Ty)],
        loc: Loc,
    ) -> StepResult<V> {
        let bind = |state: HeapState<V>, value: AbsVal| match ret {
            Some(id) => state.bind(Place::Temp(id), value),
            None => state,
        };
        match which {
            // Fresh, disjoint storage — or null. Both outcomes are real paths,
            // which is why `unchecked malloc` is a null dereference.
            Intrinsic::Alloc | Intrinsic::Open => {
                let kind = if which == Intrinsic::Alloc {
                    AllocKind::Memory
                } else {
                    AllocKind::Resource
                };
                let nonzero = V::assume(BinOp::Ne, &V::top(), &V::constant(0));

                let granted = self.generator.fresh();
                let mut ok = state
                    .clone()
                    .constrain(granted, nonzero)
                    .set_attr(granted, Attr::allocated(kind, loc));
                if kind == AllocKind::Memory {
                    ok = ok.set_attr(
                        granted,
                        Attr::uninitialized_because(loc, "allocated here, with no value"),
                    );
                }

                let refused = self.generator.fresh();
                let failed = state
                    .constrain(refused, V::constant(0))
                    .set_attr(refused, Attr::invalid(InvalidReason::AllocationFailed, loc));

                StepResult {
                    next: vec![bind(ok, granted), bind(failed, refused)],
                    faults: Vec::new(),
                }
            }

            Intrinsic::Free | Intrinsic::Close => {
                let (state, value) = self.eval(state, &args[0].0);
                let freeing = which == Intrinsic::Free;
                // `free(NULL)` is defined to do nothing. `fclose(NULL)` is not.
                if freeing {
                    let known = state.constraint(value);
                    if known.as_constant() == Some(0) {
                        return StepResult::continuing(state, Vec::new());
                    }
                    // A value that might be null and has not been followed is
                    // two paths, not one. Without the fork the obligation
                    // "must be valid" lands on every caller, and `free(p)` is
                    // reported for passing the null it is allowed to.
                    if known.may_be(0) && !state.provenance.dereferenced.contains(&value) {
                        let mut result = StepResult::default();
                        let null = V::constant(0);
                        let nonzero = V::assume(BinOp::Ne, &known, &V::constant(0));
                        let was_null = state.clone().constrain(value, null);
                        result.next.push(was_null);
                        let released = self.release(state.constrain(value, nonzero), value, loc);
                        result.next.extend(released.next);
                        result.faults.extend(released.faults);
                        return result;
                    }
                    return self.release(state, value, loc);
                }
                self.release_resource(state, value, loc)
            }

            Intrinsic::Init => {
                let (state, value) = self.eval(state, &args[0].0);
                StepResult::continuing(self.initialized(state, value), Vec::new())
            }

            Intrinsic::Nondet => {
                StepResult::continuing(bind(state, self.generator.fresh()), Vec::new())
            }

            Intrinsic::Assume => match self.assume(state, &args[0].0, true) {
                Some(state) => StepResult::continuing(state, Vec::new()),
                None => StepResult::default(),
            },
        }
    }

    /// Release heap storage the path holds a non-null pointer to.
    fn release(&self, state: HeapState<V>, value: AbsVal, loc: Loc) -> StepResult<V> {
        self.release_as(state, value, loc, true)
    }

    /// Close a resource: null is a bug here, unlike for `free`.
    fn release_resource(&self, state: HeapState<V>, value: AbsVal, loc: Loc) -> StepResult<V> {
        self.release_as(state, value, loc, false)
    }

    /// Mark `value` released, and everything it was computed from.
    ///
    /// `free(s - header)` releases the object `s` points into. The derived
    /// pointer is a value of its own, so releasing only it leaves the
    /// allocation looking live, and a length-prefixed buffer freed through its
    /// payload pointer is reported as leaked. The release keeps the
    /// allocation's history, so a later use reads allocated → freed → used.
    fn invalidate(
        &self,
        state: HeapState<V>,
        value: AbsVal,
        reason: InvalidReason,
        loc: Loc,
    ) -> HeapState<V> {
        let mut state = state;
        let mut targets = vec![value];
        targets.extend(self.origins(&state, value));
        for target in targets {
            let prior = state
                .attrs(target)
                .and_then(|attrs| attrs.get(AttrKey::Allocated))
                .map(|attr| attr.events())
                .unwrap_or_default();
            let invalid = Attr::invalid_after(reason, loc, &prior);
            state = state
                .clear_attr(target, AttrKey::Allocated)
                .set_attr(target, invalid);
        }
        state
    }

    fn release_as(
        &self,
        state: HeapState<V>,
        value: AbsVal,
        loc: Loc,
        freeing: bool,
    ) -> StepResult<V> {
        match self.check_valid(state, value, loc, None) {
            Ok(state) => {
                let reason = if freeing {
                    InvalidReason::Freed
                } else {
                    InvalidReason::Closed
                };
                StepResult::continuing(self.invalidate(state, value, reason, loc), Vec::new())
            }
            Err(mut fault) => {
                if fault.kind == FaultKind::UseAfterFree {
                    fault.kind = FaultKind::DoubleFree;
                }
                StepResult::faulted(vec![fault])
            }
        }
    }

    /// Scope metadata, which whole checker families read and nothing else does.
    fn exec_metadata(&self, state: HeapState<V>, md: &Metadata, loc: Loc) -> HeapState<V> {
        match md {
            // Fresh storage with nothing in it, at a *new* address — so a
            // pointer taken to the previous incarnation of the same name, a
            // variable declared inside a loop, keeps pointing at the old one
            // with whatever was recorded about it.
            Metadata::VariableLifetimeBegins { pvar, .. } => {
                let address = self.generator.fresh();
                state
                    .bind(Place::Var(*pvar), address)
                    .set_attr(address, Attr::uninitialized(loc))
            }
            Metadata::VariableLifetimeEnds { pvar } | Metadata::Nullify { pvar } => {
                self.leave_scope(state, *pvar, loc)
            }
            Metadata::ExitScope { pvars } => pvars
                .iter()
                .fold(state, |state, pvar| self.leave_scope(state, *pvar, loc)),
            Metadata::Abstract | Metadata::CatchEntry => state,
        }
    }

    /// A variable leaves scope: its address becomes invalid, and the name stops
    /// naming it.
    ///
    /// The attribute goes on the *address*, which outlives the binding, so a
    /// pointer taken before the scope ended still finds it. That is the whole
    /// of `stack-address-escape` and use-after-scope, and the reason attributes
    /// are not keyed on [`Place`].
    fn leave_scope(&self, state: HeapState<V>, pvar: Pvar, loc: Loc) -> HeapState<V> {
        match state.binding(Place::Var(pvar)) {
            Some(address) => state
                .set_attr(address, Attr::invalid(InvalidReason::GoneOutOfScope, loc))
                .unbind(Place::Var(pvar)),
            None => state,
        }
    }

    /// Whether narrowing `value` to `narrowed` would make a pointer this path
    /// has already followed null — an infeasible path, since following it would
    /// have faulted.
    pub(super) fn forced_null(state: &HeapState<V>, value: AbsVal, narrowed: &V) -> bool {
        state.provenance.dereferenced.contains(&value) && narrowed.as_constant() == Some(0)
    }

    /// Refine the path condition by assuming `cond` holds, or `None` if it
    /// cannot.
    ///
    /// The scalar version of this carries a `LoadLinks` set so that refining a
    /// temporary also refines the variable it was loaded from. Here there is
    /// nothing to carry: the load bound the temporary to the very value in the
    /// variable's cell, so refining it refines both, and a store to the
    /// variable puts a different value in the cell and ends the sharing on its
    /// own.
    fn assume(&self, state: HeapState<V>, cond: &Exp, taken: bool) -> Option<HeapState<V>> {
        use crate::domains::scalar::negate;

        let Exp::BinOp(op, lhs, rhs) = cond else {
            // `!e` holds exactly when `e` does not.
            if let Exp::UnOp(UnOp::LNot, inner) = cond {
                return self.assume(state, inner, !taken);
            }
            // Anything else is used as a truth value: `v != 0` when taken and
            // `v == 0` when not. Routed through the comparison below so the
            // branch *records* what it assumed, which is what lets a later
            // test of the same value contradict it. Checking the value and
            // recording nothing was the gap in the scalar domain
            // (`bug_summaries/003`), and this was a copy of it.
            let nonzero = Exp::BinOp(BinOp::Ne, Box::new(cond.clone()), Box::new(Exp::int(0)));
            return self.assume(state, &nonzero, taken);
        };

        let (state, lhs) = self.eval(state, lhs);
        let (state, rhs) = self.eval(state, rhs);
        let Some(op) = (if taken { Some(*op) } else { negate(*op) }) else {
            return Some(state); // not a comparison: nothing to refine
        };
        self.assume_values(state, op, lhs, rhs)
    }

    /// Assume `lhs op rhs` of two values, narrowing both.
    ///
    /// And when one side is a comparison's result tested against zero — the
    /// shape a lowered `||` and a stored boolean take — the comparison itself is
    /// assumed to hold or fail, narrowing *its* operands. That is how
    /// `if (flag)` after `flag = (p == NULL)` teaches the analysis about `p`.
    fn assume_values(
        &self,
        state: HeapState<V>,
        op: BinOp,
        lhs: AbsVal,
        rhs: AbsVal,
    ) -> Option<HeapState<V>> {
        use crate::domains::scalar::{evaluate, flip};

        let lhs_value = state.constraint(lhs);
        let rhs_value = state.constraint(rhs);
        if let (Some(a), Some(b)) = (lhs_value.as_constant(), rhs_value.as_constant())
            && !evaluate(op, a, b)
        {
            return None;
        }

        let narrowed = V::assume(op, &lhs_value, &rhs_value);
        if narrowed.is_bottom() || Self::forced_null(&state, lhs, &narrowed) {
            return None;
        }
        let mut state = state.constrain(lhs, narrowed);
        if let Some(flipped) = flip(op) {
            let narrowed = V::assume(flipped, &rhs_value, &lhs_value);
            if narrowed.is_bottom() || Self::forced_null(&state, rhs, &narrowed) {
                return None;
            }
            state = state.constrain(rhs, narrowed);
        }

        // `defined != 0` means the comparison held; `defined == 0`, that it did
        // not.
        if matches!(op, BinOp::Ne | BinOp::Eq) {
            let tested = match (
                state.constraint(lhs).as_constant(),
                state.constraint(rhs).as_constant(),
            ) {
                (_, Some(0)) => Some(lhs),
                (Some(0), _) => Some(rhs),
                _ => None,
            };
            if let Some(value) = tested
                && let Some((inner, left, right)) = state.comparison(value)
            {
                let holds = op == BinOp::Ne;
                let inner = if holds {
                    Some(inner)
                } else {
                    crate::domains::scalar::negate(inner)
                };
                if let Some(inner) = inner {
                    return self.assume_values(state, inner, left, right);
                }
            }
        }
        Some(state)
    }
}
