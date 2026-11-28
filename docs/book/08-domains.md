# 8. Domains

A **domain** is the answer to "what does this analysis keep track of?". Every
checker is a domain plus a rule for how each instruction changes it. This chapter
explains domains without maths, then shows which ones QED has.

## A domain is a set of descriptions

Suppose we want to know whether a divisor can be zero. We do not care about the
exact value of every variable. We care about a rough description:

| Description | Means |
|---|---|
| `{5}` | exactly 5 |
| `[0, 10]` | somewhere from 0 to 10 |
| `[1, +∞)` | positive |
| `⊤` ("top") | could be anything; we know nothing |
| `⊥` ("bottom") | impossible: control never gets here |

The descriptions are **ordered by how much they say**. `{5}` says more than
`[0, 10]`, which says more than `⊤`. In the jargon, `{5} ⊑ [0, 10] ⊑ ⊤`.

> **Going up means saying less.** This is the one rule to hold on to. Everything
> in this book about merging, widening and soundness follows from it.

## What a domain must be able to do

Four operations, and the engine uses nothing else:

| Operation | Plain meaning | Used when |
|---|---|---|
| `leq(a, b)` | "does `b` cover everything `a` says?" | checking whether the answer changed |
| `join(a, b)` | the most precise description covering both | two branches meet |
| `widen(prev, next)` | like join, but forces the climb to end | at a loop head |
| `narrow(prev, next)` | win back precision widening threw away | after the climb |

Plus `bottom()` and `is_bottom()` for "unreachable".

### The laws

Those operations must obey rules, or the engine's reasoning breaks:

- `leq` is an ordering (reflexive, transitive).
- `join` gives an upper bound that is symmetric: `a ⊑ a ⊔ b`, and `a ⊔ b = b ⊔ a`.
- `widen` is an upper bound **and** forces every endlessly growing sequence to
  stop. This is the one that is easy to get wrong, and it fails as a *hung
  analyzer*, not a wrong answer.

QED does not trust itself on these. **Every domain is property-tested.** The
tests (`crates/qed-absint/tests/laws.rs`, about 105 of them) generate random
values and check the laws hold. Write a new domain and you get the law tests for
free.

## Building domains from parts

Almost nothing is written from scratch. `qed-absint` has a kit of small
domains that combine:

| Part | What it is | Example use |
|---|---|---|
| `Flat<T>` | one value, or unknown, or impossible | constant propagation |
| `Pair<A, B>` | two domains side by side | e.g. "is it assigned" next to "what is its value" |
| `MapDomain<K, V>` | a map; a missing key means *bottom* | "set of facts per variable, none by default" |
| `InvertedMap<K, V>` | a map; a missing key means *top* | "what we know about each variable" |
| `FiniteSet`, `InvertedSet` | sets, two readings | "variables that are live" |
| `Lifted<T>` | adds a bottom under `T` | marking unreachable code |
| `BooleanAnd`, `BooleanOr` | one yes/no fact | "must" and "may" |
| `CountDomain` | a count that saturates | "how many times" |
| `Disjuncts<D, MAX>` | up to `MAX` alternative `D`s | keeping paths apart |
| `Traced<D>` | a `D` that also records where facts came from | traces |

An example of why "missing means top" versus "missing means bottom" matters. The
state `{x ↦ 1}` joined with `{}` (the other branch knows nothing about `x`):

- with **missing = top**, the result is `{}`: `x` is unknown afterwards. Right.
- with **missing = bottom**, the result is `{x ↦ 1}`. *Wrong*: it claims a fact
  that holds on only one branch.

Maps and sets inside domains are **persistent** (from the `imbl` library):
copying one shares most of its memory with the original. Abstract states are
cloned and merged constantly, and plain `BTreeMap` copies would dominate the
run time.

## The domains QED has

