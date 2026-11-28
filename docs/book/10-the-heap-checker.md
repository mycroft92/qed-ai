# 10. The heap checker

The heap checker is the biggest part of QED and works differently from the other
checkers. It finds:

| Issue type | What went wrong |
|---|---|
| `use-after-free` | memory freed with `free`/`fclose` is used or freed again |
| `use-after-scope` | a pointer to a variable is used after the variable's scope ended |
| `null-dereference` | a pointer that is null is dereferenced |
| `unchecked-allocation` | the same, where it is null only because an allocation failed |
| `memory-leak` | allocated memory is neither freed nor reachable at return |
| `resource-leak` | the same, for a handle such as a `FILE *` |
| `stack-address-escape` | the address of a local is still reachable after the function returns |
| `uninitialized-memory-read` | a field or heap cell nothing has written is read |
| `constant-address-dereference` | a fixed non-zero address is dereferenced (**off by default**: memory-mapped hardware is written exactly this way) |

## Why it is a different kind of checker

Chapter 7 ended with two engines. The fixpoint engine **merges** states at joins.
The heap checker uses the other one, **exploration**, which does not.

Here is why. When two paths merge, a merged state describes both. For numbers
that is fine: `[1,1]` merged with `[5,5]` is `[1,5]`. For a heap it is a disaster.
"On one path `p` is freed; on the other it is not" becomes "`p` might be freed".
Then a later use of `p` is reported as a possible use-after-free, even if the two
paths never reach it together. The merge has *invented a path*.

The heap checker wants a stronger promise: **every finding is a real path.** So it
never merges. It follows paths one at a time. It gives up one thing in return: if
it finds nothing, that proves nothing, because it only looked as far as its
budget allowed. This is exactly `BoundedComplete`.

## The abstract heap

One state is a snapshot of memory at one point along one path. It has four parts:

| Part | Is | Reading |
|---|---|---|
| **Stack** | place → value | where each variable lives; what each temporary holds |
| **Graph** | address → edge → address | what points at what |
| **Attributes** | address → facts | `Allocated`, `Invalid(reason)`, `MustBeValid` |
| **Path condition** | value → range | what is known about numbers (the interval-set domain) |

