//! The abstract heap: a memory graph, the stack that roots it, per-address
//! attributes, and a path condition over the values in it.
//!
//! Build-order step 7 and roadmap wave 1. `docs/HEAP.md` is the design note
//! this implements; read it first, and read its §8 for the order the pieces
//! land in. **This module is step 1 of that order** — the representation, and
//! the transfer function for `load`, `store`, `prune` and scope metadata. There
//! is no exploration engine yet (step 2), no allocation and so no
//! `use-after-free` (step 3), and no summaries or abduction (step 4).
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
pub mod graph;

pub use absval::{AbsVal, AbsValGen};
pub use attrs::{Attr, AttrKey, Attrs, InvalidReason};
pub use graph::{Access, Edges, Graph};

use crate::combinators::InvertedMap;
use crate::domain::LatticeValue;
use crate::domains::scalar::{Place, ScalarValue};
use qed_ir::{Const, Exp, Instr, Loc, Metadata, Pvar, TyKind};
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
        }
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

    fn leq_canonical(&self, rhs: &HeapState<V>) -> bool {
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
        self.path.leq(&rhs.path)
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

fn rename_access(access: Access, rename: &impl Fn(&AbsVal) -> AbsVal) -> Access {
    match access {
        Access::Index(index) => Access::Index(rename(&index)),
        other => other,
    }
}

// --------------------------------------------------------------- HeapAnalysis

/// The abstract semantics of one procedure's instructions over a [`HeapState`].
///
/// Not a [`TransferFunctions`](crate::TransferFunctions) implementation, and
/// not by oversight: that trait's `Domain` must be an `AbstractDomain`, which
/// this deliberately is not (see the module docs). The engine meant to drive
/// these methods is `explore.rs`, `docs/HEAP.md` §8 step 2; until it exists a
/// caller walks a path itself, which is what `tests/heap.rs` does.
///
/// One instance per procedure analysis. It owns the [`AbsValGen`], so an
/// `AbsVal` means the same thing in every state the analysis holds at once.
pub struct HeapAnalysis<V> {
    generator: AbsValGen,
    /// Literals already given a value, so that two occurrences of `0` are the
    /// same abstract value.
    ///
    /// Not merely a saving. Sharing is what makes `p == NULL` on one line and
    /// `q == NULL` on another agree about the value they compare against, and
    /// what lets [`Access::Index`] resolve `a[1]` written in two places to one
    /// edge.
    literals: RefCell<HashMap<i128, AbsVal>>,
    marker: PhantomData<fn() -> V>,
}

impl<V: ScalarValue> Default for HeapAnalysis<V> {
    fn default() -> Self {
        HeapAnalysis::new()
    }
}

impl<V: ScalarValue> HeapAnalysis<V> {
    pub fn new() -> HeapAnalysis<V> {
        HeapAnalysis {
            generator: AbsValGen::new(),
            literals: RefCell::new(HashMap::new()),
            marker: PhantomData,
        }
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
                (state.set_edge(base, access, target), target)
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
                let computed = V::binop(*op, &state.constraint(lhs), &state.constraint(rhs));
                self.derived(state, computed)
            }

            // A cast preserves the value unless it can lose bits. A pointer
            // cast in particular *must* preserve it — `(struct base *)derived`
            // is how half of C's polymorphism is written, and handing it a
            // fresh address would silently break every alias through it.
            Exp::Cast(ty, operand) => {
                let (state, value) = self.eval(state, operand);
                match ty.kind() {
                    TyKind::Int(int) if int.bits < 64 => (state, self.generator.fresh()),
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
                (state.bind(place, value), value)
            }
        }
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

    /// The abstract effect of one instruction.
    ///
    /// `None` means the path is refuted and stops — a `prune` whose condition
    /// cannot hold. Under an under-approximating posture that is the only way a
    /// path ends early, and there is no bottom element for it to become.
    pub fn exec_instr(&self, state: HeapState<V>, instr: &Instr) -> Option<HeapState<V>> {
        match instr {
            Instr::Load { id, exp, .. } => {
                let (state, address) = self.eval(state, exp);
                let (state, value) = self.access(state, address, Access::Deref);
                Some(state.bind(Place::Temp(*id), value))
            }

            Instr::Store { lhs, rhs, .. } => {
                let (state, address) = self.eval(state, lhs);
                let (state, value) = self.eval(state, rhs);
                let state = state.set_edge(address, Access::Deref, value);
                // The cell has contents now, whatever it had before.
                Some(state.clear_attr(address, AttrKey::Uninitialized))
            }

            Instr::Prune {
                cond, true_branch, ..
            } => self.assume(state, cond, *true_branch),

            // No model of a callee's effect on memory yet. `docs/HEAP.md` §8
            // steps 3 and 4 are where a call gets one: first for the allocation
            // intrinsics, then for arbitrary procedures through a summary.
            // Until then a call is *unmodelled* — not conservatively
            // approximated, unmodelled — which is why no checker is wired to
            // this domain in this step, and why none should be.
            Instr::Call { ret, .. } => Some(match ret {
                Some(id) => state.bind(Place::Temp(*id), self.generator.fresh()),
                None => state,
            }),

            Instr::Metadata { md, loc } => Some(self.exec_metadata(state, md, *loc)),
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
        use crate::domains::scalar::{evaluate, flip, negate};

        let Exp::BinOp(op, lhs, rhs) = cond else {
            // Anything else is used as a truth value, refutable only when what
            // is known about it settles the question.
            let (state, value) = self.eval(state, cond);
            let known = state.constraint(value);
            let refuted = if taken {
                !known.may_be_nonzero()
            } else {
                !known.may_be(0)
            };
            return if refuted { None } else { Some(state) };
        };

        let (state, lhs) = self.eval(state, lhs);
        let (state, rhs) = self.eval(state, rhs);
        let Some(op) = (if taken { Some(*op) } else { negate(*op) }) else {
            return Some(state); // not a comparison: nothing to refine
        };

        let lhs_value = state.constraint(lhs);
        let rhs_value = state.constraint(rhs);
        if let (Some(a), Some(b)) = (lhs_value.as_constant(), rhs_value.as_constant())
            && !evaluate(op, a, b)
        {
            return None;
        }

        let narrowed = V::assume(op, &lhs_value, &rhs_value);
        if narrowed.is_bottom() {
            return None;
        }
        let mut state = state.constrain(lhs, narrowed);
        if let Some(flipped) = flip(op) {
            let narrowed = V::assume(flipped, &rhs_value, &lhs_value);
            if narrowed.is_bottom() {
                return None;
            }
            state = state.constrain(rhs, narrowed);
        }
        Some(state)
    }
}