| Domain | Describes | Used by |
|---|---|---|
| **Constants** (`constants.rs`) | each variable is a known integer or unknown | engine tests; the simplest case |
| **Intervals** (`intervals.rs`) | each variable is a range `[lo, hi]` | bounds, loops |
| **Interval sets** (`interval_set.rs`) | a union of up to four ranges | `x != 0`, which is not one range |
| **Zones** (`zone.rs`) | how variables relate by difference: `i - n <= -1` | not yet read by a checker; the relational half of symbolic checking |
| **Scalar environment** (`scalar.rs`) | the above, over all the variables of a procedure | `divide-by-zero`, `array-bounds`, `uninitialized`, `constant-condition` |
| **Liveness sets** (inside `liveness.rs`) | which variables are read later | `liveness`, `unused-parameter` |
| **Heap** (`domains/heap/`) | a graph of memory with facts per address | `heap` |

### Zones: what intervals cannot say

An interval describes one variable at a time, so after `if (i < n)` it knows
nothing about `i` beyond what it already knew, unless `n` is a constant. A **zone**
keeps constraints of the form `x - y <= c`, so it remembers `i - n <= -1`, and the
fact survives a join and a loop. That is the fact a bounds check needs: `a[i]` is
safe when `i` is below the length `n`.

A bound on one variable is a difference against a special zero node (`x <= 5` is
`x - 0 <= 5`), so there is only one kind of constraint. Constraints imply others
(`x - y <= 1` and `y - z <= 2` give `x - z <= 3`), and the zone is compared and
joined in its *closed* form, where every implied constraint is listed. Closing
is cubic in the number of variables mentioned, so a zone is meant to hold the
handful of values a procedure compares, and `limit` forgets the rest.

One thing is not closed on purpose: the result of widening. Widening drops the
constraints that grew, and closing what is left would re-derive some of them with
looser bounds and could climb forever. Everything that reads a widened zone closes
a copy first, which is also why two zones compare equal when they mean the same
thing, not only when they are stored the same way.

What a zone cannot say: `x + y <= c`, or anything with a product. An assignment
from an expression it cannot read forgets the target.

### Why interval *sets*

The C guard `if (d != 0)` is how a divide is made safe. The consequence of the
guard is "`d` is below 0 or above 0", which is two ranges, not one. A plain
interval cannot say it, so a checker using it would warn on the guarded divide.
An interval set can: `d ∈ [-∞,-1] ∪ [1,+∞]`. Up to four ranges are kept, and
the closest ones are merged if there are more.

### Why variables whose address is taken are not tracked

The scalar domain refuses to track any variable whose address is ever taken
(`&x` escapes into a pointer). That is a deliberate choice, not a shortcut. A
store through an unknown pointer might change that variable, and without an
alias analysis the domain cannot tell. By leaving such variables alone, it can
promise that *every variable it does track* cannot be changed behind its back.
Calls and pointer stores then need no special handling.

The cost: those variables are unknown to the scalar checkers. The heap domain,
whose memory graph **is** the alias analysis, picks them up, and can say `x` is 1
after `int *p = &x; *p = 1;`.

## The difference between the scalar domains and the heap

| | Scalar domains | Heap domain |
|---|---|---|
| a state is | a map from variables to values | a graph of addresses, edges, attributes, and a path condition |
| the engine | fixpoint (merge, widen) | exploration (follow paths, no merge) |
| is it a lattice? | yes, with `join` and `widen` | no: it has `leq` but no `join` |
| strength | cheap, over-approximates | precise, under-approximates |

The heap domain is *not* an `AbstractDomain` on purpose. Joining two memory
graphs is hard and an invented `join` would be a law violation waiting for its
first user. Chapter 10 explains what it has instead.

## Where to read more

- [`LATTICES.md`](../LATTICES.md) — the lattice theory, step by step.
- [`tutorials/01-writing-a-domain.md`](../../tutorials/01-writing-a-domain.md) —
  build one yourself.

Next: [checkers](09-checkers.md).
