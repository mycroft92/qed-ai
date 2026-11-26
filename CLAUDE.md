# QED

An abstract-interpretation static analysis platform written in Rust.

QED analyzes real-world programs by lowering them into a typed, language-neutral
core IR and running a library of abstract-domain checkers over it. The design
goal is a *platform*: adding a language means writing a frontend, adding a check
means writing a domain — neither should require touching the other, or the
engine in between.

This document is the standing reference for what QED is and the rules that keep
it coherent. Read it before making structural changes.

New to the project? Start with [`docs/book/`](docs/book/README.md): a plain-language
walk through the whole tool, phase by phase, from a line of C to a finding.

These companion documents go deeper:

- [`docs/ROADMAP.md`](docs/ROADMAP.md) — the milestone being built toward,
  the infrastructure each checker waits on, and the order it lands in.
- [`docs/PRODUCT.md`](docs/PRODUCT.md) — what has to exist around the
  analyzer to sell it: product features, certification and assurance. Independent of the analysis roadmap.
- [`docs/WEB_UI.md`](docs/WEB_UI.md) — the findings server and web UI, kept as
  a reference; deferred until the core checkers are ready.
- [`docs/IR.md`](docs/IR.md) — the core IR's design decisions, what was left
  out, and the test for a proposed addition.
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — how the pieces interlock and
  what crosses each boundary.
- [`docs/LATTICES.md`](docs/LATTICES.md) — how a lattice domain is set up over a
  program.
- [`docs/FIXPOINT.md`](docs/FIXPOINT.md) — the iteration engine: weak
  topological ordering, component stabilization, widening and narrowing.
- [`docs/HEAP.md`](docs/HEAP.md) — the heap domain as proposed: abstract
  addresses, edge labels, the attribute lattice, and why an under-approximating
  engine sits beside the fixpoint rather than inside it. A design note, not yet
  a decision.
- [`docs/CLI.md`](docs/CLI.md) — the command surface, the build spec, and how
  checkers declare their own options.
- [`docs/DRIVER.md`](docs/DRIVER.md) — the call graph, SCC condensation, wave
  scheduling, the recursion policy, and what parallelism costs.
- [`docs/FINDINGS_DB.md`](docs/FINDINGS_DB.md) — the schema a reporting tool
  reads, and why it is a contract rather than an API.
- [`docs/MODELS.md`](docs/MODELS.md) — describing procedures with no source:
  the three tiers, precedence, and why there is no universal knowledge base.
- [`docs/READING_LIST.md`](docs/READING_LIST.md) — what to read, in the order
  you will want it.
- [`docs/BUG_SUMMARIES.md`](docs/BUG_SUMMARIES.md) — the per-crate record of
  what broke, why, and what was decided.

[`tutorials/`](tutorials) is the hands-on path: writing a domain, writing a
checker, and building one from scratch. [`crates/qed-exercises/`](crates/qed-exercises)
is six checkers to write yourself, with tests that say when each is done; its
[`MATH.md`](crates/qed-exercises/MATH.md) states what each one implements.

**`cargo test` is the green check, not `cargo test --workspace`.** The
exercises crate is deliberately outside `default-members` because its tests
fail until someone works them.

**Before starting work in a crate, read its `bug_summaries/`.** A recorded
design decision is not re-litigated by accident: either the new work respects
it, or the decision is revised deliberately and its summary updated to say so.

---

## The two levels

**Level 1 — the core IR (`qed-ir`).** Typed, lvalue-preserving, language-neutral,
and *semantically inert*. It describes what a program says, not what any
analysis concludes. It sits deliberately above machine level: field names,
types, method calls, and lvalues all survive, because checkers report at source
level and because type information drives dispatch resolution.

**Level 2 — the analysis framework (`qed-absint` and friends).** Abstract
domains, transfer functions, a fixpoint engine, interprocedural summaries, and
scheduling. Every checker is a domain plus a transfer function; everything else
is shared.

