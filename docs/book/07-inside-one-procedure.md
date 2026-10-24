# 7. Inside one procedure

This is phase 6, the engine. It takes one procedure and works out what is true
at every point in it.

It is the most "mathematical" part of QED, so this chapter goes slowly. You do
not need any maths. You need to follow one loop, step by step.

## The question

For each node of the flowchart, we want a description of the program's state
*before* the node (`pre`) and *after* it (`post`). The description depends on the
checker. For one it is "the range of each variable". For another it is "which
variables have been assigned".

Two rules connect these:

```
post[n] = what node n does to pre[n]            (the "transfer function")
pre[n]  = merge of post[p], for every p before n  (the "join")
```

At the start, `pre[entry]` is given. Everything else follows, if we can solve
the equations. With no loops, you just go through the nodes in order. With a
loop, a node depends on itself, and you must keep going round until the answers
stop changing. A set of answers that no longer changes is called a **fixpoint**.

## What a checker plugs in

The engine is written once. A checker supplies three things:

```
ProcCfg                 TransferFunctions              AbstractDomain
which nodes,            what one instruction            how to merge, compare,
which direction         does to a state                 and "widen" two states
```

- **A domain** is the type of description (chapter 8).
- **A transfer function** says what one instruction does to a description. For
  an interval domain, `x = x + 1` shifts `x`'s range up by one.
- **A CFG view** says which way to walk. Forward goes from the entry to the exit.
  **Backward** goes the other way, which liveness needs. The engine does not know
  the difference: a backward analysis is the same engine run on a flipped view.

## The problem with loops: they never end

Take our loop again.

```c
int i = 0; while (i < 10) { i = i + 1; }
```

Track the range of `i` at the loop head. Going round:

```
first time:   i = [0, 0]
second time:  i = [0, 1]
third time:   i = [0, 2]
...
```

It would creep up one at a time to 10 here, but for `while (i < n)` with an
unknown `n` it never stops. The sequence never reaches an end.

## The trick: widening

When the engine sees the range still growing, it **widens**: it jumps. Any bound
that moved is thrown out to infinity.

```
[0, 0] → [0, 1] → widen → [0, +∞)
```

Now one more trip round the loop gives `[0, +∞)` again. It did not change. We are
done going up.

`[0, +∞)` is *correct* (every value `i` really takes is in it) but it is a poor
answer. So there is a second phase.

## Fixing the overshoot: narrowing

After the climb stops, the engine does a few steps in the **other** direction. It
re-runs the loop once with the widened answer. At the loop head the condition is
`i < 10`, which holds in the body. So inside the body `i ∈ [0, 9]`, after
`i = i + 1` it is `[1, 10]`, and the head is `[0, 0]` merged with `[1, 10]`,
which is `[0, 10]`.

The infinity came back as 10:

```
iteration 1   head [0,0]       join (within the delay)
iteration 2   head [0,1]       join (within the delay)
iteration 3   head [0,+∞)      widen: the upper bound moved
iteration 4   head [0,+∞)      stable. Going up is over.

descend 1     head [0,10]      the bound is finite again
descend 2     head [0,10]      stable
```

Two knobs, both with small defaults:

- **Widening delay (2).** For the first two trips it just merges, with no jump.
  Often a bound settles by itself and never needs to be thrown away.
- **Narrowing steps (2).** Narrowing is not guaranteed to finish by itself, so it
  is capped.

## Where to widen: the weak topological order

You cannot widen at every node. It would throw away precision for no reason.
The correct place is **once per loop, at its head**. A loop head is a node every
trip round the loop passes through.

The tool for this is the **weak topological order** (WTO), from François
Bourdoncle (1993). It reads the flowchart and writes the nodes in an order with
brackets around loops:

```
#entry  ( #while_head  #while_body )  #while_exit  #while_after
        └────── one loop; head = #while_head ──────┘
```

The engine then does the following:

- Goes through the nodes in this order.
- On reaching a bracket, **repeats the inside until its head stops changing**,
  widening only at that head.
- Inner loops settle before outer ones. Nesting just works.

The alternative, ordinary reverse post-order with "widen after N visits", is
simpler and measurably less precise on nested loops. The WTO is what the
literature recommends, so QED uses it.

## What comes out: the invariant map

The result is an **invariant map**: for every node, a `pre` and a `post`. It is
kept after the analysis so a checker can ask it questions later. "Invariant" here
means a description that holds *every time* control reaches that point.

Checkers often want the state before one particular *instruction*, not node. The
map stores per-node states, so the engine offers **replay**: start from a node's
`pre` and re-run the transfer function one instruction at a time. It costs nothing
the engine has not already paid, and avoids a second numbering scheme for
instructions (which would make every `proc.node(id)` silently read the wrong node).

## When it does not converge

If the iteration limit (1000) is hit, a domain's `widen` is broken. The engine
does not pretend it finished. It records the loop head in a list, and a checker
is expected to look at that list before reporting anything, because a wrong value
at one head spreads everywhere after it. (When this happens to a recursive
group of procedures instead, `qed` prints a warning: "some summaries did not
stabilize; findings resting on them are guesses".)

## Keeping paths apart: disjunctive states

Merging at a join is where false alarms come from. Consider:

```c
if (cond) { var = 5; }
...
if (cond) { x = var + 5; }      // no run reads an unassigned var
```

After the first `if`, merging the two branches gives "`var` is maybe assigned".
The merged state cannot remember that the second `if` is the same `cond`. So a
checker would report a possible uninitialized read that cannot actually happen.

The fix is to **keep several states** instead of one. `Disjuncts` holds a bounded
set of alternatives. In the alternative where `cond` was false, the second test
`cond` is contradicted, so that state is refuted and removed.

Two limits:

- Keeping states apart only helps if the domain can *notice* a contradiction. A
  domain that does not track `cond` gains nothing.
- There is a cap (the `Effort`: Low = 10, High = 100, Exhaustive = 1000 alternatives).
  At the cap, everything is merged into one. The result stays *correct*; it just
  loses precision. The cap is the main dial between a check that runs on every
  push and one that runs nightly.

QED's `divide-by-zero` and `uninitialized` checkers use this. (`array-bounds`
and `constant-condition` run on a single merged state.)

## The other engine: exploration

The heap checker does not use any of this. It uses a second engine that **never
merges** and **never widens**. It follows individual paths, up to a bound, and
drops what it cannot afford. Chapter 10 explains why; the short version is that
merging invents paths that cannot happen, and that is exactly what a checker
promising "every finding is a real path" cannot do.

| | fixpoint engine | exploration engine |
|---|---|---|
| iterates | in WTO order, widening at loop heads | by bounded unrolling |
| at the limit | **merges** the excess | **drops** the excess |
| result | state at every node | the states that reached an exit |
| error type | false alarms | missed bugs |

## What passes on

A checker gets back the **invariant map** (or, from exploration, the list of
states that reached an exit, plus the faults found on the way), and turns it into
findings.

## Debugging it

`--trace <procedure>` prints the state before and after every instruction, in
order. It forces `--sequential`, since interleaved traces are unreadable. This
was built in on the first week, because an analyzer you cannot watch is an
analyzer nobody can fix.

## Where to read more

- [`FIXPOINT.md`](../FIXPOINT.md) — every detail of this chapter.
- [`LATTICES.md`](../LATTICES.md) — what the descriptions mean mathematically.
- [`HEAP.md`](../HEAP.md) §4 — why exploration is a separate engine.
- Bourdoncle, *Efficient chaotic iteration strategies with widenings*, 1993.

Next: [domains](08-domains.md).
