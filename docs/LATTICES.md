# How a lattice domain is set up over a program

This is the theory as QED actually implements it — what an abstract value
*means*, where it attaches to the program, and why each piece of the machinery
exists. It assumes no prior abstract interpretation.

For the crate boundaries see [`ARCHITECTURE.md`](ARCHITECTURE.md).

---

## 1. The one idea

A program point has a set of concrete states that can reach it. That set is
usually infinite and always uncomputable, so an analysis replaces it with a
*description* — an element of a lattice — that is guaranteed to cover it.

Write `γ(a)` ("gamma", the **concretization**) for the set of concrete states an
abstract element `a` describes. The whole discipline reduces to one obligation:

> At every program point, the concrete states that can reach it must all be in
> `γ` of the abstract element the analysis computed there.

Everything below is machinery for keeping that true while still terminating.

### Order is precision, upside down

`a ⊑ b` means `γ(a) ⊆ γ(b)`: `a` describes fewer states, so it *says more*.

- **Bottom** describes the empty set. Nothing reaches here. **Unreachable.**
- **Top** describes every state. We know nothing.
- Going *up* the lattice loses precision. Going up is always safe; going down
  is what needs justification.

This inversion trips everyone up once. "Bigger" means "vaguer".

### A first lattice

The one QED's constant propagation uses, `Flat<i128>`:

```
              Top                    "could be anything"
        ┌──────┼──────┐
      ...  −1   0   1  ...           "exactly this integer"
        └──────┼──────┘
             Bottom                  "unreachable"
```

`γ(Top)` is every integer, `γ(Value(3))` is `{3}`, `γ(Bottom)` is `{}`. The
distinct values are mutually incomparable: knowing `x = 3` is no more or less
precise than knowing `x = 4`.

---

## 2. Where the lattice attaches to the program

Two axes, and it is worth being explicit about both.

**Per program point.** The engine computes one element for the state *before*
each CFG node and one for the state *after*. That is the `InvariantMap`.

**Per place, inside that element.** A single integer lattice describes one
value; a program has many. So the analysis state is a *map* from places to
abstract values:

```rust
pub enum Place {
    Temp(Ident),   // an SSA temporary
    Var(Pvar),     // a program variable
}

pub type ScalarEnv<V> = InvertedMap<Place, V>;
```

This is a **non-relational** domain: each place is described independently, so
it can say `i ∈ [0,10]` and `n ∈ [0,10]` but never `i < n`. Relational domains
(octagons, polyhedra) exist and cost a great deal more. Most bug-finding gets
by without them; QED does not have one yet.

### The map's direction is a real decision

Two readings of "a key is missing from the map", and picking the wrong one is a
soundness bug rather than an imprecision.

| | missing key means | empty map is | join | use for |
|---|---|---|---|---|
| `MapDomain` | **bottom** | least element | union of keys | "facts we have accumulated" |
| `InvertedMap` | **top** | greatest element | intersection of keys | "constraints we have collected" |

A value environment needs `InvertedMap`. Consider:

```c
if (c) { x = 1; }        // one branch says x = 1
// the other branch says nothing about x
```

Joining `{x ↦ 1}` with `{}` must yield `{}` — `x` is unknown after the merge.
An `InvertedMap` gives exactly that, because a key present on only one side is
unconstrained on the other and so drops out. A `MapDomain` would produce
`{x ↦ 1}`, claiming on both paths a fact that holds on one. That is
`a_join_loses_a_constant_that_differs_on_the_branches` in
`qed-absint/tests/analysis.rs`.

### `InvertedMap` has no bottom, and that matters

Reverse inclusion has a greatest element (no constraints) but **no least one** —
you can always add another constraint. So `InvertedMap` implements only
`LatticeValue`, not `AbstractDomain`.

The engine needs a bottom, though, because bottom is how it says "unreachable".
That is what `Lifted` is for:

```rust
pub type ScalarState<V> = Lifted<Pair<ScalarEnv<V>, LoadLinks>>;
//                        ▲
//                        └── adds a fresh Bottom below the whole thing
```