The line between them is load-bearing: **`qed-ir` must never learn what an
analysis means.** If a type in `qed-ir` exists to make one checker's life
easier, it belongs in that checker.

---

## Design rules

These are the invariants. Violating one is a structural bug, not a style
preference.

1. **The IR is inert data.** No `wp`, no `sp`, no transfer semantics, no
   solver-shaped constructs in `qed-ir`. Meaning is supplied by whoever consumes
   it. If an IR variant's doc comment has to explain an engine's performance
   workaround, the variant is in the wrong crate.
2. **Loose coupling; crate boundaries are contracts.** A crate depends on the
   crates below it and nothing else. Cross-layer shortcuts get refused in
   review, not negotiated.
3. **The textual IR is human-readable and human-writable.** It is the frontend
   decoupling point *and* the primary test surface — checker tests are written
   as IR directly, not by compiling source. Round-trip (parse → print → parse)
   must be stable and is tested.
4. **Solver results must be deterministic.** *(Revised 2026-08-10. The rule was
   "no SMT solver on the hot path"; the intent was never purity, it was
   reproducibility, and stating that directly permits the useful cases the
   blanket ban also forbade.)*

   A solver query may decide a verdict only if:

   - its resource bound is expressed in **deterministic units** — conflicts or
     steps, never wall-clock. A wall-clock timeout makes the same input produce
     different findings on a loaded CI runner than on a laptop, which breaks
     checked-in benchmark baselines, the ratcheting coverage numbers, and a
     summary cache explicitly designed to move between machines;
   - an `unknown` result falls to a **stated** side, and which side is stated
     per call site: a query inside `leq` must answer "not ⊑" and cost
     iterations, while one at report time answers according to the checker's
     declared `Soundness`;
   - the bound, and whether it was hit, is recorded as an `Approximation` and
     carried into the finding.

   The practical shape this implies: **canonical representation inside the
   fixpoint, solver outside it.** `leq`, `join` and `widen` run per node per
   iteration and must stay pointer-comparison cheap — BDDs or congruence
   closure. The solver belongs at the two places precision actually pays,
   `prune` feasibility and the final implication at report time, both
   memoized.
5. **Intern everything.** `Ident`, `Pvar`, `Fieldname`, `Procname`, and `Typ`
   are `u32` newtypes into arenas. Domains compare and hash integers, never
   strings. This is why the heap domain will be fast enough to run.
6. **Persistent data structures for abstract state.** Use `imbl` (HAMT-backed)
   maps and sets inside domains. Abstract states are cloned and joined
   constantly; `BTreeMap` clones will dominate the profile and are the standard
   way a Rust analyzer ends up slower than an OCaml one.
7. **Soundness is a declared, per-checker property**, recorded in the registry
   and carried into every report. A finding must state whether it rests on a
   sound over-approximation, a bounded-complete search, or a heuristic. Users
   should never have to guess.
8. **Traces are a domain concern, not a reporting afterthought.** Abstract
   values carry provenance from the start. A report that says "null here" without
   "assigned here → passed here → dereferenced here" is not actionable, and
   provenance cannot be retrofitted into a domain that did not thread it.
9. **No `dyn` on the hot path.** Transfer functions and domains monomorphize.
   Dynamic dispatch lives at the checker-registry boundary only.
10. **No `unsafe` outside the FFI boundary**, and none at all in `qed-ir`,
    `qed-absint`, or `qed-checkers`.

---

## Repository layout

Each crate depends only on those above it.

