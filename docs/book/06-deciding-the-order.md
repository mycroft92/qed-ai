# 6. Deciding the order

This chapter is phase 5: given all the procedures of one artifact, in what order
do we analyze them, and which can run at the same time?

## The problem

To analyze `f`, it helps to know what `f`'s callees do. That knowledge is a
**summary** (chapter 12): a short description of one procedure, left behind by
its analysis for its callers to read.

So callees must be analyzed before callers. If `main` calls `parse` and `parse`
calls `read_byte`, the order is `read_byte`, `parse`, `main`.

That would be the whole story if programs never recursed. They do, and a cycle
has no "first". The design is about handling that honestly.

```
procedures ──► call graph ──► condensation ──► waves ──► run
               (who calls     (collapse         (levels)   (in parallel)
                whom)          cycles)
```

Each step lives in `qed-driver`, is tested alone, and can be wrong in its own
way.

## Step 1: the call graph

The graph has one node per procedure and an arrow from caller to callee. Arrows
come from `call` instructions and from nowhere else.

What if the callee is not a plain name?

| The callee is | QED treats it as |
|---|---|
| a function defined in this artifact | an arrow |
| a function with no body here | an **external** node with no body |
| a closure literal | an arrow (a closure names its own body) |
| anything else: a function pointer, a virtual call through a variable | **unresolved** |

Unresolved calls are **recorded, not dropped**. A checker that treats an unknown
callee as "does nothing" would give wrong answers exactly where it matters, so
each procedure carries a flag saying it contains an unresolved call, and that
shows up on any finding that rests on it.

## Step 2: collapse the cycles

If `a` calls `b` and `b` calls `a`, they are stuck together. The fix is to treat
the cycle as one unit. The standard method is **Tarjan's algorithm** for
*strongly connected components* (SCCs): groups of nodes that can all reach each
other. Replace each group by a single node, and what is left has no cycles.

Two details are worth knowing:

- **It is iterative, not recursive.** The textbook version recurses once per step
  down a call chain, so a deep chain can overflow the stack, on the user's code.
  QED's version keeps its own stack of frames. A test builds a 20,000-deep chain.
- **The order falls out for free.** Tarjan produces groups callees-first. Nobody
  needs to sort afterwards.

A group is called **recursive** if it has several members *or* if its single
member calls itself. The second case is easy to miss: a self-recursive function
is a group of one.

## Step 3: waves

Callees-first gives a correct order. It does not say what is *independent*, and
that is where speed comes from.

A **wave** is a set of groups whose callees are all in earlier waves:

```
 wave 0:   leaf   leaf   leaf       no callees: all run together
 wave 1:   mid    mid               callees are all in wave 0
 wave 2:   main                     callees are in waves 0 and 1
```

Everything in a wave can run at the same time. The widest wave tells you the most
useful number of threads. A long chain of calls has width 1 and will not go
faster on more cores, however many procedures it has.

This is simple on purpose. A fancier scheduler could start a group the moment its
own callees finish, instead of waiting for the whole wave. Waves are easy to get
right, and nobody has shown a profile that justifies more.

## Step 4: run

The driver walks the waves. Inside a wave it uses `rayon`, a Rust library for
running work on a pool of threads, to analyze groups in parallel. For each
procedure it calls the checkers (chapter 9) with the procedure and the summary
store.

Three things keep parallelism safe and the output repeatable:

1. **Each worker has its own log of findings**, merged after the wave. No shared
   report is touched from two threads.
2. **The summary store is sharded** into sixteen separately-locked parts, so two
   threads reading different callees do not wait on each other.
3. **Findings are sorted before printing** (priority, then soundness, then file and line). So
   the output never depends on which thread finished first. Five parallel runs
   give byte-identical output. A report that reorders between runs cannot be
   compared in CI.

`--sequential` turns parallelism off without changing any finding.
`--jobs <n>` sets the number of threads.

## Recursion

A non-recursive procedure is analyzed once.

A recursive group is analyzed in **rounds**. Round one: nobody's summary exists
yet for the others in the group, so calls within the group are treated as
unknown. Each procedure then writes a first summary. Round two: now those
summaries exist, so the analysis is a little better and may write different
summaries. Repeat until a round writes nothing new.

How does the driver know a round changed nothing? A counter in the summary store
goes up on every write. If it did not move, nothing was written. This is why a
checker must **not rewrite a summary that is identical** to the old one: it would
keep the counter moving and the group would run until it hit the round limit.
This happened for real: on the `cJSON` library, rewriting identical summaries
sent a group of mutually recursive parsing functions all the way to the limit of
16 rounds, taking 58 seconds. Writing only on change brought it to 10.

The limit (`max_rounds`, 16) is a safety valve, not a setting. If it is reached,
the group is reported as **non-convergent**, and findings that depend on it are
labelled as guesses. Findings from a discarded round never reach the report;
only the last round's do. Otherwise a recursive group would report the same bug
once per round, some from summaries that were still wrong.

> **Two fixpoints, one vocabulary.** There is an *inner* fixpoint, over the nodes
> of one procedure (chapter 7), and an *outer* one, over the summaries of one
> recursive group (this chapter). They share words like "converge" and "round"
> and nothing else. In a log, `qed_absint` lines are the inner one and
> `qed_driver` lines are the outer one.

## What passes on

For each procedure the driver calls the checkers with:

```rust
AnalysisCtx {
    proc,                // the procedure
    summaries,           // everything its callees left behind
    has_unresolved_calls,
    round,               // 0 unless in a recursive group
    is_model,            // is this body from a model?
    modelled_callees,    // which callees come from models
}
```

and gets back findings (into a log) and, maybe, a summary (into the store).

## What the driver does not do

- It does not know what a checker is. It takes a function to call. This is why
  its tests use counting functions and not real analyses.
- It does not know what a summary means. It only asks whether one was written.
- It does not look inside procedures. That is the engine's job.

## Reading a run

```bash
qed --log-level info analyze *.qed
QED_LOG=qed_driver=debug qed analyze *.qed
```

The line to look for:

```
scheduled procedures=18 components=22 waves=3 max_parallelism=9 parallel=true
```

More components than procedures means external callees became bodiless nodes.
Many more waves than max parallelism means the call graph is a chain and threads
will not help.

## Where to read more

- [`DRIVER.md`](../DRIVER.md) — the same material, in more detail.

Next: [inside one procedure](07-inside-one-procedure.md).
