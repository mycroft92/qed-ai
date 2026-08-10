# 002 — Artifacts shared one cache namespace, so they corrupted and evicted each other

- **Found**: 2026-08-10, dumping a cache to answer "what is actually in here?"
- **Crate**: `qed-summaries`
- **Status**: fixed
- **Commit**: the artifact-scoped cache change

## Symptom

A two-artifact project, analyzed repeatedly with the same cache, never warmed:

```
run 1:  analyzed 3 procedure(s) (3 changed, 0 affected), reused 0 from cache   [app]
        analyzed 1 procedure(s) (1 changed, 0 affected), reused 2 from cache   [tool]
run 2:  analyzed 1 procedure(s) ...                                            [app]
        analyzed 1 procedure(s) ...                                            [tool]
run 3:  identical, forever
```

`main` was never in the cache file at all. Dumping it showed `validate`,
`clamp` and `tool_entry` but never `main`, no matter how many times it ran.

## Root cause

Two faults from one omission: cache keys were `procname` and
`checker\x01procname`, with no artifact in them. The cache was designed when
analysis was a single flat pool, and per-artifact analysis was added on top
without revisiting it.

**1. Cross-artifact reuse — a correctness bug.** `validate` belongs to both
artifacts. Artifact `app` analyzed it and wrote its summary; artifact `tool`
found the key present and *reused it*. Look at run 1 above: `tool` analyzed 1
procedure and reused 2.

That is exactly what per-artifact analysis exists to prevent. A callee resolved
in one artifact may be genuinely unknown in another — the whole reason each
artifact gets its own `SummaryStore` — and a summary computed under one link
context is not valid under another. The in-memory store was correctly scoped;
the on-disk one silently undid it.

**2. Mutual eviction — why it never warmed.** `Cache::retain` prunes deleted
code by comparing what the cache holds against the procedures the run analyzed.
Given only its own artifact's modules, artifact `tool` saw `main` as deleted and
evicted it; the next artifact evicted `tool_entry`. Each run undid the last, and
the pair reached a stable state of permanent partial coldness.

`main` was absent from the dump because it was always the most recently evicted.

## Fix

The artifact is part of every key:

| Table | Key |
|---|---|
| `hashes` | `artifact\x01procname` |
| `summaries` | `artifact\x01checker\x01procname` |

`Cache::for_artifact(id)` returns a handle onto the same file scoped to one
artifact, and the driver takes one per artifact. `procedures`, `retain`,
`evict` and `len` are all scoped, so an artifact can neither read nor delete
another's entries.

`len` in particular: it is what `is_empty` answers, and `is_empty` is what
`--require-warm` consults. A cache full of another artifact's work is *cold*
for this one, and saying otherwise would let a PR job silently do a full
analysis — the exact thing that flag exists to prevent. `total_len` reports the
whole file, for the open-time log.

After the fix the same project reaches full reuse on run 2, and stays there.
Run 1 now analyzes 3 + 3 rather than 3 + 1, which is not a regression: it is
`validate` and `clamp` being analyzed once per link context, as intended.

## Why the tests did not catch it

Every cache test used one implicit namespace, because artifacts did not exist
when they were written. The bug needed two artifacts sharing a procedure — the
commonest real shape, and the one shape no unit test had.

It was found by dumping a cache to answer a question about its contents, not by
a failing test. Worth noting for the same reason as
`clang-plugin/bug_summaries/003`: the interesting failures here keep being
found by *looking at real output*, not by reading code or adding fixtures in
the vocabulary of what already works.

## What this also bought

Artifacts now touch disjoint key ranges, so they can be analyzed concurrently.
`for_artifact` is cheap — the `redb` handle is shared behind an `Arc` — and
`redb` allows concurrent reads while serializing writes. A test writes eight
artifacts from eight threads and checks that none loses an entry.

The driver still analyzes artifacts one after another. The store is ready for
it not to.
