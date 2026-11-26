# 2 — Writing a checker

A domain says what to remember. A **checker** says how the program changes it,
which direction to walk, and what conclusion is worth telling someone about.

This tutorial reads the liveness checker
([`crates/qed-checkers/src/liveness.rs`](../crates/qed-checkers/src/liveness.rs))
as a worked example, because it is the smallest checker that exercises every
part of the framework. [Tutorial 3](03-a-checker-from-scratch.md) writes a new
one from nothing.

> For the same checker set out as a dataflow framework — the lattice, the
> transfer functions, the equations, and a line-by-line map from each to the
> code — see [`docs/LATTICES.md`](../docs/LATTICES.md) §9. Read it alongside
> this page if you want the mathematics rather than the mechanics.

---

## 1. The four pieces

```
   AbstractDomain          what to remember           tutorial 1
   TransferFunctions       how instructions change it      §3
   ProcCfg                 which way to walk               §4
   Checker                 what to report                  §6
```

You write the middle two and the last one. The engine does the rest.

## 2. The problem

A variable is **live** at a point if some path from there reads it before
overwriting it. A `store` to a variable that is not live immediately
afterwards is a **dead store** — the value is thrown away.

That is usually a bug: the wrong variable was assigned, a return code was
ignored, or an update landed after the last read.

Liveness runs **backward**, because what is live here depends on what happens
later.

## 3. The domain

```rust
pub type Live = Lifted<FiniteSet<Pvar>>;
```

`FiniteSet<Pvar>` because liveness is a **may**-analysis: a variable is live if
*some* path reads it, so merges take the union — which is exactly
`FiniteSet`'s `join`.

`Lifted` because of the trap from tutorial 1: without it, "nothing is live"
would be indistinguishable from "unreachable", and the engine would stop
walking the moment the set emptied. That is not a nicety; the checker reports
nothing at all without it.

Note that no new domain code was written. This is the intended experience.

## 4. Direction, for free

```rust
let cfg = Backward::new(proc);
```

That is the entire cost of running backward. `Backward` swaps predecessors and
successors, makes the procedure's **exits** the entry points, and hands
instructions back in reverse order. The engine is direction-agnostic.

The views compose along two axes:

```rust
Forward::new(proc)                                    // normal edges
Backward::new(proc)                                   // normal edges, reversed
Forward::with_edges(proc, Edges::Exceptional)         // + exception edges
Backward::with_edges(proc, Edges::Exceptional)
```

## 5. The transfer function

Two rules, in this order: **kill what the instruction writes, then generate
what it reads.**

```rust
fn step(&self, live: FiniteSet<Pvar>, instr: &Instr) -> FiniteSet<Pvar> {
    let mut live = live;
    match instr {
        Instr::Store { lhs, rhs, .. } => {
            if let Some(pvar) = self.killed_by_store(lhs) {
                live = live.remove(&pvar);          // kill
            } else {
                live = self.generate(live, lhs);    // computed address: a read
            }
            live = self.generate(live, rhs);        // generate
        }
        Instr::Load { exp, .. } => live = self.generate(live, exp),
        Instr::Prune { cond, .. } => live = self.generate(live, cond),
        Instr::Call { callee, args, .. } => { /* callee and every arg are reads */ }
        Instr::Metadata { md, .. } => live = self.step_metadata(live, md),
    }
    live
}
```

**The order is load-bearing.** `x = x + 1` both writes and reads `x`. Killing
before generating leaves `x` live, which is correct. The other order would call
that store dead — a false positive on ordinary code.

### Three things that are easy to get wrong

**Only a direct store kills.**

```rust
fn killed_by_store(&self, lhs: &Exp) -> Option<Pvar> {
    match lhs {
        Exp::Lvar(pvar) if !self.escaping.contains(pvar) => Some(*pvar),
        _ => None,
    }
}
```

`store %p <- 1` writes through a pointer and may hit anything. It kills
*nothing*. Liveness has no alias information and must not pretend otherwise.

