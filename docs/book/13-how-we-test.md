# 13. How we test

A static analyzer can be wrong in two opposite ways: it can **miss a real bug**
or **report one that is not there**. Tests have to cover both, and no single kind
of test does. QED uses layers, each aimed at a different way of being wrong.

## The green check

```bash
cargo test
```

This is the check that must pass before anything is merged: about 500 tests
across the workspace. (Note it is `cargo test`, not `cargo test --workspace`.
The `qed-exercises` crate is deliberately left out of the default set because its
tests fail until you complete the exercises.)

## The layers

| Layer | What it catches | Where |
|---|---|---|
| **Round trip** | the parser and printer disagree | `qed-textual/tests/roundtrip.rs` |
| **Domain laws** | a domain whose `join`, `leq` or `widen` is wrong | `qed-absint/tests/laws.rs` |
| **Engine tests** | the fixpoint engine, WTO, widening, narrowing | `qed-absint/tests/analysis.rs`, `disjunctive.rs` |
| **Checker tests, in IR** | a checker misses a bug or reports a non-bug | `qed-checkers/tests/` |
| **Heap tests** | the exploration engine and fault kinds | `qed-absint/tests/explore.rs`, `heap.rs`, `heap_faults.rs` |
| **Frontend goldens** | the Clang plugin's text changed | `clang-plugin/tests/` |
| **End-to-end CLI** | phases don't fit together (specs, caches, models) | `qed-cli/tests/` |
| **Driver tests** | scheduling, recursion, parallel determinism | `qed-driver` |
| **Benchmarks** | real code behaves differently from our examples | `benchmarks/` |

### Round trip

`print(parse(text)) == text`, for canonical text. One assertion that catches a
bug in the parser, a bug in the printer, and disagreement between them.

### Domain laws

Using `proptest`, a property-testing library, the tests generate thousands of
random values for every domain and check:

- `leq` is reflexive and transitive,
- `a ⊑ a ⊔ b` and `join` is commutative and associative,
- `widen` is an upper bound and ends any ascending chain,
- `narrow` stays between its inputs.

These tests have found real design errors. An early version of `InvertedMap` had
`bottom() = top()`, and failed `bottom ⊑ a` on the first run. That led to the split
between `LatticeValue` (has an order) and `AbstractDomain` (also has a bottom).
The narrowing law was originally stated without a condition and failed on map
domains; the corrected, conditional form is the one actually required.

### Checker tests are written in the IR

To test `use-after-free`, you do not compile C. You write ten lines of IR with the
bug in them, run the checker, and check the finding. Three reasons:

- The test says exactly what it means.
- It does not move when the front end changes.
- It runs in milliseconds, with no compiler.

Compiling C to test a domain is an *integration test*, not a unit test, and is
kept apart.

### Frontend goldens

The front end is tested the other way: C in, IR out, compared against a checked-in
file. A golden changing means the lowering changed, and the diff is reviewed.

### End-to-end

`qed-cli/tests/` run the real binary. Some of them pin guarantees that nothing
else can:

- `spec.rs` deletes the source before analyzing, to prove phase two needs only
  text.
- `incremental.rs` runs a full analysis, edits a file, and checks that only the
  right procedures are re-analyzed.
- `model_loading.rs` checks precedence and the duplicate-model error.

## Why the benchmarks exist

Everything above is **written by the people who wrote the code**. That is its
limit. A test can only check what its author thought of.

The most dangerous failure in this design cannot be found by that kind of test: a
function the front end silently refuses is invisible and the run still exits 0.
The tests use constructs the front end already supports, so they pass forever
while half of real code is skipped. String literals, enum constants, aggregate
initializers and `static` locals were each removing whole files from analysis;
each was found by running over a real library, not by reading code.

So `benchmarks/` lowers real C programs, pinned to exact commits:

| Corpus | Why |
|---|---|
| cJSON | string handling, recursive descent, tagged unions |
| inih | small embedded-style parser, callbacks |
| log.c | logging: string literals and varargs |
| tinyexpr | function-pointer tables, enums, anonymous unions |
| sds | heavy pointer arithmetic, flexible array members |
| stb_sprintf | single header, macro-dense, deliberately gnarly |
| cxx_stdlib | `std::string`, `std::vector`, `std::map` (C++) |

```bash
./benchmarks/fetch.sh            # once: pulls the corpora into vendor/
./benchmarks/run.sh              # lower everything, diff against baselines
./benchmarks/run.sh --analyze    # also run the checkers (release build)
```

Two things are measured, against checked-in **baselines**:

1. **Coverage:** procedures with a body, over procedures asked about. The
   histogram of failure causes underneath is the front end's to-do list, ordered
   by how many procedures each missing construct costs.
2. **Findings:** what the checkers report on each corpus (`*.findings.txt`).

Baselines are a **ratchet**. A change that lowers coverage needs a reason in the
commit message. A change that alters findings must be read, justified, and
re-blessed deliberately.

## The standing lesson: read the findings

Over a hundred unit tests of the heap checker passed. Then the corpora were run
and **nine different false-positive causes** appeared. They were not exotic: a
null check after a dereference, `free(NULL)`, pointer arithmetic, a narrowing
cast. The tests had been written in the vocabulary of what the author expected.

So the rule:

> **Every claim that a checker is precise is made by reading its findings on real
> code**, and only then.

Not "the tests pass". Not "it found the bug I planted". Read what it says on
code nobody here wrote, and decide whether each finding is true.

## Bug summaries

Every non-trivial bug gets a short written summary in `bug_summaries/` inside the
crate that owns it: what broke, why, and what was decided. **Read a crate's
summaries before working in it.** A recorded decision is not argued again by
accident: either new work respects it, or the decision is deliberately revised and
its summary updated to say so.

## Hand-run examples

`tests/` at the top level holds C files with a comment at the top saying what to
expect (`null_deref.c`: three null dereferences, two near-misses that must stay
silent). They are for *looking at*, not for `cargo test`.

## Recall against an answer key: the Juliet suite

The tests so far check that the tool is quiet on real code and finds what its
authors thought of. A third kind is a large collection of bugs that somebody
**else** planted, with the answer key. The NIST **Juliet** suite for C/C++ is
that: small programs, each with a `bad` function (contains the bug) and `good`
variants (do not), grouped by bug class (CWE number) and by many control-flow
patterns. It gives two numbers the real corpora cannot:

- **Recall:** how many `bad` functions were flagged.
- **False positives:** how many `good` functions were flagged.

`benchmarks/juliet/run.sh` fetches a pinned, checksummed copy (never committed),
lowers the heap-related classes in C, scores by function name, and diffs the
per-class table against a checked-in baseline, as a ratchet. The misses are the
worklist for checkers and models, and `benchmarks/juliet/README.md` keeps it with
evidence.

It has already paid for itself: it found a wide-string literal that aborted whole
translation units, `exit` not ending a path, and a `NULL` anywhere in a procedure
turning every integer `0` into a pointer. It also showed that fixing a bug can
cost recall, when the old number depended on counters being unknowable, which is
why loops are now summarized (chapter 10).

It does not replace reading findings on real code. Juliet's patterns are
formulaic, and a tool can be tuned to it. It is a measuring stick for recall; real
code stays the measure of precision.

## Where to read more

- [`tutorials/`](../../tutorials) — tests are part of each tutorial.
- [`benchmarks/README.md`](../../benchmarks/README.md)
- [`BUG_SUMMARIES.md`](../BUG_SUMMARIES.md)

Next: [a map of the repository](14-map-of-the-repository.md).
