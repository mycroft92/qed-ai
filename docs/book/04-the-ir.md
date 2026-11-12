# 4. The IR

Every phase after lowering reads one thing: the **IR**, short for
*intermediate representation*. It is a small language that describes a program
the way a flowchart would. This chapter shows what is in it and, just as
important, what is not.

## Two promises the IR makes

**1. It is inert.** The IR says what a program *does*. It never says what any
analysis *concludes*. There is no "this value is probably null" in it, and
nothing in it exists to help one checker. If someone wants to add a feature to
the IR, the test is: *would a checker that does not exist yet still need this to
describe the program?* If not, it belongs in that checker.

Why so strict? Because an IR shaped around one tool slowly fills with that
tool's workarounds, and every later tool has to understand them.

**2. It stays close to the source.** Field names, types, method calls, and
variable scopes all survive. A finding that says "field `next` of `Node` is
null" helps a person. One that says "offset 8 of region 3" does not.

## The shape of a program

```
Module                       one per .qed file (one per translation unit)
 ├─ language, source file
 ├─ Tenv                     struct and class declarations
 ├─ globals                  module-level variables, with initializer, const, static
 ├─ declarations             procedures with no body here
 └─ Procdesc  ×N             one flowchart per procedure with a body
```

A **global** records what the source says about it: its type, its integer
initializer if it has one, whether it is `const`, and whether it is `static`.
That is enough for a later phase to tell `static const int OFF = 0;` (always zero)
from `int counter = 0;` (zero to start with, and anything after), which decides
whether `if (OFF)` is a real branch.

A **Procdesc** (procedure description) is a graph of **nodes**. Each node is a
straight run of instructions with no branching inside. Nodes are joined by
jumps.

Each node has a **kind**: `start` (the entry), `exit`, `stmt` (ordinary), `prune`
(the top of a branch), `join` (where branches meet), or `skip`.

## Two kinds of name

There are two different things called "variable", and mixing them up is the
classic mistake in this kind of tool.

| Name | Written | What it is |
|---|---|---|
| **Ident** | `%n0` | a temporary: assigned once, never has an address |
| **Pvar** | `&x` | a program variable: lives in memory, has an address |

Reading `x` in C is two steps in the IR: load the value out of `&x` into a
temporary `%n0`, then use `%n0`. The address `&x` and the value `%n0` are never
confused.

## The instructions

There are only five.

| Instruction | Meaning |
|---|---|
| `load` | read memory into a temporary |
| `store` | write a value to memory |
| `prune` | "this condition holds past this point" (see below) |
| `call` | call a procedure (the callee is an expression, so function pointers and virtual calls are the same instruction) |
| metadata | scope markers: `var_begin`, `var_end`, `exit_scope`, `nullify` |

Expressions inside them are **pure**: they compute a value and change nothing.
Arithmetic, comparisons, casts, field addresses (`Lfield`), array element
addresses (`Lindex`), and sizes. Changing anything happens only in `store` and
`call`.

Fields stay symbolic. `p->next` is "the `next` field of what `p` points at", not a
precomputed offset. That is what lets the heap checker follow a linked list.

## `prune`: how branches are written

An `if (x < 10)` becomes a branch to two nodes. The first begins with
`prune x < 10`; the second begins with `prune not (x < 10)`. A `prune` is not an
action. It is an *assumption*: past this point, the condition holds.

For an analysis this is gold. At the top of the "then" branch, the condition is
already known to be true, so an interval domain can narrow `x` to `[.., 9]`
without needing special code for `if`. And a path where the condition is
contradicted, such as `prune` on something the analysis already knows is false,
is simply **unreachable** and can be dropped.

## An example, start to finish

C:

```c
int f(void) { int i = 0; while (i < 10) { i = i + 1; } return i; }
```

IR:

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

Read it as a flowchart:

```
  entry ──► while_head ──► while_body ─┐
               ▲  │                    │
               └──┼────────────────────┘      (the loop)
                  └──► while_exit ──► while_after ──► return
```

Things worth noticing:

- The `while` condition is read **once** into `%n0`, at the head.
- Each successor starts with a `prune`, one with the condition and one with its
  negation.
- `while_exit` and `while_after` are separate on purpose. A `break` must land
  *after* the negated-condition prune; if it jumped onto the prune it would
  claim the loop condition was false, which a `break` does not show.

## Why the IR is also text

The IR has a written form, the **textual IR**, in files ending `.qed`. It is
meant to be readable and **writable by people**. That has three payoffs:

1. **Tests are written in the IR directly.** To test a checker you write ten
   lines of IR that contain the bug, with no C compiler in the loop. The test
   says exactly what it means and does not change when the front end changes.
2. **It is the contract with front ends.** Any program that writes `.qed` is a
   front end, in any language. A new language needs a new front end and nothing
   else.
3. **Models are written in it.** A description of `malloc` is a few lines of IR
   (chapter 5).

Printing is canonical, so `print(parse(text)) == text`. This round trip is
tested; it catches bugs in the parser, the printer, and any disagreement between
them in one assertion.

## The well-formedness check

Before any analysis, every module goes through `qed_ir::validate`. It checks
that:

- every temporary is assigned exactly once, and before it is used;
- every jump lands on a node that exists, with the right number of arguments;
- a procedure that returns a value does not fall off the end.

An ill-formed module is **refused**, not analyzed. Analyzing malformed IR gives
answers that mean nothing. Warnings are allowed through.

## Procedure names

A procedure's name (a `Procname`) carries enough to find it: the class (for
methods), the name, and the mangled form (for overloads). It also carries the
translation unit for `static` functions, since each file can have its own
`static helper()`.

## Interning

Names appear millions of times. So `Ident`, `Pvar`, `Fieldname`, `Procname`, and
`Typ` are all small integers pointing into global tables, called **interning**.
Comparing two names compares two numbers. This is a large part of why the heap
checker is fast enough to use. The one place it bites is hashing: a hash of the
number changes if files are read in a different order, so when the cache needs a
hash that survives between runs, it hashes the printed name instead (chapter
12).

## What the IR does not have

- No analysis results: no "may be null", no ranges, no aliases.
- No solver-shaped constructs.
- No pointer-arithmetic flattening and no machine layout.
- No exceptions-as-control-flow shortcuts: exception edges are part of the graph
  from the start. (They do not yet carry the right abstract state in the engine;
  a recorded known gap.)

## Where to read more

- [`IR.md`](../IR.md) — the design decisions in depth.
- [`crates/qed-textual/GRAMMAR.md`](../../crates/qed-textual/GRAMMAR.md) — the
  complete syntax.

Next: [loading a program](05-loading-a-program.md).
