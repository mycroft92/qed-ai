# Roadmap: the C and C++ milestone

This is a **checkpoint to reach**, not a wish list. It states one milestone,
the dependency graph that leads to it, and the order the pieces are built in.
Everything here is scoped to **C and C++**. Other frontends come after this
milestone is met, not alongside it.

What has to exist around the analysis to ship it — the server, the web UI,
qualification — is [`PRODUCT.md`](PRODUCT.md). It does not sit on this
document's critical path.

The status column is a ledger. It moves one way, like the coverage baselines in
[`benchmarks/`](../benchmarks): a row that goes from *built* back to *not built*
needs a reason in the commit message.

---

## 1. The milestone

> **Capability parity with Infer on C and C++.**
>
> Every defect class Infer reports on a C or C++ translation unit, QED reports
> too — at comparable precision, with a stated soundness, on a corpus where
> both have been run.

Three words in that carry weight.

**Capability**, not issue-for-issue. Infer's issue types are a taxonomy shaped
by its own history; two of ours already merge distinctions it splits, and one
of its splits (latent versus manifest) we should adopt wholesale. Parity means
*a user gets told about the same bug*, however the finding is named.

**On a corpus.** Not "the checker exists". A defect class counts as reached
when it has findings baselines over `benchmarks/` and those baselines have been
looked at by a person. Precision claims that were argued rather than measured
are how this project has been wrong before.

**Comparable precision.** A checker that finds the class and buries it in false
positives has not reached the class. `maybe-divide-by-zero` is the standing
example: it is complete for its class and switched off, because being right
about the common case is what makes a checker runnable.

### Why Infer as the yardstick

It is the closest comparable system that exists: same lineage (abstract
interpretation, procedure summaries, disjunctive execution), same target
languages, and a checker set that is public and has been run on real C and C++
at scale for a decade. Using it as the measure means the gap is *checkable*
rather than a matter of taste.

It is a yardstick, not a specification. Where Infer made a call we think is
wrong, we should say so here and diverge on purpose.

### The scope line

Excluded because they need a frontend we have not written: Fragment Retains
View, Litho Required Props, Inefficient keySet Iterator, Scope Leakage
(Java/Kotlin); Self in Block, Parameter Not Null Checked, Static Constructor
Stall (Objective-C); Lineage (Erlang).

Excluded on merit: **Config Gating** and **Config Impact**. Both identify which
feature flags gate which code. That is a deployment-telemetry question specific
to how one company ships, not a defect class, and nothing in a C or C++ corpus
would consume the answer.

**Included even though Infer deprecated them**: Buffer Overrun (InferBO),
Static Initialization Order Fiasco, Purity, Impurity, Loop Hoisting. Infer
retired the first two because Pulse subsumed them and the last three because
the analysis they fed was retired. Both are real reasons, and neither means the
defect class went away. We build them, and if something of ours subsumes them
later, we deprecate ours too — and say so here.

---

## 2. Where we stand

Nine checkers, twenty issue types. The heap checker is interprocedural and leaves a
summary behind; the rest are intraprocedural.

| Issue type | Class | State |
|---|---|---|
| `dead-store` | dead store | built |
| `missing-return` | control flow | built — also a compiler warning |
| `divide-by-zero` | arithmetic | built |
| `maybe-divide-by-zero` | arithmetic | built, **off by default** |
| `uninitialized-read` | uninitialized | built — locals only |
| `maybe-uninitialized-read` | uninitialized | built — correlated guards on a tracked variable are refuted by disjunctive execution, so it now covers only what the scalar half cannot relate |
| `null-dereference` | null deref | built — wave 1, on the heap domain; replaced the must-null checker |
| `unchecked-allocation` | null deref | built — wave 1; a null that exists only because an allocation failed |
| `use-after-free` | memory | built — wave 1 |
| `use-after-scope` | memory | built — wave 1 |
| `memory-leak`, `resource-leak` | memory | built — wave 1 |
| `stack-address-escape` | memory | built — wave 1 |
| `uninitialized-memory-read` | uninitialized | built — wave 1; fields and heap cells, beside `uninitialized`'s locals |
| `constant-address-dereference` | memory | built — wave 1, **off by default** |
| `unused-parameter` | maintainability | built, **off by default** |
| `constant-condition` | correctness | built |
| `array-bounds` | bounds | built — static lengths only |
| `maybe-array-bounds` | bounds | built, **off by default** |

The engine underneath is not the gap. Weak topological ordering with widening
and narrowing, disjunctive execution, typed content-hashed summaries with an
incremental cache, SCC scheduling under `rayon`, source-anchored findings —
that is Pulse-grade infrastructure and it is done. **What is missing is almost
entirely domains built on top of it**, which is what the rest of this document
schedules.