`Lifted::Bottom` means *control never gets here*. `Lifted::Value({})` means
*control gets here and we know nothing*. Conflating them would make every
refuted branch look like a point where all variables are unknown, and a checker
would then report bugs on paths that cannot run.

QED's property tests found this the hard way: an earlier design had
`InvertedMap::bottom() = top()`, and `bottom ⊑ a` failed on the first run.

---

## 3. The transfer function: abstract semantics

For each instruction, a rule saying how the abstract state changes. It must
over-approximate what the instruction really does — if a concrete state in
`γ(pre)` steps to a concrete state `s`, then `s` must be in `γ(post)`.

QED's scalar analysis, in full:

| Instruction | Rule | Why |
|---|---|---|
| `%t = load &p` | `env[Temp(t)] := env[Var(p)]` | a tracked variable's value |
| `%t = load <other>` | `env[Temp(t)] := ⊤` | reading through an unknown address |
| `store &p <- e` | `env[Var(p)] := eval(e)` | |
| `store <other> <- e` | *nothing* | see §5 — the escape pre-pass |
| `prune c` | refine, or `⊥` if `c` is refuted | §4 |
| `call f(...)` | result `:= ⊤` | §5 |
| `var_begin &p` | forget `p` | fresh storage holds nothing |
| `exit_scope &p...` | forget each `p` | |

`eval` is compositional over pure expressions: a literal gives its own value, a
binary operator combines its operands' abstract values, and anything the domain
cannot model gives `⊤`.

Two entries are worth defending. **A narrowing cast gives `⊤`**: the scalar
domains model integers as unbounded, so `(i8) 300` is not `300` and the honest
answer is to say nothing. And **division by zero gives `⊤`, not a value** — the
domain must not invent a result for an operation that has none; deciding it is
a bug is a checker's job.

---

## 4. Joins, prunes, and the loss of information

### Joining at merges

Where control flow merges, the engine joins:

```
pre[node] = ⨆ { post[p] | p a predecessor }
```

Join is the *least* upper bound: the most precise thing covering both. That is
where precision is lost — a path-insensitive analysis cannot say "`x` is 1 on
this path and 2 on that one", only "`x` is one of those", which the flat
lattice rounds to `⊤`.

### Prunes recover some of it

Branch conditions in QED's IR are `prune` instructions at the top of each
successor node, not labels on edges. So the transfer function refines on them:

```
#then [prune]:
  prune [if] %n0 == 5     ⟹  env[Temp(n0)] := env[Temp(n0)] ⊓ {5}
```

When the refinement is empty, the path is **refuted** and the state becomes
`⊥`. That is how the engine learns `#dead` is unreachable in:

```c
x = 1;
if (x == 2) { ... }       // this branch cannot run
```

Refuting a path is not merely an optimization — a checker that reports on
unreachable code is producing false positives.

### What a prune cannot say, and the second kind of disjunction

A prune can only refine as far as the domain can *represent*. Intervals are
convex, and the consequence of the commonest guard in C is not:

```c
if (d != 0) { return 100 / d; }
```

`⊤ ∖ {0}` is not an interval, so the refinement is the identity and the
division still looks unsafe. Ordered guards are fine — `d > 0` gives `[1, +∞)`,
still convex — and so is `!= 0` when zero sits at an endpoint of a bounded
range. It is the unbounded case, which is the common one, that a convex domain
cannot express.

There are two places to put the disjunction that fixes it, and they are not
interchangeable:

| | Where it lives | What bounds it |
|---|---|---|
| **path** | `Disjuncts<D, MAX>`, several states per program point | `Effort` |
| **value** | `IntervalSet<MAX>`, several ranges per value | `VALUE_BOUND` |

The path is the wrong place for `d != 0`. Forking into `d < 0` and `d > 0`
spends an alternative — the resource that keeps correlated branches apart — on
a fact about one variable, and a procedure with a few guards would exhaust the
budget and silently collapse back to a merged analysis. The value is the right
place: a value carries at most `MAX` ranges however many paths reach it, and a
path costs the same whether its values have holes or not.

So `assume` returning several *states* was rejected in favour of returning one
value that is internally a union. It also keeps the `ScalarValue` signature
unchanged — a hint that this is where the disjunction belongs.

