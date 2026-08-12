# The fixpoint framework

How `qed-absint` turns a domain and a transfer function into an answer about
every program point. This is the mechanism document; [`LATTICES.md`](LATTICES.md)
covers what the abstract values *mean*, and [`ARCHITECTURE.md`](ARCHITECTURE.md)
covers where this sits in the system.

---

## 1. What a fixpoint is, and why iteration finds it

Take a CFG. Each node `n` has an incoming state `pre[n]` and an outgoing state
`post[n]`, related by

```
post[n] = F_n(pre[n])                       the transfer function
pre[n]  = ⨆ { post[p] | p ∈ preds(n) }      join at merges
```

with `pre[entry]` fixed by the analysis. Substituting one into the other gives a
system of equations over the lattice. A **solution** is an assignment where
every equation holds — a *fixpoint* of the whole system.

Two things make solving it possible:

- **Monotonicity.** `F_n` and `⨆` are monotone: more information in gives no
  less information out. So starting from `⊥` everywhere and applying the
  equations repeatedly produces a sequence that only ever climbs.
- **Convergence.** A climbing sequence in a lattice of finite height must stop.
  For lattices of infinite height, widening (§6) forces it to.

The least fixpoint is the most precise sound answer. Iterating up from `⊥` finds
it — or, once widening is involved, something above it that is still sound.

**Order does not change the answer, only the cost.** Any fair iteration
converges to the same least fixpoint. What the ordering buys is fewer
iterations, and — once widening enters — a *better* answer, because widening is
not monotone and where you apply it matters.

---

## 2. The pieces

```
     ProcCfg                    TransferFunctions            AbstractDomain
   which nodes,                what one instruction         join, widen, ⊑,
   which edges,                does to the state            and a bottom
   which direction
        │                             │                           │
        └──────────────┬──────────────┴───────────────────────────┘
                       ▼
                  fixpoint::run
                       │
        Wto::build ────┤   decides iteration order and widening points
                       ▼
                InvariantMap<D>
```

`fixpoint::run` is ~120 lines. Almost all of the subtlety is in the WTO and in
the two-phase iteration strategy.

---

## 3. Iteration order: the weak topological ordering

The engine does not use a worklist. It uses a **weak topological order**
(Bourdoncle 1993), which is a *recursive* structure rather than a flat sequence:

```rust
pub enum WtoComponent {
    Node(NodeId),
    Component { head: NodeId, body: Vec<WtoComponent> },
}
```

Acyclic stretches come out as `Node`s in dependency order. Every loop becomes a
`Component` with a distinguished **head** — the node the back edge returns to —
and a `body` that is itself a WTO, so nested loops nest.

For `while (i < 10) { i = i + 1; }`:

```
#entry  ( #head  #body )  #exit  #after
        └── component, head = #head ──┘
```

### Why this rather than reverse postorder

RPO plus "widen at any node visited more than *k* times" also terminates. It is
worse on three counts:

1. **It widens at the wrong places.** Widening is a deliberate loss of
   precision, and the only place it is *needed* is a loop head. Widening
   elsewhere throws away information for nothing.
2. **It re-stabilizes inner loops.** With a flat order, every turn of an outer
   loop re-enters the inner one from scratch. The WTO stabilizes the inner
   component completely before the outer head moves again.
3. **The widening points are implicit.** "Visited too often" is a heuristic
   whose behaviour depends on traversal order. Component heads are a property
   of the graph.

### How it is built

Bourdoncle's construction is Tarjan's SCC algorithm with the recursion arranged
so that closing an SCC also produces the ordering of its interior
(`qed-absint/src/wto.rs`):

```
visit(v):
  push v; dfn[v] = ++num; head = dfn[v]; loop = false
  for w in succs(v):
      min = (dfn[w] == 0) ? visit(w) : dfn[w]
      if min <= head: head = min; loop = true
  if head == dfn[v]:                      # v closes an SCC
      dfn[v] = ∞; pop back to v
      if loop:  reset dfn of the popped nodes to 0
                partition.push_front(Component{v, component(v)})
      else:     partition.push_front(Node(v))
  return head

component(v):                             # the interior, into a fresh partition
  save partition; partition = empty
  for w in succs(v): if dfn[w] == 0: visit(w)
  return partition, restoring the saved one
```

