# 002 — `goto` left every scope it jumped out of open

- **Found**: 2026-08-09, planning for embedded code
- **Crate**: `clang-plugin`
- **Status**: fixed, and now checked by `qed check`
- **Commit**: the goto-scopes change

## Symptom

Leaving a block by `goto` emitted no `exit_scope`, so the IR claimed every
local declared in that block outlived it:

```c
{
  void *b = acquire();
  if (!b) goto err_b;      // control leaves the block HERE
  free_it(b);
}                          // ...but only this edge ended b
err_b:
  free_it(a);
  return -2;
```

```
  #if_join_5 [join]:          <- normal path
    call free_it(%n5 : *void)
    exit_scope &b             <- correct

  #if_then_3 [prune]:         <- goto path
    prune [if] !%n3
    jmp #label_err_b          <- no exit_scope. b never dies.
```

## Root cause

`break`, `continue` and `return` all unwound; `goto` did not. Not an oversight
about *whether* to unwind but about *how far*: `break` reads its depth from the
enclosing loop, and a `goto` has no equivalent — worse, a **forward** `goto`
names a label that has not been lowered yet, so the depth cannot be read off
the scope stack when the jump is emitted.

## Why it was not caught

Twice over, and both are worth remembering.

**No fixture used `goto`.** The suite covered `if`, `while`, `for`, `switch`,
`break`, `continue` and `return`, and every one of those unwound correctly. The
one construct that did not was the one nothing exercised.

**A golden test cannot catch a missing construct.** Goldens compare emitted IR
against checked-in IR, so an absence is recorded as an absence and never
questioned. This is the same failure as summary 001 and the second time it has
cost something — which is why the fix includes a *property* check rather than
another golden.

The severity was also misjudged. Summary 001 called this conservative-and-can-
wait. For the embedded C this analyzer is aimed at, `goto cleanup;` is the
dominant error-handling idiom, so the gap sat on the most common shape in the
codebase rather than on a corner case.

## The fix, and the design decision it rests on

A pre-pass, `recordLabelDepths`, walks the body before lowering and records how
many scopes are open at each label. `goto` then unwinds to that depth, exactly
as `break` unwinds to its loop's.

The pre-pass must count **precisely what `openScope` counts** — every
`CompoundStmt`, and the synthetic scope a `for` opens for its initializer.
Counting anything else unwinds the wrong number of levels, silently.

A jump *into* a deeper scope unwinds nothing: the recorded depth is greater
than the current one and `unwindScopesTo` does nothing. That is correct —
entering a scope is `var_begin`'s business.

**The decision: emitting `exit_scope` where C says a lifetime ends is
*lowering*, not analysis.** It needs no program-wide knowledge and concludes
nothing; it is the same rule already applied to three other jumps. The
information is exact and cheap in the AST (`CompoundStmt` nesting) and lossy
and expensive in the IR, where block structure has been discarded. This was
debated — the alternative was to leave it to a checker — and the deciding
argument is that every heap-domain checker would otherwise inherit a
reconstruction step that can be wrong, instead of reading a fact the frontend
already had.

## The safety net

`qed_ir::validate` gained `check_scope_balance`: every lifetime that begins
must end on every path to an exit. A *may*-analysis, so one path leaving it
open is a defect; a warning rather than an error, since such IR is still
analyzable, just less precisely than it claims.

That check would have caught this the day scope metadata landed, and it now
covers any future frontend for free.

## What would break it again

- Adding a scope-opening construct to the lowering (a new `openScope` call)
  without teaching `recordLabelDepths` to count it. The two must agree exactly.
- Adding another way to leave a block — a language with `defer`, or exception
  edges out of a scope — without unwinding on it.
- Treating `check_scope_balance` as noise and downgrading it. It is the only
  thing standing between a frontend gap and every lifetime-reasoning checker
  silently inheriting it.