Both bounds merge rather than drop when they are reached — that is what keeps
the upper-bound law, and with it the engine's soundness argument. They merge
*differently*: `Disjuncts` collapses everything to one state, while an
`IntervalSet` closes its smallest gap, because collapsing to the hull would
throw away the disequality the domain exists to carry in exactly the programs
that saturate.

### The link a non-relational domain needs

Here is a limitation that turns up immediately and is worth understanding,
because the first version of QED's interval domain got it wrong.

`while (i < 10)` lowers to a load followed by a prune:

```
#head:
  %n0 = load &i : i32
  jmp #body, #exit
#body [prune]:
  prune [while] %n0 < 10
```

The prune refines **`%n0`**, the temporary. It says nothing about **`i`**, and
the domain is non-relational so it cannot record `%n0 = i`. The loop counter
therefore stayed `[0, +∞)` and no bounds checker could have been built on it.

The fix is a second component in the state:

```rust
pub type LoadLinks = InvertedSet<(Ident, Pvar)>;
```

"temporaries that still hold the value of the variable they were loaded from".
Refining `%n0` also refines every variable it is linked to. A store to `p`
kills every link naming `p`, which is what keeps it sound when a variable is
written between its load and the test.

`InvertedSet` is the right shape because this is a **must** property — the link
has to hold on every incoming path — so join is intersection.

---

## 5. Soundness without alias analysis

A store through a pointer could hit anything, so in general every store to an
unknown address must invalidate every tracked place. That would make the domain
useless.

QED avoids it with a pre-pass. `escaping_places` collects every `Pvar` whose
address is *taken* — meaning `Lvar(p)` appears anywhere other than as the
immediate target of a `load` or `store`. Those places are never tracked at all.

The consequence is the interesting part:

> If `p`'s address is never taken, no computed address can point at `p`.
> Therefore a store through an unknown address cannot touch `p`, and neither
> can a callee.

So `store <unknown> <- e` and `call f(...)` need invalidate **nothing**. Not
because it is convenient, but because it is a theorem about the pre-pass. This
is a small instance of a general pattern: pay once for a cheap syntactic
property, and a whole class of invalidation disappears.

---

## 6. Loops: widening and narrowing

### Why joining is not enough

A finite-height lattice reaches a fixpoint by joining alone — `Flat` has height
three, so constant propagation terminates on any program. Intervals do not:

```
[0,0] ⊑ [0,1] ⊑ [0,2] ⊑ [0,3] ⊑ ...
```

Each iteration of `while (i < 10) { i = i + 1; }` grows the counter's interval
by one. Joining forever never converges.

### Widening

`widen(prev, next)` is an upper bound *chosen to force termination*. QED's
interval widening throws any bound that moved out to infinity:

```rust
fn widen(prev, next, _) -> Interval {
    Range {
        lo: if next.lo < prev.lo { NegInf } else { prev.lo },
        hi: if next.hi > prev.hi { PosInf } else { prev.hi },
    }
}
```

Blunt on purpose. A widening that tries to be clever about *how far* to jump
can be fed an input that makes it climb forever, and the failure mode is a hung
analyzer rather than a wrong answer.

Widening is the one law whose violation does not show up as a bad result. It
gets a dedicated test (`interval_widening_terminates_on_an_ascending_chain`)
and a runtime safety valve: `InvariantMap::non_convergent` records any loop
head that hit `max_iterations`, and a non-empty list invalidates the whole
analysis rather than being quietly trusted.

### Widening delay

Widening on the very first iteration is correct but throws away bounds the
analysis would have found by looking one step further. `Config::widening_delay`
(default 2) joins for the first few iterations and only then widens. Linear
cost, real precision gain.

### Narrowing

Widening overshoots. After it, `i ∈ [0, +∞)` at the loop head — sound, useless.

The descending phase recomputes and puts back bounds that widening sent to
infinity, without touching bounds that were already finite:

```rust
fn narrow(prev, next) -> Interval {
    make(
        if prev.lo == NegInf { next.lo } else { prev.lo },
        if prev.hi == PosInf { next.hi } else { prev.hi },
    )
}
```

