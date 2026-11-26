# The core IR and why it looks like this

`qed-ir` is what every frontend produces and every analysis consumes. This
document is about the *decisions* — what each construct is for, what was
deliberately left out, and which alternatives were considered and rejected.

For the textual syntax see
[`qed-textual/GRAMMAR.md`](../crates/qed-textual/GRAMMAR.md); for how the IR
sits in the system, [`ARCHITECTURE.md`](ARCHITECTURE.md).

---

## 1. Two commitments

Everything else follows from these.

### The IR is semantically inert

`qed-ir` describes what a program *says*. It has no transfer function, no
weakest precondition, no notion of what an analysis is. Meaning is supplied by
whoever consumes it.

The failure mode this prevents is specific. An IR co-designed with one engine
accumulates constructs that only make sense to that engine — a node meaning
"forget everything, the solver can't handle this", a variant that exists to
dodge a term-size explosion in one particular check. Every later analysis then
has to understand the first analysis's compromises, and the IR stops being a
description of the program and becomes a description of one tool's limits.

**The test for a proposed addition:** *would a checker that does not yet exist
still need this to describe what the program says?* If the honest answer is "no,
it is here to make one analysis easier", it belongs in that analysis.

### Globals carry what the source says about their value

A `Global` has an optional integer initializer (`init`), whether it is `const`
(`readonly`), and whether it has internal linkage (`internal`, a file-scope or
function-level `static`). In the textual form:

```
global static const @limit : i32 = 100 !3:18
global @counter : i32 = 0 !4:5
global const @extern_flag : i32 !5:18        // declared here, defined elsewhere
```

These are facts about the declaration, not conclusions. Whether the value is
*fixed for the whole program* is decided by `qed_ir::global_constants`: a `const`
with an initializer always is, and an internal-linkage global is when nothing in
its own module writes it or lets its address escape. A plain external global
never is, because another translation unit may write it. The frontend writes only
an initializer it can evaluate to an integer; anything else is left out, never
approximated, because a reader treats a present initializer as fact.

A program of many units can define the same `static` name many times (Juliet
compiles hundreds of `static const int STATIC_CONST_TRUE = 1`). Those are
separate objects, but if every declaration is fixed and they agree on the value,
the table keeps the name, since whichever copy a procedure reads, the value is
the same. One declaration that is not (a `static` that is written, a different
value, an `extern` of the same name) drops the name everywhere.

### The IR sits above machine level

Field names, types, lvalues, method calls, and scopes all survive. That is not
sentiment; three things depend on it:

- **Reports are at source level.** A finding that says "field `next` of `Node`"
  is actionable; one that says "offset 8 of region `alloca_3`" is not.
- **Type information drives dispatch.** Devirtualization, dynamic-type
  reasoning, and anything non-C need types the machine level has erased.
- **The heap must stay symbolic.** Flattening `p->next` into a mangled region
  name makes recursive data structures unrepresentable, which rules out
  most of the checkers worth writing. §4 returns to this.

Going through LLVM IR would have violated all three, which is why the C++
frontend walks the Clang AST instead.

---

## 2. Shape

```
Module
 ├─ language, source_file
 ├─ Tenv                 struct/class declarations: fields, supers, methods
 ├─ Global*              module-level variables
 ├─ ProcAttributes*      procedures declared but not defined here
 └─ Procdesc*            one CFG per defined procedure
     ├─ ProcAttributes   formals, locals, captured, return type, annotations
     └─ Node*
         ├─ params       the IR's phi nodes
         ├─ Instr*       Load | Store | Prune | Call | Metadata
         ├─ Terminator   Jump | Ret | Throw | Unreachable
         └─ exn_succs    where an exception goes
```

---

## 3. Names, and why everything is interned

```rust
pub struct Symbol(u32);                       // an interned string
pub struct Ty(u32);                           // an interned type
```

Every name — variables, fields, types, procedures — is a `u32` index into a
process-wide table. Domains therefore compare and hash integers rather than
strings.

