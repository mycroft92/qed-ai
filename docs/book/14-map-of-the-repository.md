# 14. A map of the repository

Where things live, and which crate to open for which question.

## The layers

Each crate depends only on crates above it in this list, and that is enforced by
review, not by the compiler. It keeps the pieces replaceable.

| Crate | Role | Phase |
|---|---|---|
| `clang-plugin/` (C++) | walks the Clang syntax tree and writes textual IR | 2 |
| `qed-ir` | the IR's types, name tables, well-formedness check | 3 |
| `qed-textual` | parser and printer for the textual IR | 3 |
| `qed-frontend-c` | runs the plugin as a subprocess: one compile command in, text out | 2 |
| `qed-absint` | domains, combinators, CFG views, weak topological order, fixpoint engine, exploration engine, heap domain | 6 |
| `qed-report` | issue types, findings, traces, source quoting, JSON/SARIF output | 8, 9 |
| `qed-findings` | findings kept across runs, in a database | 9 |
| `qed-checkers` | one module per checker, and the registry | 7 |
| `qed-summaries` | summary store, content hashing, on-disk cache | 7 and the cache |
| `qed-driver` | call graph, SCCs, waves, parallel run, incremental run | 5 |
| `qed-cli` | the `qed` binary: `check`, `build`, `analyze`, `checkers`, `findings` | all |
| `qed-exercises` | six checkers to write yourself; tests fail until you do | learning |

The rule that matters: **`qed-ir` never learns what an analysis means.** The
IR is data. Anything that exists to help one checker lives in that checker.

## What is in `qed-absint`

The largest crate. Its files, in the order you would read them:

| File | What it is |
|---|---|
| `domain.rs` | the `LatticeValue` and `AbstractDomain` traits |
| `combinators.rs` | `Pair`, `MapDomain`, `Flat`, `Lifted`, `Disjuncts`, `Traced`, … |
| `cfg.rs` | `ProcCfg`, `Forward`, `Backward` |
| `wto.rs` | the weak topological order |
| `transfer.rs` | `TransferFunctions`, and the disjunctive adapter |
| `fixpoint.rs` | the iteration engine: widening, narrowing, invariant map |
| `replay.rs` | instruction-by-instruction states from a node's state |
| `explore.rs` | the bounded exploration engine |
| `loops.rs` | recognizes counted loops: counter, bound, step, and what the body writes |
| `domains/constants.rs`, `intervals.rs`, `interval_set.rs`, `scalar.rs` | the number domains |
| `domains/heap/` | the heap: `graph`, `attrs`, `fault`, `summary`, and `mod.rs` for the transfer function |

## What is in `qed-checkers`

One file per checker: `liveness.rs`, `missing_return.rs`, `unused_parameter.rs`,
`uninitialized.rs`, `divide_by_zero.rs`, `array_bounds.rs`, `constant_condition.rs`,
`heap.rs`. The registry is `lib.rs`. Each file opens with a long comment saying what
the checker finds, why its domain is what it is, and what it gets wrong. These
comments are worth reading before the code.

## Outside `crates/`

| Path | What it holds |
|---|---|
| `docs/` | the design documents; this book is `docs/book/` |
| `tutorials/` | hands-on: write a domain, a checker, one from scratch |
| `models/libc.qed` | the built-in C library models |
| `benchmarks/` | real-code corpora, fetch/run scripts, baselines |
| `tests/` | C files to run by hand; each says what to expect |
| `scripts/` | small wrappers: `lower.sh`, `analyze.sh`, `check.sh`, `incremental.sh`, `trace.sh` |
| `clang-plugin/` | the C++ plugin, its goldens (`tests/`), and `smoke.sh` |
| `CLAUDE.md` | the standing rules: design rules, conventions, build order |

## Which document answers which question

| If you want to know... | Read |
|---|---|
| the rules every change must follow | [`CLAUDE.md`](../../CLAUDE.md) |
| how the pieces connect | [`ARCHITECTURE.md`](../ARCHITECTURE.md) |
| why the IR looks as it does | [`IR.md`](../IR.md) |
| the IR's exact syntax | [`GRAMMAR.md`](../../crates/qed-textual/GRAMMAR.md) |
| the lattice theory | [`LATTICES.md`](../LATTICES.md) |
| loops, widening, narrowing | [`FIXPOINT.md`](../FIXPOINT.md) |
| scheduling and recursion | [`DRIVER.md`](../DRIVER.md) |
| the heap domain and its decisions | [`HEAP.md`](../HEAP.md) |
| describing library functions | [`MODELS.md`](../MODELS.md) |
| the command line and the spec | [`CLI.md`](../CLI.md) |
| the findings database | [`FINDINGS_DB.md`](../FINDINGS_DB.md) |
| what is built and what comes next | [`ROADMAP.md`](../ROADMAP.md) |
| certification and product plans | [`PRODUCT.md`](../PRODUCT.md), [`WEB_UI.md`](../WEB_UI.md) |
| what to read in the literature | [`READING_LIST.md`](../READING_LIST.md) |
| why something was decided | the crate's `bug_summaries/` and [`BUG_SUMMARIES.md`](../BUG_SUMMARIES.md) |

## The design rules, in one list

From `CLAUDE.md`. Each exists because breaking it has a known cost.

1. **The IR is inert data.** No analysis meaning inside it.
2. **Crate boundaries are contracts.** No cross-layer shortcuts.
3. **The textual IR is human-readable and writable.** It is the test surface.
4. **Solver results are deterministic.** Bounds are counts, never seconds; an
   "unknown" falls to a stated side.
5. **Intern everything.** Names are small integers.
6. **Persistent data structures** for abstract state.
7. **Soundness is declared per checker** and carried into every report.
8. **Traces are a domain concern.** Provenance is threaded by the domain.
9. **No `dyn` on the hot path.** Dynamic dispatch only at the registry.
10. **No `unsafe`** in `qed-ir`, `qed-absint`, `qed-checkers`.

## If you are new, read in this order

1. This book, chapters 1 and 2.
2. Run something: `scripts/` and the quick start in the [README](../../README.md).
3. Chapters 4, 7 and 8 here, then
   [`tutorials/00-background.md`](../../tutorials/00-background.md) and 01.
4. Pick one checker file in `crates/qed-checkers/src/` (try `liveness.rs`) and
   read its opening comment and then its code.
5. Write the first exercise in `qed-exercises`.
6. Read [`HEAP.md`](../HEAP.md) when you are ready for the deep end.
7. Read the `bug_summaries/` of the crate you are about to change.

## Where things stand

| Area | State |
|---|---|
| C front end | lowers real code; coverage measured against six corpora |
| C++ front end | classes, methods, virtual calls; constructors, destructors, `new`/`delete` pending |
| Engine | fixpoint, WTO, disjunctive states, exploration |
| Checkers | eight; one (`heap`) bounded-complete, the others heuristic or sound |
| Driver | call graph, SCCs, waves, rayon, recursion, incremental |
| Output | text, JSON, SARIF; findings database; `--explain`, `--diagnostic`, `--trace` |
| Build capture | not built; the spec is hand-written for now |
| Web UI, certification | planned; deliberately deferred ([`PRODUCT.md`](../PRODUCT.md)) |
| Test of recall against an answer key | built (`benchmarks/juliet/`; chapter 13) |

The [roadmap](../ROADMAP.md) is the authority on what is next.
