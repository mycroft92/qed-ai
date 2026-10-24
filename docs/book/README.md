# The QED Book

How QED works, from a line of C to a finding on your screen.

This is the one place to start. It assumes you can read code and nothing more:
no knowledge of static analysis, no knowledge of Rust. Every new word is
explained where it first appears, and the [glossary](A-glossary.md) collects
them all.

The rest of `docs/` goes deeper on single topics. This book is the thread that
connects them. When a chapter says "the details are in `HEAP.md`", that is where
to go next.

---

## Contents

**Part I — The big picture**

1. [What QED is](01-what-qed-is.md) — the question it answers, and the two kinds
   of answer it can give.
2. [The phases](02-the-phases.md) — the whole journey in one chapter: what each
   phase takes in, what it hands to the next, and what can go wrong between them.

**Part II — Getting the program in**

3. [From source to IR](03-from-source-to-ir.md) — phase one: `qed build`, the
   Clang plugin, and the build spec.
4. [The IR](04-the-ir.md) — the small language every later phase reads.
5. [Loading a program](05-loading-a-program.md) — phase two begins: parsing,
   checking, artifacts, and models.

**Part III — Doing the analysis**

6. [Deciding the order](06-deciding-the-order.md) — the call graph, recursion,
   and running things in parallel.
7. [Inside one procedure](07-inside-one-procedure.md) — the fixpoint engine:
   how QED reasons about loops.
8. [Domains](08-domains.md) — what QED keeps track of, and how it is built from
   small parts.
9. [Checkers](09-checkers.md) — what a checker is, and the eight that exist.
10. [The heap checker](10-the-heap-checker.md) — the one that finds
    use-after-free, null dereference and leaks, and why it works differently from
    the rest.

**Part IV — Getting the answer out**

11. [Findings and reports](11-findings-and-reports.md) — what a finding says,
    why it says how sure it is, and how it is printed.
12. [Summaries and the cache](12-summaries-and-the-cache.md) — how knowledge
    passes from one procedure to the next, and from one run to the next.

**Part V — Trusting it**

13. [How we test](13-how-we-test.md) — the layers of testing, and why reading
    real findings matters more than any of them.
14. [A map of the repository](14-map-of-the-repository.md) — which crate does
    what, and where to look first.

**Appendix**

- [A. Glossary](A-glossary.md)

---

## The whole thing on one page

```
   C / C++ source            ┐
        │                    │  PHASE ONE — needs the compiler
        ▼                    │  command:  qed build
   Clang plugin  ──►  .qed files (textual IR, one per source file)
                             ┘
   ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─
                             ┐
   .qed files + models       │  PHASE TWO — needs only text
        │                    │  command:  qed analyze
        ▼                    │
   load, parse, check        │
        ▼                    │
   group into artifacts      │
        ▼                    │
   call graph → order        │
        ▼                    │
   for each procedure:       │
     run checkers            │
     leave summaries ────────┤  (callers read them)
        ▼                    │
   issue log                 │
        ▼                    │
   text | JSON | SARIF       ┘
```

The dashed line is the most important line in the design. Everything above it
needs the compiler and the exact flags the program was built with. Everything
below it needs only text. That is why you can build on one machine and analyze on
another, days later.

---

## How the chapters are written

Each chapter answers the same four questions, in this order:

1. **What problem is this piece solving?**
2. **How does it work, in plain words?**
3. **What does it take in, and what does it hand on?**
4. **What does it not do?** Knowing the edges is half of knowing the thing.

A small running example appears throughout:

```c
void f(void) {
  char *p = malloc(8);
  if (p) { free(p); *p = 1; }
}
```

It writes to memory after freeing it. Watch what each phase does to it.
