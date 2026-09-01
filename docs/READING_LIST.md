# Reading list

Ordered by when you will want it, not by how the field is usually taught. The
tiers match [`tutorials/00-background.md`](../tutorials/00-background.md); this
is the same map with the actual references and a note on what each is *for*.

Work through [`crates/qed-exercises/`](../crates/qed-exercises) alongside it —
the theory lands faster with something concrete to hang it on.

---

## Start here

| | |
|---|---|
| **Rival & Yi**, *Introduction to Static Analysis: An Abstract Interpretation Perspective* (MIT Press, 2020) | The single best starting book. Modern, readable, written by people who ship analyzers. If you read one thing, this. |
| **Møller & Schwartzbach**, *Static Program Analysis* (Aarhus lecture notes, free) | Shorter, more hands-on, and free. A good alternative or a warm-up. |
| **Aho, Lam, Sethi & Ullman**, *Compilers*, ch. 9 | Classical dataflow. Everything exercises 1–3 need, and no abstract interpretation at all. |

## When a domain stops being a set — the theory proper

| | |
|---|---|
| **Cousot & Cousot**, *Abstract Interpretation: A Unified Lattice Model…*, POPL 1977 | The founding paper. Read it **after** a textbook, not before. |
| **Cousot & Cousot**, *Systematic Design of Program Analysis Frameworks*, POPL 1979 | Galois connections set out properly. |
| **Cousot & Cousot**, *Comparing the Galois Connection and Widening/Narrowing Approaches*, PLILP 1992 | Why widening is a technique rather than a hack. |
| **Kildall**, *A Unified Approach to Global Program Optimization*, POPL 1973 | The **distributive** framework, where MFP = MOP. Liveness lives here. |
| **Kam & Ullman**, *Monotone Data Flow Analysis Frameworks*, Acta Informatica 1977 | What survives when distributivity is dropped. Intervals live here — exercises 5 and 6. |
| **Bourdoncle**, *Efficient Chaotic Iteration Strategies with Widenings*, 1993 | Already implemented in `qed-absint/src/wto.rs`. Read it when you want to know why the engine iterates the way it does. |

## Domains worth knowing

| | |
|---|---|
| **Cousot & Halbwachs**, *Automatic Discovery of Linear Restraints…*, POPL 1978 | Polyhedra. The fully relational end of the spectrum. |
| **Miné**, *The Octagon Abstract Domain*, HOSC 2006 | Relational, and affordable. Read it **after exercise 6**, when you have felt why intervals are not enough for array bounds. |
| **Mauborgne & Rival**, *Trace Partitioning in Abstract Interpretation Based Static Analyzers*, ESOP 2005 | Deliberately not joining, where joining destroys the answer. |

## Interprocedural

| | |
|---|---|
| **Cousot & Cousot**, *Static Determination of Dynamic Properties of Recursive Procedures*, 1977 | The origin of summary-based interprocedural analysis — what `qed-summaries` implements. |
| **Reps, Horwitz & Sagiv**, *Precise Interprocedural Dataflow Analysis via Graph Reachability*, POPL 1995 | IFDS. Worth recognising so you know when a problem fits it. |
| **Sagiv, Reps & Horwitz**, *Precise Interprocedural Dataflow Analysis with Applications to Constant Propagation*, TCS 1996 | IDE, the generalisation. |

## The heap domain

Build-order step 7, and the thing everything about pointers waits on.

> **Superseded as an ordering by [`docs/HEAP.md`](HEAP.md) §10.** This section
> was written for a *sound* heap domain, and QED is building an
> under-approximating one in the incorrectness-logic style. That changes the
> order — the separation-logic and incorrectness lineage comes early rather
> than late — and lets one entry below be skipped: **Balakrishnan & Reps** is
> deferred outright, because under-approximation gets strong updates for free.
> Every allocation is fresh and nothing is summarized, so every cell is a
> singleton and every update is already strong.
>
> The entries here are still the right entries. Take the ordering from
> `docs/HEAP.md` §10 and use this section for what each one is *for*.

**Start with the survey.** Picking the wrong representation here costs months,
and the survey is what stops you doing it.

| | |
|---|---|
| **Smaragdakis & Balatsouras**, *Pointer Analysis*, FnTPL 2015 | The map of the whole space. Read before anything else in this section. |

### The memory model — closest to what QED needs

