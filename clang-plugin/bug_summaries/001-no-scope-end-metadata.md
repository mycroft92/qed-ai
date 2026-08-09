# 001 — the plugin emits no `var_end`, `exit_scope`, or `nullify`

- **Found**: 2026-08-08, first run of the liveness checker over the fixtures
- **Crate**: `clang-plugin`
- **Status**: fixed for `exit_scope`; `nullify` remains unemitted by design
- **Commit**: the scope-metadata change, same day

## Symptom

Across all thirteen `.qed` fixtures the plugin emits `var_begin` and nothing
else. Grepping the emitted IR for the other three lifetime markers returns
zero hits in every file:

```
$ grep -c "var_end\|exit_scope\|nullify" *.qed
array_bounds.qed:0    memory_leak.qed:0    null_deref.qed:0
basics.qed:0          missing_return.qed:0 pointers.qed:0
...
```

A variable therefore appears, to any checker reading the IR, to live from its
declaration to the end of the procedure — regardless of the block it was
declared in.

## Root cause

`FunctionLowering` emits `Metadata::VariableLifetimeBegins` when it lowers a
`DeclStmt`, but never walks back out of a `CompoundStmt` to emit the matching
end marker. `ExitScope` and `Nullify` have no emission site at all.

## Why it was not caught

Nothing consumed `Metadata` until liveness existed. The golden tests compare
emitted IR against checked-in IR, so an absent construct is invisible to them:
the golden simply records the same absence. A golden test can only catch a
*change*, never a thing that was never there.

## Current impact, honestly

Smaller than it looks, because of a second design decision that compensates:
**the plugin uniquifies variable names within a procedure.** Two sibling blocks
each declaring `int tmp` lower to distinct `&tmp` and `&tmp_1`, so the reuse
case that would otherwise produce false negatives does not arise:

```c
{ int tmp = n; }        // &tmp
{ int tmp = n + 1;      // &tmp_1
  return tmp; }         // reads &tmp_1, not &tmp
```

Liveness finds the dead store to `tmp` correctly today. For liveness
specifically, a missing kill can only ever cost a *false negative* — a variable
staying live longer than it should — never a false positive.

## What this actually blocks

The heap domain (build-order step 7). Knowing when a stack address dies is how
"returns a pointer to a local" and "keeps a reference past the scope" are
detected at all, and that question has no answer without `var_end` or
`exit_scope`. It is not optional there the way it is here.

## The design decision this rests on

**Name uniquification is load-bearing, not cosmetic.** It is what keeps the
missing scope markers from producing wrong answers today. If uniquification is
ever removed — for instance to make IR read closer to source — scope-end
metadata must land first, or every scope-reusing name silently merges.

## The fix

`FunctionLowering` gained a scope stack: `std::vector<std::vector<std::string>>
Scopes`, one entry per open block, holding the names it declared.

- `compoundStmt` opens a scope, lowers its children, and closes it — emitting
  one `exit_scope` listing everything the block declared.
- `return` unwinds every open scope, innermost first, **after** computing the
  return value. `return x;` must not lower to a read of `x` after `x` has left
  scope, and the ordering in `returnStmt` is what guarantees it.
- `break` and `continue` unwind to the loop's own depth, recorded in
  `LoopTargets::ScopeDepth` when the loop is entered.
- A `for` statement opens a scope of its own for `for (int i = ...)`, closed in
  the after-node — which both the normal exit and every `break` flow through.
- A terminated node gets nothing appended: instructions after a `ret` would be
  rejected by the validator, and are unreachable anyway.

Every golden changed by pure addition — 93 inserted lines, none removed —
which is the shape a metadata-only change should have.

### What is deliberately still missing

**`nullify` is not emitted, and should not be.** `exit_scope` says a lifetime
ended; `nullify` says storage may be forgotten, which is an optimization hint
about *reusing* a slot. Nothing consumes it, and a frontend emitting hints no
consumer reads is the kind of speculative work CLAUDE.md's boundary rule
exists to prevent. It stays unemitted until a domain asks for it.

**`goto` does not unwind.** Working out which scopes a `goto` leaves requires
comparing the source scope against the label's, which the lowering does not
currently track. A missing unwind is conservative for liveness (variables stay
live longer) but will need fixing before the heap domain trusts `exit_scope` as
a complete account of stack lifetimes.

## What would break it again

- Removing or weakening per-procedure name uniquification in
  `FunctionLowering` without first emitting `var_end`.
- Adding a checker that infers "this variable is still in scope" from the
  absence of an end marker. Absence currently means "not emitted", not "still
  live".
- Blessing a golden that shows scope markers appearing, without checking that
  they appear at *every* scope exit including early `return`, `break`,
  `continue`, and `goto` out of a block.
