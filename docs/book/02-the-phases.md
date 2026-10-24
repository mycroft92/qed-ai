# 2. The phases

This chapter is the map. It follows one program from source to finding, naming
each phase and saying exactly what passes to the next. Later chapters open each
phase up.

There are **two commands** and **nine phases**.

```
qed build     phases 1–2     (needs the compiler)
qed analyze   phases 3–9     (needs only text)
```

## The nine phases at a glance

| # | Phase | Takes in | Hands on | Where |
|---|---|---|---|---|
| 1 | **Describe the build** | a build (compile commands) | a **spec**: units and artifacts | `qed-cli/spec.rs` |
| 2 | **Lower** | one source file + its flags | one **`.qed`** file of textual IR | `clang-plugin/`, `qed-frontend-c` |
| 3 | **Load** | `.qed` files, models | a **`Module`** per file, checked | `qed-textual`, `qed-ir` |
| 4 | **Group** | modules and the spec | one pool of modules per **artifact** | `qed-cli/analyze.rs` |
| 5 | **Order** | a pool of procedures | **waves** of independent components, callees first | `qed-driver` |
| 6 | **Analyze a procedure** | one procedure + its callees' summaries | **invariants** (or explored paths) | `qed-absint` |
| 7 | **Check** | the invariants | **findings** and a **summary** | `qed-checkers` |
| 8 | **Collect** | findings from every worker | one sorted, de-duplicated **issue log** | `qed-report` |
| 9 | **Report** | the issue log + the original source | text, JSON or SARIF, and an exit code | `qed-report`, `qed-cli` |

Phases 5–7 repeat: for each wave, for each procedure. Phase 7's summary is the
only thing that flows *backwards* in the table — a callee's summary is read when
its caller is analyzed in phase 6.

Here is the same list as a picture. The two boxes are the two commands.

```
┌─────────────────────────── qed build ───────────────────────────┐
│                                                                 │
│  build.json ──► (1) spec ──► (2) lower each unit                │
│                                   │  clang plugin               │
│                                   ▼                             │
│                              unit.qed  unit.qed  unit.qed …     │
└───────────────────────────────────┬─────────────────────────────┘
                                    │   text, and nothing else
┌───────────────────────────────────┼─────────── qed analyze ─────┐
│                                   ▼                              │
│  (3) load + check  ◄── models/libc.qed (built in), your models   │
│            ▼                                                     │
│  (4) group by artifact                                           │
│            ▼                                                     │
│  (5) call graph → SCCs → waves                                   │
│            ▼                                                     │
│  ┌─ for each wave, in parallel across components ─────────────┐  │
│  │ (6) analyze one procedure ─► (7) checkers read the result  │  │
│  │              ▲                          │                  │  │
│  │              └─── callee summaries ◄────┘ write summary    │  │
│  └─────────────────────────────────────────────────────────────┘  │
│            ▼                                                     │
│  (8) merge, de-duplicate, sort      ──► issue log                │
│            ▼                                                     │
│  (9) quote the source, render ──► text | JSON | SARIF + exit code│
└──────────────────────────────────────────────────────────────────┘
```

## Following the running example

Our function:

```c
void f(void) {
  char *p = malloc(8);
  if (p) { free(p); *p = 1; }
}
```

**1. Describe the build.** Nothing to do for one file. `qed analyze f.qed`
quietly makes a spec with one unit and one artifact called `default`. For a real
program, a build tool records every compile command.

**2. Lower.** The Clang plugin walks the real syntax tree and writes text. `f`
becomes a handful of nodes: a call to `malloc`, a branch on `p`, a call to
`free`, a store through `p`. File `f.qed`.

**3. Load.** `qed` reads `f.qed`, builds a data structure, and checks it is
well-formed (every temporary assigned before use, every jump lands somewhere).
It also loads the built-in model of `malloc` and `free`, because `f.qed` only
*declares* them.

**4. Group.** One artifact, `default`.

**5. Order.** `f` calls `malloc` and `free`; neither has a body, so they are
leaves. `f` is in the last wave.

**6. Analyze.** The heap checker walks `f` path by path. On one path `malloc`
returned null and nothing happens. On the other, `p` points at fresh storage;
`free` marks that storage "released"; the store tries to write to released
storage.

**7. Check.** That store is a fault: *use after free*. The checker turns it into
a finding with a trace: allocated here, freed here, used here. It also leaves a
summary for `f`, so anything that calls `f` knows what `f` does to memory.

**8. Collect.** One finding.

**9. Report.**

```
f.c:5:21: P1: this pointer was freed and is used here
    heap [use-after-free] in f (bounded-complete)

    f.c:4:13: allocated here
    f.c:5:12: freed here
    f.c:5:21: used here

    this rests on:
      - `free` was described by a model, not analyzed from source
      - `malloc` was described by a model, not analyzed from source
```

Exit code 1: findings were reported.

## The handoffs, and what each one promises

A handoff is where one phase trusts the one before it. These are the promises,
and they are worth knowing because every serious bug in a pipeline like this
lives in a broken promise.

| From → to | The promise | What breaks it |
|---|---|---|
| spec → lower | each unit has the exact flags it was compiled with | a capture that missed `-D` flags lowers a program nobody built |
| lower → load | the text parses, and a procedure is either fully lowered or absent | a hole in a body would be worse than no body, so a construct the lowering cannot model drops the *whole* procedure to a bare `declare` |
| load → group | every `.qed` is valid IR | an invalid file is refused, not analyzed |
| group → order | one artifact's modules are the whole linked program | a unit that belongs to no artifact is warned about and not analyzed |
| order → analyze | every callee is analyzed before its callers (except inside recursion) | an unresolved call, such as a function pointer |
| analyze → check | invariants hold at every node | non-convergence, which is reported rather than hidden |
| check → collect | each finding says how sure it is and what it assumed | a checker that forgets to record an approximation |
| collect → report | the same input gives the same output | thread timing — so findings are sorted before they are printed |

Two of these deserve a sentence more.

**"A refused procedure is invisible."** The most dangerous failure in this
design is not a false alarm; it is a procedure the front end could not lower. It
becomes a bare declaration, no checker looks at it, and the run still exits 0.
QED measures this: the report ends with a **coverage** line saying how many
procedures were analyzed and how many were called but had no body.
`benchmarks/` exists to catch this kind of loss on real code (chapter 13).

**"Same input, same output."** QED runs in parallel, but the result does not
depend on which thread finishes first. Findings are sorted (priority, then
soundness, then file and line) before printing, and every search budget is counted in steps,
never in seconds. A report that changes between runs cannot be compared in CI.

## What goes wrong between phases (and what you will see)

| Symptom | Phase | Likely cause |
|---|---|---|
| `qed: N unit(s) belong to no artifact` | 4 | the spec captured compiles but not the link |
| a `.qed` file is rejected with an IR error | 3 | a front-end bug; the validator names the node |
| `declare` with no body, called from analyzed code | 2 | a C construct the lowering refused; shows in coverage |
| a finding says "rests on a model" and looks wrong | 7 | the model is wrong, not the checker |
| `some summaries did not stabilize` | 5/6 | a recursive group never settled; its findings are guesses |
| a different count each run | 8 | should never happen; file a bug |

## The one rule that shapes everything

> **Phase 1–2 need the toolchain. Phase 3–9 need only text.**

It is why `qed analyze` works on a machine with no compiler, why the cache can
move between machines, and why checker tests are written directly in the IR
instead of in C. Each of the next chapters is one slice of this picture.

Next: [from source to IR](03-from-source-to-ir.md).
