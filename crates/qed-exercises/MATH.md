# The mathematics each exercise implements

What you are constructing, stated precisely, for all six.

This gives you the **specification** — the property to be computed, as a
statement about program executions — and the **obligation** — what would make
your answer wrong. It deliberately does **not** give you the lattice, the
transfer functions, or the direction. Those are the exercise.

[`docs/LATTICES.md`](../../docs/LATTICES.md) §9 works one all the way through
(liveness) and maps every symbol to the code. Read it first; this document
assumes its notation.

---

## 0. The object you are building

Every one of these is a **monotone dataflow framework**: a tuple

```
  ( L, ⊑, ⊔, ⊥, F, G, ℬ, direction )
```

| | |
|---|---|
| `L` | the carrier — what the state at a program point holds |
| `⊑` | the order, with **higher meaning less precise** |
| `⊔` | join, applied where control merges |
| `⊥` | least element (and see §0.2) |
| `F` | one transfer function `f_i : L → L` per instruction |
| `G` | the CFG, possibly reversed |
| `ℬ` | the boundary condition, at the entries of whichever direction you chose |

The equations are always the same:

```
  In(n)  = ⨆ { Out(p) | p ∈ pred(n) }        with In(entry) = ℬ
  Out(n) = f_n( In(n) )        where  f_n = f_{i_k} ∘ … ∘ f_{i_1}
```

and a least fixed point exists whenever every `f_i` is monotone and `L` has
finite height (Knaster–Tarski, then Kleene). For infinite height you owe a
widening — exercises 5 and 6.

### 0.1 The soundness obligation

For a concrete transfer `F_i` and your abstract `f_i`, with `γ` sending an
abstract value to the set of concrete states it admits:

```
  γ( f_i(a) )  ⊇  F_i( γ(a) )        for every a ∈ L
```

Everything the real program can do must lie inside what your answer admits.
When you are unsure whether an approximation is legal, this is the inequality
to check. **Write `γ` down in a comment** even when it is obvious; a domain
whose author cannot state it will have a subtly wrong `join`.

### 0.2 One thing the mathematics does not tell you

The engine reads `is_bottom` as **"this point is unreachable"**, not as "least
element of the carrier". For a value analysis those agree. For a *may*-analysis
over sets they do not: `∅` is an ordinary reachable state.

If your `⊥` is a state the program can actually be in, wrap the domain in
`Lifted`. This has already cost an afternoon once —
`crates/qed-absint/bug_summaries/001`.

### 0.3 The specification template

Answer these seven, in prose, before writing Rust. Every exercise module repeats
them with its own wording.

```
  1. carrier          the state holds ______
  2. order            a ⊑ b when ______;  higher = less precise because ______
  3. join             ⊔ = ______ because the question asks about ___ path(s)
  4. bottom / top     ⊥ = ______;  is ⊥ reachable?  (see §0.2)
  5. transfer         f_i(S) = ______ for each instruction kind
  6. boundary         ℬ = ______ at the ______ of the CFG
  7. report           report at i when ______
```

### 0.4 The one rule that decides `⊔`

```
  "on SOME path"   ⇒  may-analysis   ⇒  ⊔ is union         ⇒  FiniteSet, MapDomain
  "on EVERY path"  ⇒  must-analysis  ⇒  ⊔ is intersection  ⇒  InvertedSet, InvertedMap
```

Getting this backwards does not announce itself. A must-analysis with a union
join reports things that hold on one branch as though they held on all.

---

## 1. Missing return

### Specification

For a procedure `p` with a non-`void` return type, and `Reach(n)` the set of
nodes some execution of `p` visits:

```
  defective(p)  ⟺  ∃ n ∈ N(p) .  n ∈ Reach(p)  ∧  term(n) = unreachable
```

The frontend has already done the hard half: control falling off the end of a
value-returning procedure is lowered to `Terminator::Unreachable`, so the *site*
is syntactic. What is not syntactic is `Reach`.

### Obligation

`Reach` must be **over**-approximated. Your computed reachable set `Reach#`
must satisfy `Reach# ⊇ Reach`; a node wrongly believed unreachable is a missed
defect, and a node wrongly believed reachable is a false positive. Decide which
way you would rather be wrong and say so in the soundness declaration.

### Note

The carrier is nearly empty. That is not a trick — the exercise is about
reading an invariant map correctly, and about noticing that "the engine visited
this node" and "the program can reach this node" are the same question only if
your `⊥` means what §0.2 says it means.

---

## 2. Uninitialized read

### Specification

Let `Assigned(π, v)` hold when the execution prefix `π` has written `v`. Then a
read of `v` at instruction `i` is defective when

```
  ∃ π reaching i .  ¬ Assigned(π, v)
```

Equivalently, and more usefully for a forward analysis: compute at each point
the set of variables assigned along **every** path reaching it,

```
  A(i) = { v |  ∀ π reaching i .  Assigned(π, v) }
```

and report a read of `v ∉ A(i)`.

### Obligation

`A` must be **under**-approximated: `A# ⊆ A`. A variable wrongly believed
assigned is a **missed** defect; wrongly believed unassigned is a false
positive. Note this is the opposite direction to exercise 1, and it follows
directly from the quantifier — which is the point of the exercise.

### The three decisions the tests encode

```
  store &x <- x + 1     does the read happen before or after the assignment?
  call f(&x)            is x assigned afterwards?  is that a MUST?
  store %p <- 1         which variable did that assign?
```

Each has a defensible answer and a wrong one. §0.4 decides the first, the
definition of *must* decides the second, and the escape theorem
(`docs/LATTICES.md` §5) decides the third.

