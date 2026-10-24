# Scheduling whole-program analysis

How `qed-driver` turns a pile of procedures into an order, decides what may run
at once, and handles recursion. For the intraprocedural engine this sits on top
of, see [`FIXPOINT.md`](FIXPOINT.md); for where the crate sits, see
[`ARCHITECTURE.md`](ARCHITECTURE.md).

---

## 1. The problem

A checker analyzing `f` wants to know what `f`'s callees do. That is what a
summary is. So callees must be analyzed before callers — which is a topological
order on the call graph, and would be the end of it if call graphs were acyclic.

They are not. Recursion makes cycles, and a cycle has no topological order. The
whole design follows from dealing with that honestly:

```
  procedures ──► call graph ──► condensation ──► waves ──► run
                   (edges)        (Tarjan)       (levels)  (rayon)
```

Each step is a separate module with its own tests, because each one has a
distinct way of being wrong.

## 2. The call graph

Edges come from `Instr::Call` and nowhere else. The only interesting question
is what to do when the callee is not a name.

| Callee expression | Treated as |
|---|---|
| `Const(Fun(name))`, name defined here | an edge |
| `Const(Fun(name))`, name not defined here | an *external* callee: a node with no body |
| `Closure { name, .. }` | an edge — a closure literal names its own body |
| anything else | **unresolved** |

**Unresolved calls are recorded, not dropped.** A function pointer, a virtual
dispatch through a variable, a closure held in a local — none has a statically
known target. `CallGraph::has_unresolved_calls` reaches the checker through
`AnalysisCtx`, because a summary computed as though an unknown callee does
nothing is unsound, and by the time scheduling has finished the information is
gone.

### Static linkage

A C `static` function is a different procedure in every translation unit that
defines it, so its `Procname` carries the unit it belongs to
(`clamp@validate_c_2e5a2075`). Two units defining the same `static` name are two
nodes in the graph, while a non-static function collapses to one, as external
linkage requires. The narrow remainder is anonymous-namespace class methods in
C++, which still share a name across units. See
[`crates/qed-ir/bug_summaries/001`](../crates/qed-ir/bug_summaries/001-static-functions-shared-one-name.md).

## 3. Tarjan, and why it is iterative

Tarjan's algorithm finds strongly connected components; collapsing each to a
vertex leaves a DAG.

The textbook formulation is recursive, and its recursion depth is the longest
simple path in the call graph. A deeply layered codebase, a generated parser, or
any long call chain overflows the stack — on a user's code, not in a test. The
implementation here carries an explicit stack of frames instead. It is uglier
and it does not have that failure mode; a 20,000-deep chain is a test.

**The emission order is the useful part.** Tarjan produces components in reverse
topological order of the condensation, which is exactly callees-before-callers.
That is not something to re-derive by sorting afterwards — it falls out, and
`Condensation::components` preserves it. Every component's dependencies have a
strictly lower index, which is a property the tests assert directly.

### Recursive means two different things

```rust
pub struct Component {
    pub members: Vec<NodeIndex>,
    pub recursive: bool,
}
```

`recursive` is true when the component has several members **or** when a single
member calls itself. The second case is easy to miss: a self-recursive function
is a component of size one, and component structure alone does not distinguish
it from a leaf.

## 4. The recursion policy

Fixed up front by CLAUDE.md rather than discovered:

- A **non-recursive singleton** is analyzed once.
- A **recursive component** is iterated to a fixpoint over the summary domain,
  bounded by `Config::max_rounds`.

Iteration stops when a round writes no summaries. `SummaryStore::generation` is
a counter bumped on every write, so "did this round change anything?" is one
atomic read — cheaper and more direct than comparing summaries, which would
need every payload to be `PartialEq` through the type erasure.

A checker that produces no summary therefore converges after one round. That is
correct, not a degenerate case: an intraprocedural analysis has nothing to learn
from a second look at the same procedure.

`max_rounds` is a safety valve, not a tuning parameter. A summary domain with a
correct `widen` converges in a few rounds; hitting the limit means the domain
does not force termination, and the components are reported in
`Outcome::non_convergent` rather than silently trusted.

### Findings from discarded rounds never reach the report

Each round collects into its own `IssueLog` and only the last one is kept.
Without that, a recursive component would report the same finding once per
round — with the earlier ones computed from summaries that were still wrong.

### Two fixpoints, one vocabulary

The inner fixpoint is `qed-absint`'s, over the nodes of one CFG, ordered by
weak topological order, widened at loop heads. The outer one is this crate's,
over the summaries of one component, bounded by `max_rounds`.

They share the words — *fixpoint*, *converge*, *round* — and nothing else. When
reading a log, `qed_absint::fixpoint` spans are the inner one and `qed_driver`
spans are the outer.