| Crate | Role |
|---|---|
| `qed-ir` | Level 1: `Typ`, `Tenv`, `Exp`, `Instr`, `Procdesc`, `Procname`, interners |
| `qed-textual` | Parser and printer for the textual IR; the frontend contract |
| `qed-frontend-c` | Drives the Clang plugin: one compile command in, textual IR out |
| `qed-absint` | Level 2: domain traits, combinators, CFG views, WTO fixpoint |
| `qed-report` | `IssueType` registry, `IssueLog`, traces, source anchoring, JSON/SARIF output |
| `qed-findings` | Findings kept across runs, with source, for reporting tools to read |
| `qed-checkers` | One module per checker |
| `qed-summaries` | Typed sharded summary store, content hashing, `redb` cache |
| `qed-driver` | Call graph, SCC scheduling, parallel execution |
| `qed-cli` | The `qed` binary |
| `clang-plugin/` | C++ Clang plugin (see below) |

---

## Level 1: the core IR

**Values.** Two distinct namespaces, and conflating them is the classic mistake:

- `Ident` — an SSA temporary produced by the frontend. Immutable, no address.
- `Pvar` — a program variable with a kind (`Local | Global | Formal | Captured`).
  Has an address; appears in expressions as `Lvar`.

**Expressions** are pure and side-effect free:

```
Exp ::= Var(Ident) | Const(Const) | UnOp | BinOp | Cast(Exp, Typ)
      | Lvar(Pvar)                      -- address of a program variable
      | Lfield(Exp, Fieldname, Typ)     -- address of a field, symbolically
      | Lindex(Exp, Exp)                -- address of an array element
      | Sizeof(Typ, Option<Exp>)        -- with dynamic length
      | Closure(Procname, [Captured])
      | Exn(Exp)
```

Field access stays symbolic (`Lfield`), never flattened into a mangled region
name. Checkers that reason about individual fields need the field identity, and
anything that pre-flattens the heap into a statically enumerable partition
cannot represent recursive data structures.

**Instructions:**

```
Instr ::= Load  { id: Ident, exp: Exp, typ: Typ, loc }
        | Store { lhs: Exp, typ: Typ, rhs: Exp, loc }
        | Prune { cond: Exp, true_branch: bool, kind: PruneKind, loc }
        | Call  { ret: (Ident, Typ), callee: Exp, args: [(Exp, Typ)],
                  flags: CallFlags, loc }
        | Metadata(Metadata)
```

`callee` is an `Exp`, not a name — indirect calls, virtual dispatch, and
closures are all the same construct.

**Metadata** is not decorative; whole checker families read nothing else:

```
Metadata ::= VariableLifetimeBegins(Pvar, Typ, loc)
           | VariableLifetimeEnds(Pvar, loc)
           | ExitScope([Var], loc)
           | Nullify(Pvar, loc)
           | Abstract(loc)          -- hint: widen/abstract here
           | CatchEntry(loc)
```

**Types and the type environment.** `Typ` covers integers (with signedness and
width), floats, pointers, arrays (with optional static length), structs, and
functions. `Tenv` holds struct/class declarations: fields with types and
annotations, supertypes, and declared methods. Devirtualization, nullability,
and any non-C language need `Tenv`; it is not optional infrastructure.

**Procedures.** `Procname` is an interned, language-tagged name carrying enough
structure for dispatch (class, signature) *and for linkage*: a `static`
function is a different procedure in every translation unit that compiles it,
so internal-linkage names carry the unit they belong to. `Procdesc` is the CFG:

- Nodes hold an instruction list, a `NodeKind`, and a source location.
- Nodes have **both normal and exceptional successors.** Exception edges are
  part of the graph from day one — retrofitting them means revisiting every
  traversal.
- Attributes: formals with types, captured variables, return type, annotations,
  `is_defined`, visibility.

**Textual IR.** Human-writable by design. Checker tests are written in it
directly; that is the point. Round-trip stability is a test, not an aspiration.

---

## Level 2: the analysis framework

### Domains

```rust
pub trait AbstractDomain: Clone + PartialEq + Debug + Send + Sync {
    fn bottom() -> Self;
    fn is_bottom(&self) -> bool;
    fn leq(&self, rhs: &Self) -> bool;
    fn join(&self, rhs: &Self) -> Self;
    fn widen(prev: &Self, next: &Self, num_iters: u32) -> Self;
}
```

