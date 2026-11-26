# 007 — A summary's `a[2]` never matched the caller's `a[2]`

- **Found**: 2026-11-26, reading Juliet CWE401 flow variant 66 (a pointer stored in
  `dataArray[2]`, freed by a sink that reads `dataArray[2]`)
- **Crate**: `qed-absint` (`domains/heap/summary.rs`)
- **Status**: fixed

## Symptom

`sink(int *arr[])` frees `arr[2]`; the caller stores a fresh allocation in
`arr[2]` and calls `sink(arr)`. The caller reported a leak, and a use after the
call was not reported as use-after-free. No array index at all and it worked.

## Root cause

An `Index` edge is named by a *value*, and two indices are the same element only
when both are pinned to the same literal (`same_constant`). A summary writes the
index as a numbered value and says what it is in `pre.ranges` or `post.ranges`.
Two things went wrong:

1. The literal `2` in the callee was made by the callee, so it is not abducible,
   and its range was filed under `post.ranges` only. The precondition had an
   `Index` edge with no range for its index.
2. Applying the spec followed the precondition's edges *before* applying ranges,
   and `value_for` had just minted a fresh, unconstrained index. The lookup missed
   the caller's `[2]`, made a new cell, and read an unrelated value. The
   postcondition's `set_edge` had the same flaw.

## Fix

A literal that labels an edge is stated on both sides when the summary is built.
When it is applied, indices get their ranges before any edge is followed, and a
postcondition `Index` edge is resolved against the caller's edges with
`resolve_index`, as `access` already does. Test:
`a_callee_that_frees_an_array_element_releases_the_callers_element`.

Juliet: recall 1253 → 1265 (CWE415 +6, CWE476 +6), good-function findings 83 → 69.

## Lesson

Composition of two correct halves again. The summary format could express the
fact and the matcher could look it up; nothing checked that the fact was in the
spec when the lookup ran. A summary test should round-trip an *indexed* write.
