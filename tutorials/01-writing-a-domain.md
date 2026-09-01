# 1 — Writing a domain

A **domain** is the answer to "what does my analysis remember at each program
point?" It is a set of abstract values, an ordering on them, and five
operations. Everything else — iteration order, loops, convergence — is the
engine's problem, and you do not write any of it.

This tutorial builds one small domain by hand so that the pieces are concrete.
[Tutorial 2](02-writing-a-checker.md) turns a domain into findings.

> Theory lives in [`docs/LATTICES.md`](../docs/LATTICES.md). You do not need it
> to finish this page, but read it before designing a domain that matters.

---

## 1. The one idea

Order is precision, and *up is vaguer*.

```
        ⊤  (top)         "could be anything" — no information
      /  |  \
    ...  ...  ...        specific facts
      \  |  /
        ⊥  (bottom)      "no execution reaches here"
```

`a ⊑ b` means *`a` is at least as precise as `b`*. Every operation below is
about moving up this order in a controlled way: joining two possibilities
yields something vaguer than either, and that is the price of not enumerating
paths.

The two ends are not symmetric, and confusing them is the classic first bug:

- **Bottom** means **unreachable**. Not "empty", not "zero", not "nothing
  known" — *control does not get here*.
- **Top** means **anything**. The analysis knows nothing and is still correct.

## 2. The trait

```rust
pub trait AbstractDomain: Clone + PartialEq + Debug + Send + Sync {
    fn bottom() -> Self;
    fn is_bottom(&self) -> bool;
}

pub trait LatticeValue: AbstractDomain {
    fn leq(&self, rhs: &Self) -> bool;
    fn join(&self, rhs: &Self) -> Self;
    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self;
    fn narrow(prev: &Self, next: &Self) -> Self;
}
```

| Operation | Question it answers | Called when |
|---|---|---|
| `bottom` | what does an unvisited point hold? | initialization |
| `leq` | is this no vaguer than that? | testing for a fixpoint |
| `join` | what holds if either path was taken? | control-flow merges |
| `widen` | how do I stop climbing forever? | at loop heads |
| `narrow` | how much can I take back? | after the loop stabilizes |

## 3. A worked example: parity

Say we want to know whether an integer is even or odd.

```rust
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Parity {
    Bottom,     // unreachable
    Even,
    Odd,
    Top,        // could be either
}
```

Four values, ordered `Bottom ⊑ {Even, Odd} ⊑ Top`, with `Even` and `Odd`
incomparable to each other.

```rust
impl AbstractDomain for Parity {
    fn bottom() -> Parity { Parity::Bottom }
    fn is_bottom(&self) -> bool { matches!(self, Parity::Bottom) }
}

impl LatticeValue for Parity {
    fn leq(&self, rhs: &Parity) -> bool {
        match (self, rhs) {
            (Parity::Bottom, _) => true,       // bottom is below everything
            (_, Parity::Top) => true,          // everything is below top
            (a, b) => a == b,                  // otherwise only equals
        }
    }

    fn join(&self, rhs: &Parity) -> Parity {
        match (self, rhs) {
            (Parity::Bottom, other) | (other, Parity::Bottom) => other.clone(),
            (a, b) if a == b => a.clone(),
            _ => Parity::Top,                  // Even ⊔ Odd = "either"
        }
    }

    // Four values means no infinite ascending chain, so climbing always stops
    // on its own. Widening has nothing to do.
    fn widen(prev: &Parity, next: &Parity, _iters: u32) -> Parity {
        prev.join(next)
    }

    fn narrow(_prev: &Parity, next: &Parity) -> Parity {
        next.clone()
    }
}
```

**Widening is only interesting for lattices of infinite height.** Parity has
four values; intervals have infinitely many, which is why
[`docs/FIXPOINT.md`](../docs/FIXPOINT.md) spends a section on it. If your
domain is finite, `join` is a correct `widen` and you are done.

## 4. Test the laws, not the domain

Every domain in `qed-absint` is run against the same property tests. Write
your domain, add it to the list, get the laws checked for free — this is the
main reason the trait formulation earns its keep.

```rust
// crates/qed-absint/tests/laws.rs
domain_laws!(parity, Parity, any_parity());
```

The laws being checked:

| Law | Why it matters |
|---|---|
| `leq` reflexive, transitive | it is an order at all |
| `a ⊑ a ⊔ b` and `b ⊑ a ⊔ b` | join really is an upper bound |
| `join` commutative, associative | merge order does not change the answer |
| `⊥ ⊔ a = a` | unreachable contributes nothing |
| `widen` terminates on adversarial chains | the analysis finishes |