The `dfn` reset is the trick: it lets `component` re-walk the SCC's interior,
and that second walk is what produces the nesting.

Unreachable nodes never appear. That is deliberate — the engine has nothing to
say about them, and including them would make the fixpoint assert things about
code that cannot run.

`Wto::nesting()` additionally reports, for each node, the loop heads enclosing
it — useful for reports ("inside the loop at line 12") and for deciding where a
checker can afford to be expensive.

---

## 4. Processing a component

```rust
fn process(component) {
    match component {
        Node(n)               => update(n),
        Component{head, body} => stabilize(head, body),
    }
}

fn update(n) {
    pre[n] = incoming(n);
    apply(n);                 // post[n] = F_n(pre[n])
}
```

### `incoming`

```rust
fn incoming(n) -> D {
    let mut state = if n is an entry { transfer.initial(n) } else { D::bottom() };
    for p in cfg.preds(n) {
        if post[p].is_bottom() { continue; }        // an unreachable predecessor
        state = state.join(&transfer.exec_edge(post[p], p, n));
    }
    state
}
```

`exec_edge` defaults to the identity, and for QED's IR that default is almost
always right: branch conditions live in a `prune` at the top of each successor
rather than on the edge. The hook exists for node parameters (the IR's phi
nodes) and for analyses wanting per-successor refinement.

### `apply`

```rust
fn apply(n) {
    let mut state = pre[n];
    if backward { state = exec_terminator(state, n); }
    for (i, instr) in cfg.instrs(n) {
        if state.is_bottom() { break; }     // the path is refuted
        state = exec_instr(state, n, i, instr);
    }
    if !backward && !state.is_bottom() { state = exec_terminator(state, n); }
    post[n] = state;
}
```

Two details worth naming. **Bottom short-circuits the rest of the block** — once
a `prune` has refuted the path, nothing after it can execute, and pushing bottom
through the remaining instructions is wasted work at best. And the terminator is
processed **before** the instructions in a backward view, which is the whole of
what `Direction` is for.

---

## 5. Stabilizing a loop

This is the heart of the engine.

```rust
fn stabilize(head, body) {
    // Ascending phase
    let mut iters = 0;
    loop {
        iters += 1;
        let incoming  = incoming(head);
        let previous  = pre[head];
        let candidate = previous.join(&incoming);

        let next = if iters <= config.widening_delay { candidate }
                   else { D::widen(&previous, &candidate, iters) };

        if next.leq(&previous) { break; }            // stable
        if iters >= config.max_iterations {
            non_convergent.push(head);               // recorded, not hidden
            break;
        }

        pre[head] = next;
        apply(head);
        for c in body { process(c); }                // inner loops stabilize here
    }

    // Descending phase
    for _ in 0..config.narrowing_steps {
        let narrowed = D::narrow(&pre[head], &incoming(head));
        if pre[head].leq(&narrowed) { break; }       // no improvement left
        pre[head] = narrowed;
        apply(head);
        for c in body { process(c); }
    }
}
```

### The stability test

`next.leq(&previous)` — not `next == previous`. Equality would loop forever on a
domain whose `join` produces an equivalent but differently-represented value.
Subsumption is the right test and is what the lattice laws guarantee is
meaningful.

Note also that the body is *not* reprocessed on the iteration that breaks. It
was processed on the previous one with the same `pre[head]`, so its values still
hold.

### Nesting falls out

`for c in body { process(c) }` recurses, and a nested `Component` runs its own
`stabilize`. The inner loop therefore reaches its own fixpoint on every outer
iteration — which is exactly Bourdoncle's strategy, obtained for free from the
recursive shape of the ordering.

---

## 6. Widening, delay, and narrowing

### Widening

For a lattice of finite height, `join` suffices; `LatticeValue::widen` defaults
to it. For infinite height it does not:

```
[0,0] ⊑ [0,1] ⊑ [0,2] ⊑ ...
```

`widen(prev, next)` must be an upper bound of both **and** must force any
ascending chain to stabilize. QED's interval widening throws every bound that
moved out to infinity — blunt, and deliberately so. A widening that tries to
guess *how far* to jump can be fed an input that makes it climb forever, and the
failure mode is a hung analyzer rather than a wrong answer.

### Widening delay

