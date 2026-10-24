# 5. Loading a program

Phase two of the tool (`qed analyze`) starts here. This chapter covers phases 3
and 4: turning `.qed` files into checked, grouped programs, and bringing in
**models** for functions that have no source.

## Phase 3: parse and check

For each unit in the spec, `qed analyze`:

1. **Reads** the `.qed` file.
2. **Parses** it into a `Module` (crate `qed-textual`).
3. **Validates** it (crate `qed-ir`, chapter 4).

If parsing fails, the error is printed with the file name and position and the
unit is skipped. If validation finds errors, they are printed (each names the
node and the problem) and the unit is skipped. QED never runs on IR it knows is
broken.

The other units are still analyzed, but a skipped unit makes the run end with a
**tool error** (exit code 2) even if no findings were reported. It is never a
silent "clean" result.

## Phase 4: group into artifacts

Chapter 3 said the artifact is the unit of analysis. Here is where that
happens. The spec lists which units belong to which artifact. For each artifact
QED:

1. Loads **all** of that artifact's units first. Ordering callees before callers
   (chapter 6) cannot be done one file at a time.
2. Creates a **fresh summary store** (chapter 12) used only for this artifact.
   Summaries never leak from one artifact to another: a function that is defined
   in one program may be genuinely unknown in another, and carrying a summary
   across would claim knowledge the link does not support.
3. Runs the whole analysis (phases 5–8).
4. Tags every finding with the artifact it came from.

Units that belong to no artifact are not analyzed. QED says so out loud:

```
qed: 3 unit(s) belong to no artifact and were not analyzed
```

This is nearly always a capture that saw the compiles but missed the link step.

## Models: functions with no source

Real programs call functions QED has no source for: `malloc`, `free`, `fopen`,
system calls, third-party libraries. What should the analysis assume?

Three bad answers:

- *"They do nothing."* Wrong: then `free(p)` does not free anything, and
  use-after-free is invisible.
- *"They could do anything."* Wrong in the other direction: every call becomes an
  unknown, and nothing can be proved about the memory around it.
- *"Hard-code them in the checker."* Wrong because every checker would need its
  own copy, and users could not fix a wrong one.

QED's answer is the **model**: a short description of the function, written in
the same IR the program is written in. Here is the built-in model of `calloc`:

```
define calloc(&count : u64, &size : u64) : *void !0:0 {
  #entry [start]:
    %n0 = call __qed_alloc() : *void !0:0
    jmp #ok, #fail
  #ok [prune]:
    prune [if] %n0 !0:0
    call __qed_init(%n0 : *void) : void !0:0
    ret %n0
  #fail [prune]:
    prune [if] not %n0 !0:0
    ret %n0
}
```

Read it aloud: *"calloc returns fresh storage or null. If it is not null, the
storage has contents (it is zeroed). If it is null, it returns null."*

The names starting with `__qed_` are **intrinsics**: a tiny fixed vocabulary
(`alloc`, `open`, `free`, `close`, `init`, `nondet`, `assume`) that the heap
domain gives a meaning to. The model says *what happens*; the checker decides
*what that means*. This is why one model serves every checker.

### Where models come from, and who wins

| Source | When |
|---|---|
| `models/libc.qed` | built into the binary: `malloc`, `calloc`, `realloc`, `strdup`, `free`, `fopen`, `fclose` |
| `--models <dir>` | your own `.qed` files; can be given more than once |

- `--no-default-models` turns the built-in ones off.
- **A real definition always wins.** If the program has its own `malloc` with a
  body, that is used and the model is ignored.
- **Your model beats the built-in one.** If you supply `malloc`, the built-in is
  dropped for you.
- **Two of your own models for the same function is an error**, not "last one
  wins". Silent last-wins is how you end up debugging why `malloc` behaves
  differently depending on directory order.

A malformed model is a hard error, validated as strictly as the program itself:
a bad model would poison every caller.

### Trust is recorded

A model is an assumption. When a finding depends on one, QED says so on the
finding:

```
this rests on:
  - `free` was described by a model, not analyzed from source
```

If a result looks wrong, the first question is: *is the model right?* The
finding shows which ones were used. Findings **inside** a model are removed (no
one wants a dead-store warning in a stub); findings that merely *rest on* one
keep it.

### What is not modelled yet

`memcpy`, `memset`, string functions, and C++ `new`/`delete`. A call to a
function with neither a body nor a model is **unknown**, and every finding that
depends on it says so.

## What passes on

By the end of phase 4, for each artifact there is:

- a list of checked modules (the program),
- a list of model modules,
- an empty summary store,
- and a table from each procedure to its source file, so findings can be tied
  back to real files later.

## What phases 3–4 do not do

- They do not decide an order. That is next.
- They do not look inside any procedure.
- They do not run any checker.

## Where to read more

- [`MODELS.md`](../MODELS.md) — the three tiers of model, precedence, and why
  there is no universal knowledge base.
- [`CLI.md`](../CLI.md) — the command line.

Next: [deciding the order](06-deciding-the-order.md).