Note what this deliberately does **not** do: it does not peel `Lfield` or
`Lindex`. A store to `x.f` writes part of `x` and kills nothing, so matching
only the bare `Lvar` is the point. `Exp::addressed_pvar` exists for the
opposite question — *"does this expression hand something a route to `x`'s
storage?"* — and `&x.f` answers yes to that one. Two questions that look alike
and want opposite answers; pick by which you are asking, not by which helper is
nearer.

**Do not write the walk yourself.**

Reading an expression tree is `qed-ir`'s job, and it ships the walks:

| | |
|---|---|
| `exp.visit(&mut f)` | this expression and every sub-expression |
| `exp.pvars()`, `exp.idents()` | the variables and temporaries it names |
| `exp.addressed_pvar()` | the variable an address expression denotes |
| `instr.visit_exps(&mut f)` | the operands an instruction holds directly |
| `instr.visit_subexps(&mut f)` | those, composed with `exp.visit` |
| `terminator.visit_exps` / `visit_subexps` | the same for a terminator |

So liveness's "generate" is one line:

```rust
fn generate(&self, live: FiniteSet<Pvar>, exp: &Exp) -> FiniteSet<Pvar> {
    let mut live = live;
    for pvar in exp.pvars() {
        live = live.insert(pvar);
    }
    live
}
```

This is not tidiness. A hand-written `match` over `Exp` or `Terminator` is
correct the day it is written and silently wrong after the next variant is
added, because an arm you wrote as `_ => {}` produces no error anywhere. Five
copies of the terminator walk once existed across four crates and two of them
omitted jump arguments; nothing failed, and nothing would have.

The rule, from [`docs/IR.md`](../docs/IR.md) §9: **a `match` on `Exp` or
`Terminator` outside `qed-ir` should be selecting the one variant you care
about, not enumerating them all.** If yours enumerates, the traversal you want
belongs in `qed-ir` — add it there and import it.

**Address-taken variables are never dead.** If `&x` reaches a call, the callee
may keep the pointer and read through it later. Reuse the existing analysis
rather than writing another:

```rust
use qed_absint::domains::scalar::escaping_places;
let escaping = escaping_places(proc);
```

**`Metadata` is not decorative.** Scope markers are what make a store to a
variable that immediately goes out of scope detectable:

```rust
Metadata::VariableLifetimeBegins { pvar, .. } => live = live.remove(pvar),
Metadata::VariableLifetimeEnds { pvar }       => live = live.remove(pvar),
Metadata::Nullify { pvar }                    => live = live.remove(pvar),
Metadata::ExitScope { pvars }                 => { /* remove each */ }
Metadata::Abstract | Metadata::CatchEntry     => {}
```

Handle every variant explicitly. A `_ => {}` arm here means the next metadata
kind silently does nothing to your analysis.

> The Clang plugin does not emit `var_end`, `exit_scope`, or `nullify` yet —
> see [`clang-plugin/bug_summaries/001-no-scope-end-metadata.md`](../clang-plugin/bug_summaries/001-no-scope-end-metadata.md).
> Handle them anyway. They arrive, and hand-written test IR uses them today.

## 6. Branches: there is no branch instruction

This surprises everyone once. **A conditional branch is a non-deterministic
jump to several successors, and the condition lives in a `prune` at the top of
each one.**

```
  #entry [start]:
    %n0 = load &c : i32 !4:9
    jmp #then, #else          <-- no condition here

  #then [prune]:
    prune [if] %n0 !4:9       <-- "assume c was non-zero"
    ...

  #else [prune]:
    prune [if] not %n0 !4:9   <-- "assume c was zero"
    ...
```

`Terminator::Jump(Vec<JumpTarget>)` carries **no condition**. The frontend
emits the negation explicitly, so the two sides are distinguished by their
*condition expressions*, not by position or by a flag.

A `JumpTarget` is not empty, though: it carries `args`, the expressions bound
to the target's node parameters on the edge. If you are scanning terminators
for something — a division, an index — reach for `Terminator::visit_exps`
rather than matching `Ret` and `Throw` and stopping there, because those
arguments are ordinary expressions and a construct can hide in one.

### So where does `true_branch` come in?

