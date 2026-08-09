# 001 — an empty `FiniteSet` is read by the engine as "unreachable"

- **Found**: 2026-08-08, writing the liveness checker
- **Crate**: `qed-absint`
- **Status**: worked around in the checker; the engine is unchanged and correct
- **Commit**: the liveness slice

## Symptom

The first liveness implementation used `FiniteSet<Pvar>` directly as its
domain — the set of variables that may be read before being overwritten,
joined by union. It reported nothing at all on programs with obvious dead
stores, and the per-node states in the trace log stopped updating partway
through most nodes.

## Root cause

Two different meanings collided on one value.

`FiniteSet::is_bottom` returns true for the empty set, which is correct as
lattice theory: the empty set genuinely is the least element of a powerset
ordered by inclusion.

The fixpoint engine reads `is_bottom` as something else — *"control cannot
reach here"*. `Engine::apply` breaks out of a node's instruction loop the
moment the state is bottom, and `Engine::incoming` skips any predecessor whose
post-state is bottom:

```rust
if state.is_bottom() {
    break;  // the path is refuted; nothing after this executes
}
```

For a value analysis those readings agree: an environment with no reachable
states *is* an unreachable point. For liveness they do not. "Nothing is live
here" is an ordinary state — it is exactly the state at every procedure exit,
and at the end of any block that assigns nothing. The engine was treating the
most common state in the analysis as a refuted path.

## Why it was not caught

Nothing had used `FiniteSet` as a top-level domain before. Both existing
domains (constants, intervals) are `Lifted` at the top already, so their
`is_bottom` means "unreachable" and nothing else. The engine's overloading of
bottom is real and load-bearing, but it was never written down as a
requirement on domains.

The proptest domain laws did not catch it and could not: `FiniteSet` satisfies
every lattice law. The defect is in the *interpretation* the engine puts on
`is_bottom`, not in the lattice.

## The fix, and the design decision it rests on

Liveness uses `Lifted<FiniteSet<Pvar>>`. `Lifted` adds a fresh bottom below
the empty set, so "unreachable" and "nothing live" are different values again.

**The decision: `is_bottom` means "unreachable" to the engine, not "least
element of the lattice".** A domain whose natural least element is a reachable
state must be lifted before it is handed to the fixpoint engine. This is a
requirement on domains, not a bug in the engine — the engine's short-circuit is
what makes refuted paths cheap, and removing it would cost every analysis to
benefit one.

## What would break it again

- Using any `FiniteSet`, `InvertedSet`, `MapDomain`, or `CountDomain` directly
  as a `TransferFunctions::Domain` without wrapping it in `Lifted`. If the
  domain has a reachable state that satisfies `is_bottom`, it is wrong.
- "Simplifying" `Lifted<FiniteSet<Pvar>>` to `FiniteSet<Pvar>` in liveness
  because the `Lifted` wrapper looks like ceremony. It is not.
- Removing the `is_bottom` short-circuit in `Engine::apply` to "fix" this
  properly. That would make the meanings agree at the cost of walking every
  instruction of every refuted path in every value analysis.
