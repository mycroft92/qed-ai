# Tutorials

Hands-on, in order. Each one builds something that compiles and runs; the
reference documents in [`docs/`](../docs) explain the machinery these use.

| | | |
|---|---|---|
| 0 | [What you need to know first](00-background.md) | The background to have, in the order to get it — and what no textbook covers |
| 1 | [Writing a domain](01-writing-a-domain.md) | A lattice, the five operations, and the laws that keep it honest |
| 2 | [Writing a checker](02-writing-a-checker.md) | Turning a domain into findings, using liveness as the worked example |
| 3 | [A checker from scratch](03-a-checker-from-scratch.md) | Build one end to end: unused-parameter, about sixty lines |

## Which document do I want?

- **"What should I read before any of this?"** — [tutorial 0](00-background.md).
- **"How do I add a check?"** — start at tutorial 2, then 3.
- **"Why does my analysis lose precision in loops?"** — [`docs/FIXPOINT.md`](../docs/FIXPOINT.md).
- **"What does joining actually throw away?"** — [`docs/LATTICES.md`](../docs/LATTICES.md).
- **"What may I put in the IR?"** — [`docs/IR.md`](../docs/IR.md). Its §9 also
  has the rule about not hand-writing a walk over `Exp` or `Terminator`.
- **"How will the heap be represented, and why is it not a lattice?"** —
  [`docs/HEAP.md`](../docs/HEAP.md).
- **"Where does this crate sit?"** — [`docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md).
- **"What order do procedures get analyzed in, and why is my run not faster on more cores?"** — [`docs/DRIVER.md`](../docs/DRIVER.md).
- **"What does the CLI expose?"** — [`docs/CLI.md`](../docs/CLI.md).

## Before you start

Read the owning crate's `bug_summaries/` folder. Two of them describe traps
you will otherwise walk into within the hour:

- [`crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md`](../crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md)
- [`clang-plugin/bug_summaries/001-no-scope-end-metadata.md`](../clang-plugin/bug_summaries/001-no-scope-end-metadata.md)