Nowhere, semantically. `Prune { cond, true_branch, kind, loc }` carries
`true_branch` **purely for reporting** — so a message can say "on the true
branch of the `if` at line 12". `kind` is likewise for reporting: `If`,
`While`, `For`, `Switch`, `Boolean` (a `&&`/`||` short circuit),
`ExceptionHandler`.

Do not branch on `true_branch` to decide what a prune means. The condition
expression already says it, and a `while` loop's two prunes are both reached
with `true_branch` set on the body side across many different source shapes.

### What a checker actually writes

Nothing about splitting. You handle `Instr::Prune` in `exec_instr` like any
other instruction, and **refuting a path is returning bottom**:

```rust
Instr::Prune { cond, .. } => {
    match self.evaluate(&state, cond) {
        // The condition cannot hold here: this path does not exist.
        Some(false) => Self::Domain::bottom(),
        // It may hold. Optionally refine — `x > 0` teaches an interval domain
        // something even when it cannot decide the condition outright.
        _ => self.assume(state, cond),
    }
}
```

The engine does the rest:

1. It visits **both** successors — the jump is non-deterministic, so both are
   reachable as far as the CFG is concerned.
2. Each successor's own `prune` refines or refutes the state independently.
3. A refuted path returns bottom, and the engine short-circuits the rest of
   that node.
4. At the merge, `incoming()` joins the post-states of all predecessors, and
   **skips any whose post-state is bottom**. A refuted path contributes
   nothing.

So the "two-path split" needs no special handling anywhere in your checker.
Liveness does not even look at `true_branch` — it treats a prune as a read of
whatever the condition mentions, and that is the whole of its branch handling:

```rust
Instr::Prune { cond, .. } => live = self.generate(live, cond),
```

### Why the IR is shaped this way

Conditions-as-instructions rather than conditions-as-edge-labels means
`exec_edge` defaults to the identity and almost no checker overrides it. Path
refutation reuses the bottom machinery the engine already has, and a node's
instruction list stays unconditionally straight-line — a transfer function
never has to ask whether it is at the end of a block. See
[`docs/IR.md`](../docs/IR.md) §"Prunes as instructions".

### The one case that does need `exec_edge`

Node parameters — the IR's phi nodes — are bound on the edge, because the value
depends on which predecessor you came from:

```rust
const HANDLES_NODE_PARAMS: bool = true;

fn exec_edge(&self, state: Self::Domain, cfg: &Self::Cfg, from: NodeId, to: NodeId)
    -> Self::Domain { /* bind the target's params from the jump's args */ }
```

The engine **refuses to run** an analysis that ignores parameters on a CFG that
has them, rather than letting it read stale bindings. The Clang frontend keeps
locals in memory and never emits parameters, so most checkers leave this alone.

That assertion is also worth knowing as a hazard. Two checkers skipped jump
arguments when scanning terminators and were correct only *because* this
assertion meant they could never be handed such a CFG — correctness resting on
an unrelated check in another crate, which expires the day node parameters are
supported and warns nobody when it does. If you find yourself reasoning "that
case cannot reach me", write down which mechanism is stopping it, and prefer
the traversal that handles it anyway.

## 7. Boundary conditions

`initial` is the state where the analysis starts. For a backward analysis that
means every **exit**:

```rust
fn initial(&self, cfg: &Self::Cfg, _entry: NodeId) -> Live {
    let mut live = FiniteSet::empty();
    for pvar in all_variables(cfg.procdesc()) {
        if outlives_procedure(&pvar) {   // Global | Captured
            live = live.insert(pvar);
        }
    }
    Lifted::Value(live)
}
```

Globals and by-reference captures are live at every exit because a caller can
observe them afterwards. Locals and formals are not. Getting this wrong is how
a checker reports dead stores to globals — a false positive that destroys
trust immediately.

## 8. Running it, and reporting

```rust
let invariants = fixpoint::analyze(&transfer, &cfg);

if !invariants.converged() {
    return;   // every value in the map is a guess; reporting would be unsound
}
```

**Always check `converged()`.** A non-empty `non_convergent()` means widening
failed to force termination and the map holds guesses, not a fixpoint.

The invariant map holds one state *per node*. To find the offending
*instruction*, replay the node:

