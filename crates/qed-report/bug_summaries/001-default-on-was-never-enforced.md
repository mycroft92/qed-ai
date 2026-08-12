# 001 — `IssueType::default_on` was documentation, not behaviour

- **Found**: 2026-08-12, designing the findings baselines for `benchmarks/`
- **Crate**: `qed-report` (the type that makes the claim); fix also touches `qed-cli`
- **Status**: fixed
- **Commit**: the `default_on` enforcement slice

## Symptom

`maybe-divide-by-zero` declares `default_on: false`. Its module documentation
says it ships off, the commit that introduced it says so, and `docs/ROADMAP.md`
rests an argument on it. A default run reported it anyway:

```
$ qed analyze maybe.qed          # divides by an unconstrained parameter
2:7: P1: the divisor here can be zero
    divide-by-zero [maybe-divide-by-zero] in f (heuristic)
```

Discovered while deciding what a findings baseline should contain — the
baseline has to record what a default run *reports*, and the run reported
findings three documents promised were suppressed.

## Root cause

Nothing ever read the flag except `checkers list`, which printed
`(off by default)` next to the type. There was no filter anywhere between a
checker calling `IssueLog::report` and the report being rendered.

Selection happens one level too coarse to have caught it.
`qed_checkers::defaults()` picks *checkers*:

```rust
.filter(|checker| checker.issue_types.iter().any(|ty| ty.default_on))
```

`any` is the correct predicate for that question — `divide-by-zero` has a
definite verdict that belongs in every run, so the checker must run — but it
means a checker qualifies on the strength of one type and then reports all of
them.

## Why it was not caught

No test asserted the absence of a finding. Every checker test asserts what
*is* reported, and the CLI tests assert the shape of the surface, so a type
that leaked into the report looked exactly like a type that was meant to be
there.

The deeper reason: the flag was introduced alongside the type it described, in
the same commit, and read as a *statement about* the checker rather than as
configuration something had to honour. Nothing in the type's name says which.

## The fix, and the design decision it rests on

`IssueLog::hide_off_by_default` drops those findings and returns the count per
type; `qed analyze` calls it and prints what it hid and how to see it.

**The decision: `default_on` is a property of the issue type, enforced at
report time, and naming a checker explicitly overrides it.**

Both halves are load-bearing.

*Enforced at report time*, not by checker selection, because a checker's issue
types are not equally ready. Suppressing the maybe by not running the checker
would lose the definite verdict, which is the finding worth having.

*Overridden by `--checkers`*, because a bucket that could not be reached any
other way would be dead code rather than a default. Asking for a checker by
name is asking for everything it reports.

And it is loud, matching `require_confidence`: **a filter that silently shrinks
a report is a way of not knowing things.** Both filters return what they hid,
and both callers say so.

## What would break it again

- Adding a new output path — a new `--format`, a new subcommand, a library
  entry point — that renders an `IssueLog` without calling
  `hide_off_by_default` first. The filter lives in the caller, so every caller
  has to apply it. If a third caller appears, move it into a shared
  `finalize` step rather than copying the call.
- "Simplifying" `defaults()` to filter with `all` instead of `any`. That
  silences the maybe by dropping the whole checker, which loses
  `divide-by-zero` — the reverse of the intended behaviour, and it would make
  the tests here pass.
- Declaring `default_on: false` on a type and then reading the flag anywhere
  else as a display hint. It is configuration now.
