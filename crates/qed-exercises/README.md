# Exercises

Six checkers to write. Each states a defect, asks you to specify the framework
before writing code, and leaves the framework as `todo!()`. Tests say when you
are done.

```bash
cargo test -p qed-exercises --test e1_missing_return
```

They are **not** part of `cargo test` — they fail until they are finished, and
that must not make the suite red for everyone else. `Cargo.toml` leaves this
crate out of `default-members` for exactly that reason.

| | Exercise | Teaches | Tests |
|---|---|---|---|
| 1 | `e1_missing_return` | the invariant map, reachability | 9 |
| 2 | `e2_uninitialized` | **must**-analysis, the mirror of liveness | 11 |
| 3 | `e3_unused_parameter` | reuse an analysis rather than write one | 8 |
| 4 | `e4_constant_condition` | reuse a value domain; report at a `prune` | 6 |
| 5 | `e5_divide_by_zero` | intervals, and widening where it matters | 7 |
| 6 | `e6_array_bounds` | where non-relational domains run out | 8 |

## What is left to you

The plumbing is written: running the fixpoint, checking convergence, walking
nodes, replaying instructions, constructing findings. What remains is the
mathematics — and in most exercises it is under thirty lines.

| | You write |
|---|---|
| 1 | domain, `initial`, `exec_instr` *(done)* |
| 2 | domain, `initial`, `exec_instr`, the reporting rule |
| 3 | one function: which formals are unused |
| 4 | one function: is this condition constant, and is it worth reporting |
| 5 | one function: does this divisor count as zero |
| 6 | two: the bounds rule, and where a variable's type lives |

Each `todo!()` marks one. If you find yourself writing a loop over
`proc.nodes()`, stop — that part is already there and you are solving the wrong
problem.

## How to work one

1. Open the module. Answer the seven specification questions **in prose**,
   in the doc comment, before writing any Rust. Nearly every wrong checker is a
   wrong answer to one of them, and finding it in a sentence beats finding it in
   a fixpoint.
2. Read the tests. Several encode decisions you have to make in step 1; it is
   easier to decide deliberately than to discover from a failure.
3. Write the code.
4. Read the hints only when stuck. They are ordered from a nudge to nearly the
   answer.

## Reference

| | |
|---|---|
| [`MATH.md`](MATH.md) | What each exercise implements, as mathematics — the specification and the soundness obligation, not the answer |
| [`docs/LATTICES.md`](../../docs/LATTICES.md) §9 | One worked all the way through, mapped symbol by symbol to code |
| [`tutorials/`](../../tutorials) | The framework, hands-on |
| [`docs/READING_LIST.md`](../../docs/READING_LIST.md) | What to read, and when |
| `crates/qed-checkers/src/liveness.rs` | A finished checker to copy the shape of |

## Two tests you cannot pass

One in exercise 5 and two in exercise 6 are `#[ignore]`d. They are programs the
intended design **cannot** get right — a widening that loses a lower bound, and
a fact that a non-relational domain cannot express at all.

```bash
cargo test -p qed-exercises --test e6_array_bounds -- --ignored
```

Run them, work out why they fail, and write the reason down. That reason is the
argument for octagons, and it will read very differently after you have felt it
than it would have from a paper.

## After a checker works

A passing exercise is not a shippable checker. It still needs an honest
soundness declaration, a trace worth reading, recorded approximations, and tests
for the cases where it must stay quiet. That step is a conversation — bring the
working checker and we productize it into `qed-checkers`.
