# 0 — What you need to know first

Less than you would expect for the first few checkers, and the hard part turns
out not to be the theory.

This page is a map: what to learn, in what order, and which parts you can skip
until you need them. The tutorials that follow assume only [Tier 0](#tier-0--
enough-to-write-your-first-checker).

---

## Tier 0 — enough to write your first checker

Four ideas. Liveness, dead-store, and unused-parameter need nothing beyond
them, and all four are written up against this codebase already.

| Idea | Why it matters here | Where |
|---|---|---|
| Partial orders and lattices: `⊑ ⊔ ⊓ ⊥ ⊤` | It *is* the `AbstractDomain` trait | [`docs/LATTICES.md`](../docs/LATTICES.md) §1 |
| **Up the order means less precise** | Every design decision follows from this | [`01-writing-a-domain.md`](01-writing-a-domain.md) §1 |
| Gen/kill dataflow over a CFG | Liveness, reaching definitions, available expressions | [`02-writing-a-checker.md`](02-writing-a-checker.md) §5, and [`docs/LATTICES.md`](../docs/LATTICES.md) §9 for the same thing written as equations |
| Forward vs. backward; what a merge costs | Choosing a CFG view; why joins lose information | [`docs/LATTICES.md`](../docs/LATTICES.md) §4 |

This is classical dataflow analysis — Dragon Book chapter 9 territory — and not
yet abstract interpretation. **The test:** if you can say why liveness is a
*may* analysis and available-expressions is a *must* analysis, and what that
implies about which direction the join goes, you can write checkers in this
framework today.

## Tier 1 — designing a domain that is not a set of variables

This is where abstract interpretation proper starts, and where you need it is
the moment your domain stops being "a set of things that are true".

- **Galois connections** — the `α`/`γ` pair relating the concrete and abstract
  worlds. This is the formal core, and it turns *"is my domain sound?"* from a
  feeling into a question with an answer.
- **The soundness condition.** For a concrete transfer `F` and its abstract
  counterpart `F#`:

  ```
  γ(F#(a))  ⊇  F(γ(a))
  ```

  Everything the real program can do must be inside what the abstract answer
  admits. When you are unsure whether an approximation is legal, this is the
  inequality to check.
- **Monotonicity**, and why a non-monotone transfer function breaks the whole
  edifice — iteration stops converging to anything meaningful.
- **Fixpoints** — Knaster–Tarski says a least fixpoint exists; Kleene iteration
  is how you find it by climbing from `⊥`.
- **Widening and narrowing**, and specifically that **widening is not
  monotone**. That is why *where* you apply it changes the answer, and why the
  engine widens only at loop heads in weak topological order rather than
  wherever it happens to be.
- **Lattice height** and its relationship to termination.

[`docs/FIXPOINT.md`](../docs/FIXPOINT.md) covers the iteration machinery
thoroughly. The Galois-connection half is deliberately not in these docs — it
is the one part worth learning from the literature rather than from us.

## Tier 2 — the heap

A different literature, and genuinely harder. Needed for use-after-free, leaks,
and a null-dereference checker that can see through a pointer; see build-order
step 7 in [`CLAUDE.md`](../CLAUDE.md).

> **The design is no longer open, and the reading order changed with it.**
> [`docs/HEAP.md`](../docs/HEAP.md) is the note QED is building to, and its §10
> supersedes the ordering below. The posture chosen is *under-approximating*
> symbolic execution in the incorrectness-logic style — every reported state is
> reachable by some real execution, and silence proves nothing — which reorders
> what is worth reading and lets one entry be skipped outright. Read that
> section before starting on this tier.

- **Points-to analysis** — Andersen (inclusion-based, precise, slower) vs.
  Steensgaard (unification-based, coarse, near-linear). The precision/scale
  trade in its purest form.
- **Shape analysis** — how to represent an unbounded heap in bounded space.
  *Summarization* folds a list into a single abstract node; *materialization*
  unfolds it again when the program touches an element. Getting that pair right
  is most of the work — *for a sound domain*. Under-approximation gets out of
  half of it: every allocation is fresh and nothing is ever summarized, so every
  cell is a singleton and every update is a strong update. That equivalence is
  the deepest link between the posture and the representation, and it is why
  `docs/HEAP.md` defers recency abstraction rather than reading it early.
- **Separation logic** — the frame rule is what makes heap reasoning
  *compositional*, which is to say summary-based rather than whole-program. QED
  is built around summaries, so this is the relevant flavour.
- **Bi-abduction** — inferring a procedure's precondition rather than requiring
  one. This is what lets an analyzer start anywhere in a codebase instead of
  needing `main`.

If you read one paper before working on QED's heap domain, make it the
bi-abduction one. It is the closest existing work to what this platform is
shaped for, and under the chosen posture it is not a later refinement but the
mechanism itself: the precondition is not bolted on afterwards, it is the
footprint the execution accumulates as it runs.

## Tier 3 — precision and scale, when you actually need them

Skip until a real analysis is imprecise or slow in a way you have measured.