---

## 3. Unused parameter

### Specification

A formal `v` of `p` is unused when the value the caller passed is never read:

```
  unused(v)  ⟺  v ∉ LiveIn(entry(p))
```

That is all of it. `LiveIn` is exercise-free — `qed_checkers::liveness::live_in`
computes it — so the mathematics here is one set membership.

### Obligation

Inherited. If `LiveIn#` over-approximates liveness — which it does, and must —
then `v ∉ LiveIn#` implies `v ∉ LiveIn`, so every finding is real and some are
missed. The checker is exactly as sound as the analysis it reads, and no more.

### The subtlety

```c
void f(int p) { p = 1; g(&p); }
```

`g` reads the storage. The *argument* is dead, because `p = 1` overwrites it
first. `LiveIn(entry)` says so; `LiveOut(entry)` does not. A checker built on
the wrong one passes its tests for the wrong reason —
`crates/qed-checkers/bug_summaries/001`.

---

## 4. Constant condition

### Specification

For a `prune` at `i` with condition `c`, and `⟦c⟧σ` the concrete value of `c`
in state `σ`:

```
  constant(i)  ⟺  ∃ b ∈ {0, 1} .  ∀ σ ∈ γ( In(i) ) .  (⟦c⟧σ ≠ 0) = b
```

— the condition takes the same truth value in every state that can reach it.
Report the prune, naming which way it always goes.

### Obligation

`In(i)` must be an over-approximation of the reachable states. Then a condition
constant over `γ(In(i))` is constant over the actual reachable states, because
the latter is a subset. **Over-approximating the states under-approximates the
findings**, which is the direction you want.

### Where the mathematics stops and judgement starts

`while (1)` satisfies the specification and is not a bug. So does a `prune` of
kind `Boolean`, which is compiler-generated control flow for `&&` and `||` that
no programmer wrote.

The specification cannot tell you to exclude these; only knowing what people
write can. `PruneKind` is in the IR for exactly this, and deciding what to
filter is as much of the exercise as the analysis.

---

## 5. Division by zero

### Specification

For `BinOp(Div | Rem, _, d)` at instruction `i`:

```
  defective(i)  ⟺  ∃ σ ∈ Reach(i) .  ⟦d⟧σ = 0
```

### Obligation, and the choice it forces

With `V#(d, i)` your abstract value for `d` at `i`, soundness gives

```
  γ( V#(d, i) )  ⊇  { ⟦d⟧σ | σ ∈ Reach(i) }
```

so `0 ∈ γ(V#)` is implied by the defect but does **not** imply it. Two rules
follow, and they are the exercise:

```
  (a)  report when  γ(V#(d,i)) = {0}        under-approximates: sound-ish, quiet
  (b)  report when  0 ∈ γ(V#(d,i))          over-approximates: complete, unusable
```

(b) is the sound one and reports every `a / n` where `n` is a parameter. (a) is
what tools ship. **This is not the mathematics failing** — it is the
mathematics telling you exactly what you trade, which is what a
[`Soundness`](qed_report::Soundness) declaration is for.

### Where widening enters

```c
for (int i = 1; i < n; i++)  total += 100 / i;
```

`i ∈ [1, +∞)` after a widening that preserves the lower bound; `(-∞, +∞)` after
one that does not. Zero is excluded by the first and admitted by the second.
Same program, same domain, different widening — `docs/FIXPOINT.md` §6.

---

## 6. Array bounds

### Specification

For `Lindex(base, idx)` at `i`, where `base` has array type of length `n`:

```
  defective(i)  ⟺  ∃ σ ∈ Reach(i) .  ⟦idx⟧σ < 0  ∨  ⟦idx⟧σ ≥ n
```

With the index's interval `[lo, hi]`, the two rules of exercise 5 become

```
  (a)  certain:   hi < 0  ∨  lo ≥ n
  (b)  possible:  lo < 0  ∨  hi ≥ n
```

### The wall, stated properly

```c
void g(int *a, int n) {
  for (int i = 0; i < n; i++) a[i] = 0;
}
```

Safety needs `i < n`. An interval domain is a map

```
  Var → Interval
```

so its abstract states are exactly the **boxes** — products of one interval per
variable. The set `{ (i, n) | i < n }` is not a box, and no box contains it
without also containing points where `i ≥ n`. The fact is not merely hard to
compute; it is **not expressible in the carrier**.

This is what "non-relational" means, and it is why the ignored tests are
ignored. The fix is a domain whose elements are not boxes:

```
  octagons    conjunctions of  ± x ± y ≤ c        (Miné 2006)
  polyhedra   conjunctions of  Σ aᵢxᵢ ≤ c         (Cousot & Halbwachs 1978)
```

`i - n ≤ -1` is an octagon constraint, which is the shape you need and the
cheapest domain that has it.

### The other gap, which is not the domain's fault

`int *a` carries no length in its type. Nothing about `a[i]` is decidable there
by any domain, because the information does not exist in the program. That is a
property of C, not of your analysis — worth being able to tell the two apart.

---

## Where to go next

| After | Read |
|---|---|
| 1–3 | Rival & Yi chs. 2–3, or Møller & Schwartzbach 4–5 |
| 4 | `docs/LATTICES.md` §4 on what prunes recover |
| 5 | `docs/FIXPOINT.md` §6, then Cousot & Cousot 1992 on widening |
| 6 | Miné on octagons — it will read differently now |

Full list in [`docs/READING_LIST.md`](../../docs/READING_LIST.md).
