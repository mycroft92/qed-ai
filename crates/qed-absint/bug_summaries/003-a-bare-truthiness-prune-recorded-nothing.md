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
