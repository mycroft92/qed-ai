# tests/

C and C++ programs to run the analyzer against by hand. Every file says at the
top what it expects, so a surprise is a real signal.

```bash
./scripts/run.sh --list
./scripts/run.sh aliasing
```

> These are **not** part of `cargo test`. The automated suites live elsewhere:
> checker behaviour is pinned in `crates/qed-checkers/tests/` as textual IR (so
> it does not move when the frontend changes), frontend lowering is pinned by
> the goldens in `clang-plugin/tests/`, and the end-to-end incremental run is
> `crates/qed-cli/tests/incremental.rs`. These files are for looking at.

| File | Expects |
|---|---|
| `aliasing.c` | **No findings.** Stores that look dead and are not, because the value is read back through a pointer. |
| `dead_stores.c` | **Six dead stores.** Nothing here has its address taken, so the checker reasons exactly. |
| `null_deref.c` | **Three null dereferences** — one local, one only visible across a call, one on a single path. Two near-misses that must stay silent. |
| `correlated_conditions.c` | **One `uninitialized-read`, nothing else.** Two guards on the same value; the paths are kept apart and the infeasible one refuted, so the safe read is silent. |
| `incremental/` | Three files for `scripts/incremental.sh`; see below. |

## Why the first two are a pair

`aliasing.c` and `dead_stores.c` are the same question from both sides, and
between them they pin the escape handling in liveness.

A dead-store checker is only useful if it is quiet on correct code. Every
function in `aliasing.c` contains a store a naive reading calls dead:

```c
int read_through_alias(void) {
  int x;
  int *p = &x;
  x = 5;        // looks dead
  return *p;    // ...but this reads it
}
```

The read at `return *p` lowers to `%n1 = load %n0` — it mentions no variable at
all. The checker only gets this right because `alias_read` treats any read
through a pointer as a read of every address-taken variable. Watch it happen:

```bash
./scripts/trace.sh aliasing read_through_alias
```

`dead_stores.c` is the other half: no address is ever taken, so the analysis is
exact and every store below really is discarded. If a change makes the checker
quieter, that file catches it; if it makes it noisier, `aliasing.c` does.

## correlated_conditions.c

The file is the case that decides whether an uninitialized-read checker is
usable:

```c
if (x == 1) { a = 5; }
...
if (x == 1) { y = a + 5; }   // no execution reads an unassigned `a`
```

Both guards test the same value, so the read is safe — but the two conditions
lower to two *different* SSA temporaries, `%n0` and `%n2`, each loaded from
`&x`. A set-of-variables analysis has no way to record that they are the same
value, and the CFG genuinely contains the path *¬(x==1) then (x==1)*.

A single merged state would report it: the CFG genuinely contains that path.
The checker runs under `Disjunctive` beside the interval-set scalar domain, so
the alternative that skipped the assignment carries `x != 1` and the second
guard refutes it. Only `never_assigned` is reported, as `uninitialized-read`,
where there is nothing to argue about.

This is the pattern that made GCC's `-Wmaybe-uninitialized` a warning many
projects switch off. The `maybe` bucket remains for guards the scalar half
cannot relate; it was a false positive here before it was fixed here.

```bash
./scripts/run.sh tests/correlated_conditions.c --checkers uninitialized
```

## null_deref.c

The interprocedural case is the point:

```c
int *get_default(void) { return 0; }              // always null
int  read_default(void) { int *p = get_default(); return *p; }   // reported
```

Neither procedure is wrong alone. The bug exists only in the composition, which
is what summaries are for. The near-misses matter as much: a callee that
*might* return null and a pointer reassigned before the dereference are left
alone, because a null that does not reach the dereference is not a bug.

A null on **one** branch only is reported, as it is a real path. The first
checkers here reported only what was null on every path; the heap checker
reports paths.

## incremental/

Three files, one of which changes:

| File | Role |
|---|---|
| `config_v1.c` | `get_config()` returns null — the bug |
| `config_v2.c` | the fixed version |
| `reader.c` | dereferences the result; **byte-identical across both runs** |
| `util.c` | unrelated; must be reused from the cache, not re-analyzed |

```bash
./scripts/incremental.sh
```

The finding is in `reader.c`, and it clears when `config.c` is fixed — without
`reader.c` changing a character. That is a changed summary propagating to its
caller, and it is why an incremental run reports on the *re-analyzed* set
rather than on changed files.

## Adding a case

Put the expectation in a comment at the top, one behaviour per function, and
name the function after what it demonstrates. If a case is worth keeping
honest, add it to `crates/qed-checkers/tests/` as textual IR too — that version
is the one that will not drift when the frontend changes how it lowers a loop.