Frontend coverage as of this writing: 229 / 255 procedures over the pinned
corpora (89.8%), but C++ alone is 61.5% and every refusal there is
`CXXConstructExpr` or `CXXBindTemporaryExpr` — object lifetime, which is wave 4.

---

## 3. The infrastructure, named

Every checker below depends on one of these. Naming them first is what makes
this a graph rather than a list.

| | Piece | What it is | State |
|---|---|---|---|
| **H** | Abstract heap | addresses, edges `Field \| Index \| Deref \| Origin \| Copy`, per-address attributes (`Invalid(reason)`, `Allocated`, `Uninitialized`, `MustBeValid`), value history | **built** — [`HEAP.md`](HEAP.md), build order step 7 |
| **M3** | Tier-3 models | intrinsics plus `models/libc.qed`: `malloc`, `free`, `fopen`, `fclose` as specifications | **built** — seven intrinsics, eight C library functions, built into the binary |
| **P** | Preconditions | a summary recording what a *caller* must guarantee, so a maybe is reported at the caller that violates it | **built, inside H** — a by-product of abduction, as `HEAP.md` §9 argued; not yet applied to the scalar checkers |
| **S** | Symbolic values | intervals over symbols, so `[0, len-1]` is expressible | not built — build order step 8 |
| **L** | C++ object lifetime | constructors, destructors, `new`/`delete`, temporaries, RAII, in the frontend | not built; wants **H** first |
| **AP** | Access paths | `x.f[*].g` as a first-class abstraction of a location | not built |
| **CC** | Concurrency model | must-held lock set, thread roles, ownership | not built |
| **T** | Taint | sources, sinks and sanitizers as configuration, plus propagation | not built |
| **K** | Cost domain | cost polynomials, loop-bound inference, purity | not built |
| **GI** | Cross-TU global init | which globals a translation unit's initializers read and write | not built; artifacts and the summary store already fit it |

### Folded in: MOD/REF (**MR**)

MOD/REF — what a call may modify, what it may reference — was listed here as
its own piece and is not one. **H** supersedes it from the start, and by
construction rather than by accident.

A heap summary is a pair of states. The addresses reachable in the
precondition *are* REF; the addresses whose contents differ between pre and
post *are* MOD. Computing a separate MOD/REF summary alongside would be
computing a coarser answer from the same analysis and storing it twice, and the
two could disagree — which is the failure mode where a checker trusts the wrong
one.

The same holds for the places MOD/REF would otherwise have been reached for:

- **Preconditions (P)** do not need it. The precondition heap is the
  precondition; that is what makes wave 2 a summary-shape change rather than a
  new analysis.
- **An unknown callee** — no body, no model — is answered by *reachability in
  the heap graph* from the arguments, computed at the call site. There is
  nothing to store.
- **Purity and impurity (wave 7)** read the footprint out of the heap summary.
  Infer builds its impurity checker on Pulse for exactly this reason.

The one thing that could bring it back: a cheap fallback for procedures where
the heap analysis gives up — recursion it declines to iterate, or a state that
saturates. A degraded MOD/REF would be better than "assume everything". That is
a real possibility and a speculative one, so it gets built if and when the
fallback is needed, not scheduled now.

The reading under *MOD/REF — what a call changes* in
[`READING_LIST.md`](READING_LIST.md) stays worth reading. It is the background
for heap footprints; it is just not a separate thing to build.

---

## 4. The waves

Each wave is defined by the infrastructure it introduces. A checker sits in the
earliest wave whose infrastructure it can be built on.

### Wave 0 — nothing new required

| Checker | Infer origin | Status |
|---|---|---|
| findings baselines over `benchmarks/` | — | **built** |
| `array-bounds`, constant-size arrays only | InferBO | **built** |
| `constant-condition` | — | **built** |
| `unused-parameter` | — | **built** |
| SARIF output *(build-order step 5)* | — | **built** |

The only wave whose constraint was writing time rather than design.

**Findings baselines came before everything else in it.** Until they existed,
every precision claim in this repository was an argument rather than a
measurement — and the one time a precision change *was* measured, in the
`IntervalSet` work, it moved nothing. That result is only interpretable because
the measurement existed.

Building them paid for itself immediately, in a way worth recording: the `sds`
corpus had **never been analyzed**. `qed analyze` refused the unit, the harness
piped the error away, and 47 lowered procedures at 95.9% coverage looked
exactly like a corpus with no findings. Coverage could not see it, because
lowering had succeeded and the failure was one layer later. See
`clang-plugin/bug_summaries/001`.