```rust
for instr in cfg.instrs(node) {          // already reversed by Backward
    if let Instr::Store { lhs, loc, .. } = instr
        && let Exp::Lvar(pvar) = lhs
        && !live.contains(pvar)          // not read later ⇒ dead
    {
        log.report(dead_store(proc, *pvar, *loc, declared));
    }
    live = transfer.step(live, instr);
}
```

In a backward analysis `invariants.pre(node)` is the state *after* the node in
source order, and instructions arrive reversed — so this walk reconstructs the
state after each store, which is exactly the question being asked.

## 9. The `Checker` impl

```rust
impl Checker for Liveness {
    const NAME: &'static str = "liveness";
    const SOUNDNESS: Soundness = Soundness::Sound;
    const SUMMARY: &'static str = "finds stores whose value is never read";
    const ISSUE_TYPES: &'static [IssueType] = &[DEAD_STORE];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        /* ... */
    }
}
```

Every checker takes the `SummaryStore` whether or not it reads one — the driver
has already analyzed each callee it could, so what a callee left behind is
there for the taking. An intraprocedural checker names it `_summaries` and
moves on. One rule if you do read it: **a missing summary means *unknown*, never
*empty*.** The procedures whose summaries are absent are disproportionately the
ones the analysis could not handle.

Then one line in `crates/qed-checkers/src/lib.rs`:

```rust
pub const REGISTRY: &[Registered] = &[Registered::of::<liveness::Liveness>()];
```

`qed checkers list`, `--checkers`, and `--disable` all work from that.

(A checker that should confirm or drop *another checker's* findings instead of
finding its own sets `REFINES` and overrides `refine`; nothing in this tutorial
needs it. See `docs/ROADMAP.md`, "Staged checkers".)

### Declaring soundness honestly

`SOUNDNESS` is carried into every finding, so a reader never has to go looking
it up. Pick the one that is true:

| Value | Means |
|---|---|
| `Sound` | silence is a guarantee; false positives possible, false negatives not |
| `BoundedComplete` | exhaustive up to a limit, silent past it |
| `Heuristic` | usually right, neither direction guaranteed |
| `Degraded` | sound in principle, but this run had incomplete input |

Liveness is `Sound` *with respect to the IR it is given*: escaping variables
are treated as always live, so it under-reports rather than over-reports.

### Traces

A finding that says "dead store here" is not actionable. One that says
"declared here → written here, never read" is:

```rust
Issue::new(NAME, DEAD_STORE, proc.name(), loc, message, SOUNDNESS)
    .with_trace(vec![
        TraceStep::new(decl_loc, proc.name(), "`x` declared here"),
        TraceStep::new(loc, proc.name(), "`x` written here, and no path reads it"),
    ])
```

Build the trace as you go. CLAUDE.md rule 8 exists because provenance cannot
be retrofitted into a domain that did not thread it.

## 10. Testing

**Write tests in textual IR, not in C.** They stay valid when the plugin
changes how it lowers a `for` loop, and they say exactly what they mean:

```rust
#[test]
fn a_self_referential_store_reads_before_it_writes() {
    let found = dead_stores(r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 0 : i32 !3:5
    %n0 = load &x : i32 !4:9
    store &x <- %n0 + 1 : i32 !4:5
    %n1 = load &x : i32 !5:10
    ret %n1
}
"#);
    assert!(found.is_empty(), "unexpected findings: {found:?}");
}
```

Cover the negatives as deliberately as the positives — the escaping variable,
the store through a pointer, the global, the value read on only one branch.
Compiling C to test a domain is an integration test and belongs in `qed-cli`.

## 11. Running it

```bash
qed analyze path/to/file.qed
qed analyze --format json --out findings.json file.qed
qed analyze --checkers liveness file.qed

QED_LOG=qed_checkers=debug qed analyze file.qed      # what it decided
QED_LOG=qed_absint::fixpoint=trace qed analyze file.qed   # state per instruction
```

That last one is the tool for "why did it conclude *that*". It prints the
abstract state before and after every instruction, and the widening and
narrowing steps at every loop head.

---

## Next

[Tutorial 3](03-a-checker-from-scratch.md) — build a new checker end to end.
