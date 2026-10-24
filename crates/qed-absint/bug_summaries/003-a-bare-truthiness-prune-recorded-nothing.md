# 003 — `prune c` / `prune not c` refined nothing in the scalar domain

- **Found**: 2026-10-24, wiring disjunctive execution into the uninitialized checker
- **Crate**: `qed-absint`
- **Status**: fixed
- **Commit**: the commit that changed `ScalarAnalysis::assume`

## Symptom

With disjuncts and the scalar domain in place, `if (c) { v = 5; } ... if (c) {..}`
still reported. The `else` alternative should carry `c == 0` and be refuted by the
second `prune c`; it was not.

## Root cause

`assume` handled only `BinOp` conditions. A bare variable, or `not` of one, took
the fallback that refutes *only when the value already settles the question* and
otherwise records nothing. So the alternative never learned `c == 0`. The `== 1`
form worked, which hid the gap: it is a `BinOp`.

## Why it was not caught

The existing disjunctive test starts `c` at the constant 0, where the value
settles the question by itself.

## The fix, and the design decision it rests on

`!e` assumes `e` with the polarity flipped. A bare place is `v != 0` when taken
and `v == 0` otherwise, and is routed through the comparison path. Truthiness and
comparison are one mechanism.

## What would break it again

Handling a new condition shape by adding a branch that only *checks* the value.
Any condition that can be refuted must also *record* what it assumed.

## Also found in the heap domain

`HeapAnalysis::assume` (`domains/heap/mod.rs`) had the same fallback, copied
from the scalar one before the gap was known: a bare `prune c` refuted when the
value settled it and otherwise recorded nothing. Fixed in step 2 of the heap
work the same way, and pinned by
`tests/explore.rs::a_bare_truthiness_test_is_recorded_so_a_later_test_contradicts_it`.
Two implementations of `assume` is the cause; if a third condition shape is
ever added, it needs adding in both, or the two should share it.