Ship the combinator kit before the first real checker: `Pair`, `MapDomain` and
`InvertedMap`, `FiniteSet` and `InvertedSet`, `Lifted` (bottom/top), `Flat`,
`CountDomain`, `BooleanAnd`/`BooleanOr`, and a `Traced<D>` wrapper that threads
provenance. Most checkers should be assembled from these, not written.

**Domain laws are property-tested with `proptest`**: `leq` reflexive and
transitive, `a ⊑ a ⊔ b`, `join` commutative and associative, and widening
terminating on adversarial ascending chains. This is the main reason the trait
formulation is worth it — write the law tests once, get them for every domain.

### Transfer functions and CFG views

```rust
pub trait TransferFunctions {
    type Domain: AbstractDomain;
    type Cfg: ProcCfg;
    type Data<'a>;

    fn exec_instr(&self, pre: Self::Domain, data: &Self::Data<'_>,
                  node: NodeId, idx: usize, instr: &Instr) -> Self::Domain;
}
```

A disjunctive variant returns several successor states and is adapted into the
main trait by a bounded `Disjuncts<D, MAX>` wrapper domain.

`ProcCfg` is a trait with adapters, so one engine serves every traversal
direction: `Forward` / `Backward` (swaps preds and succs — backward analyses
come free) and `Edges::Normal` / `Edges::Exceptional` on either. **Exception
edges do not yet carry the right state** — see
`qed-absint/bug_summaries/002`; they are sound only for nodes whose
instructions cannot throw, which is nothing worth relying on.

Instruction-granular states come from `Replay` rather than from a
`OneInstrPerNode` view. A view presenting each instruction as its own node
would need a synthetic `NodeId` space, and `ProcCfg::procdesc` hands back the
real `Procdesc` that checkers index with the id they were given — so every
`proc.node(id)` would silently read a different node. Replaying a node from its
`pre` state costs nothing the engine has not already computed and needs no
second id space.

### The fixpoint engine

Iteration order is **Bourdoncle's weak topological order** (*Efficient chaotic
iteration strategies with widenings*, 1993), not reverse postorder. Loops become
hierarchical components; components stabilize innermost-first; widening is
applied **only at component heads**. RPO with "widen after N visits" is easier
and measurably less precise on nested loops.

Built in from the start, because each is painful to retrofit:

- **Widening delay** — join for the first *k* iterations before widening.
- **Narrowing** — a bounded descending phase recovers much of what widening lost.
- **Invariant map** — `NodeId → (pre, post)`, retained for report-time queries.
- **Per-instruction debug trace** — structured state dumps before and after
  every instruction. This is the difference between a debuggable analyzer and an
  oracle nobody can fix. Build it in the first week.

### Summaries and checkers

```rust
pub trait Checker: 'static {
    type Summary: Serialize + DeserializeOwned + Send + Sync + 'static;
    const NAME: &'static str;
    const SOUNDNESS: Soundness;
    fn analyze(&self, proc: &Procdesc, ctx: &mut AnalysisCtx) -> Option<Self::Summary>;
}
```

A checker may declare `REFINES: &[&str]` and override `refine`, in which case it
runs after those checkers, in the same step, and is handed their findings for the
procedure to confirm, enrich or drop; a finding keeps `stages` recording who stood
behind it. See `docs/ROADMAP.md`, "Staged checkers".

Summaries are stored as `Arc<dyn Any + Send + Sync>` keyed by `(ProcId, TypeId)`
behind a typed façade — no checker ever handles `Any`. They serialize for the
incremental cache but stay in memory as `Arc` within a run.

### Scheduling and recursion

Recursion policy is decided up front, not discovered:

