# Bug summaries

Every bug worth more than a one-line fix gets a short document in the owning
crate's `bug_summaries/` folder. Not a changelog — git already has one — but a
record of *what was believed, why it was wrong, and what was decided instead*.

The point is the last part. A fix usually settles a design question, and that
decision is invisible in the diff. Six months later someone re-litigates it,
"simplifies" the fix away, and the bug returns wearing different clothes. The
summary is what makes that a detectable mistake rather than an invisible one.

---

## Where they live

Each crate owns its own, next to the code the bug was in:

```
crates/qed-ir/bug_summaries/
crates/qed-textual/bug_summaries/
crates/qed-absint/bug_summaries/
crates/qed-report/bug_summaries/
crates/qed-checkers/bug_summaries/
crates/qed-cli/bug_summaries/
clang-plugin/bug_summaries/
```

**File the summary against the crate that had to change**, not the one where
the symptom appeared. A checker reporting nonsense because the plugin emitted
the wrong `Metadata` is a `clang-plugin/` bug. If the fix genuinely spans two
crates, write it once where the design decision lives and link to it from the
other.

Filenames are `NNN-kebab-summary.md`, numbered per crate in the order written:
`003-nullify-emitted-before-last-use.md`.

---

## The format

```markdown
# NNN — one-line statement of the bug

- **Found**: YYYY-MM-DD, by <test, fixture, or activity>
- **Crate**: <owning crate>
- **Status**: fixed | worked-around | open
- **Commit**: <fix commit, once there is one>

## Symptom

What was observed. Concrete: the input, the expected output, the actual output.

## Root cause

What was actually wrong, one level below the symptom. If the symptom was in
crate A and the cause in crate B, say so explicitly.

## Why it was not caught

The honest answer. Usually one of: no test covered it, the test covered it but
asserted the wrong thing, or the invariant was never written down.

## The fix, and the design decision it rests on

What changed, and — the part that matters — what was decided. State it as a
rule a future reader can check code against.

## What would break it again

The change that would silently reintroduce this. Write it as an instruction:
"do not X", "any Y must also Z".
```

Keep them short. Half a page is normal; two pages means the design decision
wants promoting into `CLAUDE.md` or a `docs/` document instead, with the
summary linking to it.

---

## How they are used

**Before starting work in a crate, read its `bug_summaries/`.** That is the
whole return on writing them. Specifically:

1. Do not reintroduce a listed bug.
2. Do not "simplify" away a fix whose summary explains what it is load-bearing
   for. If a fix looks gratuitous and a summary explains it, the summary wins
   until someone argues it down deliberately.
3. If new work conflicts with a recorded design decision, that conflict is
   resolved explicitly — either the new work changes, or the decision is
   revised and its summary updated to say so and why. Silently contradicting a
   recorded decision is the failure mode this convention exists to prevent.

A summary whose decision has been superseded is **edited, not deleted**: append
a `## Superseded` section pointing at what replaced it and why. The record of a
wrong turn is worth as much as the record of the fix.

---

## What does not need one

- Typos, formatting, renames.
- A test that was simply missing, where writing it *is* the whole fix.
- Anything where the fix is obvious from the diff and settles no question.

When unsure, write it. They are cheap, and the expensive failure is the one
nobody recorded.
