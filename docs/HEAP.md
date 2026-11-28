# The heap domain

Build-order step 7, roadmap wave 1, and the critical path: `H → M3 → P → S → L`
is essentially serial and five of the eight waves sit behind it.

This document is a **design note, not a decision**. It states a representation,
the reasons for each choice, and what each one gives up. Read it with the
papers in [§10](#10-the-reading-in-the-order-this-plan-wants-it); the places it
is most likely wrong are marked.

---

## 1. The posture: Pulse-X first

The original wave plan built a heap domain and then, in wave 2, added
preconditions on top to move `maybe-` findings from the callee that computes
them to the caller that causes them. This note takes a different entry point:

> **Build the heap as an under-approximating symbolic execution in the
> incorrectness-logic style from the first commit, rather than as a sound
> over-approximation that acquires a precondition mechanism later.**

The consequence is the argument for it. In incorrectness separation logic the
precondition is not a mechanism bolted onto the analysis — it is the *footprint*
the execution accumulates as it runs. Every time execution dereferences
something the current state has no edge for, it invents the edge and records it
in the precondition. By the time the procedure exits, the precondition is
finished. There is nothing left for a later wave to add.

So the choice is not "incorrectness instead of preconditions". It is
**preconditions in wave 1, obtained as a by-product, instead of in wave 2 as a
summary-shape change.** That directly attacks the standing embarrassment
recorded in the roadmap — `maybe-divide-by-zero` is complete for its class and
shipped off, because `100 / n` for an unconstrained parameter `n` is reported at
the division rather than at the caller passing zero.

### What it costs

Every wave-1 checker declares `Soundness::BoundedComplete`, not
`Soundness::Sound`. The existing variant already says exactly the right thing —
*"exhaustive up to some limit (disjunct count, unrolling depth), and silent
beyond it"* — so no new vocabulary is needed, but the trade is real: the
analysis stops claiming that silence means the property holds.

That is the right trade for a bug-finder and the wrong one for a verifier, and
QED already made this choice once. `Soundness` is per-checker precisely so both
can coexist.

### The thing people get wrong about incorrectness logic

"True positive by construction" is a claim about the **post**: every state the
analysis reaches is reachable by some real execution *of that procedure, from
that precondition*. It is not a claim that the precondition itself occurs.

A dereference of a parameter that some caller might pass null is a real bug in
the procedure's own terms and a false positive in the program's terms if no
caller ever does. This is the **latent versus manifest** distinction, and it is
not optional garnish on the design — it is what the guarantee actually says.
A latent finding is promoted to manifest only when a caller is found whose state
satisfies the precondition. Findings that never get promoted are not reported by
default.

---

## 2. The representation

### 2.1 One namespace for addresses and values

```rust
/// An abstract value: a symbolic unknown. Also an abstract address.
pub struct AbsVal(u32);
```

An `AbsVal` is a fresh symbolic variable — "some value we do not know". It is
*also* how addresses are named, and the conflation is deliberate.

The alternative is two newtypes, `AbsAddr` and `AbsVal`, with the type system
enforcing which is which. It does not survive contact with C. A value loaded out
of memory is routinely dereferenced again (`p->next->next`); a pointer stored
into a struct is a value in one line and an address in the next. Two newtypes
buy a conversion at every dereference and a coercion function that is total,
which is a type distinction that does not distinguish anything.

What names an address is **position**: an `AbsVal` on the left of an edge is
being used as an address. Nothing else marks it.

Interned as a `u32` per design rule 5. Allocation is per-procedure-analysis and
monotonic; two runs over the same `Procdesc` must number identically, which
rule 4 requires and which the summary cache depends on.

### 2.2 The memory graph and its edge labels

```rust
pub enum Access {
    /// `base.Struct.field` — from an address to the address of a field.
    Field(TypeName, Fieldname),
    /// `base[i]` — from an address to the address of an element.
    Index(AbsVal),
    /// `*base` — from an address to the value stored there.
    Deref,
}

pub type Edges  = imbl::HashMap<Access, AbsVal>;   // corrected; see §11
pub type Graph  = imbl::HashMap<AbsVal, Edges>;
```

*(This document first wrote these as `MapDomain`s. They cannot be: a
`MapDomain`'s value must be a `LatticeValue`, and there is no join of two
addresses. §11 has the argument.)*

Three labels, matching CLAUDE.md's sketch and the three address-forming
expressions the IR has (`Lfield`, `Lindex`, and a `Load` through a pointer).

The uniform rule is worth stating once, because everything else follows from it:

> **`Field` and `Index` edges go address → address. `Deref` edges go address →
> contents.**

So `x.f` is one `Field` edge from the address of `x` to the address of `x.f`,
and reading it follows a second, `Deref` edge. This is why there is no separate
"offset" concept and no mangled region names: `Lfield` stays symbolic in the IR
(CLAUDE.md, Level 1) exactly so the graph can keep field identity as an edge
label.

Three notes on the labels:

- **`Field` carries the `TypeName`, because `Exp::Lfield` does.** Dropping it
  would merge `struct a { int x; }` and `struct b { int x; }` at the same
  address, which is precisely the C idiom (a cast between layouts) where you
  most want them separate.
- **`Index(AbsVal)` is symbolic, not an integer.** Two indices name the same
  element iff the path condition cannot separate them. For v1, resolve only when
  both are known constants, and otherwise fall back to
  `MapDomain::weak_update` — which already exists and does the right thing.
- **`Deref` is an access, not a special case.** It keeps the graph one uniform
  map, and it is what lets an unknown pointer be given contents lazily by
  abduction (§5) instead of by a case in the transfer function.

`MapDomain` is HAMT-backed via `imbl` (design rule 6). These maps are cloned per
disjunct per instruction; a `BTreeMap` here is the standard way this gets slow.

### 2.3 The stack

```rust
pub type Stack = MapDomain<Place, AbsVal>;   // Place = Temp(Ident) | Var(Pvar)
```

Reuse `scalar::Place` rather than inventing a key. The two cases are read
differently and the IR says which is which:

| | binds to | because |
|---|---|---|
| `Var(p)` | the **address** of `p` | `Exp::Lvar(p)` denotes an address |
| `Temp(i)` | the **value** in `i` | `Exp::Var(i)` denotes an SSA value |

Evaluation is then three lines: `Lvar(p)` is `stack[Var(p)]`, `Var(i)` is
`stack[Temp(i)]`, `Lfield(b, tn, f)` is `graph[eval(b)][Field(tn, f)]`, and
`Load { exp }` is `graph[eval(exp)][Deref]`.

**This is what kills the escape pre-pass.** `domains/scalar.rs` does not track
any variable whose address is ever taken, and says plainly that this is not an
optimization — it is what makes the scalar domains sound with no alias analysis
at all. The heap graph *is* the alias analysis, so `int x; int *p = &x; *p = 1;`
becomes answerable for the first time. That is also the first test to write
(§8), because it is a one-line demonstration that the new domain buys something
the old one structurally could not.

### 2.4 The path condition

```rust
pub type PathCond<V> = InvertedMap<AbsVal, V>;    // V: ScalarValue
```

Reuse, not new work: instantiate the existing `ScalarValue` trait over `AbsVal`
keys instead of `Place` keys, with `IntervalSet<VALUE_BOUND>` as the value.

This is a larger win than it looks. `IntervalSet` was built so that `x != 0` is
representable as `[-∞,-1] ∪ [1,+∞]` rather than collapsing to ⊤ — and
"is this pointer possibly zero" is the entire null-dereference question. The
domain that made `divide-by-zero` work is the same domain that makes
`null-dereference` work, at zero additional cost.

`ScalarAnalysis` itself is not reusable — it is a transfer function keyed on
`Place`, with the escape pre-pass baked in. Only the `ScalarValue` trait and its
implementations transfer. Making `ScalarEnv` generic over its key is a small
refactor that would let more of it be shared; worth doing if it stays small, not
worth contorting for.

**Design rule 4 applies here and is the constraint to keep in view.** A solver
may eventually decide feasibility at `prune`, but `leq` and `join` run per node
per iteration and must stay cheap. Canonical representation inside the loop,
solver outside it.

### 2.5 Attributes, and the lattice they form

This is the part most easily got wrong, so it is stated in full.

```rust
pub enum AttrKey { Invalid, Allocated, Uninitialized, MustBeValid, Closed, /* … */ }

pub enum Attr {
    /// Dereferencing this is a bug. The reason is what makes the finding
    /// readable: freed here, went out of scope here, is the constant null.
    Invalid(Traced<Flat<InvalidReason>>),
    /// Fresh storage, not yet released. Carries what kind, so `memory-leak`
    /// and `resource-leak` are one mechanism.
    Allocated(Traced<Flat<AllocKind>>),
    Uninitialized(Traced<()>),
    /// An obligation, not a fact. See below.
    MustBeValid(Traced<()>),
}

pub type Attrs    = imbl::HashMap<AttrKey, Attr>;  // corrected; see §11
pub type AttrMap  = imbl::HashMap<AbsVal, Attrs>;
```

*(Also first written as `InvertedMap`s, and wrong for the same reason: `Attr`
is a sum type whose arms carry unrelated payloads, so a **total** `join` on it
would have to invent an answer for a cross-arm case that keying by discriminant
exists precisely to prevent. The reverse-inclusion reading below is still the
right one — it is the reading the merge will implement when something needs a
merge.)*

**Reverse inclusion, i.e. a must-reading.** An attribute records something that
*definitely* holds. Joining two paths must keep only what both agree on, so
`join` is intersection and the empty attribute set is the greatest element —
which is what `InvertedMap` means. A may-reading would let one path's `Invalid`
contaminate a path where the pointer is fine, and every leak checker built on it
would report on the branch that frees nothing.

**Keyed by discriminant, not a plain set — and this is the trap.** The obvious
encoding is `InvertedSet<Attr>`. It is wrong: `Invalid(freed at L1)` and
`Invalid(freed at L2)` are distinct set elements, so intersecting them yields
*neither*, and a pointer freed on both paths joins to "not invalid". Keying on
the discriminant and making the payload its own lattice gives the right answer —
`Flat<InvalidReason>` joins two different free sites to `Flat::Top`, which reads
as **"invalid, reason unknown"** rather than "valid". Weaker, and true.

**`MustBeValid` is an obligation, and lives in a different heap.** It is not a
fact about the current state; it is a demand on the caller. It is written into
the *precondition's* attribute map by abduction (§5), never into the post. The
type is the same in both maps; the reading comes from which map it is in. That
uniformity is what lets summary application be a single graph operation instead
of two.

### 2.6 Traces

Design rule 8, and the wrapper already exists. The granularity decision:

> **Traces attach to attributes, not to values.**

"Allocated here", "freed here", "assigned null here" are the events a report
needs. A trace on the `AbsVal` itself would accumulate every arithmetic step it
passed through, hit `MAX_EVENTS` on real code, and truncate away the two events
that mattered.

One interaction to know about: `Traced::leq` and `PartialEq` deliberately ignore
events, so two states differing only in provenance are the same lattice element,
and subsumption may discard the state with the better trace. Under
drop-not-join exploration (§4) this bites less than it would under joining, but
it is a real effect and `qed-absint`'s own docs call it out.

---

## 3. The state, assembled

```rust
pub struct HeapState<V: ScalarValue> {
    stack: Stack,
    graph: Graph,
    attrs: AttrMap,
    path:  PathCond<V>,
}

/// `Lifted` supplies the bottom. Neither `InvertedMap` has one, which is the
/// same reason both scalar domains are built this way.
pub type Heap<V> = Lifted<HeapState<V>>;
```

`HeapState` implements `LatticeValue` and not `AbstractDomain`, following the
established pattern in this crate.

> **Superseded by §4 of this document, and by the implementation.** A
> `LatticeValue` impl requires a `join`, which §4 goes on to argue should not be
> written until something needs one. `HeapState` therefore implements neither
> trait: `leq` is an inherent method, a refuted path is `None` out of
> `exec_instr`, and with no bottom to lift to, `Lifted` is not needed either.
> See §11.

**`leq` is the expensive one, and it is not structural equality.** Two states
can be identical up to a renaming of their `AbsVal`s, so the honest check is a
bisimulation: does there exist a substitution making one graph a sub-graph of
the other, consistent with the attributes and the path condition? Pulse does an
isomorphism check here and it is a known cost centre.

Recommendation: start with **canonical numbering** — number `AbsVal`s in a
deterministic traversal order from the stack roots, then compare structurally.
It is cheap, it is deterministic (rule 4), and it is *incomplete*: it will call
some equal states unequal, which costs iterations and never correctness. Upgrade
to a real isomorphism check only if the benchmark corpora say to.

`join` is the harder question, and §4 argues it is mostly not needed.

---

## 4. The strategy layer: why this is not a `Disjuncts`

`combinators::Disjuncts<D, MAX>` keeps alternatives apart and, at the bound,
**joins** the excess. Its documentation states the reason and, unusually, also
states the road not taken:

> *Dropping breaks `a ⊑ a ⊔ b`, so the result would not be a lattice at all,
> and the engine's termination and soundness both rest on that law.
> Under-approximate exploration is a different execution strategy rather than a
> different domain, and belongs at a layer where it can say so.*

Pulse-X drops. So this note is that layer arriving, and the existing combinator
should be left exactly as it is.

**The proposal: a second engine, `explore.rs`, sibling to `fixpoint.rs`.**

| | `fixpoint.rs` | `explore.rs` |
|---|---|---|
| iteration | WTO, widening at component heads | bounded unrolling, no widening |
| at the bound | join the excess | **drop** the excess |
| terminates because | widening on a finite-height lattice | both budgets are finite |
| yields | invariant map, `NodeId → (pre, post)` | a set of (pre, post) pairs at exit |
| soundness | over-approximate | under-approximate |

This is not a small addition, and it should be justified rather than assumed.
The justification is that the alternative is worse in a specific way: keeping
the heap inside `Disjuncts` means that at saturation the states are *joined*,
and a joined heap state is exactly where "every state here is reachable" stops
being true. The guarantee would hold on small procedures and quietly fail on
large ones, which is the failure mode that is hardest to notice and worst to
ship.

**A consequence worth welcoming: `join` on `HeapState` may not be needed at
all.** If the exploration engine never merges, the only remaining caller is the
driver's recursion fixpoint for non-trivial SCCs — and the `Checker` contract
already lets a checker whose summary is not a domain opt out and treat recursive
calls as unknown. Joining two memory graphs is genuinely hard and Infer avoided
it for years. **Do not implement `join` speculatively.** Implement `leq`, run
without a `join`, and let the first thing that actually needs one say what it
needs. An unexecuted path through the code is not evidence of anything —
`qed-absint/bug_summaries/002` was written about exactly that.

---

## 5. The summary, and why wave 2 folds into wave 1

```rust
pub struct HeapSummary<V: ScalarValue> {
    /// Bounded. Each is one way the procedure can run.
    disjuncts: SmallVec<[Spec<V>; 4]>,
    /// Whether the bound was hit, so a reader knows this is partial.
    truncated: bool,
}

pub struct Spec<V: ScalarValue> {
    pre:  HeapState<V>,
    post: HeapState<V>,
    outcome: Outcome,
}

pub enum Outcome {
    Ok,
    /// A bug on this path. Latent until a caller is found that satisfies
    /// `pre`; manifest once one is.
    Error { issue: IssueType, at: Loc },
    /// The procedure does not return on this path.
    ExitProgram,
}
```

### Abduction, in one paragraph

Execution proceeds over the post-state. When it needs an edge that is not there
— dereferencing a parameter, reading a field of something the caller passed —
it does two things: adds the edge to the current state so execution can
continue, and adds the *same* edge to the precondition, recording what the
caller must have supplied. When it dereferences a value with no `Allocated` or
`Invalid` attribute, it writes `MustBeValid` into the precondition's attribute
map. That is the whole mechanism. The precondition is finished when the
procedure exits.

This is why **P is not a separate wave under this plan**. The roadmap's wave 2
described preconditions as "a summary-shape change rather than a new analysis";
under ISL it is not even that, because the shape above is the only summary shape
the heap ever has.

Applying a summary at a call site is then the frame rule: find a substitution
matching `pre` against the caller's state, fail (drop the disjunct) if none
exists, and otherwise replace the matched portion with `post` and leave the rest
untouched. Reasoning about the callee without knowing the caller's heap is the
one idea the whole compositional line rests on, and it is why this scales.

### Where `topl` goes

Roadmap wave 2 also carried `topl` (typestate over user-supplied automata).
It does not fold in, and should stay a separate item: it needs
checker-declared options, the same infrastructure wave 0.5's
`annotation-reachability` is waiting on.

---

## 6. Budgets, determinism, and what a finding must say

Three budgets, all in deterministic units per rule 4 — never wall-clock, because
a wall-clock bound makes the same input produce different findings on a loaded
CI runner, which breaks the checked-in baselines and a summary cache explicitly
designed to move between machines.

| Budget | Unit | Reuse |
|---|---|---|
| paths per program point | disjunct count | `Effort` — 10 / 100 / 1000 |
| loop unrolling | iterations | new |
| pre/post pairs per summary | disjunct count | new, smaller than the above |

**Every budget that is hit must reach the finding.** `Approximation` has no
variant for this today, and the closest ones say something else:
`WidenedLoop` and `NonConvergent` are over-approximation artifacts, and this
engine does neither. Add one:

```rust
/// The bounded search gave up: disjuncts dropped, or a loop unrolled to its
/// limit. Findings past this point are still real; the *absence* of findings
/// no longer means anything.
SearchTruncated { budget: &'static str, at: Loc },
```

`Disjuncts::saturated()` already exists and its documentation anticipates
exactly this — *"worth reporting on a finding: past the bound this is an
ordinary single-state analysis again, and a reader deserves to know which they
are looking at."*

---

## 7. What this gives up

Stated now, so that none of it is a surprise later, and so a reader of a finding
knows the shape of what is missing.

- **Unions and type punning.** Keying `Field` on `(TypeName, Fieldname)` means
  writing through one union member and reading another is not modelled. This is
  the central subject of Miné (LCTES 2006) and is the strongest reason to read
  that paper before committing. A byte-offset overlay is the known fix and is
  substantially more machinery; deferring it is a real choice with a real cost.
- **Pointer arithmetic beyond `Lindex`.** `p + 1` where `p` is a `char *` walking
  a struct is invisible.
- **Arrays are element-wise or nothing.** No summarized "all elements" node in
  v1. Symbolic bounds are wave 3 (**S**), and `array-bounds` stays static-length
  until then.
- **Silence proves nothing.** The headline cost of the posture, and the reason
  every wave-1 checker carries `BoundedComplete`.
- **Recursion.** With no `join` on `HeapState` (§4), non-trivial SCCs are
  treated as unknown calls. Acceptable at first, and a real precision hole on
  recursive data-structure code — which is much of what the corpora contain.
- **Exception edges.** Still wrong, still `#[ignore]`d, still wave 4. Nothing
  here fixes them, and nothing here should try:
  `qed-absint/bug_summaries/002` records why `pre ⊔ post` is not the patch.

---

## 8. Build order, with the test that closes each step

Each step ends at something runnable. Tests are hand-authored textual IR, per
CLAUDE.md's testing rules — compiling C to test a domain is an integration test.

1. **Graph, stack, attributes, no calls.** `Load`/`Store`/`Lvar`/`Lfield`/
   `Lindex` only.
   *Closes when* `int x; int *p = &x; *p = 1; return x;` yields 1. The scalar
   domain cannot answer this at all, because its escape pre-pass drops `x`.
   ***Done.*** `crates/qed-absint/src/domains/heap/`, with
   `tests/heap.rs::a_store_through_a_pointer_reaches_the_variable` asserting
   both halves — the answer, and constant propagation's ⊤ beside it. `Prune`
   came along with it, because the path condition is not worth having without
   it and it is what shows the `LoadLinks` set of `domains::scalar` becoming
   unnecessary. See §11 for where the implementation corrected this document.
2. **`explore.rs`** — bounded exploration, drop at the budget, no summaries.
   *Closes when* a two-branch procedure keeps both states apart and the budget
   test shows states being dropped rather than joined.
   ***Done.*** `crates/qed-absint/src/explore.rs`, closed by
   `tests/explore.rs::a_two_branch_procedure_keeps_both_states_apart` and
   `::past_the_budget_states_are_dropped_not_joined`. See §11.
3. **Attributes plus the tier-3 intrinsics** `__qed_alloc` / `__qed_free`.
   *Closes when* `use-after-free` fires intraprocedurally, with a trace reading
   *allocated here → freed here → used here*. **First new defect class.**
   ***Done.*** `tests/heap_faults.rs::use_after_free_fires_with_the_trace_allocated_freed_used`
   at the domain, and `crates/qed-checkers/tests/heap.rs::use_after_free_is_reported_with_allocated_freed_used`
   at the checker, which asserts the trace step by step. The seven intrinsics
   and `models/libc.qed` landed here; see `MODELS.md` §7.
4. **Abduction and `HeapSummary`.** *Closes when* the same bug is found with the
   `free` and the use in different procedures, and the finding is labelled
   latent or manifest.
   ***Done.*** `tests/heap_faults.rs::the_same_bug_is_found_with_the_free_in_another_procedure`,
   `::a_callee_that_dereferences_its_parameter_is_latent_until_a_caller_passes_null`
   and `::a_demand_composes_through_a_caller_that_forwards_its_parameter` — the
   last being the point of abduction, that an obligation travels through a
   caller that merely forwards its parameter. A manifest finding names the
   callee and carries the callee's own account of where it dereferenced.
5. **The rest of wave 1**, in dependency order: `null-dereference` rebuilt
   (`MustBeValid` + `path.may_be(0)`), then `memory-leak` (an `Allocated`
   address unreachable from the stack at exit), `resource-leak` (the same
   mechanism, different `AllocKind`), `stack-address-escape` (needs the pre/post
   pair), `constant-address-dereference`, and `uninitialized` extended to fields.
   ***Done***, as one checker (`crates/qed-checkers/src/heap.rs`) with eight
   issue types; the must-null `null-deref` checker is retired.
6. **Baselines over `benchmarks/`, read by a person.** The roadmap's definition
   of a wave being done, and the only thing that turns any precision claim here
   into a measurement.
   ***Done.*** Read by hand across all seven corpora; `ROADMAP.md` wave 1 has
   the result. Reading them is what found nine of the corrections in §11.

Step 3 is the first point where the whole thing is worth having. Steps 1 and 2
should be judged on whether they get there, not on their own elegance.

### Where the code goes

```
crates/qed-absint/src/domains/heap/{mod,absval,graph,attrs,fault,summary}.rs
crates/qed-absint/src/explore.rs        sibling of fixpoint.rs
crates/qed-checkers/src/{use_after_free,memory_leak,resource_leak,…}.rs
models/libc.qed                          new; malloc, free, fopen, fclose
```

Model *loading* is built — tiers 1 and 2, with `crates/qed-cli/tests/model_loading.rs`
pinning precedence — but there is no `models/` tree and no intrinsics yet.
`docs/MODELS.md` says tier 3 waits deliberately,
so that `__qed_alloc`'s signature is a claim the heap domain actually makes
rather than a guess — step 3 is where that debt comes due, and the four
intrinsic names above are still a sketch, not a commitment.

---

## 9. Consequences for the roadmap

If this note is accepted, three rows move, and `docs/ROADMAP.md` §6 asks that
the reason be recorded rather than quietly edited in.

1. **Preconditions (P) move from wave 2 into wave 1**, as a by-product of
   abduction rather than a mechanism of their own (§5).
2. **Wave 2 shrinks to `topl`**, which is waiting on checker options — the same
   dependency as wave 0.5 — and might reasonably merge with it.
3. **The latent/manifest split arrives in wave 1**, which is what makes
   `maybe-divide-by-zero` and `maybe-array-bounds` candidates for
   `default_on: true`. Those are the roadmap's own standing example of a checker
   that is complete for its class and switched off.

Not to be edited in advance: the roadmap is a ledger, and rows move when the
work lands.

---

## 10. The reading, in the order this plan wants it

`docs/READING_LIST.md` orders the heap section for a *sound* heap domain, with
the pointer-analysis survey first and recency abstraction close behind. This
plan changes that order, and one entry can be deferred outright.

| | | why here |
|---|---|---|
| 1 | **Smaragdakis & Balatsouras**, *Pointer Analysis* (FnTPL 2015) | Skim, for vocabulary and to decline Andersen and Steensgaard **deliberately**. Both are whole-program points-to; this is compositional symbolic execution. Knowing why you are not building them is worth an afternoon, not a week. |
| 2 | **Reynolds**, *Separation Logic* (LICS 2002) | The assertions. |
| 3 | **O'Hearn, Reynolds & Yang**, *Local Reasoning…* (CSL 2001) | The frame rule — the one idea that makes §5's summary application legal. |
| 4 | **Berdine, Calcagno & O'Hearn**, *Symbolic Execution with Separation Logic* (APLAS 2005) | The algorithm rather than the logic. Closest to what §4's engine does. |
| 5 | **Calcagno, Distefano, O'Hearn & Yang**, *Bi-abduction* (POPL 2009 / JACM 2011) | Abduction, before the incorrectness papers, because they are stated against it. |
| 6 | **O'Hearn**, *Incorrectness Logic* (POPL 2020) | The guarantee, and its exact scope. |
| 7 | **Raad et al.**, *Incorrectness Separation Logic* (CAV 2020) | Where the `Invalid` attribute gets its formal meaning — a negative heap assertion, not an absence. Read §2.5 of this document alongside it. |
| 8 | **Le et al.**, *Finding Real Bugs in Big Programs with Incorrectness Logic* (OOPSLA 2022) | Pulse-X. What all of it looks like when it ships, including the budgets. |
| 9 | **Miné**, *Field-sensitive value analysis of embedded C…* (LCTES 2006) | Read **before committing to §2.2**. It is the case for a byte-offset overlay, and §7's first bullet is what declining it costs. |

**Deferred: Balakrishnan & Reps, *Recency-Abstraction* (SAS 2006).** The reading
list places it early, and under a sound design it belongs there — it is how
per-address attributes get strong updates instead of going immediately to ⊤.
Under-approximation gets strong updates a different way: every allocation
produces a *fresh* `AbsVal` and nothing is ever summarized, so every cell is a
singleton and every update is strong. That equivalence is worth understanding —
it is the deepest connection between the posture in §1 and the representation in
§2 — but it can be read when a sound variant is wanted, not before.

Also worth knowing while reading: **`docs/READING_LIST.md` § MOD/REF** is
already marked as subsumed by this domain. A heap summary is a pair of states;
the addresses reachable in the pre *are* REF, and those whose contents differ
between pre and post *are* MOD. There is nothing separate to build.

---

## 11. Corrections from the implementation

This document is a proposal, and §8 step 1 is the first of it to be built. What
building it changed, recorded here rather than edited in silently.

**1. The graph and the attribute maps are not lattice combinators.**

`MapDomain<K, V>` and `InvertedMap<K, V>` both require `V: LatticeValue`, and
neither an `AbsVal` nor an `Attr` is one. There is no join of two addresses, and
`Attr` is a sum type whose arms carry unrelated payloads, so a *total* join
would have to answer the cross-arm case that keying by discriminant exists to
prevent.

Three ways out, and the reason for the one taken:

| | |
|---|---|
| implement `LatticeValue for AbsVal` | Either a `panic!` the law tests would find, or an equality-only order that claims to be a lattice and is not. |
| `MapDomain<Access, Flat<AbsVal>>` | Honest, and buys a join §4 has decided not to have — at the cost of unwrapping a `Flat` at every dereference in the analysis. |
| **a plain `imbl` map** | Taken. HAMT-backed as rule 6 requires, and the ordering these need lives in `HeapState::leq`, which could not be pointwise in any case because it has to work up to a renaming of abstract values. |

Nothing about the *readings* in §2.2 and §2.5 changes. The graph is still
ordered by inclusion and the attribute map still by reverse inclusion; those are
statements about what `leq` does, and `leq` is written by hand.

**2. `HeapState` implements no lattice trait at all, and `Lifted` is unused.**

§3 and §4 disagreed, and §4 is right: `LatticeValue` requires `join`. The
resulting interface is stated at the top of `domains/heap/mod.rs`.

**3. `Flat<InvalidReason>` is kept, and `Traced<()>` needed a decision.**

The `Flat` payload survives, because it is a representation choice rather than a
speculative algorithm and it is what lets `Attr::leq` order "invalid, because it
was freed here" below "invalid, reason unknown". `Traced<()>` does not implement
`LatticeValue`, because `()` does not; rather than add a one-point lattice with
no other use, `Attr::leq` answers `true` for two `Uninitialized`s directly —
there is one inhabitant and nothing to be more specific about.

**4. `Allocated` and `MustBeValid` are absent, not declared-and-unwritten.**

Steps 3 and 4 add them along with the code that produces them. A variant nothing
writes is the same bet `bug_summaries/002` lost.

**5. What step 1 does *not* model, and what depends on it.**

A `Call` binds a fresh unconstrained value to its return temporary and does
nothing to memory. That is not a conservative approximation, it is no model at
all — steps 3 and 4 supply one, first for the allocation intrinsics and then for
arbitrary procedures via a summary. Until then **no checker should be wired to
this domain**, and none is.

---

**What step 2 decided, beyond the note.**

**6. Subsumption is not a budget.** A state covered by one already explored at
the same node (`HeapState::leq`) is skipped and counted in
`Exploration::subsumed`, and costs no `paths` budget. That is what ends a loop
whose state stops changing: the second arrival at the head carries more
constraints than the first and is covered by it, so a loop like `while (n != 0)`
finishes with `complete() == true`. A loop whose state changes every iteration —
a counter — is not covered, and only `unroll` stops it. The two tests that pin
this are `a_loop_whose_state_does_not_change_…` and
`a_counting_loop_is_unrolled_…`.

**7. Silence is visible, and loops make it common.** A counting loop to 100
under `unroll = 3` reaches no exit at all: every path was cut first, and the
only evidence is `Exploration::truncations`. That is the posture working as
§7 says, and it is why a checker must carry the truncations into its findings
(`Approximation::SearchTruncated`, §6) rather than treat an empty result as a
clean one. The variant itself is added in step 3, with the first checker that
needs it.

**8. Budgets are runtime values.** `Budgets { paths, unroll }`, defaulting to
`Effort::Low` and three visits, not const generics like `Disjunctive`'s bound.
No path yet carries `--effort` from the command line to a checker, since
`Checker::analyze` takes no configuration (`CLI.md` §4 is unbuilt); checkers
use `Budgets::default()` until it does.

**9. The heap's `assume` shared the scalar domain's gap.** A bare `prune c`
checked the value and recorded nothing. Fixed the same way, with a test in
`tests/explore.rs`; see `qed-absint/bug_summaries/003`.

---

**What steps 3–6 decided, beyond the note.** Numbered on from above.

**10. The domain reports faults; checkers only name them.** `HeapAnalysis::step`
returns the successor states *and* the bugs found on the way (`Fault`). A fatal
fault ends the path in the domain, not in a checker, because a path that has
faulted must not continue whether or not anyone is listening — a second
dereference after a null one is not a second bug. Uninitialized reads are the
non-fatal kind. A checker decides the issue type, the wording and the trace.

**11. A summary is plain data in a canonical numbering.** Not a `HeapState`:
a summary outlives the run and must compare equal when nothing changed, so that
"did this change?" is answerable. Values are renumbered by a deterministic walk
from the inputs, labels are strings (an interned id means nothing in the next
run), and every list has a fixed order. The same procedure analyzed twice gives
the same bytes (`summaries_are_the_same_across_independent_runs`). Applying a
summary is the frame rule by substitution — match the inputs, check the
obligations, write the postcondition — and is in `summary.rs`.

**12. An obligation is not a range.** Dereferencing something the caller
supplied records `MustBeValid`, and *not* `!= 0` in the spec's precondition. If
non-nullness were a range, a caller passing literal null would find the spec
inapplicable and the bug would vanish; as an obligation, the caller meets it
and the bug is found at the call. The implied non-nullness is kept separately
(`dereferenced`) and used only to refute: after a pointer is followed, a path
that makes it null is infeasible. This one distinction is the difference
between a summary that describes the program and one that describes runs that
cannot happen — *dereference, then null-check* is everywhere in C, and the
first version of this reported every caller of every such function.

**13. Narrowing a followed pointer to null is refuted everywhere it can occur:**
a `prune`, *and* applying a callee's precondition. The second was missed and was
the second source of the same false positive.

**14. Types are how pointers are told from integers.** `BinOp` is untyped, so
`p + 8` and `n + 8` look the same. The IR types every load, store, cast and
call result, so those mark values as pointers; pointer arithmetic then produces
a fresh value, non-null if its base was, linked back to the base by an `Origin`
edge. Without the link, `s = sh + hdrlen; return s;` — every length-prefixed
buffer — leaks `sh`. With it, reachability, use-after-free and release all see
through the offset. A release of a derived pointer releases what it came from.

**15. A comparison remembers what it compared.** `if (a == NULL || b == NULL)`
is lowered by storing each comparison into a boolean and testing the boolean.
Without the link the test narrows the boolean and nothing else, and the guard on
`b` never reaches the path condition. This is `domains::scalar`'s `LoadLinks`,
for the heap's values.

**16. A narrowing cast keeps a value that fits.** `return false;` is the cast of
`0` to a one-bit type. Discarding what is known of it made a callee's null case
return "unknown", indistinguishable from its other cases.

**17. Storage kept at a symbolic index counts as escaped.** Two symbolic indices
are never unified, so `a[n] = malloc()` followed by `free(a[i])` in a cleanup
loop cannot be matched. Reporting a leak there would be an error of our own
making; treating the allocation as reachable costs a missed leak instead. This
is §7's "arrays are element-wise or nothing", with its consequence for leaks
stated.

**18. An unknown call forgets what it could have written** — the contents of
everything reachable from its arguments and every global — and the allocations
among them are no longer reported as leaked, since it may have stored or freed
them. This replaces MOD/REF, as `ROADMAP.md` §3 argued it would.

**19. `free(p)` of a maybe-null `p` is two paths.** The null one does nothing;
the other carries the obligation. Otherwise every caller that might pass the
null `free` is defined to accept is accused of passing it.

**20. A failed allocation is a path, and is classified.** `__qed_alloc` forks
into granted and refused, so an unchecked `malloc` is a null dereference on the
refused path. A null on a path where an allocation failed — including one that
arrives as a literal `NULL` returned by a callee when `malloc` failed — is
reported as `unchecked-allocation`, a separate issue type, so a codebase whose
allocator aborts can switch it off without losing a null that is the program's
own. Each spec carries whether it describes such a path, because the failed
allocation itself is not reachable from anything a caller sees. Where a site is
reached both with and without a failure, the report is the one without: it is
the stronger claim.

**21. A checker must not rewrite an identical summary.** The driver decides a
recursive component has stabilized by whether anything was *written* in a round.
The first version wrote every time, so cJSON's `parse_value` / `parse_object` /
`parse_array` iterated to the round cap — forty-odd re-analyses of procedures
taking a second each, 58 s against 10 s. Compare, then write.

**22. Subsumption compares cached canonical forms.** Canonicalizing is the
expensive half of `leq`. At a hundred paths per node, canonicalizing both sides
of every comparison was the whole cost; each state is now canonicalized once.

**23. The exploration budget is `High` for this checker.** Every allocation
forks and so does every branch; ten alternatives at a join is exhausted by a
function with four allocations. The bound counts steps, never time (rule 4), so
raising it changes the answer identically everywhere. Truncations reach the
finding as `Approximation::SearchTruncated`.

**24. `return &local` is evaluated before the scope ends.** It is lowered as
`exit_scope; ret &x`, and evaluating `&x` after the scope ended names a fresh
cell rather than the one just invalidated, so the dangling address was
invisible. The exploration engine evaluates the return expression before the
node's trailing scope metadata runs.


**25. A literal used as a pointer is its own value, and a call that does not
return ends the path.** Found by the Juliet suite (`benchmarks/juliet/`), not by
the corpora. Pointer-ness is a mark on a value and a literal is shared by every
expression that computes it, so `NULL` anywhere in a procedure made every integer
`0` in it a pointer. `HeapAnalysis::as_pointer` gives a literal used as a pointer a
value of its own; `qed-absint/bug_summaries/006`. Correct arithmetic made item 7
bite: a `for (i = 0; i < 100; i++)` initialization loop is exactly 100 iterations
and `unroll` is 3, so nothing after one is reached. Juliet's CWE416 recall went from
118 of 138 to 58 on fixing it. That is now the largest known recall loss, and the
next decision in this document (`benchmarks/juliet/README.md`, item 1).

**26. A counted loop is left by summary, and the finding says so.** The decision
item 25 asked for. `qed-absint::loops` recognizes a loop whose guard compares a
local with a constant and whose body steps it by a constant (`for (i = 0; i < 100;
i++)`, `i <= n`, counting down, `!=` when the step lands on it). When a path
arrives at such a head past `unroll`, `HeapAnalysis::leave_loop` sets the counter
to the value at which the guard fails and forgets what the body writes, and the
path continues from there. The guard's own `prune`s then do the rest: the body's
refutes, the exit's holds. Juliet's CWE416 recall is back to 118 of 138 with no
new false positive, and the pinned corpora's findings baselines are unchanged.

This is the first place the engine stops being under-approximate. A path through a
summarized loop is not one real execution: the body's stores became "something was
stored here". Three things keep that honest.

- It is recorded. `Exploration::summarized` counts the paths that left each loop
  this way, as `truncations` counts cuts, and the checker attaches
  `Approximation::WidenedLoop` to every finding of a procedure that did it. A
  finding that never crossed a summarized loop is as real as before.
- It refuses what it cannot name. A body that calls anything or stores through
  an address the loop changes (`*p++ = x`) is not summarized, and the path is cut
  as before. So is a counter that is not a known constant, and a forgotten
  variable that holds or reaches a pointer: dropping the only reference to an
  allocation would invent a leak, and an alias would read a stale cell.
- It forgets by name. A direct write (`a[i] = x`) forgets the variable; a write
  through an unchanging pointer (`p[i] = x`) forgets what `p` points to, which
  every alias shares because the graph is keyed by value. Both are marked written,
  so the array does not read as uninitialized afterwards.

A loop that runs at most `unroll` times is simply run, exactly, and a head arrived
at with the counter already past its bound is not counted against the budget (the
final guard test used to cost one visit, so a three-iteration loop was cut).

**Open.** A pointer to an element taken *before* the loop still sees the old cell.
A procedure's `HeapSummary` is built from exits that may have crossed a summarized
loop, and `bug_summaries/004` is the warning about summaries that describe runs
that cannot happen; nothing here has been seen to cause one, but nothing rules it
out. Loops with a `break` or `return` inside, symbolic bounds and pointer-valued
bodies are still cut. The recognition lives in `qed-absint`, not the heap domain,
so a fixpoint domain can widen to the exit value instead of to infinity.

**27. A global that never changes is its initializer.** Item 2 of the Juliet
worklist. `static const int STATIC_CONST_FALSE = 0;` and Juliet's `static int
staticTrue = 1;` ("not defined as const, but never assigned any other value")
made `if (X)` fork, and the dead arm's defect was reported. The IR now carries a
global's integer initializer, `const`, and internal linkage (`docs/IR.md`), and
`qed_ir::global_constants` decides which are fixed across the program: `const` with
an initializer; or internal and neither written nor address-escaped in its own
module. The CLI hands the result to the checkers through `SummaryStore`, and
`HeapAnalysis::with_constants` makes the first read of such a global the literal.
The edge is put in the state without being demanded in the precondition, since the
caller supplied nothing. An unmodelled call no longer forgets it: that was why the
first attempt moved nothing, and `printLine`-style calls are everywhere.

Juliet: good-function findings 194 -> 166, recall unchanged. The pinned corpora's
findings are unchanged. **Open:** an external non-const global such as `globalTrue`
is never assumed constant, correctly, and stays a false-positive source until a
whole-artifact "never written" analysis exists.

**Follow-up: the scalar half reads them too, and many units can share a name.**
`ScalarAnalysis::with_constants` gives the `uninitialized` checker the same table
(a load of a constant global is its literal, so `if (STATIC_CONST_FALSE)` refutes
the dead arm). That alone moved CWE457 only 57 -> 48, and the reason was the table:
it dropped any `static` name declared in more than one module, and a Juliet artifact
is hundreds of units each defining `STATIC_CONST_TRUE`, so *both* analyses had been
seeing almost none of them. The rule is now that a name is kept when every
declaration is a fixed, initialized one agreeing on the value, and dropped when any
is not (written, a different value, an `extern` of the same name). Juliet
good-function findings 166 -> 83 (CWE401 101 -> 51, CWE457 57 -> 28, CWE775 8 -> 4),
recall unchanged, corpora unchanged.

**28. A summary finds the caller's array element.** A sink that frees `arr[2]`
released nothing in its caller, because the summary's index was a literal the
callee made and so carried no precondition range, and applying the spec looked the
edge up before the index had a value (`qed-absint/bug_summaries/007`). Fixed in the
summarizer (an index that labels an edge is stated on both sides) and the applier
(ranges before edges; postcondition indices resolve against the caller's). Juliet
flow variant 66: recall 1253 -> 1265, good-function findings 83 -> 69.

**29. A structure passed by value.** Fields live on addresses, so a callee's reads of
its by-value parameter hang off the formal's own cell, which a summary does not
export, and the caller's `myStruct.structFirst` was never seen to be freed (Juliet
variant 67). Reading a structure whole now gives a fresh value with a `Copy` edge back
to the cell it was read from. Applying a summary whose precondition has `Field` edges
on a formal's cell matches them against that source; the callee's writes to its copy
are not exported, since the postcondition is rooted in the formal's value. `Copy` is
deliberately *not* ownership: reachability, escape and summaries never follow it. My
first attempt used `Origin`, and `global_error = local_error` in cJSON became a
`stack-address-escape` (the corpora baseline caught it). Juliet: recall 1265 -> 1277,
good-function findings 69 -> 55. **Open:** a by-value struct handed to a call with no
summary does not carry the pointers in its fields as escaped (as before).

**30. A callee that always returns one value.** `if (globalReturnsTrue())` forked
the scalar half of `uninitialized`, and the dead arm's missing assignment was
reported. `scalar::return_constant` runs the scalar analysis over a procedure and
answers the one integer every reachable `ret` returns (`return 1;`, `return
STATIC_CONST_TRUE;`); `scalar::return_constants` does it for an artifact, dropping a
name whose definitions disagree. The CLI hands the table to the checkers through
`SummaryStore::set_return_constants`, and `ScalarAnalysis::with_return_constants`
reads a call to such a procedure as the constant. Only `uninitialized` is wired:
`constant-condition` would start reporting `if (STATIC_CONST_TRUE)`, which wants a
decision of its own. Juliet: good-function findings 55 -> 37 (CWE457 28 -> 10),
recall and corpora unchanged. **Open:** a callee whose result flows from another
call is unknown; that wants the latent/manifest treatment, which is not built.

**31. An external global nothing writes, under `--whole-program`.** `int globalTrue =
1;` is not `const` and not `static`, so another unit could write it, and the table
rightly left it out. Whether anything can is a fact about the *build*, not the code,
so it is a flag: `qed analyze --whole-program` says each artifact is the whole
program, and `qed_ir::global_constants_in(modules, true)` then also fixes an
initialized non-`static` global that no module writes or lets escape (a write in
*any* unit defeats it). The assumption is not hidden: every finding in such a run
carries `Approximation::AssumedWholeProgram`, and the flag is part of the summary
cache's identity, so a cache written without it does not answer with it. Juliet runs
with the flag, and defines `globalTrue/False/Five` in `models/support.qed` because
`io.c` cannot be lowered. Good-function findings 37 -> 0, recall unchanged, corpora
unchanged (they are not run with it). *Was open, fixed in 32:* a change to a global's
initializer in another file did not invalidate a cached summary that read it.

**32. An approximation belongs to a path, not to a procedure.** The checker used to
attach every approximation of a procedure to every finding in it, so a null
dereference before a summarized loop was labelled as resting on the loop, and the
opposite failure was invisible: a finding built from a *callee's* spec that had
left a loop by summary carried nothing, because `HeapSummary` recorded only
`truncated`. Now `HeapState` carries `crossed`, a set of `Crossing`s (`Loop(head)`
when a counted loop is left by summary, `Callee(name)` when a call applies a spec
that was itself abstracted). Each `Located` fault and each `Exit` reads the set of
the path it was found on; `Spec::abstracted` carries it across a call (serde
default, so it is one more field on the wire, and a cache from another build is
discarded as before). A finding that crossed anything is `Soundness::Heuristic`
instead of `BoundedComplete` — the claim "this is a path that exists" is withdrawn
for it, per finding — and lists `WidenedLoop` / `AbstractedCallee`. Two tie-breaks
keep the stronger claim: the site reported is the one reached without crossing
(for faults and for leaks), and exploration does not subsume a clean state under a
prior one that crossed something. `Located::crossed` and `HeapState::crossed` are
not part of what a state means, so `leq_canonical` ignores them. Juliet 1277/2792,
0 good-function findings, and the benchmark findings are unchanged: this relabels,
it does not add or remove findings. **Also fixed here:** the cache scope is now
`artifact#digest-of-global-constants`, so a changed initializer in another file is a
different scope (the return-constants table is deliberately not in the digest: only
`uninitialized` reads it, and it leaves no summary). **Open:** `uninitialized`,
`divide-by-zero` and `missing_return` still attach their approximations per
procedure; they have no summaries to carry, so only the first half applies to them.