1. Build the call graph; compute the SCC condensation (Tarjan).
2. Process SCCs in reverse topological order — callees first.
3. Singleton SCC: analyze once.
4. Non-trivial SCC (mutual recursion): iterate members to a fixpoint over the
   *summary* domain, with widening. Checkers whose summary is not a domain opt
   out and treat recursive calls as unknown.

Parallelism is `rayon` over independent SCCs at the same condensation level,
with the summary store behind sharded locks. Real threads, shared memory, no
process forking and no serialization cost inside a run.

### Reporting

`IssueType` registry (id, priority P1/P2/P3, category, docs, default-on), `IssueLog` with
deduplication and source anchoring, config-driven filters and suppressions, and
output as both JSON and **SARIF** — SARIF from day one, for CI and IDE
integration.

### Incremental analysis

Designed in, not bolted on: content-hash each `Procdesc` at IR level, record
which callee summaries each analysis read, invalidate transitively. Backing
store is `redb` or SQLite.

---

## The Clang frontend

C and C++ enter through a **Clang plugin written in C++** (`clang-plugin/`),
which walks the real Clang AST and emits textual IR. Rust drives the plugin as a
subprocess and parses its output.

Going through the AST rather than LLVM IR is deliberate: LLVM IR has already
discarded the field names, types, lvalues, and source structure that checkers
report on, and optimization artifacts actively corrupt the semantics an analyzer
sees. libclang is not sufficient either — it exposes a lossy view of the AST,
and full C++ support requires the real `clang::Stmt`/`clang::Decl` hierarchy.

**Boundary rule: the plugin emits text and nothing else.** No analysis, no
lowering decisions that need program-wide knowledge, no cleverness. If C++ is
doing something a Rust crate could do, move it.

### Two phases, deliberately separable

```
qed build   --spec build.json     compile commands -> one .qed per unit
qed analyze --spec build.json     pool per artifact -> findings
```

**Phase one needs the toolchain; phase two needs only text.** Lowering a
translation unit requires the exact flags it was compiled with — `-I`, `-D`,
`-std`, the target triple — and those exist only on the machine that built it.
A translation unit is a file *plus* its flags; lowering `parse.c` without the
`-DFEATURE_X` the build used produces IR for a program nobody compiled.

Phase two reads `.qed` files and nothing else. No compiler, no headers, no
build tree. So a full build can run on a build machine and the analysis in CI
days later, which is what the summary cache was designed for and what
`crates/qed-cli/tests/spec.rs` pins by deleting the source before analyzing.

The **artifact**, not the file, is the unit of analysis. A translation unit on
its own cannot answer an interprocedural question: `parse.c` calling
`validate()` from `check.c` sees only a declaration. Each artifact is analyzed
in its own context with its own summary store, because a procedure resolved in
one artifact may be genuinely unknown in another — and a unit linked into two
executables really is two programs.

Loose `.qed` files on the command line synthesize a one-artifact spec, so
single-file mode is the same code path rather than a second one that drifts.

### Coverage is measured, not assumed

Lowering is all-or-nothing per procedure: a construct the walker cannot model
abandons the body, and the emitter writes a bodiless `declare`. That is the
right call — a body with a hole in it would be worse — but it has a failure
mode worth stating plainly:

> **A refused procedure is invisible to every checker, and the run still exits
> 0.** Not a false positive. No answer at all, reported as success.

A frontend's own fixtures cannot find this. They are written in the vocabulary
of what the lowering already supports, so they pass forever while half of real
code is skipped. Only code nobody here wrote can find it: string literals,
enum constants, aggregate initializers and `static` locals were each removing
whole files from analysis, and every one was found by running over a real
library rather than by reading the code.

So `benchmarks/` is part of the frontend's contract, not a nicety. It lowers
six pinned real-world C corpora and reports **coverage** — procedures with a
body over procedures attempted — against checked-in baselines. The failure
histogram underneath is the frontend worklist, ordered by how many procedures
each missing construct actually costs.