`Config::widening_delay` (default 2) joins for the first few iterations before
widening starts. The cost is linear; the precision gain is real, because a bound
that stops moving within the delay is never thrown away at all.

### Narrowing

Widening overshoots: `i ∈ [0, +∞)` at the head, sound and useless. The
descending phase recomputes and puts back bounds that widening sent to infinity,
without touching bounds that were already finite — so it cannot descend below
the fixpoint.

It is bounded (`Config::narrowing_steps`, default 2) because narrowing need not
terminate by itself.

Narrowing's law is conditional: **if** `next ⊑ prev` then
`next ⊑ narrow(prev, next) ⊑ prev`. QED's property test originally stated it
unconditionally and failed on map domains; the conditional form is the one
actually required.

### The counted loop, in numbers

`int i = 0; while (i < 10) { i = i + 1; }`, intervals, delay 2:

| Iter | incoming at `#head` | `pre[#head].i` | why |
|---|---|---|---|
| 1 | `[0,0]` | `[0,0]` | join — within the delay |
| 2 | `[0,0] ⊔ [1,1]` | `[0,1]` | join — within the delay |
| 3 | `[0,0] ⊔ [1,2]` | `[0,+∞)` | **widen** — the upper bound moved |
| 4 | `[0,0] ⊔ [1,+∞)` | `[0,+∞)` | stable; ascending phase ends |

| Descend | recomputed | `pre[#head].i` |
|---|---|---|
| 1 | `[0,0] ⊔ [1,10] = [0,10]` | `[0,10]` — the `+∞` comes back finite |
| 2 | `[0,10]` | stable |

The `[1,10]` comes from the body: the prune `%n0 < 10` refines `%n0` to `[0,9]`,
the load link carries that to `i`, and `i + 1` gives `[1,10]`.

---

## 7. Non-convergence is reported, not hidden

`max_iterations` (default 1000) is a safety valve, not a policy. Hitting it
means a domain's `widen` does not force termination — a bug in the domain.

The engine records the offending head in `InvariantMap::non_convergent()` rather
than returning the truncated value as though it were a fixpoint. **A non-empty
list invalidates the whole analysis, not just those nodes**, because a wrong
value at a loop head propagates everywhere downstream of it. A checker must
check `converged()` before reporting anything.

This is the runtime half of the soundness story; the compile-time half is the
property tests, which check that `widen` is an upper bound, plus a targeted test
that an adversarial ascending chain stabilizes.

---

## 8. Directions and edge sets

The engine never sees a `Procdesc`. It goes through `ProcCfg`, and swapping the
view is what gives a backward analysis:

| View | entries | succs | instruction order | terminator |
|---|---|---|---|---|
| `Forward` | the start node | terminator targets | as written | last |
| `Backward` | every `ret` / `throw` | predecessors | reversed | first |

`Edges::Exceptional` adds exception edges to either, for properties that must
hold even when an exception propagates — resource release, lock release.

Liveness therefore costs nothing extra: it is an ordinary `TransferFunctions`
over `Backward`. Same engine, same WTO, same widening machinery.

Backward views commonly have **several** entries, which is why `Wto::build`
takes a slice and seeds the traversal from each in turn.

---

## 9. What is not built yet

- **Disjunctive execution.** Pulse-style analyses keep a bounded *set* of
  states rather than one joined state, so paths stay separate. That is a
  `Disjuncts<D, MAX>` wrapper domain plus a transfer trait returning several
  successor states. The engine needs no change; the domain does.
- **Interprocedural iteration.** `stabilize` is the intraprocedural fixpoint.
  The same shape recurs one level up: SCCs of the call graph, iterated to a
  fixpoint over the *summary* domain, with widening. Decided, not written.
- **Incremental reuse.** Re-running the fixpoint only for procedures whose IR
  hash or whose callees' summaries changed.

---

## 10. Reading the code

| File | What is in it |
|---|---|
| `wto.rs` | Bourdoncle's construction, `WtoComponent`, `nesting()` |
| `fixpoint.rs` | `Config`, `InvariantMap`, `run`, `stabilize` |
| `cfg.rs` | `ProcCfg`, `Forward`, `Backward`, `Edges`, `Direction` |
| `transfer.rs` | `TransferFunctions` |
| `domain.rs` | `LatticeValue`, `AbstractDomain`, `HasTop` |
| `tests/laws.rs` | the lattice laws, property-tested |
| `tests/analysis.rs` | the engine run over real `.qed` programs |

