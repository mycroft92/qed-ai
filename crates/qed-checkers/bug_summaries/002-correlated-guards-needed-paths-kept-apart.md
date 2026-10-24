# 002 — the uninitialized checker reported correlated guards as "maybe"

- **Found**: 2026-10-24, asking whether the fixpoint engine could settle `tests/correlated_conditions.qed`
- **Crate**: `qed-checkers` (with a dependency fix in `qed-absint`, see its summary 003)
- **Status**: fixed
- **Commit**: the commit that introduced `Both` in `uninitialized.rs`

## Symptom

`if (x == 1) a = 5; ... if (x == 1) y = a + 5;` was reported as
`maybe-uninitialized-read`. No execution reads `a` unassigned. The module doc
and a test both described this as a known false positive that "needs path
conditions — build-order step 8".

On the `sds` corpus the same mechanism fired on `bufstrlen` after a `while (1)`
whose only exit is a `break` after the assignment: the merged analysis counted
the never-taken exit edge of the `1` condition.

## Root cause

The checker ran a plain `Assignedness` fixpoint, one merged state per point. It
cannot reach ⊥ at a `prune`, so it could not refute anything. The engine already
had both halves of the remedy: `Disjunctive` to keep alternatives apart, and a
scalar domain with load links and `IntervalSet` to refute them. `divide-by-zero`
used the pair; this checker never did. "Needs step 8" was a belief nobody had
tried to falsify.

## Why it was not caught

A test pinned the false positive as the *expected* result, so it passed forever.
That is the worst shape of test: it certifies the defect.

## The fix, and the design decision it rests on

The checker's domain is `Both { assigned, scalar }`, run under
`Disjunctive<_, Effort::LOW>`. The pair is bottom when **either** half is — the
generic `Pair` is bottom only when both are, which is wrong here. Reporting joins
`assigned` over the surviving alternatives, so the verdict is the old one minus
the paths a scalar fact refuted.

Rule: **a correlated-guard false positive is decided by keeping paths apart and
letting a value domain refute one, not by a path-condition domain.** Path
conditions remain for facts that are not values of a tracked variable.

## What would break it again

- Running the checker on `Assignedness` alone. The test
  `the_correlated_condition_case_is_refuted_by_the_scalar_half` pins the absence.
- Making `Both::is_bottom` a conjunction.
- Dropping the two over-refutation tests: a guard on a *different* variable and a
  store to the guard between the tests must both stay `maybe`.