## 5. Waves

The condensation gives a correct sequential order. What it does not say is which
components are *independent* — and that is the whole of the parallelism.

A **wave** is a set of components whose dependencies all lie in earlier waves:

```
  wave 0:  leaf  leaf  leaf        <- no callees; all parallel
  wave 1:  mid   mid               <- callees all in wave 0
  wave 2:  main                    <- callees in waves 0 and 1
```

Computing it is one pass, because components are already in reverse topological
order: every dependency of `at` has a lower index, so its level is final by the
time it is read.

`Schedule::max_parallelism` is the widest wave — an upper bound on useful thread
count, and the first thing to look at when a run is slower than expected. A
call chain has `max_parallelism == 1` and will not go faster on more cores, no
matter how many procedures it contains.

### What waves give up

A component in wave 2 whose only dependency finished early still waits for all
of wave 1. A work-stealing scheduler with per-component dependency counts would
not.

That is a deliberate trade. Waves are simple enough to be obviously correct, and
the profile that would justify the alternative does not exist yet. Revisit it
with measurements, not intuition.

## 6. Parallelism, and determinism

`rayon` across the components of a wave. Two properties make it safe:

- **Each component gets its own `IssueLog`**, merged after the wave. The shared
  report path stays out of the parallel section entirely, and merging preserves
  deduplication.
- **The summary store is sharded** — sixteen independently locked maps — so
  concurrent readers of different callees do not contend. One mutex around one
  map would serialize exactly the thing parallelism was for.

**Output does not depend on thread timing.** `IssueLog::issues` sorts by
severity and then source position before rendering. A parallel analyzer whose
report reorders between runs cannot be diffed in CI, which makes it useless
there. Five parallel runs over the same input produce byte-identical output, and
that is worth keeping true.

`--sequential` turns off the parallelism without changing the findings, which is
occasionally what a debugging session needs. `--jobs <n>` sets the thread count.

## 7. What the driver does not do

- **It does not know what a checker is.** `run` takes a closure. That is what
  keeps scheduling testable without any checker existing, and why the driver's
  own tests use counting closures.
- **It does not decide what a summary means.** It only asks whether one was
  written, via the generation counter.
- **It does not own the cache.** `qed-summaries` has content hashing and a `redb`
  store; `incremental::run` consults them to skip a procedure whose semantic hash
  is unchanged, walking up the call graph only while summaries differ. The driver
  is the only place that knows what it is about to analyze, so that logic lives
  here, and the `Persistence` hooks keep it ignorant of summary types.

## 8. Reading a run

```bash
qed --log-level info analyze *.qed      # the shape of the schedule
QED_LOG=qed_driver=debug qed analyze *.qed   # components, waves, stabilization
qed analyze --sequential *.qed          # deterministic execution order
```

The `info` line worth knowing:

```
scheduled procedures=18 components=22 waves=3 max_parallelism=9 parallel=true
```

More components than procedures means external callees became nodes without
bodies. `waves` far exceeding `max_parallelism` means the call graph is a chain
and threads will not help.

---

## References

- Tarjan, *Depth-first search and linear graph algorithms*, SIAM J. Comput.
  1(2), 1972.
- Cousot & Cousot, *Static determination of dynamic properties of recursive
  procedures*, 1977 — the origin of summary-based interprocedural analysis.

---

## Artifacts and the cache

The artifact is the unit of analysis, and it is also the unit of *caching*.

Each artifact gets its own `SummaryStore` in memory and its own key namespace
on disk (`Cache::for_artifact`). The same procedure analyzed under two
artifacts is two analyses — a callee resolved in one may be genuinely unknown
in another — so their summaries are not interchangeable, and neither artifact
can read or evict the other's entries.

That last part is not only correctness. `Cache::retain` prunes deleted code by
comparing what the cache holds against what the run analyzed; unscoped, a
second artifact's run saw the first's procedures as deleted and removed them,
so a multi-artifact build could never warm its cache at all. See
[`crates/qed-summaries/bug_summaries/002`](../crates/qed-summaries/bug_summaries/002-the-cache-did-not-know-about-artifacts.md).

### Parallelism across artifacts

Artifacts are independent by construction, so they are the coarsest and
cheapest parallelism available — no shared summary state, no cross-invalidation,
no coordination beyond merging the findings.

The store is ready: `for_artifact` is cheap, the `redb` handle is shared behind
an `Arc`, `redb` allows concurrent reads and serializes writes, and disjoint key
ranges mean two artifacts cannot collide. A test writes eight artifacts from
eight threads and checks that none loses an entry.

The driver still runs them one after another. Turning that on is a scheduling
change, not a storage one.