This is a performance decision made early because it cannot be made late. An
abstract heap domain compares states on every join, of which there are
millions; a string comparison in that path is the difference between a
framework that runs and one that does not. Interning is also why `Ty` is `Copy`
and structural type equality is a `u32` compare.

Interned strings are leaked deliberately (`Box::leak`). An analyzer's name set
is bounded by the program under analysis and lives for the whole run, so
reclaiming it buys nothing and costs a lifetime parameter on every type in the
IR. The leak is safe, not `unsafe`.

### `Ident` versus `Pvar`

Two distinct namespaces, and conflating them is the classic way to get an
analyzer subtly wrong:

```rust
pub struct Ident(Symbol);                     // an SSA temporary: no address
pub struct Pvar { name: Symbol, kind: PvarKind }   // a program variable: has one
pub enum PvarKind { Local, Formal, Global, Captured }
```

Only a `Pvar` can be the target of `&`. An `Ident` is assigned exactly once and
is not addressable, so an analysis may treat it as a pure value with no aliasing
concerns at all — which is what makes the scalar domains' escape analysis
(§9) possible.

`kind` is part of the variable's *identity*: a global `x` and a local `x` are
different variables. Making that a field rather than a lookup means a `Pvar`
carries everything needed to disambiguate it.

### `Procname`

```rust
pub struct Procname {
    class: Option<TypeName>,
    name: Symbol,
    mangled: Option<Symbol>,
}
```

`mangled` exists because in C++ a class and a name do not identify a procedure —
overloading means two methods can share both. The frontend supplies the Itanium
mangling, and identity includes it. In C the field is `None`.

---

## 4. Expressions: pure, and the address formers

```
Exp ::= Var(Ident)                     the value of a temporary
      | Const(Const)                   int, float, string, null, or a procedure
      | UnOp(op, Exp) | BinOp(op, Exp, Exp)
      | Cast(Ty, Exp)
      | Lvar(Pvar)                     the address of a variable
      | Lfield(Exp, TypeName, Fieldname)   the address of a field
      | Lindex(Exp, Exp)               the address of an element
      | Sizeof { ty, dynamic_len }
      | Closure { name, captured }
      | Exn(Exp)
```

**Expressions are pure.** Evaluating one has no effect and reads no memory. Only
`Load` and `Store` touch memory, so an expression denotes either a *value* or an
*address* — `Lvar`, `Lfield`, and `Lindex` are the address formers.

That split is what lets a domain evaluate an expression compositionally with no
side conditions. A frontend must therefore hoist anything effectful — a call, an
assignment, a load — into its own instruction first, which the Clang plugin
does.

### Why `Lfield` stays symbolic

This is the single most consequential decision in the IR.

The alternative is to flatten field accesses into named regions at lowering
time: `p->next` becomes region `p$f1`. That is tempting because it makes a
non-relational numeric domain immediately useful, and it is what a
verification-condition-oriented IR tends to do.

It also makes **recursive data structures unrepresentable**. A linked list needs
unboundedly many regions, so any statically enumerable partition of the heap
must either bound the list or collapse it. Every checker that matters — use
after free, memory leak, null dereference through a data structure — needs to
say "the address stored in `x->next` was invalidated here", and a flattened IR
cannot express that sentence.

Keeping `Lfield(base, StructName, field)` symbolic defers the decision to the
domain. A separation-logic heap can build a graph of abstract addresses with
edges labelled by field; a numeric domain can ignore fields entirely. Neither is
forced on the other.

The struct name is carried alongside the field name so an expression is
self-describing: resolving `%p.Point.x` does not require inferring `%p`'s type.

### `Closure`

```rust
Closure { name: Procname, captured: Vec<Captured> }

pub struct Captured {
    exp: Exp,          // the value, or the address for a by-reference capture
    pvar: Pvar,        // what it binds inside the closure body
    ty: Ty,
    mode: CaptureMode, // ByValue | ByReference
}
```

A closure is a first-class value: a procedure plus the environment it carries.
Calling one is an ordinary `Call` whose callee expression evaluates to it.