The loop's own exit condition supplies the real bound, and `[0, 10]` comes
back. It is bounded (`Config::narrowing_steps`, default 2) because narrowing
need not terminate by itself.

Narrowing's law is only constrained on a *descending* step — if `next ⊑ prev`
then `next ⊑ narrow(prev, next) ⊑ prev`. QED's property test originally stated
it unconditionally and failed on map domains; the conditional form is the
textbook one and the one that is actually required.

---

## 7. Where to widen: the weak topological order

Widening at every node would be sound and very imprecise. Widening only at loop
heads needs knowing where the loops are — which is what a **weak topological
order** (Bourdoncle, 1993) gives.

A WTO is a hierarchical ordering. Acyclic stretches come out flat; each loop
becomes a *component* with a distinguished head, and nested loops nest:

```
#entry  ( #head  #body )  #exit  #after
        └── component, head = #head ──┘
```

The engine's strategy follows the parentheses:

1. Process a plain node once.
2. For a component: iterate until the **head** stops growing, processing the
   body in order each time. Widen only at the head, and only after the delay.
3. Then run the bounded descending phase.

Nesting matters: an inner component stabilizes completely before the outer one
turns over again. Reverse postorder with "widen wherever a node is revisited
too often" also terminates, but it widens at nodes that are not loop heads and
re-stabilizes inner loops repeatedly — slower *and* less precise.

### The counted loop, step by step

`int i = 0; while (i < 10) { i = i + 1; }`, with `widening_delay = 2`.

| Iteration | incoming at `#head` | `pre[#head].i` | how |
|---|---|---|---|
| 1 | `[0,0]` from entry | `[0,0]` | join (within delay) |
| 2 | `[0,0] ⊔ [1,1]` | `[0,1]` | join (within delay) |
| 3 | `[0,0] ⊔ [1,2]` | `[0,+∞)` | **widen** — the upper bound moved |
| 4 | `[0,0] ⊔ [1,+∞)` | `[0,+∞)` | stable; ascending phase ends |

Now the body: the prune `%n0 < 10` refines `%n0` to `[0,9]`, and the load link
carries that to `i`, so `i = i + 1` yields `[1,10]`.

| Descending step | recomputed | `pre[#head].i` |
|---|---|---|
| 1 | `[0,0] ⊔ [1,10] = [0,10]` | `[0,10]` — the `+∞` bound comes back finite |
| 2 | `[0,10]` again | stable |

Final answer: `i ∈ [0,10]` at the head, and `%n0 = [10,10]` on the exit edge —
which is exactly the fact a bounds checker needs. Both are asserted in
`qed-absint/tests/analysis.rs`.

---

## 8. May and must

The same program property can be posed two ways, and the lattice direction
follows.

|  | may ("on some path") | must ("on every path") |
|---|---|---|
| join | union / ⊔ | intersection / ⊓ |
| bottom | empty | — often absent |
| combinator | `FiniteSet`, `MapDomain` | `InvertedSet`, `InvertedMap` |
| example | "this pointer may be null" | "this variable is definitely assigned" |

Getting this backwards is the classic beginner error and does not announce
itself: a must-analysis with a union join reports things that hold on one path
as though they held on all.

QED's scalar state uses both at once — an `InvertedMap` for values and an
`InvertedSet` for load links — combined with `Pair`, which orders
componentwise. Building a domain out of combinators means it satisfies the
lattice laws by construction, which is most of why the combinator kit exists.

---

## 9. A framework end to end: liveness

Everything above is machinery. This section sets one analysis out as a dataflow
framework in full, then says where each part of it lives in the code — because
the gap between "I understand lattices" and "I can read `liveness.rs`" is
exactly this correspondence.

Liveness is the right example: it is the smallest analysis that uses every
piece, and it is the checker `qed-checkers/src/liveness.rs` implements.

### 9.1 The program

A control-flow graph:

```
  G = (N, E, n₀, X)

  N            nodes
  E ⊆ N × N    edges
  n₀ ∈ N       entry
  X ⊆ N        exits

  succ(n) = { m | (n,m) ∈ E }
  pred(n) = { m | (m,n) ∈ E }
```

