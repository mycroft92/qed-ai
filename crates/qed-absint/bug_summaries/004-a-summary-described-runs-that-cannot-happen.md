# 004 — heap summaries described runs that cannot happen

- **Found**: 2026-10-24, reading the heap checker's findings on the pinned corpora
- **Crate**: `qed-absint`
- **Status**: fixed
- **Commit**: the heap-checker commit

## Symptom

The first run of the heap checker over cJSON reported 21 `null-dereference`
findings and over sds 16. Every one read "this call passes null to `f`, which
dereferences it" — and in the cJSON cases the caller visibly checked first:

```c
if (!cJSON_IsString(item)) return NULL;
return item->valuestring;               // reported
```

## Root cause

Not one bug but one *kind*: a summary (or the state it was built from) admitted
a path no execution can take. Four separate doors, found one at a time.

1. **Dereference, then null-check.** `sdslen(s)` reads `s[-1]`; later the
   caller tests `s == NULL`. The exploration kept the null branch, so the spec
   said "`s` is null *and* dereferenced". Fix: a followed pointer is recorded
   (`dereferenced`), and a `prune` that would make it null is refuted. It is
   deliberately **not** written into the path condition — see below.
2. **Applying a precondition.** `apply_spec` narrowed the caller's values by the
   callee's ranges without that check, so a callee's `if (x == NULL) return …`
   spec pinned an already-followed pointer to `{0}` in the caller.
3. **A comparison tested through a temporary.** `a == NULL || b == NULL` is
   lowered by storing each comparison into a boolean and testing the boolean.
   The test narrowed the boolean and nothing else, so `b != NULL` never reached
   the path condition and the callee looked unguarded.
4. **A cast that forgot its operand.** `return false;` is `(cJSON_bool)0`, and a
   cast to a narrow integer type produced a fresh unconstrained value. The null
   case of `cJSON_IsString` returned "unknown", so a caller testing the result
   could not rule that case out.

And one in the other direction, found alongside: **`free(NULL)` is defined to do
nothing**, but the model of `free` demanded its argument valid, so every caller
that might pass null was accused of passing it.

## Why it was not caught

Every unit test was a small program written in the vocabulary of what the domain
already did. None of them had a guard written through a temporary, a callee that
tests its result, or a cast of a literal. A hundred-odd tests passed first.

## The fix, and the design decision it rests on

Rule: **a summary may describe only runs that can happen, and an obligation is
not a range.**

- Non-nullness implied by following a pointer lives in `Provenance::dereferenced`
  and is used *only to refute*. If it were written into the path condition it
  would become part of the spec's precondition (`pre.ranges`), and a caller
  passing literal null would find the spec inapplicable — the bug would vanish
  instead of being found at the call.
- Narrowing a followed pointer to null is refuted in `assume_values` and in
  `apply_spec` alike (`HeapState::forced_null`).
- A value computed by a comparison records the comparison
  (`Provenance::comparisons`), and a test of it assumes the comparison.
- A narrowing integer cast keeps a value that fits the target type.
- `free` of a maybe-null value forks into the null path and the released path.

## What would break it again

- Adding a place that narrows a value without going through `forced_null`.
  There are two today; a third is the same bug.
- Writing the implied non-null into `path` "to make the refutation simpler".
- Treating `dereferenced` as part of a spec. It is not, and the tests
  `a_callee_that_dereferences_its_parameter_is_latent_until_a_caller_passes_null`
  and `a_demand_composes_through_a_caller_that_forwards_its_parameter` fail the
  moment it is.
