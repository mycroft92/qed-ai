# How QED fits together

This document is about the *seams*: what each piece is responsible for, what
crosses each boundary, and why the boundaries are where they are. For the rules
themselves see [`CLAUDE.md`](../CLAUDE.md); for the lattice theory see
[`LATTICES.md`](LATTICES.md).

---

## The pipeline

```
  C / C++ source
        │
        │  clang-plugin/  ── a C++ Clang plugin walks the AST
        ▼
  textual IR  (.qed)          ◄── frontends and the analyzer meet here, and
        │                          nowhere else
        │  qed-textual::parse_module
        ▼
  qed_ir::Module              ── Tenv, globals, Procdesc per procedure
        │
        ├─ qed_ir::validate    ── well-formedness; a frontend's self-check
        │
        │  qed_driver::CallGraph      ── who calls whom
        ▼
  Condensation (Tarjan)       ── mutual recursion collapsed; a DAG remains
        │
        │  qed_driver::Schedule
        ▼
  waves of components         ── independent work, callees before callers
        │
        │  rayon across each wave; one procedure at a time within it
        ▼
  ┌───────────────────────── per procedure ─────────────────────────┐
  │                                                                 │
  │   qed_absint::Forward / Backward                                │
  │         ▼                                                       │
  │   a ProcCfg view          ── direction and which edges to follow│
  │         │  qed_absint::Wto::build                               │
  │         ▼                                                       │
  │   weak topological order  ── where the loops are, hence widening│
  │         │  qed_absint::fixpoint::run  +  your TransferFunctions │
  │         ▼                                                       │
  │   InvariantMap<D>         ── state before and after every node  │
  │         │                                                       │
  │         ▼                                                       │
  │   a checker reads it, reports into an IssueLog,                 │
  │   and may leave a summary in the SummaryStore                   │
  └─────────────────────────────────────────────────────────────────┘
        │
        │  qed_report::SourceMap  ── quote the original source
        ▼
  text | JSON                 ── and SARIF, once the shape settles
```

Two nested fixpoints, and they are easy to confuse. The **inner** one is
`qed-absint`'s, over the nodes of one CFG. The **outer** one is `qed-driver`'s,
over the summaries of one recursive component. They share the vocabulary and
nothing else; see [`DRIVER.md`](DRIVER.md) §4.

Everything above exists today except SARIF output, a real `--spec` parser, and
the incremental use of the summary cache — which is built and tested but not
yet wired into a run.

---

## Crates, and what crosses each boundary

Each crate depends only on those above it. That is enforced by nothing but
review, so it is worth stating what each edge actually carries.

| Crate | Owns | Hands downstream |
|---|---|---|
| `clang-plugin/` (C++) | Clang AST traversal | **text**, and nothing else |
| `qed-textual` | grammar, parser, canonical printer | `qed_ir::Module` |
| `qed-ir` | IR types, interners, well-formedness | inert data |
| `qed-absint` | lattices, CFG views, WTO, fixpoint | `InvariantMap<D>` |
| `qed-report` | issue types, findings, traces, source anchoring | `IssueLog`, rendered output |
| `qed-checkers` | one module per checker; the registry | findings, via `IssueLog` |
| `qed-summaries` | typed sharded store, content hashing, `redb` cache | `SummaryStore` |
| `qed-driver` | call graph, SCC condensation, wave scheduling | `Outcome` — a merged log |
| `qed-cli` | the `qed` binary | diagnostics on stderr, reports on stdout |

Three edges are worth stating explicitly because they are the ones most likely
to be drawn wrongly:

- **`qed-summaries` does not depend on `qed-checkers`.** It cannot: checkers
  sit above it. A checker declares `SummaryKind` for itself, and the two line
  up by convention rather than by an edge that would invert the layering.
- **`qed-driver` does not depend on `qed-checkers` either.** It takes a closure.
  That is what keeps scheduling testable without a checker existing, and it is
  why the driver's own tests use counting closures rather than real analyses.
- **`qed-report` knows nothing about artifacts.** It carries opaque ids. What
  produces them is a resolution pass that runs before the analyzer; see
  [`CLI.md`](CLI.md) §3.

### Why the plugin emits text

The alternative — linking Clang into the analyzer, or having the plugin build
IR structures directly — couples the analyzer's release cycle to Clang's ABI
and makes every frontend a C++ project. Text decouples them completely: a
frontend is any process that writes `.qed`, in any language, and can be tested
without the analyzer existing.