`Var` is the finite set of program variables.

### 9.2 The specification

Two program points per node: just before it, and just after it. Then

```
  v ∈ LiveIn(n)  ⟺  ∃ a path  n = m₀ → m₁ → … → m_k  such that

                        v ∈ ref(m_k)                    -- it is read at the end
                    and v ∉ def(m_i)  for all i < k     -- and not overwritten first
```

where `ref(m)` is what `m` reads and `def(m)` what it *definitely* writes.

This is the specification. Everything below computes it.

### 9.3 The lattice

```
  L = ( ℘(Var), ⊆, ∪, ∩, ∅, Var )

  order    ⊑  =  ⊆
  join     ⊔  =  ∪
  bottom   ⊥  =  ∅
  top      ⊤  =  Var
```

Complete, and of finite height `|Var|`.

Join is union because liveness is a **may** property (§8): live if live along
*some* successor path. The larger set is the weaker claim, so larger is higher
is less precise — §1's rule, applied.

### 9.4 Local functions

For an instruction `i`:

```
  gen(i)  = ref(i)
  kill(i) = def(i)
```

`kill` must be a **must**-write set:

```
              ⎧ {v}   if  i = (store &v ← e)
  kill(i)  =  ⎨
              ⎩ ∅     otherwise
```

A store through a computed address is a *may*-write, so it kills nothing. A
store *to a named variable* always kills it — whether or not something else
holds its address, the store really does overwrite it.

Aliasing enters on the **read** side instead, because that is where the missing
information is. A read through a pointer names no variable at all, so `ref`
must be widened rather than `def` narrowed:

```
  ref(i)  ⊇  ℰ      whenever i can read through a pointer
                    (an indirect load, or any call)
```

where `ℰ` is §5's escaping set. Without this, `gen ⊊ ref` for escaped
variables, the computed live set is too small, and every client that reports on
"not live" over-reports. Putting the correction in `kill` instead does not
work: suppressing a kill only grows the live set, and never puts back a
variable that was never genned. See
[`qed-checkers/bug_summaries/001`](../crates/qed-checkers/bug_summaries/001-escape-suppression-was-in-the-wrong-place.md).

### 9.5 Transfer functions

```
  f_i : ℘(Var) → ℘(Var)

  f_i(S) = ( S ∖ kill(i) ) ∪ gen(i)
```

Removal before insertion. That ordering is the whole reason `v = v + 1` keeps
`v` live: `kill = {v}` and `gen = {v}`, so

```
  f(S) = (S ∖ {v}) ∪ {v} = S ∪ {v}
```

whereas `(S ∪ {v}) ∖ {v} = S ∖ {v}` would call the store dead.

A node holds a list of instructions, and its transfer function is their
composition **in reverse source order**:

```
  f_n = f_{i₁} ∘ f_{i₂} ∘ … ∘ f_{i_k}
```

so the state is pushed through `i_k` first. Composing per-instruction functions
this way computes the block-level `gen`/`kill` for free; they are never formed
separately.

### 9.6 The equations

```
  LiveOut(n) = ⨆ { LiveIn(s) | s ∈ succ(n) }

  LiveIn(n)  = f_n( LiveOut(n) )

  LiveOut(x) = ℬ                              for every exit x ∈ X
```

`ℬ` is the boundary condition: what an observer can still read after the
procedure returns. Globals and by-reference captures; not locals.

### 9.7 Direction, formally

Liveness is the **forward** framework run on the reverse graph:

```
  Gᴿ = ( N, Eᴿ, X, {n₀} )        where  Eᴿ = { (b,a) | (a,b) ∈ E }
```

Nothing about the solver changes. Only the graph does.

### 9.8 That a solution exists, and which one

Each `f_i` is monotone, and `L` is a complete lattice of finite height.
Knaster–Tarski gives a least fixed point; Kleene iteration from `⊥` everywhere
reaches it in finitely many steps. Finite height means **no widening is
needed** — `widen` can be `join`, as §6 says.

One further property, which liveness has and interval analysis does not:
`f_i(S) = (S ∖ K) ∪ G` is *distributive* over `∪`, so

