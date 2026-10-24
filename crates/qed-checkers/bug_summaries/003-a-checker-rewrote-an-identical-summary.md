# 003 — a checker rewrote an identical summary every round

- **Found**: 2026-10-24, the cJSON benchmark ran for ten minutes
- **Crate**: `qed-checkers` (the driver's contract, stated here)
- **Status**: fixed
- **Commit**: the heap-checker commit

## Symptom

`benchmarks/run.sh --analyze` did not finish on cJSON. With logging on, the same
procedures appeared dozens of times: `parse_object`, at 1.25 s a pass, forty-odd
times. 58 s for 112 procedures in a release build.

## Root cause

cJSON's `parse_value`, `parse_object` and `parse_array` call each other, and
the driver iterates a recursive component until a round *writes no summary*
(`SummaryStore::generation` unchanged). The heap checker wrote one every time,
identical or not, so the component never stabilized and ran to `max_rounds`.

## Why it was not caught

Every earlier summary-producing checker was cheap enough that sixteen rounds
cost nothing, and none had a fixture with mutual recursion. The incremental
tests compare summaries across runs, not within a round.

## The fix, and the design decision it rests on

**A checker writes a summary only if it differs from the one already there.**
`HeapSummary: PartialEq`, so the comparison is free. 58 s became 10 s.

This is a contract of the driver that the `Checker` trait does not state, and
this summary is the statement of it: stabilization is detected by *writes*, so
a write must mean a change.

Two further costs the same run exposed, recorded because they are the same
shape (work repeated that adds nothing): subsumption canonicalized both states
of every comparison, and is now done once per state; and the benchmark harness
runs the release build, because a path-exploring analysis in a debug build is an
order of magnitude slower and cJSON alone took minutes.

## What would break it again

- `summaries.put` without a comparison.
- A summary containing anything that differs between identical analyses — an
  interned id, a hash-map order, a timestamp. `summaries_are_the_same_across_independent_runs`
  is the test for this.