Baselines are a ratchet. A change that lowers coverage needs a reason in the
commit message.

---

## Conventions

- **Errors**: `thiserror` in libraries, `anyhow` in binaries. No `unwrap` outside
  tests and provably-infallible interner lookups.
- **Collections**: `imbl` inside abstract domains; `SmallVec` for disjunct sets
  and instruction lists; `indexmap` where insertion order is observable.
- **IDs**: newtype wrappers over `u32`, never bare integers or strings.
- **Naming**: mirror the vocabulary of the abstract interpretation literature —
  `join`, `widen`, `leq`, `bottom`, `pre`, `post`, `fixpoint`. Do not invent
  synonyms.

## Testing

- **Golden files** for the frontend: `.c` → textual IR, checked in and diffed.
- **Round-trip** tests for `qed-textual`: parse → print → parse is stable.
- **Domain laws** via `proptest`, applied uniformly to every domain.
- **Checker tests written directly in textual IR** — small, precise, and
  independent of frontend churn. Compiling C to test a domain is an integration
  test, not a unit test.

---

## Build order

The sequence matters; each step exercises the previous one's weak points.

1. `qed-ir` + `qed-textual` — types, interners, textual round-trip, and a
   well-formedness pass a frontend can check itself against. No analysis. *Done.*
2. The Clang plugin — a C subset first; no varargs, no bitfields, no C++.
   *Done for C: all of C's control flow, short-circuit operators,
   memory-resident locals, structs, and calls. C++ classes, base classes,
   methods with `this` as an ordinary formal, virtual dispatch, references, and
   mangled overloads follow; object lifetime — constructors, destructors,
   `new`/`delete` — is the outstanding piece and wants the heap domain first.*
3. `qed-absint` core — domain traits, combinator kit, proptest laws, WTO
   fixpoint. Validated with constant propagation, then intervals. Toy checkers,
   real framework. *Done.* See `docs/LATTICES.md`.
4. **Liveness / dead store** — the first real checker, chosen deliberately: a
   trivial domain that forces the `Backward` CFG view and correct scope and
   `Metadata` handling. *Done.* It found real dead stores in the C and C++
   fixtures, and surfaced the frontend's missing scope metadata — since fixed.
5. `qed-report` — issues, traces, source anchoring. Ahead of summaries, not
   after: the first checker is intraprocedural, so it needs somewhere to put
   findings before it needs anything interprocedural. *Done*, SARIF included.
   Findings quote the original source, so a user never has to read IR.
6. `qed-summaries` + `qed-driver` — make something trivially interprocedural
   work before interprocedural precision matters. *Done.* Typed sharded store,
   content hashing and a `redb` cache; call graph, Tarjan condensation, wave
   scheduling, `rayon`. See [`docs/DRIVER.md`](docs/DRIVER.md). The remaining
   gap is a `Checker::Summary` type — no checker has needed one yet.
7. **The heap domain** — abstract addresses, edges labeled
   `Field | Index | Deref`, per-address attributes (`Invalid(reason)`,
   `Allocated`, `Uninitialized`, `MustBeValid`), and value history. Then
   null-dereference, then use-after-free, then leaks, in that order.
   *Done.* One checker, `heap`, with use-after-free, null dereference,
   leaks, dangling stack addresses and uninitialized fields; the C library is
   described by models. Every finding is a real path, and silence proves
   nothing (`BoundedComplete`). See [`docs/HEAP.md`](docs/HEAP.md).
8. **Path conditions** — a purpose-built arithmetic domain. Still no SMT.
9. **Incremental analysis** — once everything above is stable.

Steps 7 and 8 are the spine of a longer plan.
[`docs/ROADMAP.md`](docs/ROADMAP.md) states the milestone they serve —
capability parity with Infer on C and C++ — and what each remaining checker is
waiting on. Read it before proposing a new checker: the answer to "why not this
one first" is usually a piece of infrastructure that does not exist yet.