```
  f(A ∪ B) = f(A) ∪ f(B)
```

and therefore MFP = MOP: joining at merge points loses **nothing**. Liveness's
only imprecision is that `G` admits paths the program cannot take. Contrast
§4's `[1,1] ⊔ [3,3] = [1,3]`, which admits a value neither branch produced —
intervals are monotone but not distributive, and that difference is where all
of §6 comes from.

### 9.9 The client property

A store to `v` at instruction `i` is a **dead store** iff

```
  v ∉ LiveOut(i)
```

where `LiveOut(i)` is the live set at the point immediately after `i` in source
order.

---

### 9.10 Where each part lives

| Mathematics | Code |
|---|---|
| `Var` | `Pvar` |
| `℘(Var)` | `FiniteSet<Pvar>` |
| `⊑` = `⊆` | `FiniteSet::leq` → `is_subset` |
| `⊔` = `∪` | `FiniteSet::join` → `union` |
| `⊥` = `∅` | `FiniteSet::bottom` → `empty()` |
| the lift of `⊥` (§9.12) | `Lifted<FiniteSet<Pvar>>`, aliased `Live` |
| `Gᴿ` | `Backward::new(proc)` |
| `ℬ` | `LivenessTransfer::initial` |
| `gen(i)` | `LivenessTransfer::generate`, plus `alias_read` for the `ℰ` part |
| `kill(i)` | `LivenessTransfer::killed_by_store` |
| `ℰ` | `escaping_places(proc)` |
| `f_i` | `LivenessTransfer::step` |
| `f_n` | the engine's `Engine::apply` |
| `⨆ over succ(n)` | the engine's `Engine::incoming` |
| Kleene iteration | `fixpoint::analyze` |
| `LiveOut(n)` | `invariants.pre(node)` |
| `LiveIn(n)` | `invariants.post(node)` |
| `v ∉ LiveOut(i)` | `!live.contains(pvar)` in `report_node` |

### 9.11 The correspondences worth spelling out

**§9.7 — the reverse graph is one constructor.**

```rust
let cfg = Backward::new(proc);
```

`Backward` *is* `Gᴿ`:

```rust
fn entries(&self)      -> self.proc.exits()          // X becomes the entry set
fn succs(&self, node)  -> self.preds[node]           // Eᴿ
fn preds(&self, node)  -> node.succs()
fn instrs(&self, node) -> node.instrs.iter().rev()   // i_k first
```

That last line is why `f_n = f_{i₁} ∘ … ∘ f_{i_k}` falls out of an ordinary
forward loop over instructions.

**§9.6 — you do not write the equations.** `Engine::incoming` is
`⨆ over succ(n)`:

```rust
for pred in self.cfg.preds(node) {      // = forward successors, under Backward
    state = state.join(&along_edge);    // = ⊔
}
```

and `Engine::apply` is `f_n`. Hence the correspondence that confuses everyone
once:

```
  pre[n]  =  LiveOut(n)
  post[n] =  LiveIn(n)
```

The names look inverted because they are the *solver's* names — before and
after in traversal order — and the traversal runs backward.

**§9.5 — `step` is the formula, written out.**

```rust
Instr::Store { lhs, rhs, .. } => {
    if let Some(pvar) = self.killed_by_store(lhs) {
        live = live.remove(&pvar);          // S ∖ kill(i)
    } else {
        live = self.generate(live, lhs);    // computed address: an extra read
    }
    live = self.generate(live, rhs);        // ∪ gen(i)
}
Instr::Load  { exp, .. }  => live = self.generate(live, exp),
Instr::Prune { cond, .. } => live = self.generate(live, cond),
```

**§9.4 — `kill`'s two clauses are the two guards.**

```rust
fn killed_by_store(&self, lhs: &Exp) -> Option<Pvar> {
    match lhs {
        Exp::Lvar(pvar) if !self.escaping.contains(pvar) => Some(*pvar),
        _ => None,
    }
}
```

`Exp::Lvar(_)` is "the target is a named variable, so this is a must-write".
`!escaping` is "no alias can observe it". Everything else returns `None`, which
is `kill(i) = ∅`. `ℰ` is computed once before the fixpoint and is a parameter of
the framework instance, not part of the dataflow.

