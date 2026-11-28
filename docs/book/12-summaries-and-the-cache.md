# 12. Summaries and the cache

Two kinds of knowledge move through QED, and this chapter covers both.

- **Across procedures, within a run:** a callee leaves knowledge for its callers.
  That is a **summary** in the **summary store**.
- **Across runs:** knowledge from yesterday's run saves work today. That is the
  **cache** and **incremental analysis**.

They are one idea at two timescales: *do not redo work whose inputs have not
changed.*

## Summaries

A summary is what one procedure's analysis leaves behind for the analyses of its
callers. What it contains is the checker's choice. The heap checker's summary
holds, for each way the procedure can run, a precondition, a postcondition and a
return value (chapter 10). The `divide-by-zero` and `array-bounds` summaries are
lists of formals that must not be zero, or must be a valid index into an array of
a given length, each with the place where the harm lands (chapter 9). The store
requires only that a summary can be written to disk and shared between threads.

### The store

Per artifact, in memory, during one run:

```
SummaryStore:  (procedure, checker) → summary
```

- A checker calls `put::<MyChecker>(proc, summary)` and `get::<MyChecker>(proc)`,
  and gets its **own** summary type. The type-erased machinery inside the store
  never leaks out.
- It is **sharded** into sixteen separately locked parts, so threads reading
  different callees do not queue behind one lock.
- Summaries are handed out as shared pointers (`Arc`), not copies. A summary is
  read once per call site, and copying a big one at each call would be slow.
- A counter goes up on each write. The driver uses it to see whether a round of a
  recursive group changed anything (chapter 6).

### The rule that matters

> **A missing summary means *unknown*, never *empty*.**

If `get` returns nothing, it says "no analysis, or it had nothing to say". A
checker that reads that as "the callee does nothing" will be wrong in exactly the
cases that matter, because the procedures with no summary are disproportionately
the ones the analysis could not handle. So a missing summary is treated as an
unknown call, and recorded on every finding that rests on it.

## The cache: knowledge across runs

Without a cache, every run analyzes every procedure. For a large project, that is
the difference between a check on every pull request and a nightly job.

### The two workflows

QED is built for exactly two, and one binary serves both:

| Workflow | When | Command |
|---|---|---|
| **Full build check** | nightly; first run on a machine; no cache yet | `qed analyze --spec build.json --cache qed.cache --rebuild` |
| **Incremental CI check** | on each pull request | `qed analyze --spec build.json --cache qed.cache` |

`--require-warm` makes a run **fail** if the cache is empty, instead of quietly
doing a forty-minute full analysis. Without it, a cache miss inside a PR job is
how people end up switching the check off.

### What is stored

On disk, in one `redb` file (a small embedded database):

| Table | Holds |
|---|---|
| `meta` | format version, analyzer build, project root, when written |
| `hashes` | for each procedure, two hashes of its IR |
| `summaries` | for each procedure and checker, the summary as JSON |

All keys start with the artifact's name, so two artifacts that share a file never
read or evict each other's entries. The name also carries a digest of the
artifact's global constants: a summary may have read a global as its initializer,
and that is not visible in the procedure's own hash, so a different initializer
anywhere in the artifact is a different scope and nothing stale is offered.

### Deciding what changed: two hashes

How do we know a procedure is the same as last time? Not by comparing source
text; reformatting a comment changes text and not meaning. Not by hashing
everything, either: if line numbers were part of the hash, adding a comment at
the top of a file would mark every procedure below it as changed, and the cache
would be useless.

So each procedure gets **two** hashes, taken over its IR:

| Hash | Covers | If it changes |
|---|---|---|
| **semantic** | instructions, types, shape of the flowchart. No locations | the summary may have changed: re-analyze, and tell the callers |
| **full** | the above plus every source location | re-report at the new lines. Do **not** re-analyze or tell callers |

A change that only shifts lines re-reports without re-analyzing anything.

### How a hash stays stable

Names inside QED are small numbers (chapter 4: interning). The number for
`foo` depends on which files were read first. So hashing the number would make
an edit to one file change the hash of names in *every* file, and an
"incremental" run would quietly become a full one.

Instead every name is hashed through its printed form. It costs a little time. It
buys a hash that means the same thing in two different processes, on two
different machines. A fixed algorithm (FNV-1a) is used, not Rust's default hasher,
which is explicitly not stable between compiler releases.

### Incremental analysis, step by step

Implemented in `qed-driver/src/incremental.rs`:

```
1. Hash every procedure.
2. Mark dirty: every procedure whose semantic hash moved, or never seen before.
3. Load the cached summaries for all the others.
4. Walk the waves, callees first. Analyze a group if any member is dirty.
5. When a procedure's new summary DIFFERS from the cached one,
   mark its callers dirty. If it came out the same, stop there.
6. Report findings from everything that was re-analyzed.
```

Step 5 is the whole feature. Without the "differs" test, editing a leaf utility
function would re-analyze the entire program above it. With it, propagation stops
the moment a summary settles, and usually most edits do not change what a function
promises its callers. This is also why a checker must not rewrite identical
summaries: that would make step 5 see a "change" where there was none.

Because waves already run callees first, marking a caller dirty always marks
something not yet visited. One pass is enough. No worklist.

**What gets reported:** findings from the *re-analyzed* set, not just from changed
files. A change in `f` can introduce a bug in its caller `g` without a character
of `g` changing. Reporting only from changed files would miss exactly the bugs
that interprocedural analysis exists to find.

The run says what it did:

```
qed: analyzed 2 procedure(s) (1 changed, 1 affected), reused 847 from cache
```

### The cache is portable, by design

The intended workflow is a full analysis on a build machine and incremental runs
on CI machines, so the file gets copied. Four rules make that safe:

1. **Nothing machine-specific is stored.** Keys are printed names, not interner
   numbers. Hashes use a fixed algorithm.
2. **The file describes itself:** format version, analyzer build, project root,
   when written.
3. **A mismatch means "recompute"**, never "abort" and never "trust anyway": a
   different format version, a different analyzer build, or a summary that no
   longer reads back all discard the old entries. The cache is always valid for
   the running build after it opens.
4. **No absolute paths in keys.** The project root is recorded once.

The cache is stored as JSON rather than a compact format on purpose. A cache you
cannot open and read is a cache nobody can debug after it has been copied between
machines and blamed for a disagreement.

### What the cache is *not*

It is not the findings database. The cache is **derived data**: lose it and the
next run is only slower. The findings database (chapter 11) is a **record**: lose
it and history is gone. This is why the cache silently purges on a version
mismatch while the findings database refuses to open.

## What passes on

Out of the cache come warmed summaries and a set of procedures to re-analyze.
Into the cache, after a run, go new hashes and summaries. The rest of the
pipeline does not know a cache exists.

## Where to read more

- [`DRIVER.md`](../DRIVER.md) §7 and the section on artifacts and the cache.
- [`FINDINGS_DB.md`](../FINDINGS_DB.md) — the other database.
- The README sections "The two workflows" and "Moving the cache between
  machines".

Next: [how we test](13-how-we-test.md).