A domain that passes these is not necessarily *useful*, but a domain that
fails one will produce wrong answers or hang, and you will spend a day finding
out why.

## 5. Assemble, do not write

Most domains should be built from the combinator kit rather than written out.

| Combinator | Shape | Typical use |
|---|---|---|
| `Lifted<T>` | adds a fresh bottom below `T` | **see the trap below** |
| `Pair<A, B>` | two domains side by side | tracking two things at once |
| `MapDomain<K, V>` | `K → V`, joined pointwise | a value per variable |
| `InvertedMap<K, V>` | as above, ordered by reverse inclusion | must-information |
| `FiniteSet<T>` | union at join | may-information |
| `InvertedSet<T>` | intersection at join | must-information |
| `Flat<T>` | ⊥ ⊑ each value ⊑ ⊤ | constant propagation |
| `BooleanAnd` / `BooleanOr` | one bit | reachability-ish flags |
| `CountDomain<MAX>` | a counter that saturates at `MAX` | bounded tallies |
| `Disjuncts<D, MAX>` | a bounded set of alternatives, kept apart | path-sensitivity |
| `Traced<D>` | `D` plus the events that produced it | rule 8 provenance |

Two of those have a subtlety worth knowing before you reach for them.
`Disjuncts` **joins** the excess once it hits `MAX`, which keeps every lattice
law intact and degrades gracefully into single-state analysis — it does not
drop. And `Traced::leq` and `PartialEq` look only at the value, ignoring the
events: ordering by provenance would make a loop's state differ from the
previous iteration's forever, and rule 8 would have bought you a hang.

A per-variable interval analysis is `Lifted<MapDomain<Pvar, Interval>>` and
needs no new domain code at all.

### The trap

> **`is_bottom` means "unreachable" to the engine — not "least element".**

The fixpoint engine short-circuits on bottom: it stops walking a node and
skips predecessors. That is right for a value analysis, where an environment
with no reachable states *is* an unreachable point.

It is wrong for a may-analysis. `FiniteSet::is_bottom` is true for the empty
set, which is correct lattice theory — but "the set of live variables is
empty" is an ordinary, extremely common state, not an unreachable one. Handing
a bare `FiniteSet` to the engine makes it treat the most common state in the
analysis as a refuted path.

**If your domain has a reachable state that satisfies `is_bottom`, wrap it in
`Lifted`.** Liveness uses `Lifted<FiniteSet<Pvar>>` for exactly this reason.

The full story, and what would reintroduce it, is in
[`crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md`](../crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md).
Note that the property tests **cannot** catch this: `FiniteSet` satisfies every
lattice law. The defect is in what the engine reads into `is_bottom`.

---

## 6. When it is not a lattice at all

Everything above assumes you are building something the fixpoint engine can
run, which means a lattice with a `join`. Not every abstract state is one, and
the newest domain in the tree is the worked example: `domains::heap` implements
**neither** `AbstractDomain` nor `LatticeValue`.

The reason is its posture. It is an *under-approximating* symbolic execution —
every state it holds is reachable by some real execution — and the engine meant
to drive it drops excess states at its budget rather than merging them.
Dropping breaks `a ⊑ a ⊔ b`, so it is not a lattice operation and cannot live
in a domain; it is a different *execution strategy*, which is why it belongs in
an engine beside the fixpoint rather than in a combinator.

What the interface looks like once you accept that:

| | lattice domain | the heap |
|---|---|---|
| ordering | `LatticeValue::leq` | an inherent `leq`, used to drop a state that adds nothing |
| merging | `join`, `widen` | **none written**, because nothing needs one yet |
| unreachable | `bottom` / `is_bottom` | `None` out of `exec_instr` |
| lifting | `Lifted<T>` for a domain with no bottom | not needed — there is no bottom to lift to |

The **merging** row is the one with a lesson in it. Joining two memory graphs
is genuinely hard — Infer avoided it for years — and a `join` written before
anything calls it is a law violation sitting in the tree waiting for its first
caller. [`bug_summaries/002`](../crates/qed-absint/bug_summaries/002-an-exception-edge-carries-the-wrong-state.md)
is what an unexecuted path through this crate turned out to be worth: an
exception-edge view that looked right until the first test ever ran it. So:
implement `leq`, run without a `join`, and let the first thing that genuinely
needs one say what it needs.

`domains::heap` is also why `tests/laws.rs` names one domain as deliberately
absent rather than leaving a reader to wonder. If you write something that is
not a lattice, say so where the laws are checked.

The full argument is [`docs/HEAP.md`](../docs/HEAP.md) §4.

---

## Next

[Tutorial 2](02-writing-a-checker.md) — attaching a domain to a program and
turning the result into findings.
