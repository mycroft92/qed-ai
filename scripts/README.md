# scripts/

Wrappers for running QED by hand. Nothing here is needed to build or test the
project — `cargo test` covers that — these exist so you can point the analyzer
at a C file and watch what it does.

All of them take `--help`.

| Script | Does |
|---|---|
| `setup.sh` | Build everything, then prove it works. Run this first. |
| `run.sh` | Lower C/C++ **and** analyze it. The one to reach for after that. |
| `lower.sh` | C/C++ → textual IR |
| `analyze.sh` | textual IR → findings |
| `check.sh` | Validate IR, optionally print its canonical form |
| `trace.sh` | The abstract state before and after every instruction |
| `incremental.sh` | The three-file incremental demo, start to finish |
| `lib.sh` | Shared discovery; sourced by the others, not run |

## Setup

```bash
./scripts/setup.sh              # debug build, plugin included
./scripts/setup.sh --release    # optimized analyzer
./scripts/setup.sh --check      # verify an existing build, build nothing
./scripts/setup.sh --skip-plugin
```

Idempotent — cargo and cmake both no-op when nothing moved. Run it again after
changing the plugin or updating LLVM.

The verification at the end is the point, not decoration. A plugin that builds
but cannot be loaded by the Clang on this machine is the commonest way to get
stuck, and without a check it surfaces much later as something baffling. So
setup lowers a real file, asserts liveness finds exactly the six dead stores in
`tests/dead_stores.c`, and asserts it stays silent on `tests/aliasing.c`.

The scripts find the plugin, a usable Clang, and the `qed` binary themselves,
and say what to do if one is missing. Override any of them:

| Variable | Default |
|---|---|
| `QED_CLANG` | Homebrew LLVM, then `/usr/local`, then `clang-19/18/17` |
| `QED_PLUGIN` | `clang-plugin/build/qed-emit-ir.{so,dylib}` |
| `QED_BIN` | `target/release/qed` if newer, else `target/debug/qed` |
| `QED_LLVM_PREFIX` | `brew --prefix llvm`, then `llvm-config --prefix` (setup only) |

On macOS the **system** Clang cannot load the plugin — it was built against
different headers. Use Homebrew's.

## Usage

A bare name is looked up in [`tests/`](../tests), so these are equivalent:

```bash
./scripts/run.sh aliasing
./scripts/run.sh tests/aliasing.c
```

```bash
./scripts/run.sh --list                        # what is in tests/
./scripts/run.sh dead_stores                   # expect six findings
./scripts/run.sh aliasing                      # expect none
./scripts/run.sh null_deref --checkers null-deref
./scripts/run.sh aliasing --show-ir            # print the IR first
./scripts/run.sh my.c --keep-ir                # leave my.qed beside the source
./scripts/run.sh my.c --keep /tmp/a.qed        # ...or somewhere specific

./scripts/lower.sh null_deref                  # IR to stdout
./scripts/lower.sh foo.c -o foo.qed
./scripts/lower.sh foo.c -- -I include -DNDEBUG   # extra Clang flags

./scripts/analyze.sh build/*.qed --format json --out findings.json
./scripts/check.sh out.qed --print
```

Exit codes are the analyzer's: **0** clean, **1** findings, **2** the tool
could not finish. Keeping 1 and 2 apart is what lets CI tell "your code has a
bug" from "the analyzer broke".

## Watching an analysis think

```bash
./scripts/trace.sh aliasing read_through_alias
```

```
TRACE pre                                                    items: {}
TRACE exec at=0 Metadata { ExitScope { pvars: [&x, &p] } }   items: {}
TRACE exec at=1 Load { id: %n1, exp: Var(%n0) }              items: {&x}
TRACE exec at=2 Load { id: %n0, exp: Lvar(&p) }              items: {&p, &x}
TRACE exec at=3 Store { lhs: Lvar(&x), rhs: Const(Int(5)) }  items: {&p}
TRACE exec at=4 Store { lhs: Lvar(&p), rhs: Lvar(&x) }       items: {&x}
```

Liveness runs backward, so read upward from the exit. The state shown is the
one *after* that instruction has been applied.

This particular trace is the escape handling working: at `at=1` the read goes
through `%n0` and mentions no variable at all, yet `&x` enters the live set —
that is `alias_read`. So at `at=3` the live set going in was `{&p, &x}`, `x`
was live, and the store is correctly not reported.

Add `--raw` to see the unfiltered log lines, or name a different checker with
`--checkers`.

The script is a thin wrapper over a flag on the binary, so this works too:

```bash
qed --trace read_through_alias analyze --checkers liveness out.qed
```

`--trace` scopes the engine's per-instruction dump to one procedure — via a
span-field filter, so nothing has to be grepped out — and implies
`--sequential`, because interleaved traces from several procedures are
unreadable. Scoping matters: at `trace` the engine emits a line per instruction
per iteration, which over a whole module is tens of thousands of lines with the
interesting twenty somewhere in the middle.

## The incremental demo

```bash
./scripts/incremental.sh
```

Runs the three-file program in [`tests/incremental/`](../tests/incremental)
twice: once with the bug, once with `config.c` fixed and nothing else touched.
The finding in `reader.c` disappears without `reader.c` changing, and `util.c`
is reused from the cache rather than re-analyzed.