**`annotation-reachability` was in this wave and does not belong here.** The
claim was that `Tenv` carries annotations and the driver has the call graph, so
only a reachability summary was missing. Two things are missing:

- **The Clang plugin emits no annotations at all.** The textual IR parses them
  and `ProcAttributes` carries them, but nothing in the frontend reads
  `__attribute__((annotate("…")))`, so no procedure lowered from C has one.
  The checker would be unrunnable on every corpus here.
- **Checker-specific options are a design, not a mechanism.** Source/sink pairs
  have to be named by the user, and `docs/CLI.md` §4 sketches the registry-built
  option surface that would let a checker declare them. None of it exists.

So it needs one small frontend change and one piece of CLI infrastructure —
neither large, neither nothing. It is deferred to its own wave rather than
being written against hand-authored IR it could never see in practice. The
correction is left here rather than quietly edited away, because being wrong
about what a checker rests on is the failure this document exists to make
visible.

### Wave 0.5 — annotation reachability

| Checker | Infer origin | Needs |
|---|---|---|
| `annotation-reachability` | Annotation Reachability | frontend annotations, checker options, a reachability summary |

Small, and independent of everything below it. It answers "does anything
reachable from this interrupt handler allocate", which is a question C
codebases genuinely ask — but only once a user can name the pair and the
frontend can see the attribute.

### Wave 1 — the heap (**H**, **M3**) — **built**

| Checker | Infer origin | State |
|---|---|---|
| `null-dereference`, rebuilt heap-aware | Pulse | built; the must-null `null-deref` checker is retired |
| `uninitialized`, extended to fields and heap | Pulse | built as `uninitialized-memory-read`; locals stay with `uninitialized` |
| `use-after-free` / `use-after-delete` | Pulse | built for C (`free`, `fclose`); `delete` waits on wave 4 |
| `memory-leak` | Pulse | built |
| `resource-leak` (`FILE*`, descriptors) | Pulse | built |
| `stack-address-escape` | Pulse | built; also `use-after-scope`, which came for free |
| `constant-address-dereference` | Pulse | built, **off by default** |

All of it is one checker, `heap`, declared `BoundedComplete`: every finding is a
path that exists, and silence proves nothing. See [`HEAP.md`](HEAP.md) for the
domain and §11 for what building it corrected.

**What the baselines showed**, which is the definition of a wave being done.
Over the seven pinned corpora the heap checker reports nothing on cJSON, inih,
logc, tinyexpr and the C++ corpus; 20 findings on sds, every one on a path where
an allocation failed (17 `unchecked-allocation`, 3 leaks that need a failure);
and one `null-dereference` in stb_sprintf, a real path under a negative `count`.
Getting to that took nine separate false-positive causes, found by reading
findings on these corpora, each now a test: a null branch after a dereference,
pointer arithmetic losing what it pointed into (twice), a spec narrowing a
pointer already followed, a narrowing cast discarding a constant, a `||`
lowered through a temporary, `free(NULL)` demanded valid, array cells at
symbolic indices, and a release of a derived pointer. Over a hundred unit tests
had passed before any of them was found, which is the recurring lesson of this
project: only code nobody here wrote finds these.

It also unblocked tier-3 models. The `null-deref` checker this wave replaced
named it as its own rebuild trigger.

**Still open from this wave.** Pointer arithmetic is tracked by type and by an
`Origin` link, not by offset, so a `free` of an interior pointer is not told
apart from a free of the base. Arrays are element-wise: two symbolic indices are
never unified, so an allocation stored at one is treated as escaped rather than
leaked. Recursion is iterated by the driver, not joined (`HEAP.md` §7). None of
these produces a wrong finding; each costs one.

**Target architecture, not scheduled: sound first, confirm second.** The heap
checker is under-approximate, and loop summaries (`HEAP.md` item 26) are the first
place it over-approximates. The shape this points at: an over-approximating pass
finds every *candidate* defect, and the path engine tries to confirm each one by
finding a real path to it. A confirmed candidate is reported as a real path; an
unconfirmed one is reported as possible, with its approximation attached. That
states rule 7 per finding instead of per checker, and it is what lets a
`Sound` checker coexist with a low false-positive rate. It waits on an
over-approximating heap domain — summarized recursive structures, which is shape
analysis — and cheap enough for `leq`, `join` and `widen` to run per node per
iteration (rule 4). Nothing in wave 1 needs it. The loop-shape recognition in
`qed-absint::loops` is built to be reused by it.

