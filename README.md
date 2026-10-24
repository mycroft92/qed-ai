# QED

An abstract-interpretation static analysis platform, written in Rust.

QED lowers real programs into a typed, language-neutral core IR and runs a
library of abstract-domain checkers over it. It reports at **source level**:
you should never have to read IR to understand, verify, or fix a finding.

```
clang-plugin/tests/scopes.c:15:19: warning: the value stored in `scratch` is never read
    liveness [dead-store] in inner_block_dead_store (sound)

    14 |   {
    15 |     int scratch = n * 2;
       |                   ^ the value stored in `scratch` is never read
    16 |     scratch = n * 3; // dead: nothing reads scratch after this

    clang-plugin/tests/scopes.c:15:9: `scratch` declared here
            int scratch = n * 2;
```

> **Status: early.** Eight checkers, C and most of C++, text/JSON/SARIF output,
> no build capture yet. What is here is tested (about 500 tests) and the
> architecture is settled. See [Where this is going](#where-this-is-going).

---

> **New here?** [`docs/book/`](docs/book/README.md) explains the whole tool in
> plain language, phase by phase.

## Contents

- [Install](#install)
- [Quick start](#quick-start)
- [Analyzing a whole build](#analyzing-a-whole-build)
- [The two workflows](#the-two-workflows)
- [Command reference](#command-reference)
- [Understanding a finding](#understanding-a-finding)
- [The checkers](#the-checkers)
- [Logging and debugging](#logging-and-debugging)
- [Writing your own checker](#writing-your-own-checker)
- [How it works](#how-it-works)
- [Coverage: what the analyzer could not see](#coverage-what-the-analyzer-could-not-see)
- [Where this is going](#where-this-is-going)
- [License](#license)

---

## Install

You need Rust (2024 edition) and, for analyzing C or C++, an LLVM development
install matching the plugin.

```bash
./scripts/setup.sh               # builds both, then proves they work
```

It checks prerequisites, builds the analyzer and the Clang plugin, and then
verifies the two together by lowering a real file and asserting the expected
findings — because a plugin that builds but cannot be *loaded* by the Clang on
this machine is the commonest way to get stuck.

`--release` for an optimized analyzer, `--check` to verify an existing build
without rebuilding, `--skip-plugin` if you only want the Rust side. Doing it by
hand instead:

```bash
cargo build --release
cmake -S clang-plugin -B clang-plugin/build \
      -DCMAKE_PREFIX_PATH="$(brew --prefix llvm)"
cmake --build clang-plugin/build
```

On Linux, point `CMAKE_PREFIX_PATH` at your LLVM install instead. The Rust side
builds and tests without the plugin — frontend tests skip themselves when it is
absent, so `cargo test` works on a machine with no Clang headers.

Check what you built:

```bash
$ qed version
qed 0.1.0
  commit:   3e6f384d7834da1370ee5e52930b20d6ce2b4f21
  describe: 3e6f384-dirty
  date:     2026-08-08T10:21:59+05:30
  profile:  release
  tree:     dirty
```

Every report carries this. A finding you cannot tie to a commit is a finding
you cannot reproduce.

---

## Quick start

Analysis happens in two steps, and they are deliberately separate.

### 1. Source → IR

The Clang plugin walks the real Clang AST and writes textual IR:

```bash
clang -fplugin=clang-plugin/build/qed-emit-ir.so \
      -Xclang -plugin-arg-qed-emit-ir -Xclang out=build/foo.qed \
      -fsyntax-only src/foo.c
```

For C++, add `-x c++ -std=c++17`. Use `out=-` to write to stdout instead.

### 2. IR → findings

```bash
qed analyze build/foo.qed
```

That is the whole pipeline for one file. For a real project, describe the build
once and let QED drive both steps — see
[Analyzing a whole build](#analyzing-a-whole-build).

### Or use the scripts

[`scripts/`](scripts) wraps both steps and finds the plugin, Clang, and the
binary for you. [`tests/`](tests) holds C programs that each say at the top
what they expect.

```bash
./scripts/run.sh path/to/your.c         # any file, anywhere
./scripts/run.sh --list                 # the bundled examples
./scripts/run.sh dead_stores            # expect six findings
./scripts/run.sh aliasing               # expect none
./scripts/run.sh aliasing --show-ir     # print the IR first

./scripts/trace.sh aliasing read_through_alias   # watch the live sets
./scripts/incremental.sh                         # the incremental demo

./clang-plugin/smoke.sh                 # the deliberately-buggy fixtures
```

---

## Analyzing a whole build

One file is a demo. A project is a set of translation units, each compiled with
its own flags, linked into one or more artifacts — and that is what a *spec*
describes.

```json
{
  "version": 1,
  "units": [
    {"id": "u_parse", "workdir": "/src/proj", "source": "lib/parse.c",
     "argv": ["clang", "-c", "-Iinclude", "-DFEATURE_X", "lib/parse.c", "-o", "build/parse.o"],
     "object": "build/parse.o", "ir": "build/parse.qed"},
    {"id": "u_main", "workdir": "/src/proj", "source": "src/main.c",
     "argv": ["clang", "-c", "-Iinclude", "-DFEATURE_X", "src/main.c", "-o", "build/main.o"],
     "object": "build/main.o", "ir": "build/main.qed"}
  ],
  "artifacts": [
    {"id": "app", "kind": "executable", "members": ["u_parse", "u_main"],
     "external": ["/usr/lib/libc.so"]}
  ]
}
```

Then two commands:

```bash
qed build   --spec build.json     # compile commands -> one .qed per unit
qed analyze --spec build.json     # pool per artifact -> findings
```

### Why two commands and not one

**Phase one needs the toolchain. Phase two needs only text.**

A translation unit is not a file — it is a file *plus* the flags it was
compiled with. `-I`, `-D`, `-std` and the target triple change which
declarations exist and what they mean; lowering `parse.c` without the
`-DFEATURE_X` the build used produces IR for a program nobody compiled. Those
flags, and the headers they point at, exist only on the machine that built it.

Phase two reads `.qed` files and nothing else. No compiler, no headers, no
build tree — the source can be deleted and the analysis still works. So:

```bash
# on the build machine
qed build --spec build.json
tar cf ir.tar build/*.qed build.json

# on the CI machine, days later, with no toolchain
qed analyze --spec build.json --cache qed.cache
```

### The artifact is the unit of analysis, not the file

`parse.c` calling `validate()` from `check.c` sees only a declaration. Nothing
interprocedural can be answered one file at a time, so the pool that gets a
call graph is the set of units that were **linked together**.

Each artifact is analyzed in its own context with its own summary store, and
findings carry the artifact they were found in. A unit belonging to two
artifacts is analyzed twice — which is correct rather than wasteful, because a
library linked into two executables really is two programs, and a call that is
unresolved in one may be defined in the other.

### `qed build`

| Option | Meaning |
|---|---|
| `--spec <path>` | The build to lower (required) |
| `--jobs <n>` | Worker threads (default: available cores) |
| `--stop-on-error` | Stop at the first unit that will not compile |

Units are independent, so they lower in parallel. By default one broken file
does not stop the other nine hundred.

It reports what it produced, and what it could not:

```
lowered 47 of 47 units: 892 of 907 procedures (98.3%)

procedures with no body, by cause:
     11  variadic functions are not modelled
      4  member access through an unnameable record

these are invisible to every checker. A procedure with no body is not
analyzed and produces no findings — see docs/MODELS.md to describe one.
```

### Loose files are a spec too

`qed analyze a.qed b.qed` synthesizes a one-artifact spec internally. Single-file
mode is the *same code path*, not a second one — a parallel path would drift,
and the drift would show up as findings that appear in one mode and not the
other.

### Writing the spec

For now, by hand or from a script. A capture tool that observes a build and
writes one — Bear-style, or from `compile_commands.json` — is deliberately a
separate program: see [Where this is going](#where-this-is-going).

---

## The two workflows

QED is built for exactly two, and one binary serves both.

### Full build check

Analyze everything. Run it nightly, or on `main`.

```bash
qed build   --spec build.json
qed analyze --spec build.json --cache build/qed.cache
```

The call graph spans every file, so procedures are analyzed **callees first**
and interprocedural findings work across translation units.

### Incremental CI check

Analyze only what a change can have affected, against the cache the full build
produced.

```bash
qed analyze --spec build.json --cache build/qed.cache --require-warm
```

```
qed: analyzed 2 procedure(s) (1 changed, 1 affected), reused 847 from cache
```

**What "affected" means.** A change in `f` can introduce a bug in its caller
`g` without `g` changing a character. QED re-analyzes `g` too, because the
finding belongs there. Reporting only on changed *files* misses precisely the
bugs interprocedural analysis exists to catch.

**Why it stays fast.** Propagation up the call graph stops as soon as a
recomputed summary matches the cached one — which is almost always immediately,
because most edits do not change what a function promises its callers.

**A cache is what makes a run incremental — not the spec.** The same
`build.json` serves both workflows, because it describes what was compiled and
how it links, not what changed. So:

- **`--cache <path>` given** → incremental against it, and it is updated.
- **no `--cache`** → a full analysis of every artifact.

Both are first-class. A full build from a spec is the nightly, the first run on
a machine, and any run before a cache exists. Either way the run reports what
it did:

```
qed: analyzed 2 procedure(s) (1 changed, 1 affected), reused 847 from cache
qed: analyzed 892 procedure(s) in full (no cache)
```

**`--require-warm` is for the PR job.** With `--cache` alone, a cache that
turns out to be empty still falls back to a full run — which inside a pull
request is a forty-minute surprise, and how people end up disabling the check.
`--require-warm` makes it a failure instead, so the job says "the cache is
missing" rather than quietly doing the nightly's work.

### Moving the cache between machines

The full build and the CI run are usually different hosts, so copy the cache
file across:

```bash
scp build-machine:/build/qed.cache ./build/qed.cache
```

This is supported, not merely tolerated. The cache stores no absolute paths, no
interner indices, and no machine-dependent hashes; it records the analyzer
build that wrote it and discards its own contents if a different build opens
it. A stale cache makes a run slow, never wrong.

---

## Command reference

```
qed check    [--print] [--errors-only] <file.qed>...
qed build    --spec <spec.json> [--jobs <n>] [--stop-on-error]
qed analyze  [options] <file.qed>... | --spec <spec.json>
qed checkers list | describe <name>
qed version  [--short]
```

### `qed check`

Parse IR and report well-formedness problems. No analysis. This is what a
frontend tests itself against, and it keeps working when every checker is
broken.

| Option | Meaning |
|---|---|
| `--print` | Write the canonical form to stdout |
| `--errors-only` | Report errors, not warnings |

### `qed analyze`

| Option | Meaning |
|---|---|
| `--spec <path>` | Analyze a captured build instead of loose files |
| `--format text\|json` | Output format (default `text`) |
| `--out <path>` | Write the report here instead of stdout |
| `--checkers <a,b>` | Run only these |
| `--disable <a,b>` | Run everything except these |
| `--cache <path>` | Use (and update) a summary cache; makes the run incremental |
| `--rebuild` | Ignore cached entries, analyze everything, rewrite the cache |
| `--require-warm` | Fail if the cache is empty rather than doing a full run |
| `--jobs <n>` | Worker threads (default: available cores) |
| `--sequential` | One component at a time |
| `--explain <id>` | Why one finding was reported |
| `--diagnostic <path>` | Write a support bundle |
| `--findings-db <path>` | Record this run, with history across runs |
| `--models <dir>` | Describe procedures the analysis base has no source for |

`--sequential` changes execution order, never findings. Output is sorted before
rendering, so parallel runs are byte-identical to sequential ones and diffable
in CI.

### Exit codes

| Code | Meaning |
|---|---|
| `0` | Ran to completion, nothing to report |
| `1` | Ran to completion, found something |
| `2` | Did not run to completion — bad input, missing file, internal error |

Keeping 1 and 2 apart is what lets CI distinguish "your code has a bug" from
"the analyzer broke". A tool that returns the same code for both gets turned
off the first time it breaks.

### Streams

Machine output on stdout, diagnostics and logs on stderr, always. So
`qed analyze --format json > findings.json` is correct with no further thought.

---

## Diagnosing a wrong verdict

Every finding carries a **stable id** — a hash of what the finding is, not
where it landed — so it survives reruns, machines, and edits elsewhere in the
file:

```
reader.c:7:10: error: this pointer is null here and is dereferenced
    heap [null-dereference] in read_setting (bounded-complete)  id daa83bb9fadd
```

### `--explain <id>`

```bash
qed analyze --explain daa83bb9fadd build/*.qed
```

```
finding 34df3f409b9f
  checker    heap [null-dereference]
  soundness  bounded-complete
  procedure  mixed
  at         approx.c:9:10

  this pointer is null here and is dereferenced

   8 |   use_ptr(&guard);
   9 |   return *p;
     |          ^ this pointer is null here and is dereferenced

how it got there
  1. approx.c:9:10: dereferenced here, and every path reaching it leaves the pointer null

what the analysis had to assume
  - `unknown_alloc` has no summary; its effects are unknown
  - `use_ptr` has no summary; its effects are unknown
  - `guard` has its address taken, so its value is tracked conservatively

  A wrong verdict is usually one of these having been too coarse.
```

That last section is the point. A false positive is always some approximation
having been too coarse, so the approximations that *actually applied* to this
finding are recorded during the analysis and reported with it. They also appear
under `this rests on:` in the ordinary report — a reader who disagrees with a
finding should not have to ask anyone what the analyzer assumed.

| Approximation | Means |
|---|---|
| `address-taken` | The variable's address escaped, so its value is tracked conservatively |
| `missing-summary` | A callee had no summary; its effects are unknown |
| `unresolved-call` | A call with no statically known target |
| `widened-loop` | A loop invariant was widened — the usual cause of a false positive in a loop |
| `non-convergent` | The fixpoint hit its limit; everything derived from it is a guess |
| `incomplete-input` | The run did not see everything it needed |

### `--diagnostic <path>` — the support bundle

When the explanation is not enough and someone else has to look, this packages
the analyzer's input *and* output together:

```bash
qed analyze --diagnostic ./bundle build/*.qed        # a directory, to read
qed analyze --diagnostic bundle.json.gz build/*.qed  # one file, to send
```

```
bundle/
  manifest.json   which analyzer build ran, how it was invoked, when
  report.txt      the findings as the user saw them
  report.json     the same, with the stable id per finding
  ir/*.qed        the exact IR that was analyzed
  README.txt      how to replay it
```

The `ir/` directory is what makes it reproducible: it is precisely what the
analyzer read, so the run can be repeated anywhere.

```bash
cd bundle && qed analyze ir/*.qed          # same findings, same ids
qed analyze --explain <id> ir/*.qed
```

That usually matters more than it sounds, because **source often cannot be
shared and IR often can** — it has already discarded comments and preprocessor
text, and it is what the analyzer actually reasoned about.

The `.gz` form is one self-describing JSON document with the IR inlined, for
sending: IR is repetitive text and compresses by roughly 3–4×, which beats a
support thread asking for one more file at a time.

### Keeping findings across runs

```bash
qed analyze --findings-db findings.redb build/*.qed
```

```bash
$ qed findings --db findings.redb list
c9986625d4af  regressed  seen   2x  runs 1-3  this pointer is null here and is dereferenced
```

A file of findings answers "what is wrong now". Only a record across runs
answers the question anybody in front of a report actually has: **is this new,
or has it been there for months? was it fixed last week and has it come back?**
Every finding has a stable id, so tracking one over time only needs the
sequence to have been kept.

| `status` | Means |
|---|---|
| `new` | Not in the previous run |
| `open` | In both |
| `fixed` | Present before, absent now, and a **full** run looked |
| `regressed` | Fixed at some point, and back |

Status only moves to `fixed` on a full run. A finding missing from an
*incremental* run was not necessarily fixed — it may not have been looked at,
and treating that as a fix would report phantom progress.

The database also stores the **source text** each finding points at, because a
report that highlights code has to have the code, and by the time anyone opens
it the working tree has usually moved on.

It is meant to be read by other tools, so its schema — not any API — is the
contract: [`docs/FINDINGS_DB.md`](docs/FINDINGS_DB.md). Values are JSON in a
`redb` file; a consumer needs a `redb` reader and nothing else.

```bash
qed findings --db findings.redb runs      # every run
qed findings --db findings.redb show <id> # one finding, as JSON
```

### Describing what you cannot analyze

Every real program calls things whose source is absent — `malloc`, a vendor
SDK, a register write behind inline asm. Treating them all as unknown is sound
and useless; guessing is fast and wrong. Describe them instead:

```bash
qed analyze --models models/ build/*.qed
```

A model is a `.qed` file with a hand-written body. The textual IR is
human-writable by design, so this needs no new format — the call graph sees it,
the scheduler analyzes callees first, and summaries land before any caller needs
them.

Three rules, all enforced rather than assumed:

- **A real definition always wins.** If your program defines `malloc`, that is
  what runs; the model is reported as shadowed.
- **One model per procedure.** Two is a load error, never last-wins.
- **A finding says when it rests on one.**

```
what the analysis had to assume
  - `get_config` was described by a model, not analyzed from source
```

That last one is what makes a wrong verdict traceable to a bad model rather
than mystifying. Full design, including the tiers and where intrinsics fit,
in [`docs/MODELS.md`](docs/MODELS.md).

### Step by step

When you want the analysis itself rather than its conclusion:

```bash
qed --trace read_setting analyze build/*.qed
```

## Understanding a finding

```
reader.c:7:10: error: this pointer is null here and is dereferenced
    heap [null-dereference] in read_setting (bounded-complete)

     6 |   int *p = get_config();
     7 |   return *p;
       |          ^ this pointer is null here and is dereferenced
     8 | }

    reader.c:7:10: used here
            return *p;
```

Line by line:

- **`reader.c:7:10`** — where. Paths are shortened against your working
  directory in text output and kept absolute in JSON.
- **`P1`** — priority: `P1` highest offenders, `P2` minor offences, `P3` warnings.
- **`heap`** — which checker.
- **`[null-dereference]`** — the issue type. This is the stable id to use in
  suppressions and CI config; it never changes meaning.
- **`in read_setting`** — the procedure.
- **`(bounded-complete)`** — **the soundness basis**, see below.
- **The snippet** — the actual code, with a caret at the column.
- **The trace** — how the analysis got there, each step with its own source.

### Soundness is declared, per finding

You should never have to guess what silence means.

| Basis | What it promises |
|---|---|
| `sound` | If the checker is silent, the property holds. False positives possible, false negatives not. |
| `bounded-complete` | Exhaustive up to some limit, silent past it. |
| `heuristic` | Usually right. Neither direction guaranteed. |
| `degraded` | Sound in principle, but this run had incomplete input. |

### JSON output

```bash
qed analyze --format json --out findings.json build/*.qed
```

Each result carries `checker`, `issue_type`, `procedure`, `loc`, `message`,
`soundness`, `artifacts`, `trace`, and `source_line` — so an IDE or review bot
needs nothing but the report, even if the source has since moved.

---

## The checkers

```bash
$ qed checkers list
liveness         sound      finds stores whose value is never read
missing-return   sound      finds value-returning procedures that can fall off the end
heap             bounded-complete  finds use-after-free, null dereference, leaks, and dangling stack addresses by exploring an abstract heap

$ qed checkers describe heap
heap  —  finds use-after-free, null dereference, leaks, and dangling stack addresses by exploring an abstract heap
  soundness: bounded-complete
  reports:
    use-after-free        error    memory       memory is used or released after it was already released
    null-dereference      error    correctness  a pointer that is null is dereferenced
    memory-leak           warning  memory       allocated memory is never released
    …
```

### `liveness` — dead stores

A `store` whose value no path reads. Usually the wrong variable was assigned,
an error code was ignored, or an update landed after the last read.

Sound with respect to the IR: a variable whose address escapes is treated as
always live, so it under-reports rather than over-reports.

### `missing-return` — falling off the end

A value-returning procedure with a path that reaches the end without a
`return`. The frontend already lowers that to `unreachable`, so the analysis
exists only to decide whether such a node is *reachable* — a branch the
analysis can refute must not be reported.

Sound with respect to the IR: reachability is over-approximated, so silence is
a guarantee and the errors run towards false positives.

### `uninitialized` — reading a variable before it is assigned

Reports in **two buckets**, because one would be unusable:

| | Meaning |
|---|---|
| `uninitialized-read` | **no** path to this read assigns the variable |
| `maybe-uninitialized-read` | some paths assign it, some do not |

The split exists because of correlated conditions:

```c
if (cond) { var = 5; }
...
if (cond) { x = var + 5; }   // no execution reads an unassigned var
```

A single merged must-analysis reports here, and is not wrong on its own terms
— the CFG contains the path *¬cond then cond*. That path is infeasible, but one
set of variables per program point cannot record that the two `cond`s are the
same value. This is the pattern that made GCC's `-Wmaybe-uninitialized` a
warning many projects switch off.

So the checker keeps the paths apart. It runs under disjunctive execution beside
the interval-set scalar domain: the alternative that skipped the assignment also
carries `cond == 0`, the second test refutes it, and the alternative is dropped.
No path-condition domain is involved. The correlated case above is silent.

The weaker bucket remains for what the scalar half cannot relate — guards on
different expressions, a variable whose address escapes, a value a call may have
changed, or a procedure that branches past the alternative bound — and says so
in the finding, which keeps the stronger bucket a claim worth acting on.

**Both are P1**, deliberately. Severity says *how bad if real* — an
indeterminate read is undefined behaviour either way — and *how sure* is what
`Soundness` records, per finding.

### `heap` — memory errors

One checker, several issue types, because they are one analysis read several
ways: a bounded symbolic execution over an abstract heap, whose every finding is
a path that really exists in the model of the program.

| Issue type | What is wrong with the heap |
|---|---|
| `use-after-free` | an address released by `free`/`fclose` is used, or released again |
| `use-after-scope` | an address whose variable has left scope is dereferenced |
| `null-dereference` | a value that is exactly zero is dereferenced |
| `unchecked-allocation` | the same, where the null exists only because an allocation failed |
| `memory-leak` | an allocation is neither released nor reachable when the procedure returns |
| `resource-leak` | the same, for a handle: a `FILE *`, a descriptor |
| `stack-address-escape` | the address of a local is still reachable after the variable is gone |
| `uninitialized-memory-read` | a field or allocated cell nothing has written is read |
| `constant-address-dereference` | a constant non-zero address is dereferenced — **off by default**, since memory-mapped I/O is written exactly this way |

```c
void f(void) {
  char *p = malloc(8);
  if (p) { free(p); *p = 1; }
}
```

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

**Silence proves nothing.** The search is bounded, and a bound that is hit is
recorded on every finding from that procedure as "the search was cut off at …".
A finding is real; the absence of one is not a guarantee. That is what
`bounded-complete` means, and why this is not declared `sound`.

**Latent and manifest.** Dereferencing something the caller supplied is not a
finding — it is a demand on the caller, kept in the procedure's summary. When a
caller cannot meet the demand (it passes null, or a freed pointer), the bug
becomes manifest *at that call*, and the finding names the callee that
dereferences it.

**The C library is described by models**, built into the binary
([`models/libc.qed`](models/libc.qed)): `malloc`, `calloc`, `realloc`, `strdup`,
`free`, `fopen`, `fclose`. `--no-default-models` turns them off and `--models
<dir>` adds your own; see [`docs/MODELS.md`](docs/MODELS.md). Without a model a
call is unknown, and the checker says so on every finding that depends on it.

**`unchecked-allocation`** is a separate issue type so that a codebase whose
allocator aborts can switch it off without losing a pointer that is null for a
reason of the program's own.

See [`docs/HEAP.md`](docs/HEAP.md) for the domain and what it gives up.

---

## Logging and debugging

Five levels, with fixed meanings:

| Level | What it shows | Volume |
|---|---|---|
| `error` | The tool could not do what was asked | per failure |
| `warn` | Analyzable, but something was lost | rare |
| `info` | Phase boundaries: file parsed, schedule built, findings emitted | per file |
| `debug` | Structure: WTO shape, iteration counts, widening events | per node |
| `trace` | Abstract state before and after **every instruction** | per instruction |

```bash
qed -v analyze file.qed                       # info
qed --log-level debug analyze file.qed
qed --banner --log-format json analyze file.qed
qed --log-file run.log analyze file.qed

QED_LOG=warn,qed_driver=debug qed analyze *.qed      # per-crate filters
```

For "why did it conclude *that*", there is a dedicated flag:

```bash
qed --trace read_setting analyze file.qed
```

It prints the abstract state around every instruction of one procedure, plus
every widening and narrowing step at its loop heads:

```
TRACE exec at=1 instr=Call { ret: Some(%n0), callee: Const(Fun(get_default)) } state=({%n0 ↦ Null}, {&p ↦ ⊤})
TRACE exec at=2 instr=Store { lhs: Lvar(&p), rhs: Var(%n0) }                   state=({%n0 ↦ Null}, {&p ↦ Null})
```

It is scoped to one procedure and implies `--sequential`, because at this level
the engine emits a line per instruction per iteration and interleaved traces
from several procedures are unreadable. `./scripts/trace.sh <file> <procedure>`
wraps it and trims the repeated span fields.

---

## Writing your own checker

Start with [`tutorials/`](tutorials):

0. [What you need to know first](tutorials/00-background.md) — the background
   worth having, in the order to get it, and the parts you can defer.
1. [Writing a domain](tutorials/01-writing-a-domain.md) — a lattice, five
   operations, and the laws that keep it honest.
2. [Writing a checker](tutorials/02-writing-a-checker.md) — turning a domain
   into findings, with liveness as the worked example.
3. [A checker from scratch](tutorials/03-a-checker-from-scratch.md) — build one
   end to end in about sixty lines.

Before starting work in any crate, read its `bug_summaries/` folder. They
record what broke, why, and what was decided — so a fix does not get
"simplified" back into the bug it prevented. Format in
[`docs/BUG_SUMMARIES.md`](docs/BUG_SUMMARIES.md).

---

## How it works

```
  C / C++ source
        │  clang-plugin/   a C++ Clang plugin walks the AST
        ▼
  textual IR (.qed)        ◄── frontends and the analyzer meet here, and nowhere else
        │
        ▼
  call graph → Tarjan SCC condensation → waves of independent work
        │
        ▼  rayon across each wave, callees before callers
  per procedure: CFG view → weak topological order → fixpoint → invariants
        │
        ▼
  checkers read the invariants, report findings, leave summaries
        │
        ▼
  findings quoted against the original source
```

Two levels, and the line between them is load-bearing:

- **The core IR** (`qed-ir`) is typed, lvalue-preserving, language-neutral, and
  *semantically inert*. It describes what a program says, never what an
  analysis concludes.
- **The analysis framework** (`qed-absint` and up) supplies domains, transfer
  functions, the fixpoint engine, summaries, and scheduling. Every checker is a
  domain plus a transfer function; everything else is shared.

Design documents:

| Document | Covers |
|---|---|
| [`CLAUDE.md`](CLAUDE.md) | The standing rules and what QED is |
| [`docs/IR.md`](docs/IR.md) | The core IR, what was left out, and why |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | How the pieces interlock |
| [`docs/LATTICES.md`](docs/LATTICES.md) | Setting a lattice over a program |
| [`docs/FIXPOINT.md`](docs/FIXPOINT.md) | WTO iteration, widening, narrowing |
| [`docs/DRIVER.md`](docs/DRIVER.md) | Call graph, SCCs, scheduling, parallelism |
| [`docs/CLI.md`](docs/CLI.md) | Command surface and the build spec |
| [`docs/BUG_SUMMARIES.md`](docs/BUG_SUMMARIES.md) | How defects get recorded |

### Crates

| Crate | Role |
|---|---|
| `qed-ir` | Typed, inert core IR and interners |
| `qed-textual` | Parser and printer; the frontend contract |
| `qed-frontend-c` | Drives the Clang plugin: one compile command in, IR out |
| `qed-absint` | Domains, combinators, CFG views, WTO fixpoint |
| `qed-report` | Issue types, findings, traces, source anchoring |
| `qed-checkers` | One module per checker |
| `qed-summaries` | Typed sharded store, content hashing, `redb` cache |
| `qed-driver` | Call graph, SCC scheduling, parallel and incremental execution |
| `qed-findings` | Findings kept across runs, for reporting tools to read |
| `qed-cli` | The `qed` binary, and the build spec |
| `clang-plugin/` | C++ Clang plugin |

---

## Coverage: what the analyzer could not see

Lowering is **all-or-nothing per procedure**. A construct the frontend cannot
model does not produce a worse body — it produces no body, and the emitter
writes a bodiless `declare`. That is the honest choice, but it has a failure
mode worth stating plainly:

> A procedure the frontend refused is invisible to every checker, and the run
> still exits 0.

Not a false positive. No answer at all, reported as success. So every run ends
with what it could *not* look at:

```
No issues found.

what was not analyzed
  112 of 118 procedures had a body
  6 called procedures had no body, so nothing was concluded about them:
      __builtin___memcpy_chk
      __builtin_object_size
      ...
  a call to one of these is treated as unknown: it may do anything,
  so findings that depend on what it does were not reported.
  `--models <dir>` describes them (docs/MODELS.md).
```

Only procedures **called from analyzed code** are named. Every C program
declares `malloc`; listing them all would train you to skip the section that
matters.

The same figure is in the JSON, under `summary.coverage`.

### Measured against real code

A frontend's own fixtures cannot find what a frontend cannot see — they are
written in the vocabulary of what it already supports, so they pass forever.
[`benchmarks/`](benchmarks) lowers six pinned real-world C corpora plus a C++
standard-library one and reports coverage against checked-in baselines:

```bash
./benchmarks/fetch.sh     # once
./benchmarks/run.sh       # coverage, diffed against the baselines
```

Every gap closed so far was found this way, not by reading the code: string
literals (from a logging call), enum constants (tinyexpr), `__func__` (sds),
float exponents in the *lexer* (cJSON's `DBL_EPSILON`). Baselines are a
ratchet — a change that lowers coverage needs a reason in the commit message.

---

## Where this is going

Built and tested:

- Core IR, textual round-trip, well-formedness validation
- Clang frontend for C, and C++ classes, methods, virtual dispatch, references,
  lambdas, and block scopes
- WTO fixpoint engine with widening delay, narrowing, and property-tested
  domain laws
- Liveness/dead-store checker, and the heap checker: use-after-free, null
  dereference, leaks, dangling stack addresses, with summaries and models
- Call graph, SCC condensation, wave scheduling, `rayon` parallelism
- Summary cache with content hashing, transportable between machines
- Incremental analysis driven by that cache

Not yet:

- **Build capture** — a tool that *observes* a build and writes the spec.
  Deliberately a separate program: see [below](#the-orchestrator)
- **A sound heap analysis** — the heap checker under-approximates, so silence
  proves nothing; an over-approximating counterpart is a separate piece of work
- **C++ object lifetime** — constructors, destructors, `new`/`delete`
- **Anonymous-namespace class methods** still share one name across units —
  the narrow remainder of [translation-unit identity](#translation-unit-identity)

### The orchestrator

`qed build` and `qed analyze` are the two halves, and they work. What is still
missing is the thing that *drives* them for a real build, and it belongs at the
top rather than inside either half:

```
        ┌──────────── orchestrator ────────────┐
        │                                      │
   observe a build            per unit:  plugin -> .qed      (independent,
   -> spec                                                    parallel,
        │                     per artifact: .qed + models      cacheable)
        │                                   -> analyze
        └──────────────────────────────────────┘
```

The reason it is a separate layer and not a flag on the existing pair:

- **A unit must stay independently runnable.** Lowering one translation unit is
  the thing that can be cached, retried, distributed, or reproduced by hand
  when a lowering looks wrong. Burying it inside an orchestrator loop takes
  that away.
- **The two halves have different dependencies.** One needs a toolchain, the
  other needs text. An orchestrator that owns both would drag the compiler
  requirement into the analysis machine, which is exactly what the split
  exists to prevent.
- **Stitching is its own job.** Pooling `.qed` per link target, resolving which
  models apply, and deciding what an `external` library means are decisions
  about a *program*, not about a translation unit or an abstract domain.

So the orchestrator calls the pieces; it does not absorb them.

### Translation-unit identity

**Built**, for free functions. Two translation units that include the same
header used to produce two procedures with one name; now each carries its unit
(`clamp@validate_c_2e5a2075`). The fix is deliberately **not** a registry that
hands out unique ids: identity has to be *derived*, not *allocated*.

An allocated id depends on insertion order, which depends on directory
iteration order and on what else happened to be lowered first — so the same
unit lowered twice would get different names, and phase one could no longer run
in parallel or on a different machine. That is the mistake
[`crates/qed-summaries/bug_summaries/001`](crates/qed-summaries/bug_summaries/001-interned-handles-are-not-content.md)
already records in another form.

The identity is available locally, at lowering time:

- a C `static` function is **TU-local by definition**, so it is qualified by its
  unit — the same trick `static` locals already use (`counting$counter`);
- an anonymous-namespace function in C++ is the same case;
- a non-static `inline` function in a header is the **same function** under the
  ODR, so it must *not* be qualified — it must collapse to one definition, and
  two units disagreeing about its body is a real defect worth reporting.

A store still helps, but for *detecting* collisions rather than for allocating
names: two definitions claiming one name should be reported, never silently
resolved by whichever was loaded last.

---

## License

Copyright © 2026 Madhukar Yerraguntla. All rights reserved.

**Free for personal and academic use.** Individuals, students, educators, and
academic researchers may use, modify, and distribute QED at no cost.

**Commercial use requires a paid license.** That includes use inside a
for-profit company — even on your own code — and any product or service built
on QED. Contact **madhukar.yerraguntla@gmail.com**.

Full terms in [`LICENSE`](LICENSE). This is not an OSI-approved open source
license.

QED reports *possible* defects. It produces false positives and false
negatives, and must not be relied upon as the sole basis for any safety,
security, or correctness claim.
