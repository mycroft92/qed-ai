# Juliet: the answer key

```
./benchmarks/juliet/fetch.sh            # once: about 150 MB, checksum-pinned, into vendor/ (gitignored)
./benchmarks/juliet/run.sh              # lower, analyze, score, diff against the baseline
./benchmarks/juliet/run.sh CWE416       # one class
WORK=/tmp/jl ./benchmarks/juliet/run.sh # keep the IR, findings and miss lists to read
./benchmarks/juliet/run.sh --bless      # rewrite the baseline, then read the diff
```

Takes about a minute. Needs `jq` and the Clang plugin built.

## Why it exists

[`../run.sh`](../run.sh) lowers real programs nobody here wrote and reads what the
checkers say. It can show **false positives**, but not what was missed, because it
does not know the bugs. Juliet is NIST's collection of small programs with a bug
planted in a function called `*_bad` and fixed variants called `*good*`, in dozens
of control-flow shapes (flow variants `01`–`18`, then `21`–`84` for data passed
through calls, globals, unions, function pointers, arrays and structs). Someone
else wrote the answer key, so two numbers can be read off:

| Column | Meaning |
|---|---|
| `cases` | test cases in the class (a multi-file case, `…_54a.c` to `…_54e.c`, is one) |
| `lowered` | cases whose `_bad` function the front end produced |
| `detected` | cases where a `_bad` function drew a finding **of the class's issue type** |
| `false-pos` | cases where a `good` function drew one |

`cwes.tsv` says which issue type counts for which class. A leak in a use-after-free
test is not a use-after-free: Juliet's `goodG2B` functions leak on purpose
("POTENTIAL INCIDENTAL"), and counting that would score every one as a failure.

C only, and the heap-related classes only. Juliet's injection, crypto and race
classes are not what QED looks for.

## What it is not

Not a precision measure. Juliet's patterns are formulaic and a tool can be tuned to
them; the real-code corpora in `../` stay the measure of false positives that
matter. This is the measure of recall.

`models/support.qed` stands in for Juliet's `io.c` (`printLine` reads the string it
is given; `globalReturnsTrue` returns 1, …). `io.c` itself lowers since the
wide-string fix, but a model of `printLine` that dereferences its argument is what
makes "use after free" visible through it: the real one calls `printf`, which has no
model.

## What the first run found

Baseline: `baselines/juliet.txt`. Each item below is a worklist entry with evidence.

**Found and fixed while building this.** A wide string literal aborted the Clang
plugin and took the whole unit with it (300 files; `clang-plugin/bug_summaries/005`).
`exit`/`abort` did not end a path in the heap domain, so every guarded allocation
was an `unchecked-allocation`. A `NULL` anywhere in a procedure turned every integer
`0` in it into a pointer, so `for (i = 0; i < 1; i++)` ran twice
(`qed-absint/bug_summaries/006`). That last fix **cost recall**: CWE416 fell from
118 to 58, because the old number depended on counters being unknowable.

**1. A counted loop cuts every path through it (recall). Fixed.** `for (i = 0; i <
100; i++) data[i] = 5;` is 100 iterations and `unroll` is 3, so nothing after it was
reached. Counted loops are now left by summary and the finding carries
`WidenedLoop` (`docs/HEAP.md` §11 item 26): CWE416 is back to 118 of 138. What is
still cut is a loop with a `break` or `return`, a symbolic bound, or a body that
calls something.

**2. Constants the analysis cannot see (false positives). Mostly fixed.** The IR now
carries a global's initializer, `const` and internal linkage, and a global that never
changes is read as its initializer (`docs/HEAP.md` §11 item 27): good-function findings
went from 194 to 166, and to 83 once the `uninitialized` checker read them too and a
`static` defined in many units stopped being dropped (HEAP.md item 27). What is left:
variants 08 and 11 branch on `staticReturnsFalse()` and
`globalReturnsFalse()`: `uninitialized` now reads a callee that returns one constant
(HEAP.md item 30), taking good-function findings to 37, though a callee whose result
depends on another call is still unknown (the latent/manifest treatment is not built);
variant 66 was a summary that could not find the caller's array element (fixed, HEAP.md item
28); 67 passed a struct by value, whose fields hang off the callee's own formal cell and so
never reached the summary (fixed, HEAP.md item 29); and variants 10 and 14 read an
external non-const global (`globalTrue`), which is a constant only if the artifact is
the whole program: the benchmark passes `--whole-program` and defines those three
globals in `models/support.qed` (HEAP.md item 31). **Good-function findings are now 0.**
Read that number for what it is: Juliet's patterns are formulaic, `--whole-program` is
an assumption the real corpora are not run under, and the tool was tuned against this
suite. It says the rules are right for these patterns, not that precision on real code
is perfect; `../run.sh --analyze` is that measure.

**3. Data that crosses a boundary the domain cannot follow (recall).** Flow variants
34 (union; the plugin refuses union locals, 136 procedures), 44 and 65 (function
pointer), 45 and 68 (a global written in one function, read in another), 66 and 67
(array or struct holding the pointer), 54–84 (a chain of calls).

**4. Initialization is tracked per cell, not per element (CWE457).** `int_array_malloc_no_init`
and `…_partial_init` are the bulk of the 380 misses; `alloca` is not modelled.

**5. No `open`/`close` model, no invalid-free issue type (CWE775, CWE590).**
`open_no_close` and `w32CreateFile_no_close` are 76 of the 81 CWE775 misses, and
CWE590 (free of a stack address or global) is 0% because there is nothing to detect
it with. The row is kept at 0 on purpose.

**6. Check-after-use (CWE476, 18 cases).** `*p = x; if (p == NULL) …` is reported
by Juliet as a null dereference. QED does not report a pointer of unknown provenance,
by design; the pattern is a different finding (an inconsistent null check).

## Reading it

A miss is a case id in `$WORK/<class>.missed`; the lowered IR for it is in
`$WORK/<class>/`. Start with the `_bad` function in the C file, then the IR, then
`qed analyze --checkers heap` on that file alone with `--models benchmarks/juliet/models`.