**Staged checkers: one passing its findings to another.** *Decided and built
(2026-11-26), with no real refiner yet.* The mechanism is the smallest that gives
the four things a pipeline needs, and it is additive: existing checkers did not
change.

- **A declared dependency.** `Checker::REFINES: &[&str]`, empty by default. A
  refiner is ordered after what it names (`qed_checkers::stage_order`), and `qed
  analyze --checkers` refuses one whose upstream is not being run, because running
  it would hand it nothing and report a clean bill from a pipeline that never ran.
  A test pins that `REGISTRY` lists every refiner after its upstream.
- **A candidate a later stage can confirm, refute or enrich.** There is no new
  candidate type: an upstream finding is an `Issue`, and `Checker::refine(proc,
  summaries, upstream, log)` is handed the ones its upstream raised *in this
  procedure*. What it reports is what the pipeline stands behind; what it does not
  report is refuted. The default `refine` passes everything through, so a refiner
  that cannot decide a case degrades to its upstream's answer, not to silence.
  Nothing about an `Issue` is typed by *who* may refine it. That was considered and
  left out: a typed candidate per pair of stages is a lot of ceremony for one
  consumer, and an `Issue` already carries a location, a message, a trace and its
  approximations.
- **Per-stage provenance.** `Issue::stages: Vec<Stage { checker, verdict, note }>`
  with `Verdict::{Proposed, Confirmed, Enriched, Unconfirmed}`, appended by
  `Issue::handed_to`. It is absent from the output of a finding nobody refined
  (nearly all of them), shown as "passed through" in the text report, and carried
  in JSON, SARIF properties and the findings database. Soundness is per finding
  because `handed_to` leaves the choice of `soundness` to the refiner, which is
  what "confirmed by a real path" needs.
- **Cache invalidation.** None needed *for a refiner that reads only its upstream's
  findings in the same procedure*: both run in one step, which re-runs exactly when
  the procedure or a summary it read changes. A refiner that reads *another
  procedure's* verdict must publish a summary of its own (`SummaryKind`), and the
  existing transitive invalidation then covers it. This is a rule the trait cannot
  enforce, so it is written on `REFINES`.

**External confirmation: a finding as a lead for a verifier.** *Built
(2026-11-28), the QED half only.* A SARIF result carries `properties.lead`
for the classes a verifier can state as an assertion: `class`
(`null-dereference` or `divide-by-zero`, a vocabulary of properties, not our
issue ids), `sink` (the instruction that violates it) and, where there is one,
`source` (the allocation that can fail). The sink is not the primary location.
`unchecked-allocation` is reported where a possibly-null pointer is passed on,
and the dereference is the last step of its trace, often in another procedure,
so a consumer asserting at the reported line checks the wrong instruction.
Approximations were already structured in `properties.approximations`; they are
the probable causes a verifier is handed. The consumer is
`smash-plus-ultra`'s `--findings`; it still keys on the Clang and Infer rule
names, so reading `lead` there is its half of the work. Classes with no
assertion form (leaks, use-after-free, uninitialized, bounds) carry no `lead`.

**Open.** No refiner exists. The first real one is "sound first, confirm second"
(above), which waits on an over-approximating pass; until then the mechanism is
exercised by toy checkers in `crates/qed-checkers/tests/stages.rs`.

### Wave 2 — preconditions (**P**) — **mostly absorbed into wave 1**

| Checker | Infer origin | State |
|---|---|---|
| latent → manifest promotion, across every checker | Pulse | built for `heap`, `divide-by-zero` and `array-bounds` |
| `topl` — typestate over user-supplied automata | Topl | not built; waits on checker options |

`HEAP.md` §9 predicted this and it held: preconditions came out of abduction as
a by-product, so for the heap checker the latent → manifest split exists and
is what makes `unchecked-allocation` reportable at the caller. What is left of
the wave is `topl`. The scalar checkers are on the same mechanism: a procedure's
summary lists the formals that must not be zero, or must index inside an array of
known length, and the finding lands on the caller that passes the bad value. They
find the requirements by re-running the procedure with a formal seeded, not by
abduction, so what they record is exactly what the scalar domain can express; an
index that is a function of a parameter is not recorded, and the symbolic domain
of wave 3 is what covers it.

The wave whose position is the most arguable, and the argument for it being
this early is worth stating.

Our `maybe-` buckets are a crude latent/manifest split. `100 / n` for an
unconstrained `n` is reported *at the division*, which is why
`maybe-divide-by-zero` ships off: intraprocedurally, most divisions by a
parameter look unsafe. With preconditions the summary instead records
**"requires `n != 0`"**, and the finding lands on the caller that passes zero.