Two details are deliberate. **`mode` is recorded** because it is not recoverable
from the expression alone and is load-bearing for lifetime reasoning — a lambda
capturing a local by reference and outliving its scope is a dangling read, the
same lambda capturing by value is fine. And **`pvar` names the binding**, so the
association is explicit rather than positional; a frontend cannot silently
misalign a closure's captures against its callee's declarations.

The alternative — lowering a C++ lambda to its closure *class*, a record with a
field per capture plus an `operator()` — would be faithful to C++ and useless.
It needs object construction, and it discards the fact that the thing is a
closure. The first-class form also serves ObjC blocks, Hack closures, and Rust
closures without change.

---

## 5. Five instructions

```rust
pub enum Instr {
    Load  { id: Ident, exp: Exp, ty: Ty, loc: Loc },
    Store { lhs: Exp, ty: Ty, rhs: Exp, loc: Loc },
    Prune { cond: Exp, true_branch: bool, kind: PruneKind, loc: Loc },
    Call  { ret: Option<Ident>, ret_ty: Ty, callee: Exp,
            args: Vec<(Exp, Ty)>, flags: CallFlags, loc: Loc },
    Metadata { md: Metadata, loc: Loc },
}
```

Five, and no more. Every effect a program can have is one of these.

**`Load` and `Store` are the only memory operations.** Everything else is pure,
which is what makes expression evaluation compositional.

**`Prune` is how conditions enter.** The branch condition lives in a `prune` at
the top of each successor node rather than as a label on an edge. A transfer
function then handles it as an ordinary instruction — no separate edge-transfer
machinery — and refuting a path is just returning bottom. `true_branch` records
which side of the source-level branch this is, purely for reporting.

**`Call`'s callee is an `Exp`, not a name.** Direct calls, function pointers,
virtual dispatch, and closure invocation are therefore one construct, with
`CallFlags` recording which. An analysis that resolves indirect targets improves
every one of them at once.

`ret_ty` is carried **even when `ret` is `None`**. Discarding a result does not
make a call `void`, and a checker needing the signature should not have to go
find the callee. (This was wrong in an earlier version — a discarded call
printed as `: void` — and the bug was invisible until a C++ lambda's result was
dropped.)

**Control flow is not an instruction.** It lives in the node's terminator, so a
node's instruction list is unconditionally straight-line and a transfer function
never has to ask whether it is at the end of a block.

### `Metadata` is not decorative

```rust
pub enum Metadata {
    VariableLifetimeBegins { pvar, ty },
    VariableLifetimeEnds { pvar },
    ExitScope { pvars },
    Nullify { pvar },
    Abstract,
    CatchEntry,
}
```

Whole checker families read nothing else. Liveness and dead-store need
`ExitScope`; use-after-scope and C++ destructor reasoning need the lifetime
markers; uninitialized-read needs `VariableLifetimeBegins` to know storage came
into scope with nothing in it. A frontend that omits metadata silently disables
those checkers rather than producing wrong answers, which is the right failure
mode but an easy one to overlook.

`Abstract` is a frontend hint that a program point is a good place to widen.
Nothing uses it yet; it costs one variant and cannot be reconstructed later.

---

## 6. The CFG

```rust
pub struct Node {
    id: NodeId, label: Symbol, kind: NodeKind, loc: Loc,
    params: Vec<(Ident, Ty)>,
    instrs: Vec<Instr>,
    terminator: Terminator,
    exn_succs: Vec<NodeId>,
}

pub enum Terminator {
    Jump(Vec<JumpTarget>), Ret(Option<Exp>), Throw(Exp), Unreachable,
}
```

### Successors are derived, not stored

`Node::succs()` reads the terminator. There is no successor list to keep in
sync, so the two cannot disagree.

This is a deliberate departure from Infer's SIL, which has no `ret` instruction:
a return is a store to a distinguished variable plus an edge to the exit node,
and the two must be maintained together. Being explicit round-trips trivially
through the textual form and removes a class of bug entirely. The cost is one
enum.

### Exception successors are separate, and present from day one