- **Relational domains** — octagons, polyhedra. Track relationships *between*
  variables rather than one fact per variable.
- **Trace partitioning** — deliberately keeping paths apart instead of joining,
  where joining would destroy the answer.
- **Disjunctive completion** — the `Disjuncts<D, MAX>` idea: a bounded set of
  abstract states instead of one merged one.
- **IFDS / IDE and the tabulation algorithm** — a different interprocedural
  framework that solves distributive problems exactly. Worth recognising so you
  know when a problem fits it; not needed to use summaries.

---

## Reading, shortest path first

| Source | Use it for |
|---|---|
| **Rival & Yi**, *Introduction to Static Analysis: An Abstract Interpretation Perspective* (MIT Press, 2020) | The single best starting book. Modern, readable, written by practitioners. **Start here.** |
| **Møller & Schwartzbach**, *Static Program Analysis* (Aarhus lecture notes, free online) | Excellent free alternative. Shorter and more hands-on. |
| **Nielson, Nielson & Hankin**, *Principles of Program Analysis* (1999) | The thorough reference. Dense; look things up in it rather than learning from it. |
| **Aho, Lam, Sethi & Ullman**, *Compilers* ch. 9 | Classical dataflow, which is all Tier 0 needs. |
| Cousot & Cousot, *Abstract interpretation: a unified lattice model…* (POPL 1977) | The founding paper. Read it after a textbook, not before. |
| Cousot & Cousot, *Comparing the Galois connection and widening/narrowing approaches* (1992) | Where widening and narrowing are set out properly. |
| Bourdoncle, *Efficient chaotic iteration strategies with widenings* (1993) | Already the basis of [`docs/FIXPOINT.md`](../docs/FIXPOINT.md). |
| Calcagno, Distefano, O'Hearn & Yang, *Compositional shape analysis by means of bi-abduction* (POPL 2009) | Read before designing the heap domain. |
| Sagiv, Reps & Wilhelm, *Parametric shape analysis via 3-valued logic* (2002) | The other main shape-analysis tradition. |
| Miné, *The octagon abstract domain* (2006) | The relational domain with a usable cost. |
| Reps, Horwitz & Sagiv, *Precise interprocedural dataflow analysis via graph reachability* (POPL 1995) | IFDS. |
| Blanchet et al., *A static analyzer for large safety-critical software* (PLDI 2003) | Astrée. The best case study in making an analyzer *usable* rather than merely correct. |

---

## What no textbook will tell you about QED

Three conventions specific to this codebase. Each has already cost someone
time, and each is recorded in a `bug_summaries/` folder.

**`is_bottom` means "unreachable", not "least element of the lattice".** The
fixpoint engine short-circuits on it: it stops walking a node and skips the
predecessor. A textbook-correct `FiniteSet` is therefore wrong as a top-level
domain, because the empty set is an ordinary reachable state for a
may-analysis. Wrap it in `Lifted`. See
[`qed-absint/bug_summaries/001`](../crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md)
— and note the property tests could not catch it, because `FiniteSet` satisfies
every lattice law. The defect was in what the *engine* reads into `is_bottom`.

**Conditions are instructions, not edge labels.** There is no branch
instruction: a conditional is a non-deterministic jump to several successors,
each of which opens with a `prune`. Refuting a path is `exec_instr` returning
bottom. Most textbook presentations put conditions on edges, so this reads
oddly at first. [`02-writing-a-checker.md`](02-writing-a-checker.md) §6.

**`Ident` and `Pvar` are different namespaces.** An `Ident` is an SSA temporary
with no address; a `Pvar` is a program variable that has one. Conflating them
is the classic first mistake, and the IR keeps them apart precisely so a
checker cannot make it by accident.

---

## The half that is not theory at all

Worth saying plainly: after the first couple of checkers, most of what
separates a good one from a bad one has nothing to do with lattices.

**False-positive discipline.** A checker at 30% precision gets switched off,
and it takes the checkers next to it down with it. Reporting only *definite*
nulls rather than *possible* ones — as `null-deref` does — is a product
decision, not a soundness one. Being sound does not oblige you to report
everything you are entitled to.

**Knowing the frontend's lowering.** Half your debugging will be *"why does the
IR look like that?"* rather than *"why does my domain say that?"*. Learn to
read the textual IR fluently, and reach for the trace log early:

```bash
QED_LOG=qed_absint::fixpoint=trace qed analyze file.qed
```

**Trace quality.** "Null here" is not actionable; "assigned here → passed here
→ dereferenced here" is a fix. That is engineering, not theory, and it is why
[`CLAUDE.md`](../CLAUDE.md) rule 8 threads provenance from the start rather than
reconstructing it at report time.

**Choosing the bug class.** The best checkers target defects that are common,
cheap to detect, and expensive to miss. That judgement is worth more than any
amount of domain sophistication applied to a bug nobody writes.

---

## Next

[Tutorial 1 — Writing a domain](01-writing-a-domain.md).