The graph edges are labelled by *how* you get from one address to the next:
`Field(name)`, `Index`, or `Deref`. An address is made up when needed ("fresh
allocation #3"). `p->next->value` is `p`'s `next` edge, then its `value` edge.

The invalid reasons say *why* something is invalid: `Freed`, `Closed`,
`GoneOutOfScope`, `AllocationFailed`. This is how a trace can say "freed here".

Because the graph tracks what points at what, the heap domain is its own alias
analysis. After `int *p = &x; *p = 1;` it knows `x` is 1. The scalar domains
cannot know that and never will.

## The exploration engine, step by step

`explore` (in `qed-absint/src/explore.rs`) works like this:

1. Start at the entry with an initial state.
2. At each node, run its instructions on **every state** that arrived there.
3. At a branch, send each state to **both** successors. The `prune` at the top of
   each branch then checks the condition against that state, and if it
   contradicts, the state is dropped. So the two arms of an `if` stay separate to
   the end.
4. At a join, **do not merge**. Just keep going.
5. When a state reaches an exit, record it.

Two budgets keep this finite, and both are counts, never seconds:

| Budget | Value | Meaning |
|---|---|---|
| `unroll` | 3 | one path may visit one node at most 3 times (this bounds loops) |
| `paths` | 100 | at most 100 states are admitted at one node (the `High` effort) |

Whatever exceeds a budget is **dropped** and the drop is recorded. There is one
exception, for loops that can be summarized (next section). One more thing
is dropped without cost: a state that is no more informative than one already
explored at the same node (it is *subsumed*, by `leq`). That costs no budget and
loses nothing. The `leq` check is incomplete, so occasionally two equal states are
both explored; that costs time, never correctness.

### Counted loops are left by summary

A loop like `for (i = 0; i < 100; i++) data[i] = 5;` runs 100 times and `unroll`
is 3, so cutting it would mean nothing after it is ever reached. When the guard
compares a local with a constant and the body steps it by a constant
(`qed-absint/src/loops.rs` recognizes this, nested loops included), a path that
arrives at the head past the limit does not stop. The counter jumps to the value
where the guard fails, and everything the body wrote is **forgotten** but marked
as written, so the array is not reported as uninitialized. The code after the loop
then runs.

That is an over-approximation, and the tool says so. Every state carries the set
of abstractions its path has gone through; a finding takes the set of the path it
was found on and lists a **WidenedLoop** note for each loop, or an
**AbstractedCallee** note when the loop was inside a callee whose summary it
applied (a summary records whether the path it describes went through one). Such
a finding is labelled heuristic rather than bounded-complete. A finding on a path
that never reached the loop carries nothing. It refuses when it cannot name what the body writes: a call
in the body, a pointer the loop moves, a counter that is not a known constant, or
a forgotten variable that holds a pointer (forgetting the only reference to an
allocation would invent a leak). Those loops are cut, as before.

### Constant globals

`if (STATIC_CONST_FALSE)` must not fork. A global that is `const`, or `static` and
never written in its module (see chapter 4), is read as its initializer, and an
unknown call does not unsettle it. The branch guarded by it is refuted instead of
explored.

Order is fixed: nodes in successor order, states first-in-first-out. The same input
gives the same findings on any machine.

## Faults

When an instruction does something wrong to a state (loads from freed memory,
stores through null), the state does not just stop. The engine records a
**fault**: what kind, where, and the state it happened in. That is how a trace
exists: the state remembers where memory was allocated and where it was freed, and
the fault reads them back.

The checker then converts faults into findings. The same bug at the same place on
a hundred different paths is **one** finding: the site matters, not which path.

## Models make `malloc` and `free` mean something

`malloc` has no body in your program. The built-in model (chapter 5) is written
with the intrinsics:

- `__qed_alloc()`: new storage, or null. Forks the path in two.
- `__qed_free(p)`: release storage. `free(NULL)` does nothing.
- `__qed_open()` / `__qed_close(p)`: the same for handles. Closing null is a bug.
- `__qed_init(p)`: the storage now has contents.
- `__qed_nondet()` / `__qed_assume(c)`: an unknown value, and an assumption.

So `p = malloc(8)` produces two worlds: one where `p` is null and
(marked `AllocationFailed`), one where `p` points at a fresh, allocated block.

### Unchecked allocation is its own issue type

Every unchecked `malloc` is a possible null dereference *on the path where the
allocation failed*. That is true in almost all C, and it matters only where
allocation failure can be survived. Many programs abort on allocation failure and
never check. So those findings are classified separately as `unchecked-allocation`,
so a project can switch them off without losing a pointer that is null for its own
reason. Where a site is reachable both with and without an allocation failing, the
report is the one that does not need the failure, as the stronger claim.

## Summaries: latent and manifest

Now the interprocedural part. Suppose:

```c
void set_name(struct cfg *c) { c->name = "x"; }    // dereferences its parameter
void f(void)                 { set_name(NULL); }   // passes null
```

Analyzing `set_name` alone, `c` is a parameter. Is `c->name = ...` a bug? Not
necessarily. It is a **demand on the caller**: "`c` must point at valid memory".
So the checker does not report a finding in `set_name`. It records the demand in
the procedure's **summary**. This is called *abduction*: when the code needs a
fact about something the caller supplied, the checker adds the fact to the
procedure's precondition and carries on assuming it holds.

A bug whose cause is outside the function is **latent**. When `f` calls
`set_name(NULL)`, QED applies the summary, sees the demand is not met, and the
bug becomes **manifest**: a finding at the call in `f`, naming `set_name` as the
callee that dereferences and where.

### What is in a summary

A summary is plain data (not code), so it can be written to disk and read by
another run. For each way the procedure can run:

- the **precondition**: what the caller must supply,
- the **postcondition**: what the memory looks like after,
- the **return value**.

### Applying a summary at a call

Done by *substitution*: match the callee's precondition against the caller's
state, replacing the callee's made-up addresses with the caller's actual ones. If
no match exists, that case is dropped. Otherwise the callee's postcondition
replaces the matched part and the rest of the caller's state is left untouched.
This is the **frame rule**: reasoning about the callee without knowing the
caller's whole heap. It is the idea that lets the analysis scale, because each
function is analyzed once, and not once per caller.

### When a callee has no summary

`unknown_call`: the callee might do anything to anything reachable from its
arguments. QED then forgets what it knew about those, and records the unknown call
on any finding downstream of it. (Never "harmless": a missing summary means
*unknown*.)

## What a finding says about its limits

Every heap finding carries:

- **BoundedComplete**: this path is real; silence elsewhere proves nothing.
- **SearchTruncated** (if the budget was hit in this procedure): the search was
  cut off here. The finding is still real, but others past that point may be
  missing.
- **WidenedLoop** (if the path left a counted loop by summary): the loop was
  abstracted, so this path is not one real execution of it.
- **ModelUsed** for every modelled function the procedure calls.

## The lesson from the real corpora

Over a hundred unit tests passed before the benchmark corpora were run. Reading
the actual findings turned up **nine distinct false-positive causes**. Each
was fixed and became a test:

1. A null-check *after* a dereference being treated as a real branch.
2. A callee's precondition narrowing a pointer the caller had already followed.
3. `a || b` lowered through a temporary losing the link to the comparison.
4. A narrowing cast throwing away a constant.
5. `free(NULL)` demanded as valid. Now: null does nothing, non-null is checked.
6. Pointer arithmetic forgetting what the result points into (two ways).
7. Storage at a symbolic index treated as having escaped.
8. Freeing a derived pointer not freeing what it came from.

The lesson is recorded in the project instructions: **every claim that a checker
is precise is made by reading its findings on real code**, and only then. A test
suite written by the author tests what the author thought of.

## What the heap checker does not do (yet)

- Over-approximate. A sound counterpart (silence meaning safety) is separate future work.
- Model `memcpy`, `memset` or the string functions.
- Handle C++ `new`/`delete`, constructors and destructors.
- Export which comparisons a function returned, so a function returning
  `(p == NULL)` loses the link for its callers.
- Take `--effort`; the budget is fixed at `High`.
- Join recursion; recursion is iterated by the driver (chapter 6).

## Where to read more

- [`HEAP.md`](../HEAP.md) — design, decisions 1–24, and what it gives up.
- [`MODELS.md`](../MODELS.md) — how to describe a library function.
- `crates/qed-absint/bug_summaries/004`, `005` and `crates/qed-checkers/bug_summaries/003`.
- Tests: `crates/qed-absint/tests/heap_faults.rs`,
  `crates/qed-checkers/tests/heap.rs`.

Next: [findings and reports](11-findings-and-reports.md).