It also gives the plugin a hard boundary that is easy to police. If the plugin
is doing something a Rust crate could do by reading the text, it is in the
wrong place. The plugin emits fully parenthesized expressions for exactly this
reason: precedence rules belong in `qed-textual`'s printer, not in C++.

### Why `qed-ir` is inert

`qed-ir` has no transfer function, no weakest precondition, no notion of what
an analysis *is*. That is the single most important boundary in the project.

The failure mode it prevents is specific and common: an IR co-designed with one
engine acquires variants that only make sense to that engine — a node that
means "havoc everything because the solver cannot handle this", a special case
that exists to dodge a term-size explosion. Every later analysis then has to
understand the first analysis's compromises. Keeping `qed-ir` inert means a new
domain reads the IR as a description of the program and nothing else.

The test for a proposed IR change is: *would a checker that never existed still
need this to describe what the program says?* If the honest answer is "no, it
is here to make one analysis easier", it belongs in that analysis.

---

## The three contracts

Almost all of the coupling in the system runs through three interfaces.

### 1. The textual IR — frontends ↔ analyzer

Documented in [`qed-textual/GRAMMAR.md`](../crates/qed-textual/GRAMMAR.md).

It is human-writable on purpose. Checker tests are written as IR directly
rather than compiled from source, so a test says exactly what it means and does
not move when a frontend changes. Every test in `qed-absint` is written this
way; none of them invokes Clang.

Printing is canonical, which is what makes `.qed` files usable as golden files:
`print(parse(text)) == text` is a single assertion that catches parser bugs,
printer bugs, and disagreement between the two.

### 2. `ProcCfg` — the engine ↔ the shape of control flow

```rust
trait ProcCfg {
    fn direction(&self) -> Direction;
    fn entries(&self) -> Vec<NodeId>;
    fn succs(&self, node: NodeId) -> Vec<NodeId>;
    fn preds(&self, node: NodeId) -> Vec<NodeId>;
    fn instrs(&self, node: NodeId) -> Vec<&Instr>;
    fn procdesc(&self) -> &Procdesc;
}
```

The engine never touches a `Procdesc` directly. `Forward` and `Backward` are
two implementations; `Edges::Exceptional` adds exception edges to either.

This is why a backward analysis costs nothing extra. Liveness is an ordinary
`TransferFunctions` run over `Backward` — same engine, same WTO, same widening
machinery, with `instrs` handing back each node's instructions reversed and the
terminator processed first.

### 3. `AbstractDomain` + `TransferFunctions` — the engine ↔ a checker

```rust
trait LatticeValue { fn leq; fn join; fn widen; fn narrow; }
trait AbstractDomain: LatticeValue { fn bottom; fn is_bottom; }

trait TransferFunctions {
    type Domain: AbstractDomain;
    type Cfg: ProcCfg;
    fn initial(&self, cfg, entry) -> Domain;
    fn exec_instr(&self, pre, cfg, node, index, instr) -> Domain;
    fn exec_terminator(&self, state, cfg, node) -> Domain;   // default: identity
    fn exec_edge(&self, state, cfg, from, to) -> Domain;     // default: identity
}
```

A checker is these two things. Iteration order, widening points, convergence,
and the invariant map are the engine's business.

**The split between `LatticeValue` and `AbstractDomain` is load-bearing**, and
the property tests found it the hard way. Not every useful lattice has a least
element: `InvertedMap` — the "constraints collected so far" reading — gets
*smaller* as it gains keys, and there is no most-constrained map. An earlier
design had it implement `AbstractDomain` with `bottom() = top()`, which failed
`bottom ⊑ a` on the first property run. The fix is that such a lattice
implements only `LatticeValue`, and anything needing a bottom wraps it in
`Lifted`. Both scalar domains are built exactly that way, which is what lets
them distinguish "nothing is known here" from "control never gets here".

---

## Where each design rule is actually enforced

| Rule | Enforced by |
|---|---|
| The IR is inert | review; there is no mechanical check, which is why the rule is written down |
| Textual IR round-trips | `qed-textual/tests/roundtrip.rs`, one byte-for-byte assertion |
| Domains obey the lattice laws | `qed-absint/tests/laws.rs`, ~105 property tests |
| Widening terminates | a targeted ascending-chain test, plus `InvariantMap::non_convergent` at runtime |
| Frontends emit well-formed IR | `qed_ir::validate`, run by `qed check` and by every frontend test |
| The plugin does no analysis | review, plus the fact that it has no access to a `Module` |
| Node parameters are handled | `TransferFunctions::HANDLES_NODE_PARAMS` + a debug assertion in the engine |

