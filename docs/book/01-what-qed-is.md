# 1. What QED is

QED reads a program without running it and tells you where it is likely to go
wrong. That kind of tool is called a **static analyzer**. "Static" means the
program stays still: nobody executes it.

## The question

For a real program, we want answers to questions like these:

- Can this pointer be null when it is used?
- Is this memory used after it was freed?
- Is this division ever by zero?
- Is this array index ever past the end?
- Is this variable read before it was given a value?

A test can only answer these for the inputs you thought to try. QED tries to
answer them for **all** inputs at once, by working with *descriptions of values*
instead of actual values.

## Abstract interpretation, in one example

Look at this loop:

```c
int i = 0;
while (i < 10) { i = i + 1; }
```

To find out what `i` can be, you could run it. That tells you `i` ends at 10.
But if the loop bound came from user input, you could not run every case.

Instead, QED keeps a *range*. At the start `i` is `[0, 0]`. After one trip around
the loop it is `[0, 1]`, then `[0, 2]`. Doing that forever would never finish, so
QED has a trick (called **widening**, chapter 7) to jump straight to a range
that is big enough to cover all the trips, then tighten it using the loop
condition. It ends up with `i ∈ [0, 10]`.

That is **abstract interpretation**: run the program on descriptions ("some
number between 0 and 10") instead of values ("7"). The descriptions come from an
**abstract domain**, and a domain is the thing a checker is built from. The idea
is from Patrick and Radhia Cousot, 1977, and it is the foundation of everything
in this book.

## Two kinds of answer

This is the most important idea in QED, so it comes early.

A checker can be built in two ways, and they give different guarantees.

**The over-approximating way (called "sound").** The checker tracks *every*
value a variable might have, plus some it never really has. So:

- If it says "no problem here", you can trust it. Nothing was missed.
- If it says "problem here", it might be a false alarm.

**The under-approximating way (called "bounded-complete").** The checker follows
real paths through the program, one at a time, up to a limit. So:

- If it says "problem here", it found a real path that breaks. It is not a guess.
- If it says nothing, that proves nothing. It may simply not have looked far
  enough.

|  | Sound | Bounded-complete |
|---|---|---|
| A finding means | possibly a real bug | a real bug on a real path |
| Silence means | the property holds | nothing — the search was bounded |
| Cost of being wrong | false alarms | missed bugs |
| In QED | `liveness`, `missing-return`, `unused-parameter` | `heap` |

Every finding QED prints carries a label saying which kind it is, so you never
have to guess. There are two more labels: **heuristic** (a pattern that is
usually right, but neither direction is guaranteed) and **degraded** (it would be
sound, but this run was missing input). The scalar checkers — `divide-by-zero`,
`array-bounds`, `uninitialized`, `constant-condition` — are declared
**heuristic** today, because they do not yet reason about aliasing or the whole
program. Better to say so than to claim more. See chapter 11.

## What QED is made of

Three big ideas hold it together:

1. **One small language in the middle.** Every program, whatever it was written
   in, is first turned into a simple language called the **IR** (intermediate
   representation). Analyses read the IR and never read C. Add a new source
   language by writing a new front end. Add a new check by writing a new domain.
   Neither touches the other.

2. **A shared engine.** Loops, ordering, recursion and parallelism are handled
   once, in the engine. A checker brings only two things: what to keep track of,
   and what each instruction does to it.

3. **Honesty about uncertainty.** Every finding says how sure it is, what it
   assumed, and which library functions it took on faith.

## What QED is not

- It does not run your program.
- It does not prove your program correct. It finds bugs; for most checkers, the
  absence of a finding is evidence, not proof (see the table above).
- It is not a style checker. It does not care about naming or formatting.
- It does not yet have a web interface, a build monitor, or any safety
  certification. Those are planned and written down in
  [`PRODUCT.md`](../PRODUCT.md) and [`WEB_UI.md`](../WEB_UI.md).

## Where it stands

C is lowered end to end. C++ is partly done: classes, methods, base classes and
virtual calls work, but constructors, destructors, `new` and `delete` do not yet.
Eight checkers exist. The [roadmap](../ROADMAP.md) lists what comes next and
what each future checker is waiting on.

Next: [the phases](02-the-phases.md).