**§9.6 — the boundary condition.**

```rust
fn initial(&self, cfg: &Self::Cfg, _entry: NodeId) -> Live {
    let mut live = FiniteSet::empty();
    for pvar in all_variables(cfg.procdesc()) {
        if outlives_procedure(&pvar) {          // Global | Captured
            live = live.insert(pvar);
        }
    }
    Lifted::Value(live)
}
```

The engine calls `initial` on each node in `cfg.entries()`, which under
`Backward` is `X` — so it lands on the exits, which is where `ℬ` belongs.

**§9.9 — the property is about an instruction, the map is about a node.** So
`report_node` replays `f_n`, and the running `live` is exactly `LiveOut(i)` at
the moment of the test:

```rust
let mut live = /* pre[n] = LiveOut(n) */;

for instr in cfg.instrs(node) {                    // i_k, …, i₁
    if let Instr::Store { lhs: Exp::Lvar(pvar), loc, .. } = instr
        && !transfer.escaping.contains(pvar)
        && !live.contains(pvar)                    // v ∉ LiveOut(i)
    {
        log.report(dead_store(...));
    }
    live = transfer.step(live, instr);             // now LiveOut(i_{j-1})
}
```

The test precedes the `step`. After it, `live` is `LiveIn(i)` — which for a
store never answers the question.

### 9.12 The one place theory and engine disagree

The mathematics says `⊥ = ∅`. The engine reserves `⊥` for **unreachable** and
short-circuits on it:

```rust
if state.is_bottom() { break; }
```

For liveness `∅` is an ordinary reachable state — it is the state at every
exit. So the domain is the *lift* `L⊥`, adding a fresh bottom below `∅`:

```rust
pub type Live = Lifted<FiniteSet<Pvar>>;
```

This is a constraint of this engine, not of the theory, and it is the single
most common way to get a may-analysis silently wrong here. Recorded in full in
[`qed-absint/bug_summaries/001`](../crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md).

---

## 10. Adding a domain: the checklist

1. **State the concretization.** Write down, in a comment, what `γ(a)` is for
   your elements. Every soundness question reduces to it, and a domain whose
   author cannot state it will have a subtly wrong `join`.
2. **Pick may or must**, and pick the matching combinators.
3. **Assemble rather than write.** `Pair`, `MapDomain`, `InvertedMap`,
   `FiniteSet`, `InvertedSet`, `Flat`, `Lifted` compose, and a domain built
   from them inherits the laws.
4. **Decide whether you have a bottom.** If not, implement `LatticeValue` only
   and wrap in `Lifted`.
5. **Check the height.** Finite? `widen` can be `join` (the default). Infinite?
   Write a real widening and add an ascending-chain test.
6. **Add it to `tests/laws.rs`.** Both macros if it has a bottom, the lattice
   one otherwise. This costs a line; finding a broken `widen` from a hung
   fixpoint costs an afternoon.
7. **Write the transfer function**, and be explicit about what you refuse to
   model. `⊤` is always a sound answer.
8. **Test it on textual IR**, not on compiled C. The test then says what it
   means and does not move when a frontend changes.

---

## References

- P. Cousot and R. Cousot, *Abstract Interpretation: A Unified Lattice Model
  for Static Analysis of Programs by Construction or Approximation of
  Fixpoints*, POPL 1977. The original.
- F. Bourdoncle, *Efficient Chaotic Iteration Strategies with Widenings*,
  FMPA 1993. The WTO, implemented in `qed-absint/src/wto.rs`.
- P. Cousot and R. Cousot, *Comparing the Galois Connection and
  Widening/Narrowing Approaches to Abstract Interpretation*, PLILP 1992. Why
  widening is not just a hack.
- G. Kildall, *A Unified Approach to Global Program Optimization*, POPL 1973.
  The distributive framework of §9.8, where MFP = MOP.
- J. Kam and J. Ullman, *Monotone Data Flow Analysis Frameworks*, Acta
  Informatica 1977. What is left when distributivity is dropped — which is the
  setting every domain in §6 actually lives in.