The last one is worth spelling out. Node parameters are the IR's phi nodes. An
analysis that tracks values and silently ignores them would read stale
bindings, so the engine refuses to run such an analysis on a CFG that has them.
The Clang frontend keeps locals in memory and never emits parameters, so most
checkers can leave the flag alone — but the failure is caught rather than
tolerated.

---

## A worked trace

Take one C function and follow it all the way down.

```c
int f(void) { int i = 0; while (i < 10) { i = i + 1; } return i; }
```

**Clang plugin** produces textual IR. Locals live in memory, so no SSA
construction is needed for `i`, and the temporaries are single-assignment by
construction:

```
define f() : i32 {
  local &i : i32;

  #entry [start]:
    var_begin &i : i32
    store &i <- 0 : i32
    jmp #while_head_0

  #while_head_0 [join]:
    %n0 = load &i : i32
    jmp #while_body_1, #while_exit_2

  #while_body_1 [prune]:
    prune [while] %n0 < 10
    %n1 = load &i : i32
    store &i <- %n1 + 1 : i32
    jmp #while_head_0

  #while_exit_2 [prune]:
    prune [while] not %n0 < 10
    jmp #while_after_3

  #while_after_3 [join]:
    %n2 = load &i : i32
    ret %n2
}
```

Two things in that output are deliberate and easy to get wrong. The branch
condition lives in a `prune` at the top of each successor rather than on the
edge — which is why `TransferFunctions::exec_edge` defaults to the identity and
most checkers never override it. And `#while_exit_2` is separate from
`#while_after_3` because a `break` must land *after* the negated-condition
prune; jumping onto it would assert that the loop condition failed, which a
`break` does not establish.

**`qed-textual`** parses this into a `Procdesc`. **`qed_ir::validate`** confirms
single assignment, that every temporary is assigned before use, that jump arity
matches, and that a value-returning procedure does not fall off the end.

**`Forward::new(&proc)`** wraps it. **`Wto::build`** yields:

```
#entry  ( #while_head_0  #while_body_1 )  #while_exit_2  #while_after_3
        └──────── one component, head = #while_head_0 ────────┘
```

The parentheses are the loop. The engine will iterate that component until its
head stabilizes and widen **only at `#while_head_0`**.

**`fixpoint::run`** with the interval domain converges to `i ∈ [0, 10]` at the
head, and `%n0 = [10, 10]` on the exit edge. [`LATTICES.md`](LATTICES.md) walks
that iteration step by step, including why the answer is `[0, 10]` and not
`[0, +∞)`.

---

## What is not built yet

Roughly in the order they should be built:

- **Interprocedural checkers.** All the machinery is there — `SummaryStore`,
  the driver's SCC iteration, `AnalysisCtx` — but the `Checker` trait has no
  `Summary` associated type yet, because nothing has needed one. The first
  checker that does will settle its shape.
- **SARIF output.** The JSON is laid out with SARIF's expectations in mind (a
  run with tool metadata, results with locations and code-flow steps), so this
  is a renderer rather than a redesign.
- **The `--spec` parser and `spec/schema.json`.** The synthesized path already
  exercises the same `Spec` type; what is missing is JSON in and validation.
  See [`CLI.md`](CLI.md) §3.
- **Incremental analysis.** Content hashing and the `redb` cache are built and
  tested; nothing yet consults them to skip a procedure whose hash has not
  changed. That belongs in `qed-driver`, which is the only place that knows
  what it is about to analyze. See [`DRIVER.md`](DRIVER.md) §7.
- **The heap domain** — abstract addresses, edges labelled
  `Field | Index | Deref`, per-address attributes. Everything in
  `clang-plugin/tests/smoke/` beyond `missing_return` and the dead stores waits
  on this.
- **C++ object lifetime** — constructors, destructors, `new`/`delete` are
  refused by the frontend today, and want the heap domain to exist first.
- **Translation-unit identity in `Procname`.** Needed twice over: for `static`
  functions in the call graph ([`DRIVER.md`](DRIVER.md) §2) and for artifact
  scoping ([`CLI.md`](CLI.md) §3). Worth doing once, for both.
