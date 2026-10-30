# 006 — the integer zero became a pointer, and a call that does not return returned

- **Found**: 2026-10-24, running the Juliet suite (CWE415, flow variant 17)
- **Crate**: `qed-absint`
- **Status**: fixed (the second half exposes a limit that is recorded below, not fixed)
- **Commit**: the Juliet harness commit

## Symptom

A double free that is not there:

```c
char *data = malloc(10);
if (data == NULL) { exit(-1); }
for (j = 0; j < 1; j++) { free(data); }     // "freed here … passed to free here"
```

The loop ran twice. Removing `char *p = NULL;` from the procedure made the finding
go away, which is what made it findable.

## Root cause

Two separate defects met in one report.

1. **A literal is one shared value, and pointer-ness was a mark on a value.**
   Every `0` in a procedure is the same `AbsVal`, so that `p == NULL` and
   `q == NULL` agree about what they compare against. `NULL` is a *cast of that
   literal to a pointer type*, and a cast to a pointer type marks its operand as a
   pointer. So after `p = NULL`, the `0` in `int j = 0` was a pointer, `j + 1` was
   pointer arithmetic (non-null, nothing an interval can say), and `j < 1` held on
   a second trip round the loop. Bug summary 005's rule — types decide what is a
   pointer — was right, and its implementation attached the decision to a value
   that does not belong to one type.

2. **`call [noreturn] exit(…)` was ignored by the heap domain.** The flag has been
   in the IR since the start and `missing_return` reads it. The heap domain
   carried on past `exit`, so `if (p == NULL) { exit(1); }` was not a null check,
   and every guarded allocation in Juliet was an `unchecked-allocation`.

## The fix

`HeapAnalysis::as_pointer`: a literal used as a pointer becomes its own value
(`pointer_literals`), with the same constraint, and that is what is marked. Used at
every site that marks (cast, load, store, call result). A call with
`flags.no_return` ends the path. Tests:
`a_null_pointer_does_not_turn_the_integer_zero_into_a_pointer`,
`a_call_that_does_not_return_makes_the_null_check_before_it_a_check`.

## What the fix exposed

Correct arithmetic makes `for (i = 0; i < 100; i++)` a loop of exactly 100
iterations, and `unroll` is 3, so every path through it is cut and **nothing after
a fixed-size initialization loop is reached**. Juliet's CWE416 detection fell from
118 of 138 to 58, because the earlier number had depended on `i` being unknowable.
`docs/HEAP.md` §11 item 7 predicted this ("a counting loop to 100 under
`unroll = 3` reaches no exit at all") and called it the posture working; Juliet is
the evidence that it is also the largest recall loss. See
`benchmarks/juliet/README.md`.

One real-corpus finding went with it: `sds.c:860` (`memory-leak`, `sdssplitlen`),
which depended on `elements` and `start` being treated as pointers because
`return NULL` appears in the same procedure. The sds baseline is re-blessed.

## Why it was not caught

Every fixture that wrote `NULL` was a pointer procedure; none also counted with an
integer zero. Reading findings on real corpora found nine other causes and not this
one, because the corpora's loops mostly are not bounded by a constant. A suite whose
bugs were planted by someone else, in many control-flow shapes, found it in an
afternoon.
