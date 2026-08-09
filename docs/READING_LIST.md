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

## The heap — before build-order step 7

| | |
|---|---|
| **Calcagno, Distefano, O'Hearn & Yang**, *Compositional Shape Analysis by Means of Bi-abduction*, POPL 2009 | Infer's foundation, and the closest existing work to what QED is shaped for. **Read this one first of the four.** |
| **Reynolds**, *Separation Logic: A Logic for Shared Mutable Data Structures*, LICS 2002 | The frame rule, which is what makes heap reasoning compositional. |
| **Sagiv, Reps & Wilhelm**, *Parametric Shape Analysis via 3-Valued Logic*, TOPLAS 2002 | The other main tradition. Summarization and materialization. |
| **Andersen** (1994 thesis) / **Steensgaard**, *Points-to Analysis in Almost Linear Time*, POPL 1996 | The precision/scalability trade in its purest form. |

## Interprocedural

| | |
|---|---|
| **Cousot & Cousot**, *Static Determination of Dynamic Properties of Recursive Procedures*, 1977 | The origin of summary-based interprocedural analysis — what `qed-summaries` implements. |
| **Reps, Horwitz & Sagiv**, *Precise Interprocedural Dataflow Analysis via Graph Reachability*, POPL 1995 | IFDS. Worth recognising so you know when a problem fits it. |
| **Sagiv, Reps & Horwitz**, *Precise Interprocedural Dataflow Analysis with Applications to Constant Propagation*, TCS 1996 | IDE, the generalisation. |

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
