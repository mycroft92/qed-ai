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

**1. A counted loop cuts every path through it (recall).** `for (i = 0; i < 100;
i++) data[i] = 5;` is exactly 100 iterations and `unroll` is 3, so nothing after it
is reached. This is the CWE416 `int`/`long`/`int64_t`/`struct` misses, and it will
be most of real code's "initialize a buffer, then use it". `docs/HEAP.md` §11 item 7
predicted the cut and called it the posture working; the evidence says it is the
largest recall loss. The `paths` budget counts admissions per node over the whole
exploration, so simply raising `unroll` spends it on one path. It wants a loop
decision: summarize a loop whose condition is a constant bound, or exit a loop at
the bound with what it writes forgotten and say so on the finding.

**2. Constants the analysis cannot see (false positives).** Flow variants 04–14
branch on a value that is fixed but not written as a literal. `static const int
STATIC_CONST_FALSE = 0;`, `GLOBAL_CONST_FIVE` and `globalTrue` are globals, and the
IR has no global initializers, so `if (STATIC_CONST_FALSE)` forks and the dead
branch's `data = NULL; data[0]` is reported (CWE401, CWE775, and the `uninitialized`
half of CWE457). That needs an initializer on `Global` in the IR, emitted by the
plugin for `const` globals with constant initializers, and a read of one in the
heap and scalar domains. Variants 08 and 11 branch on `staticReturnsFalse()` and
`globalReturnsFalse()` instead: `uninitialized` is intraprocedural and does not read
what a callee returns, so it needs the latent/manifest treatment the scalar
checkers are waiting for. Variants 17, 66 and 67 account for about 35 of CWE401's
126 false positives and have a different cause that has not been read yet.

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
