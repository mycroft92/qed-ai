# 008 — an approximation was labelled on the procedure, not on the path

- **Found**: 2026-11-28, auditing what a finding says about what it rests on
- **Crate**: `qed-absint` (`explore.rs`, `domains/heap/`), `qed-checkers` (`heap.rs`)
- **Status**: fixed

## Symptom

Two opposite errors in what a finding claimed.

1. Every finding in a procedure listed every approximation of the procedure. A
   null dereference before a summarized loop said it rested on the loop; one on a
   `sds` function showed four `search-truncated` entries far from its trace.
2. A finding built by applying a callee's spec carried nothing for what the
   callee did. `HeapSummary` recorded only `truncated`, so a spec derived from an
   exit that crossed a loop summary was indistinguishable from one derived from a
   real execution. This is the risk `004` left open, and it points the dangerous
   way: the finding looks *cleaner* than it is.

## Root cause

`approximations_of` ran once per procedure, from counters the explorer kept per
node. Provenance of a *path* was never recorded, so the checker had nothing finer
to attach.

## Fix

`HeapState::crossed` — a set of `Crossing` (`Loop(head)`, `Callee(name)`) added when
a loop is left by summary and when a call applies a spec with `abstracted` set.
Faults and exits read it from the path they were found on; `Spec::abstracted`
carries it over a call. A finding that crossed anything is `Heuristic`, not
`BoundedComplete`. The set is ignored by `leq_canonical`, but a state is not
subsumed by a prior that crossed something it has not, or a clean path would be
lost behind an abstracted one and its findings relabelled.

## Why it was not caught

Every test of `WidenedLoop` put the loop *after* the finding and asserted the
label was present, which is the over-labelling this removed. None put it between
an allocation and its use, or behind a call.