`exn_succs` is not merged into the normal successors, because most analyses want
only the normal ones and the few that want both want to know which is which. A
resource-leak checker must follow exception edges; a constant propagation should
not have its values polluted by them.

They exist now rather than later because retrofitting them means revisiting
every traversal in the framework. `Edges::Exceptional` on a CFG view is the
switch.

### Node parameters are the phi mechanism

```
#join(%n2 : i32):        receives values from   jmp #join(%n0)
```

Rather than a `phi` instruction, a node declares parameters and jumps supply
arguments. Parameters are ordinary definitions, so the SSA property is checked
by the same rule as everything else, and there is no instruction that means
something different depending on where it appears in a block.

The Clang frontend never emits them — it keeps locals in memory, so temporaries
are single-assignment by construction. The mechanism exists for frontends that
do build SSA, and the framework guards against analyses that ignore it:
`TransferFunctions::HANDLES_NODE_PARAMS` is `false` by default and the engine
refuses to run such an analysis on a CFG that has parameters. Silently reading
stale bindings would be worse than refusing.

---

## 7. Types and the type environment

```rust
pub enum TyKind {
    Void,
    Int(IntTy),                      // signedness + width; width 1 is bool
    Float(FloatTy),
    Ptr(Ty),
    Array { elem: Ty, len: Option<u64> },
    Struct(Symbol),                  // fields live in the Tenv
    Fun { params: Vec<Ty>, ret: Ty },
}
```

Integers carry **signedness and width** because a checker reasoning about
overflow or truncation needs both, and because a domain modelling integers as
unbounded has to know when a cast may wrap. The scalar domains use exactly this:
a cast to fewer than 64 bits yields top rather than pretending the value
survived.

**A struct's fields are not in its type.** `TyKind::Struct` holds only a name;
the `Tenv` holds fields, supertypes, methods, and annotations. Two consequences:
a type can be referenced before it is declared, and two translation units agree
on a type by name — which is what makes a whole-program `Tenv` assemblable from
per-file ones.

C++ references lower to `Ptr`. The IR gains no reference form: a reference is a
pointer the source promised is non-null, and an attribute on the value can carry
that promise when a domain wants it. Inventing a distinct type would buy
nothing and cost every consumer a case.

Unions have **no representation at all**. Overlaid fields cannot be expressed by
per-field addressing, so the frontend refuses the type and the enclosing
procedure comes out as a bodiless `declare` rather than as a body that quietly
treats a union as a struct.

---

## 8. Validation

`qed_ir::validate` checks the structural invariants every consumer is entitled
to assume: single assignment, no reads of unassigned temporaries, jump arity
against node parameters, declared variables, field accesses against the `Tenv`,
return kind against the signature, and reachability.

**It is deliberately not in the parser.** A checker test must be able to write
deliberately broken IR — that is most of what `tests/invalid/` is for — and a
parser that enforced well-formedness would make those tests impossible to write.
Frontends run `validate` as their own self-check; `qed check` runs it on demand.

Diagnostics come back in a deterministic order so they can be compared against
golden files.

---

## 9. What the shape buys downstream

Two examples where an IR decision pays off in the framework rather than in the
IR.

**The escape pre-pass.** Because only `Lvar(p)` can produce `p`'s address, a
purely syntactic scan finds every variable whose address is taken. Variables not
in that set cannot be reached by any computed address — so a store through an
unknown pointer, or a call, needs to invalidate *nothing*. That is a theorem
about the IR's shape, not a heuristic, and it is what lets the scalar domains be
sound with no alias analysis at all.

**Prunes as instructions.** Because conditions are instructions rather than edge
labels, `TransferFunctions::exec_edge` defaults to the identity and almost no
checker overrides it. Refuting a path is `exec_instr` returning bottom, which
the engine already handles by short-circuiting the rest of the block.

### Traversal belongs here, not in each consumer

The IR ships the walks over its own shape, and every consumer imports them
rather than matching on the variants:

