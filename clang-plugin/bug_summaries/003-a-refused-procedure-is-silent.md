# 003 — Half of ordinary C was refused, and nothing said so

- **Found**: 2026-08-09, writing a `noreturn` test that reported nothing
- **Crate**: `clang-plugin`
- **Status**: fixed for the constructs found; the measurement is now permanent
  in `benchmarks/`
- **Commit**: the frontend-breadth change

## Symptom

A three-procedure test for `noreturn` handling produced zero findings. The
checker was correct; all three procedures had been refused, because one of them
called `panic("bad input")` and the frontend could not lower a string literal.

A survey of twelve ordinary C functions found **seven refused**, five of them
for a string literal alone:

```
a has no body: unsupported lvalue: StringLiteral       <- log_msg("hello")
b has no body: unsupported lvalue: StringLiteral       <- return "hello"
d has no body: unsupported lvalue: StringLiteral       <- strlen("hi")
e has no body: unsupported lvalue: StringLiteral       <- printf("%d\n", n)
g has no body: static or extern local variables are not modelled
j has no body: unsupported expression: InitListExpr    <- struct P p = {1, 2}
```

## Root cause

Not one bug — four missing constructs. What made it a *bug summary* rather than
a feature list is the failure mode they share.

Lowering is all-or-nothing per procedure, which is the right call: a body with
a plausible-looking hole would be worse than no body. But the consequence had
never been stated:

> A refused procedure is invisible to every checker, and the run still exits 0.

Not a false positive. Not a wrong answer. **No answer**, reported as success.
The analyzer looked clean on code it had never read.

Each construct then compounded it. `printf` and `puts` are in most functions
that do anything; refusing string literals removed most of a real file. And
because the frontend's own tests were written against what it already
supported, every one of them passed.

## Fix

Four constructs, then five more the measurement turned up:

| | |
|---|---|
| string literals | `Const::Str` already existed in the IR; only the lowering was missing. A literal is an array lvalue in static storage, so it denotes its own address and array-to-pointer decay is the identity on it. |
| aggregate initializers | A store per member through `Lfield`/`Lindex`, reading Clang's **semantic** form so designated initializers arrive in declaration order with the gaps filled. Zero-fill is explicit, capped by `kInitializerBudget`. |
| `static` locals | A global named inside a procedure: no `var_begin`, no `exit_scope`, and **no initializing store in the body** — one there would reset the variable on entry. The name is qualified (`counting$counter`) because two procedures may each declare `counter`. |
| the comma operator | Both sides always run, so unlike `&&` it needs no control flow. |
| enum constants | Clang leaves an enumerator as a bare `DeclRefExpr` with no `LValueToRValue` cast, so it fell through to "unsupported expression". This took out 16 procedures in `tinyexpr`. |
| `__func__` | A string literal, once those worked. |
| compound literals | An initializer list needing a synthetic local to have an address. |
| float exponents | See `crates/qed-textual/bug_summaries/001`. |
| records from headers | See `004`. |

## Why the tests did not catch it

They were written against the frontend's own vocabulary. A fixture suite
authored alongside the lowering can only test what someone thought to
implement — it is a closed loop, and it will pass forever.

Real code is the open loop. Every gap here came from running the frontend over
code nobody here wrote:

- `noreturn` test → string literals
- 12-function survey → initializers, static locals
- cJSON → the comma operator, then float exponents in the *lexer*
- tinyexpr → enum constants
- sds → `__func__`
- log.c → compound literals
- stb_sprintf → functions defined in headers (still open)

## What changed beyond the fixes

`benchmarks/` now measures coverage — procedures with a body over procedures
attempted — across six pinned real-world C corpora, with checked-in baselines.
Coverage went 89.2% → 90.3% during the session as the histogram was worked
down, and the histogram is the worklist: it says which construct costs the most
procedures, ordered by evidence instead of by guess.

The standing rule this leaves behind:

> A frontend's test suite cannot tell you what a frontend cannot see. Only code
> you did not write can do that.