The tests are the best entry point: `interval_analysis_bounds_a_counted_loop`
and `nested_loops_nest_in_the_wto` are each about ten lines and pin down the two
behaviours everything else rests on.

---

## References

- F. Bourdoncle, *Efficient Chaotic Iteration Strategies with Widenings*,
  FMPA 1993 — the WTO and the two-phase strategy.
- P. Cousot and R. Cousot, *Abstract Interpretation*, POPL 1977 — the fixpoint
  formulation.
- P. Cousot and R. Cousot, *Comparing the Galois Connection and
  Widening/Narrowing Approaches to Abstract Interpretation*, PLILP 1992 — why
  widening is a technique rather than a hack.

---

## Disjunctive states

`Disjuncts<D, MAX>` keeps a bounded set of alternatives instead of merging at
every join. Merging is what invents paths the program cannot take, and that is
the dominant source of false positives:

```c
if (cond) { var = 5; }
...
if (cond) { x = var + 5; }   // no execution reads an unassigned var
```

One state per program point cannot record that the two `cond`s are the same
value. Two states can — and in the disjunct that took the `else`, a scalar
domain knows `cond == 0`, so the second `prune` refutes it outright.

**Disjuncts alone prove nothing.** They preserve the *opportunity* to refute; a
value domain has to do the refuting. Wrapping a domain in `Disjuncts` and
changing nothing else buys precision only where the wrapped domain can already
contradict itself.

`Disjunctive<A, MAX>` is the adapter that runs any existing analysis this way.
Alternatives arise at **joins**, not from instructions, so an instruction is
simply executed in each and the domain's `join` does the rest — which is why no
new transfer trait was needed. A `prune` that refutes one alternative removes
it and leaves the others alone; that is the entire mechanism.

The measurable effect, from `tests/disjunctive.rs`:

```c
if (c) { x = 1; } else { x = 2; }
use x;                              merged:       x = ⊤
                                    disjunctive:  x ∈ {1, 2}
```

The flat domain has no element for "1 or 2", so one state has to say ⊤ — and
every checker that asks *can this be zero here* (divide-by-zero, array bounds,
null-deref) is asking a question ⊤ cannot answer.

### What happens at the bound

The excess is **joined**, never dropped, and everything collapses rather than
just the overflow. Two consequences, and the difference between them is the
whole design:

| Law | At the bound |
|---|---|
| `a ⊑ a ⊔ b` | **holds** — the result over-approximates every input |
| commutative, idempotent | **hold** — the collapse rule is canonical |
| associative | **fails** |

Associativity fails because `(a ⊔ b) ⊔ c` can reach the bound where
`a ⊔ (b ⊔ c)` does not. That is inherent to bounding — Infer's disjunctive
domain has the same property — and it costs *precision determinism*, not
soundness: the answer can depend on the order joins happen in, and the WTO
fixes that order so a run is still reproducible.

Keeping `MAX - 1` states and merging only the excess would be more precise and
would make the result depend on which states arrived first, breaking
commutativity as well. Collapsing everything costs precision exactly where the
analysis has already conceded, and buys a `join` that means one thing.

`tests/laws.rs` tests both regimes: the full law suite below the bound, where
`Disjuncts` is a genuine lattice, and an explicit `at_the_disjunct_bound`
module for what changes at it.

### Why there is no drop policy

Under-approximation — discarding alternatives to report only what can be
demonstrated, as Infer's Pulse does — is **not implemented as a domain**, and
deliberately.

Dropping breaks `a ⊑ a ⊔ b`. That is the upper-bound law, which is *soundness*
rather than precision, and the engine's correctness argument rests on it. A
type that violates it cannot honestly implement `AbstractDomain`, and
exempting it from `tests/laws.rs` would turn a checked guarantee into a comment.

Under-approximate exploration is a different **execution strategy**, not a
different lattice, and belongs at a layer that can say so.

### Effort

`Effort` presets the bound: `Low` = 10, `High` = 100, `Exhaustive` = 1000.
Cost is roughly linear in it — every alternative pays for every instruction of
every iteration — so it is the main dial between a checker that runs on every
push and one that runs nightly. The numbers are starting points for
measurement, not claims; `benchmarks/` is where that measurement belongs.