| | |
|---|---|
| `Exp::visit` | this expression and every sub-expression, outermost first |
| `Exp::pvars`, `Exp::idents` | the variables and temporaries an expression names |
| `Exp::addressed_pvar` | the variable an address expression denotes, peeling `Lfield`/`Lindex`/`Cast` |
| `Instr::visit_exps`, `Terminator::visit_exps` | the operands held directly |
| `Instr::visit_subexps`, `Terminator::visit_subexps` | those, composed with `Exp::visit` |

This is not tidiness. A hand-written match over `Exp` or `Terminator` is correct
on the day it is written and silently wrong after the next variant is added,
because adding a variant to an enum a consumer matches with a `_ =>` arm
produces no error anywhere. Five copies of the terminator walk existed across
four crates; two of them omitted jump arguments, and nothing failed — the one
fixture with node parameters is valid, so a validator skipping its arguments
still reported nothing and still passed.

The rule that follows: **a `match` on `Exp` or `Terminator` outside `qed-ir`
should be selecting one variant it cares about, not enumerating them all.** If
it enumerates, the traversal it wants belongs here.

*What deliberately stays outside.* `qed-summaries`' content hashing walks
terminators itself, because it interleaves jump *targets* with their arguments
and rewriting it would change every hash and invalidate the cache. Anchoring a
finding to a node's terminator is `qed-report::node_anchor`, not a `Node`
method: choosing a fallback location is a reporting judgement, and design rule 1
keeps those out of `qed-ir`.

---

## 10. Compared with the alternatives

### Infer's SIL

The closest relative, and the model for the overall shape: five instruction
forms, symbolic field access, a `Tenv`, metadata, exception edges.

Taken: the `Ident`/`Pvar` split, `Lfield`/`Lindex`, `Prune`, `Metadata`, callee
as an expression, `Procname` with manglings.

Not taken: SIL's implicit return (§6); its lack of capture modes on closures;
and its accretion of analysis-specific constructs, which is a discipline
question rather than a design one — SIL started clean too.

### LLVM IR

Rejected as an analysis IR. It has already discarded field names, lvalues, and
source structure, so reports cannot be phrased at source level; it does not
exist for Java, Hack, or Python; and optimization artifacts corrupt the
semantics an analyzer sees. It is an excellent compiler IR and a poor
description of what a program *says*.

### A verification-condition IR

An IR whose instructions carry weakest-precondition semantics directly. Fast to
get one solver-backed analysis working, and structurally unable to host a
second: the constructs encode one engine's approximations, and the heap ends up
flattened for the solver's benefit (§4).

---

## 11. Known gaps

Ordered by how much they matter.

- **Object lifetime.** No representation of construction or destruction. C++
  constructors, destructors, and `new`/`delete` are refused by the frontend
  today. This wants the heap domain to exist first, so the IR can be shaped by
  what that domain actually needs rather than guessed at.
- **Unions and bitfields.** No representation, as above.
- **Concurrency.** No lock acquire/release, no thread annotations. RacerD-class
  checkers need both.
- **Varargs.** No representation.
- **Attributes on values.** Non-nullness (from references), alignment,
  ownership. Currently these are either lost or inferred; several checkers would
  want them carried.
- **Interprocedural structure.** The IR describes one translation unit. Call
  graphs, summaries, and cross-module `Tenv` merging live above it and do not
  exist yet.

---

## 12. Extending it

1. **Apply the test in §1.** Would a checker that does not yet exist need this
   to describe what the program says?
2. **Prefer a new `Metadata` variant to a new `Instr`.** Metadata is inert by
   construction and analyses that do not care can ignore it uniformly.
3. **Prefer carrying information to making it inferable.** Capture mode and
   `ret_ty` are both cases where the reconstruction was possible-but-fragile,
   and carrying it cost one field.
4. **Update the textual grammar in the same change.** The syntax is the
   contract; an IR construct with no way to write it down cannot be tested.
5. **Add a `.qed` fixture.** `tests/ir/` round-trips every construct, and the
   golden is the readable specification of how it prints.
6. **Consider whether `validate` should have an opinion.** If the construct has
   a well-formedness rule, encode it, with a fixture in `tests/invalid/`.