| | |
|---|---|
| **Miné**, *Field-sensitive value analysis of embedded C programs with union types and pointer arithmetic*, LCTES 2006 | Directly on point: embedded C, unions, pointer arithmetic. The nearest thing in the literature to the model QED wants. |
| **Cousot et al.**, *The ASTRÉE Analyzer*, ESOP 2005 | What being sound on real embedded code actually costs. |
| **Balakrishnan & Reps**, *Recency-Abstraction for Heap-Allocated Storage*, SAS 2006 | How to get **strong updates** on heap cells — for a *sound* domain, where summarization has already merged them. **Deferred**, per `docs/HEAP.md` §10: under-approximation summarizes nothing, so every update is strong already. Worth reading when a sound variant is wanted, and not before. |

### Points-to, for scale

| | |
|---|---|
| **Andersen**, *Program Analysis and Specialization for the C Programming Language* (thesis, 1994) | Inclusion-based. Precise, cubic. |
| **Steensgaard**, *Points-to Analysis in Almost Linear Time*, POPL 1996 | Unification-based. Coarse, near-linear. |

Know both: the tradeoff between them is the main design axis, not a detail.

### Separation logic — the Infer lineage

| | |
|---|---|
| **Reynolds**, *Separation Logic: A Logic for Shared Mutable Data Structures*, LICS 2002 | The foundational paper. |
| **O'Hearn, Reynolds & Yang**, *Local Reasoning about Programs that Alter Data Structures*, CSL 2001 | The frame rule, which is *the* idea — reasoning about a procedure without knowing the rest of the heap. |
| **Berdine, Calcagno & O'Hearn**, *Symbolic Execution with Separation Logic*, APLAS 2005 | The algorithm rather than the logic. |
| **Distefano, O'Hearn & Yang**, *A Local Shape Analysis Based on Separation Logic*, TACAS 2006 | SpaceInvader. Shape analysis that ran on real drivers. |
| **Calcagno, Distefano, O'Hearn & Yang**, *Compositional Shape Analysis by Means of Bi-Abduction*, POPL 2009 / JACM 2011 | What made it **compositional**, hence what made Infer possible. Bi-abduction is sufficient for inferring preconditions — not necessary for every property, and worth knowing which is which. |

### The other tradition

| | |
|---|---|
| **Sagiv, Reps & Wilhelm**, *Parametric Shape Analysis via 3-Valued Logic*, TOPLAS 2002 | TVLA. Worth understanding even if you never build it — the abstraction ideas turn up everywhere. |

### Incorrectness — read this earlier than feels natural

| | |
|---|---|
| **O'Hearn**, *Incorrectness Logic*, POPL 2020 | The formal account of *"this finding is a true positive by construction"* — a different guarantee from soundness, and usually the more useful one for a bug-finder. |
| **Raad et al.**, *Local Reasoning About the Presence of Bugs: Incorrectness Separation Logic*, CAV 2020 | The separation-logic version. |
| **Le et al.**, *Finding Real Bugs in Big Programs with Incorrectness Logic*, OOPSLA 2022 | Pulse-X. What this looks like when it ships. |

This cluster bears directly on QED's design: `Soundness` is a declared per-checker
property carried into every finding (design rule 7), and incorrectness logic is
what lets a checker declare the *other* direction rigorously.

## MOD/REF — what a call changes

Classically **MOD** (what a call may modify) and **REF** (what it may
reference). QED needs it for the uninitialized-variable question — *did the
callee write through this pointer?* — and it is where `Checker::Summary` first
earns its keep.

### Foundations of summaries

| | |
|---|---|
| **Sharir & Pnueli**, *Two Approaches to Interprocedural Data Flow Analysis*, 1981 | The **functional** (summary) versus **call-strings** distinction. QED takes the functional approach; this is where it comes from, and the single most useful paper for reading `qed-summaries`. |
| **Reps, Horwitz & Sagiv**, *Precise Interprocedural Dataflow Analysis via Graph Reachability*, POPL 1995 | IFDS — exact summaries for distributive problems, in polynomial time. |

### MOD/REF proper

| | |
|---|---|
| **Banning**, *An Efficient Way to Find the Side Effects of Procedure Calls and the Aliases of Variables*, POPL 1979 | The original. |
| **Cooper & Kennedy**, *Interprocedural Side-Effect Analysis in Linear Time*, PLDI 1988 | The efficient version, and still the shape you would implement. |

### With pointers — the part that is actually hard

| | |
|---|---|
| **Landi & Ryder**, *A Safe Approximate Algorithm for Interprocedural Pointer Aliasing*, PLDI 1992 | |
| **Choi, Burke & Carini**, *Efficient Flow-Sensitive Interprocedural Computation of Pointer-Induced Aliases and Side Effects*, POPL 1993 | |

