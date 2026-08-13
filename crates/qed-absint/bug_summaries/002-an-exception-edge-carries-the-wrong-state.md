# 002 — an exception edge carries the state from the end of the block

- **Found**: 2026-08-13, writing the first test that ever ran `Edges::Exceptional`
- **Crate**: `qed-absint`
- **Status**: open — the view is sound only for nodes whose instructions cannot throw
- **Commit**: the exception-edge test slice

## Symptom

```
#entry [start]:
  store &x <- 2 : i32
  jmp #body
#body unwind #cleanup:
  store &x <- 1 : i32
  jmp #cleanup
#cleanup [join]:
  ret 0
```

Under `Forward::with_edges(proc, Edges::Exceptional)`, constant propagation
says `x == 1` on entry to `#cleanup`.

It cannot be 1 on every path that reaches there. `#cleanup` is reached by the
unwind edge as well, and an exception raised *before* the store means `x` is
still 2. The correct answer is ⊤, and a checker that trusts the given one —
"the lock was released", "the file was closed" — draws exactly the conclusion
exception edges exist to prevent.

## Root cause

The engine propagates a predecessor's **post** state along every edge, because
until now every edge meant "control left this node normally, having run all of
it". An exception edge does not mean that. It means *control left from
somewhere in the middle*, and the state at that point is neither the node's
pre-state nor its post-state.

Nor is `pre ⊔ post` enough, which is worth recording because it is the obvious
patch:

```
pre:  x = 2
      store &x <- 5      x = 5      ← an exception here is described by neither
      store &x <- 1
post: x = 1
```

`pre ⊔ post` is `[1,2]` under intervals, and 5 is outside it. The sound value
is the join of the states at **every** point in the node — which is exactly
what `Replay` now computes, so the material exists.

The `Edges` enum, `Forward::with_edges` and `Backward::with_edges` are all
correct about *which* edges to follow. The defect is in what travels along
them.

## Why it was not caught

Nothing ever ran it. `Edges::Exceptional` was implemented on both views, and
until this test there was no caller and no test in the workspace — an
audit on 2026-08-13 found the enum by reading, not by anything failing.

The frontend does not produce exception edges either: the Clang plugin lowers
no `try`/`catch`/`throw`, so no corpus and no fixture could have exercised it.
Implemented, never executed, and indistinguishable from code that works.

That is the general lesson rather than a detail of this bug: **an unexecuted
path through the code is not evidence of anything**, and infrastructure built
ahead of its first consumer needs a test written against hand-authored IR, or
it is a guess with a type signature.

## The fix, and the design decision it rests on

Not made yet. What it requires, so the next person does not rediscover it:

1. **`ProcCfg` must distinguish exceptional predecessors from normal ones.**
   Today `preds` returns one merged list, so the engine cannot treat the two
   differently even if it wanted to.
2. **A node needs an *escape state*** — the join of the states at every program
   point within it, which `Replay` produces — and exceptional edges must carry
   that instead of the post-state.
3. **The backward direction needs its own answer.** What an exception edge
   means to a backward analysis is a separate question, not the mirror image of
   this one, and liveness over `Edges::Exceptional` is the case to think with.

Sequenced with wave 4 of `docs/ROADMAP.md`, where C++ object lifetime gives
exception edges a producer. Fixing it before there is anything to run it on
would be building a second thing that has never been executed.

## What would break it again

- Using `Edges::Exceptional` for a real checker before this is fixed. It is
  sound only where no instruction in a node can throw, which is not a property
  anything checks.
- "Simplifying" the fix to `pre ⊔ post` when it is made. See above: an
  intermediate value can be outside both.
- Deleting the ignored test in `tests/analysis.rs` because it fails. It is the
  specification; the `#[ignore]` is the admission.
