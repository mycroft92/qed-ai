# 001 — the escape rule was on the report, not in the analysis

- **Found**: 2026-08-09, answering "why doesn't a store to an escaping variable kill it?"
- **Crate**: `qed-checkers`
- **Status**: fixed
- **Commit**: the alias-read change

## Symptom

Two smells, which turned out to be the same defect seen from both ends.

`killed_by_store` refused to kill a variable whose address had escaped, even
though `store &v <- e` unambiguously writes `v`. `kill = def` is a *must*-write
set, and the store is a must-write, so the suppression had no justification in
the framework.

Meanwhile the reporting pass carried its own `!escaping.contains(pvar)` guard.
Deleting it and rebuilding immediately produced a false positive:

```c
int read_through_alias(void) {
  int x;
  int *p = &x;
  x = 5;        // reported as dead
  return *p;    // ...but this reads it
}
```

## Root cause

`gen` was incomplete, and the two suppressions were compensating for that
rather than fixing it.

A read through a pointer mentions no variable. The IR for the example above
ends with

```
    %n0 = load &p : *i32
    %n1 = load %n0 : i32     <- reads x, names only a temporary
```

`generate` walks the expression looking for `Lvar`, finds none, and contributes
nothing. So `gen ⊊ ref` for escaping variables, the computed live set is
smaller than the truth, and any client that reports on "not live" over-reports.

Neither suppression addressed that. Suppressing the *kill* only ever grows the
live set, which is the safe direction but does not put `x` back into it — in
the example `x` was never in the set to begin with, because nothing genned it.
The report-side guard was doing all the actual work, which meant the analysis
was unsound and only the one client that knew to distrust it was safe.

## Why it was not caught

Every test asked the dead-store checker for findings, and the dead-store
checker had the guard. The unsoundness was invisible from that direction —
the only way to see it was to ask the *analysis* a question instead of asking
the checker, which is what `live_in` exists for and what nothing tested.

## The fix, and the design decision it rests on

`alias_read` gens **every** escaping variable at any instruction that can read
through a pointer: an indirect `load`, and any `call`. The kill suppression is
gone; a direct store kills, escaping or not.

**The decision: aliasing is accounted for on the read side, in `gen`, never by
weakening `kill` and never by filtering findings.** `kill` is a must-write set
and stays exactly that. If an analysis cannot see a read, the fix is to make it
see the read.

The report-side guard is *kept*, but its justification changed and the comment
now says so: it is a **noise** decision, not a soundness one. With `alias_read`
in place, a store this analysis calls dead really is dead on every path it can
see — but "you took its address, passed it somewhere, and the last write is
redundant" rests on the callee not having stashed the pointer, and readers
argue with findings like that.

The cost is precision: an escaped variable is now live at nearly every
instruction. That is honest. Narrowing it means a points-to analysis, which is
a different and much larger piece of work.

## A second defect, found by the test written for the first

`live_in` returned the `pre` map. In a backward analysis `pre[n]` is
`LiveOut(n)` and `post[n]` is `LiveIn(n)`, because the engine names states by
*traversal* order and this traversal runs backward. So `live_in` returned the
state *after* each node while claiming to return the state before it.

The test asserting a formal was dead on entry passed for entirely the wrong
reason — it was reading the boundary condition, which is empty for formals, so
it would have passed against any implementation whatsoever. Tutorial 3's
unused-parameter sketch inherited the same mistake.

Fixed to build from `invariants.post`.

## What would break it again

- Re-adding an escape test to `killed_by_store`. The kill is correct; if
  something looks wrong, the missing information is in `gen`.
- Adding an instruction that can read memory without going through `Load` or
  `Call`, and not calling `alias_read` from it.
- Treating the report-side `!escaping` guard as load-bearing for soundness and
  building another client on that assumption. It is a noise filter. `live_in`
  has no such filter and does not need one.
- Reading `InvariantMap::pre` in a backward analysis and calling it "live in".
  For any backward analysis, `post` is the state at the node's source-order
  entry.
