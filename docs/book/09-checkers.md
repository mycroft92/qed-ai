# 9. Checkers

Phase 7. This chapter is about what a checker is and the eight that exist. The
heap checker gets its own chapter after this one.

## A checker is small

The engine does the hard work. A checker supplies four things:

1. **A name** (`liveness`, `heap`, …), used on the command line.
2. **A soundness claim**: `Sound`, `BoundedComplete`, `Heuristic` or `Degraded`.
3. **A list of issue types** it may report, each with an id, a priority, and a
   one-line meaning.
4. **One function**, `analyze`, that looks at a procedure and reports.

```rust
pub trait Checker {
    const NAME: &'static str;
    const SOUNDNESS: Soundness;
    const SUMMARY: &'static str;               // one line, for `qed checkers list`
    const ISSUE_TYPES: &'static [IssueType];

    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog);
}
```

Reading it: *give me a procedure, plus whatever my callees' analyses left behind;
I will put findings in the log, and leave anything my callers need in the store.*

The declarations come before the function so that `qed checkers describe` can
answer questions without running anything.

## What `analyze` usually does

Most checkers follow the same four moves:

```
1. Choose a domain and write a transfer function.   (what to track; what an
                                                      instruction does to it)
2. Run the engine.                                  (chapter 7)
3. Walk the result.                                 (replay each node, one
                                                      instruction at a time)
4. At each place the state shows a problem, build a finding.
```

For example, `divide-by-zero`: the domain tracks a range for each variable. After
the engine finishes, the checker replays every node. At each division it asks the
current state, "can the divisor be zero?" and reports if so.

Checkers are written **in the IR's terms**, not C's, which is why the same checker
will work for any language that has a front end.

## The registry

The binary needs a list of all checkers to run them by name. That list is the
**registry** (`REGISTRY` in `qed-checkers/src/lib.rs`). Each entry holds the
checker's name, soundness, issue types, what it refines, and function pointers:
`run`, `refine`, `warm` and `flush` (the last two load and save summaries for the cache, chapter
12).

Dynamic dispatch exists *only* at this boundary, and even here it is a function
pointer, not a trait object. Inside a checker everything is concrete types known
at compile time, so the compiler can optimize the hot loop. (One of the project's
design rules: *no `dyn` on the hot path.*)

A checker can also declare that it **refines** another (`REFINES`). It then runs
after it, is handed the findings that other checker raised in the same procedure,
and reports only the ones it stands behind; each finding keeps a list of the
stages it passed through. No checker does this yet. The mechanism is there so the
first one that needs it does not have to change the checker interface to get it.
Asking for a refiner without the checker it refines is an error, for the same
reason as above.

Which checkers run?

- By default: every checker with at least one **default-on** issue type.
- `--checkers a,b` runs just those and reports everything they can report.
- `--disable a,b` drops those.
- Naming nothing left to run is an error. Running no checkers and printing "No
  issues found" would be a clean bill of health from an analysis that never
  happened.

## The eight checkers

| Checker | Finds | Soundness | Domain | Direction |
|---|---|---|---|---|
| `liveness` | `dead-store`: a value written and never read | Sound | set of live variables | backward |
| `missing-return` | a value-returning function that can fall off the end | Sound | one bit: "reachable?" | forward |
| `unused-parameter` | a parameter whose value is never read (off by default) | Sound | live variables | backward |
| `uninitialized` | `uninitialized-read`, `maybe-uninitialized-read` | Heuristic | "assigned" × scalar values, disjunctive | forward |
| `divide-by-zero` | `divide-by-zero`; `maybe-divide-by-zero` (off by default) | Heuristic | interval sets, disjunctive | forward |
| `array-bounds` | `array-bounds`; `maybe-array-bounds` (off by default) | Heuristic | intervals | forward |
| `constant-condition` | a branch condition that always has the same value | Heuristic | intervals | forward |
| `heap` | use-after-free, null dereference, leaks, … (chapter 10) | BoundedComplete | abstract heap | exploration |

### Latent and manifest in the scalar checkers

