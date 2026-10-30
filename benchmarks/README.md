# Benchmarks: how much real code can the frontend actually see?

```
./benchmarks/fetch.sh      # once — pulls the corpora into vendor/ (gitignored)
./benchmarks/run.sh        # lower everything, diff against the baselines
./benchmarks/run.sh --analyze   # and run the checkers over what lowered
                                # (the release build: exploring paths in debug takes minutes)
```

---

## Why coverage is the metric

Lowering is **all-or-nothing per procedure**. When the walker meets a construct
it does not model it abandons the body, and the module emitter writes a
bodiless `declare` instead of a `define`. That is the honest thing to do — a
body with a plausible-looking hole in it would be worse — but it has a
consequence that is easy to miss:

> A procedure the frontend refused is invisible to every checker, and the run
> still exits 0.

There are no false positives from a refused procedure. There are no findings at
all. So the analyzer looks clean on code it never read, and nothing in the
output says so.

Small hand-written fixtures do not surface this, because they are written
against what the frontend already supports. Real code does, immediately. The
first survey that prompted this suite found **7 of 12** ordinary C functions
refused, five of them for containing a string literal — which is to say, for
logging.

So the number tracked here is:

```
coverage = procedures with a body / procedures the frontend was asked to lower
```

and the histogram underneath it — *which construct* cost the most procedures —
is the worklist. It is ordered by evidence rather than by guess, which is the
whole point of running it.

---

## The corpora

Pinned to exact commits in [`corpora.tsv`](corpora.tsv). Pinning to a branch
would make the baseline move when upstream moves, which tells you nothing about
the frontend.

| Corpus | What it exercises |
|---|---|
| [cJSON](https://github.com/DaveGamble/cJSON) | string handling, recursive descent, tagged unions |
| [inih](https://github.com/benhoyt/inih) | small embedded-style parser, callbacks |
| [log.c](https://github.com/rxi/log.c) | logging — i.e. string literals and varargs |
| [tinyexpr](https://github.com/codeplea/tinyexpr) | function-pointer tables, enums, anonymous unions |
| [sds](https://github.com/antirez/sds) | heavy pointer arithmetic, flexible array members |
| [stb_sprintf](https://github.com/nothings/stb) | single-header, macro-dense, deliberately gnarly |
| `cxx_stdlib` (local) | `std::string`, `std::vector`, `std::map` |

Nothing is vendored into the repository. The corpora are other people's code
under their own licences, and a pinned commit plus a fetch script says exactly
as much as a copy would. Corpora that *do* ship here live in
[`local/`](local/), marked with `-` for the repo — used where the point is to
pin a behaviour rather than to measure someone else's code.

---

## Baselines

`baselines/*.txt` are checked in, and `run.sh` diffs against them. A change in
coverage shows up in review as a diff rather than as a number nobody was
watching.

They are a **ratchet, not a target**. Going up is the normal direction; going
down needs an explanation in the commit message. `--bless` rewrites them, and
the diff is the thing to read afterwards.

One caveat: the `cxx_stdlib` baseline depends on the libc++ shipped with the
local toolchain, so its type and procedure counts can differ between machines.
Treat a diff there as a question, not a regression.

### Findings baselines

`baselines/*.findings.txt` are the second ratchet, written by
`run.sh --analyze` and requiring `jq`. Coverage says what the analyzer could
*see*; these say what it *concluded*.

They exist because a precision claim nobody measured is an argument. The
interval-set work — a value domain that can represent `x != 0`, so that
`if (d != 0)` stops being reported — changed **no finding on any corpus here**.
That is worth knowing, and it was only knowable because the measurement
existed. Read a diff here the same way: a change is a claim about real code,
and the commit message should say which way.

Every checker runs, named explicitly, **including issue types that are off by
default**. Those are precisely the ones worth watching: the evidence for
turning one on is how it behaves on real code, and `by default:` in each file
separates the two counts. A new checker joins the baselines the day it is
registered, because the list is read from the binary.

Two things are normalized out, and neither can be left in a checked-in file:

- **Absolute paths.** Findings carry them, which is right for a report read on
  the machine that produced it and wrong for a baseline.
- **Translation-unit tags.** An internal-linkage procedure is named
  `fac@tinyexpr_c_a0a06d6c`, where the suffix hashes the file's *absolute*
  path — so it differs per checkout. The baseline records `fac`.

---

## What the numbers say today

**89% overall**, and the remaining failures are a short, specific list:

| Construct | Procedures lost | Notes |
|---|---|---|
| anonymous unions / structs in a record | 14 | all in tinyexpr; needs a union representation, or field flattening |
| `CXXConstructExpr` / `CXXBindTemporaryExpr` | 4 | object lifetime — build-order step 7, behind the heap domain |
| variadic definitions | 3 | `va_list` needs a representation |
| `PredefinedExpr` | 2 | `__func__`; lowers to a string constant, now that those exist |
| `CompoundLiteralExpr` | 2 | `(struct P){1, 2}` — an initializer list needing a temporary |
| `CXXOperatorCallExpr` in lvalue position | 1 | `s[i]` on a `std::string` |

`stb_sprintf` reports 0/0, which is a finding rather than a pass: every one of
its functions is `static` and defined **in the header**, and the emitter walks
only the main file's declarations. That rule is right for procedures in general
— nobody wants every inline function in every system header lowered — but it
means header-only libraries, and the `static inline` helpers that fill embedded
project headers, are skipped entirely. Fixing it needs translation-unit
identity in `Procname` first, or the same function lowered from two `.c` files
becomes two conflicting definitions of one name.

### The C++ split

`cxx_stdlib` is deliberately half and half, and the boundary is clean:

- **Methods on an object that already exists lower fine.** `std::string`
  becomes an opaque record and `size()` becomes an ordinary call — exactly the
  shape a summary-based analysis wants, and exactly what a model can describe.
- **Constructing one does not.** Every failure is `CXXConstructExpr` or
  `CXXBindTemporaryExpr`.

That is not an accident of the standard library; it is object lifetime, which
CLAUDE.md's build order already parks behind the heap domain. Abstract
addresses and per-address attributes are what a constructor call needs
somewhere to *go*.

---

## Adding a corpus

Append a tab-separated line to `corpora.tsv`:

```
name<TAB>owner/repo<TAB>commit-sha<TAB>file1.c,file1.h<TAB>-I. -DFLAG
```

Resolve a tag to its commit first:

```sh
curl -s https://api.github.com/repos/OWNER/REPO/commits/TAG | python3 -c 'import sys,json;print(json.load(sys.stdin)["sha"])'
```

A header-only library needs a translation unit that asks for the
implementation; put it in `drivers/<name>.c` and `fetch.sh` will copy it in.

Then `./benchmarks/fetch.sh <name> && ./benchmarks/run.sh --bless <name>`, and
check the baseline in with the change.

## Juliet

[`juliet/`](juliet/README.md) scores recall against NIST's planted bugs, which these
corpora cannot: they have no answer key.