These two make the point that fixes the build order: **MOD in the presence of
pointers degenerates into points-to analysis.** "Does `f` write through `p0`?"
cannot be answered without knowing what `p0` may point to. MOD is therefore not
a separate thing to build — it is a query that becomes answerable once the heap
domain exists.

## Race detection

The target after the heap domain. RacerD is the reference, but read the C one
too — QED's targets are C and C++, and the concurrency there is messier than
the `synchronized` blocks RacerD was built for.

| | |
|---|---|
| **Blackshear, Gorogiannis, O'Hearn & Sergey**, *RacerD: Compositional Static Race Detection*, OOPSLA 2018 | The main one. Read it for **what the summary is** — a set of accesses with the lock state and thread state at each — rather than for the race rule, which is the easy half. |
| **Gorogiannis, O'Hearn & Sergey**, *A True Positives Theorem for a Static Race Detector*, POPL 2019 | The formal justification for a deliberately unsound analyzer. Directly relevant to QED's per-checker `Soundness`: it states the conditions under which every report is real, which is the guarantee a bug-finder actually wants. |
| **Engler & Ashcraft**, *RacerX: Effective, Static Detection of Race Conditions and Deadlocks*, SOSP 2003 | **The C one.** Kernel code, raw locks, deadlock as well as races. Closer to QED's targets than RacerD is, and a useful corrective on how much of RacerD's design is Java-shaped. |
| **Savage et al.**, *Eraser: A Dynamic Data Race Detector for Multithreaded Programs*, 1997 | Where the lockset algorithm comes from. Short, and everything since is a variation on it. |
| **Naik, Aiken & Whaley**, *Effective Static Race Detection for Java*, PLDI 2006 | Chord. The lockset-plus-alias predecessor RacerD was reacting to. |

### What RacerD would need from QED that does not exist yet

Worth knowing while reading, so the gaps are obvious rather than surprising:

- **Ownership** — RacerD's main precision mechanism is knowing a value is
  freshly allocated and has not escaped, so it cannot race. That is the heap
  domain: abstract addresses plus an `Allocated` attribute. Not optional.
- **Access paths.** Accesses are on `x.f.g`, not on variables. `Lfield` and
  `Lindex` stay symbolic in the IR precisely so this is possible, but the
  abstraction itself is unbuilt.
- **A concurrency vocabulary.** The IR has no locks and no threads, and in C
  it never will — `pthread_mutex_lock` and `pthread_create` are *library
  calls*. This is what tier-3 intrinsics are for
  ([`docs/MODELS.md`](MODELS.md) §2), and race detection is the first checker
  that will drive them: `__qed_lock`, `__qed_unlock`, `__qed_thread_start`.
- **Thread entry points.** RacerD gets them from annotations. In C they come
  from `pthread_create(&t, 0, worker, arg)`, which is a call-graph seeding
  problem rather than an annotation one.

## Analyzers as built things

| | |
|---|---|
| **Blanchet et al.**, *A Static Analyzer for Large Safety-Critical Software*, PLDI 2003 | Astrée. The best case study in making an analyzer *usable* rather than merely correct. |
| **Calcagno et al.**, *Moving Fast with Software Verification*, NFM 2015 | How Infer was actually deployed, and why compositionality was the thing that made it possible. |
| **Blackshear, Gorogiannis, O'Hearn & Sergey**, *RacerD: Compositional Static Race Detection*, OOPSLA 2018 | A checker whose **summary** is the interesting object rather than a per-program-point invariant. Also the clearest argument for deliberate unsoundness. |
| **Distefano, Fähndrich, Logozzo & O'Hearn**, *Scaling Static Analyses at Facebook*, CACM 2019 | What actually determines whether people act on findings. |

## In this repository

Written against the code, so they say what the literature means *here*:

| | |
|---|---|
| [`tutorials/00-background.md`](../tutorials/00-background.md) | What to learn, in what order, and what no textbook covers about QED |
| [`docs/LATTICES.md`](LATTICES.md) §9 | Liveness as a dataflow framework, mapped symbol by symbol to the code |
| [`docs/FIXPOINT.md`](FIXPOINT.md) | The iteration engine: WTO, widening delay, narrowing |
| [`docs/DRIVER.md`](DRIVER.md) | Call graph, SCCs, scheduling, and the two nested fixpoints |
| [`crates/qed-exercises/MATH.md`](../crates/qed-exercises/MATH.md) | What each exercise implements, as mathematics |
| `*/bug_summaries/` | Where the theory and this implementation have already disagreed |