`divide-by-zero` has two issue types. *"The divisor here is always zero"* is
rare and almost always real. *"The divisor can be zero"* is far more common, and
off by default, because a function that divides by its own parameter has an
unconstrained divisor, which reads as "may be zero" even when every caller checks
first.

So a division by a parameter is not reported where it is. It becomes a demand on
callers (chapter 10 explains the idea for the heap): the checker's summary says
"this function divides by its formal number 0", and the finding appears at a
caller that passes zero, with a trace that ends at the division. A caller that
passes its *own* parameter passes the demand up a level. A guard in the callee
(`if (n != 0)`) means no demand at all.

How the checker finds the demand: it analyzes the procedure again with one
integer formal held at zero on entry. A division that is then worse than it was
(possibly zero before, certainly zero now) depends on that formal. A division
whose divisor does not come from a parameter, a call result for instance, is
still reported where it is, as a maybe.

`array-bounds` works the same way for an index that is a parameter used as it
is: `xs[i]` with a four-element `xs` becomes "formal `i` must be in `[0, 4)`",
checked at each caller against the argument's interval. It tells the two cases
apart by running with the formal at two different in-range values and seeing the
index follow it exactly. An index that is some function of the parameter
(`xs[i + 1]`) is not a bound a caller can be checked against, so it stays a
possible finding where it is.

The `maybe-` types remain off by default: a caller that passes a value it knows
nothing about, other than its own parameter, is still only a maybe.

### Two checkers worth a closer look

**Liveness** is the oldest and simplest. It runs *backward*: a variable is live at
a point if some later path reads it before writing it. A store to a variable that
is not live right after is a **dead store**. A variable whose address escapes is
never reported, since the store may be read through the pointer. It was the first
real checker on purpose: a trivial domain that forced the backward view and
correct scope handling into existence.

**Uninitialized** shows why paths matter. The obvious version asks "is the
variable assigned on every path?" and reports a read if not. But:

```c
if (cond) { var = 5; }
...
if (cond) { x = var + 5; }
```

has a path (*not cond*, then *cond*) that reads `var` unassigned. It is in the
flowchart. It cannot happen in a real run. A checker on one merged state reports
it; this is why many projects switch off GCC's `-Wmaybe-uninitialized`. QED keeps
alternatives apart and lets the value domain notice that the second `cond`
contradicts the first, so the report disappears. The checker answers two
questions at once and says which: *no path assigns it* (`uninitialized-read`) or
*some do, some don't* (`maybe-uninitialized-read`).

## Soundness is set per checker, and shown per finding

When a checker is written, the author declares its `SOUNDNESS`. Every finding it
reports carries that label. The label is not a guess dressed up as a fact: the
heap checker says `BoundedComplete` because it really is; the scalar checkers say
`Heuristic` because they do not yet deal with aliasing or with whole-program
information, and the author preferred to under-claim. Chapter 11 shows how this
looks in a report.

## What a checker must not do

These are the mistakes that recorded bug summaries warn about:

- **Treat a missing summary as empty.** A missing summary means *unknown*. The
  procedures with no summary are disproportionately the ones the analysis
  could not handle.
- **Report at every caller of a bug.** If `b` has a defect and `a`, `c`, `d` call
  it, reporting four findings for one bug floods the report. Report where the fix
  goes.
- **Rewrite an identical summary.** It keeps the recursion loop spinning
  (chapter 6).
- **Report from a non-converged analysis** without saying so.

## Writing a new one

The tutorials do this step by step, with tests:

1. [`tutorials/01-writing-a-domain.md`](../../tutorials/01-writing-a-domain.md)
2. [`tutorials/02-writing-a-checker.md`](../../tutorials/02-writing-a-checker.md)
3. [`tutorials/03-a-checker-from-scratch.md`](../../tutorials/03-a-checker-from-scratch.md)

[`crates/qed-exercises/`](../../crates/qed-exercises) has six checkers to write
yourself, with tests that tell you when each is done.

## Listing what exists

```bash
qed checkers list
qed checkers describe heap
```

Next: [the heap checker](10-the-heap-checker.md).
