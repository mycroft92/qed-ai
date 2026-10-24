# 005 — pointer arithmetic lost what it pointed into

- **Found**: 2026-10-24, reading the sds findings
- **Crate**: `qed-absint`
- **Status**: fixed
- **Commit**: the heap-checker commit

## Symptom

Five `memory-leak` findings on sds, none real:

```c
sh = s_malloc(hdrlen+initlen+1);
s = (char*)sh + hdrlen;             // the payload pointer
return s;                           // "sh is never released"
```

and, after that was fixed, three more where the buffer *was* freed:

```c
s_free((char*)s - sdsHdrSize(s[-1] & SDS_TYPE_MASK));    // frees sh
```

## Root cause

`p + n` produced a fresh value with nothing linking it to `p`, so the allocation
looked unreachable the moment only the offset pointer was kept — which is how
every length-prefixed buffer in C is written. Releasing `s - header` released
only that derived value, leaving `sh` allocated.

A second effect: interval arithmetic was applied to pointers. `newsh + 8` for a
non-null `newsh` came out as "anything but 8", which does not exclude zero, so
`if (s == NULL) return NULL;` after a successful `realloc` was a feasible path
and the old block leaked on it.

## Why it was not caught

`BinOp` is untyped, so the domain could not tell `p + 8` from `n + 8`, and every
fixture that did arithmetic did it on integers.

## The fix, and the design decision it rests on

**Types decide what is a pointer.** The IR types loads, stores, casts and call
results; those mark values as pointers (`Provenance::pointers`). Arithmetic with
exactly one pointer operand makes a fresh value, non-null iff its base was, and
links it to the base with an `Origin` edge. Reachability follows `Origin`, a use
of the derived pointer after `free(base)` finds the base invalid, and releasing a
derived pointer releases everything it was derived from — in the callee and
again when the callee's release is applied in the caller.

Two corollaries recorded here because they are the same mistake from the other
side. Storage kept in an array at a symbolic index is treated as escaped, since
two symbolic indices are never unified (`a[n] = malloc()`, `free(a[i])`).
And the return expression is evaluated before the node's trailing scope
metadata, or `return &local` names a fresh cell rather than the invalidated one.

## What would break it again

- Giving pointer arithmetic back to the interval domain.
- Releasing only the value passed to `free`.
- Evaluating `ret` after `exit_scope`.