That is not a precision improvement in the value domain — no better domain
fixes it — it is a change in *where the report goes*, and it is what makes a
whole family of checkers shippable by default. Wave 1 will produce maybes of
exactly this shape in volume, which is the argument for building the mechanism
immediately after rather than eventually.

### Wave 3 — symbolic values (**S**)

| Checker | Infer origin |
|---|---|
| `buffer-overrun`, symbolic | InferBO *(deprecated upstream)* |
| `integer-overflow` | InferBO *(deprecated upstream)* |
| `divide-by-zero`, sharpened | — |

Turns wave 0's constant-size `array-bounds` into the real check: `[0, len-1]`
where `len` is a parameter. Also the prerequisite for loop-bound inference,
which is why cost is four waves later rather than adjacent.

**Decided (2026-11-28): relational, and lengths from the heap.** The value domain
for this wave is a **zone** (`domains/zone.rs`): difference constraints `x - y <= c`
over a procedure's values, so `i < n` is remembered as a relation and survives a
join. It was chosen over intervals with symbolic bounds because the check this
wave exists for, `a[i]` against a length `n` after `for (i = 0; i < n; i++)`,
needs the relation between two variables, which a non-relational domain cannot
hold. Lengths come from the heap: an allocation records its size symbolically
(`malloc(n)` is `n` bytes), so a pointer into it has a length a zone can compare
an index with.

Built: the zone domain, with the lattice laws and a widening that terminates.
Not built, in this order: (1) a zone alongside the scalar environment, updated by
loads, stores of `x`, `x ± c`, constants, and the guards of a `prune`; (2) sizes on
heap allocations, and a pointer's offset against them; (3) `array-bounds` and
`divide-by-zero` reading both, with the wave-2 summaries recording a relation to a
formal instead of a probe; (4) integer overflow, which wants the zone's bounds and
the type's width.

### Wave 4 — C++ object lifetime (**L**, **GI**)

| Checker | Infer origin |
|---|---|
| `use-after-lifetime` (RAII) | Pulse |
| `vector-invalidation`, iterator invalidation | Pulse |
| `unnecessary-copy`, `const-refable-param` | Pulse |
| `readonly-shared-ptr-param` | Pulse |
| `static-init-order-fiasco` | SIOF *(deprecated upstream)* |
| exception edges that carry the right state | — |

Frontend-heavy rather than domain-heavy, and the wave where C++ stops being a
rounding error: the corpus lowers at 61.5% today and every refusal is a
construct this wave adds.

Exception edges belong here because this is where they first have a producer.
`Edges::Exceptional` exists on both CFG views and is **wrong** as written — it
carries a node's post-state along the unwind edge, as if the whole block had
run before throwing. See `qed-absint/bug_summaries/002` for what fixing it
needs, including why `pre ⊔ post` is not the patch.

SIOF is the one item here that leans on **GI** rather than **L**, and it fits
the existing architecture unusually well — a per-artifact summary of what each
translation unit's initializers touch is exactly what the summary store is for.

### Waves 5–7 — the independent bets

These share no prerequisites with each other and can be ordered by appetite.

| Wave | Introduces | Checkers | Size |
|---|---|---|---|
| 5 | **AP**, **CC** | `racerd` (data races), `starvation` (deadlock) | largest — two new abstractions, neither started |
| 6 | **T** | Pulse-style taint | cheapest of the three, given **H** |
| 7 | **K** | `cost` / complexity, `purity`, `impurity`, `loop-hoisting` | most speculative in value for C and C++ |

Wave 7's last three exist only to serve cost — Infer built purity and impurity
as inputs to its cost analysis and deprecated all of them together. If cost
does not make the cut, they leave with it. That is different from InferBO and
SIOF, which are real defect classes that were subsumed rather than abandoned.

---

## 5. The critical path

`H → M3 → P → S → L` is essentially serial and covers five of the eight waves.
Everything parallelizable is either small (wave 0) or optional relative to the
milestone (waves 5–7).

So the schedule is dominated by **how fast the heap domain lands**, and the
second-order question is whether preconditions come before or after symbolic
values. This document says before, on the argument in wave 2. If that turns out
wrong, the place to record it is here.

---

## 6. Maintaining this document

A wave is done when its checkers have findings baselines and someone has read
them. When that happens, move the rows and say in the commit message what the
baselines showed — including if the answer was "nothing changed", which has
happened before and is information rather than failure.

When something here is subsumed by a better idea of our own, deprecate it in
place with the reason, the way Infer did to InferBO. A roadmap that only ever
grows is one nobody is reading.
