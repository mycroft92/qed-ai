# 11. Findings and reports

Phases 8 and 9. A checker has found something. This chapter covers how it
becomes a line on your screen, and how much that line should be trusted.

## What a finding is

A finding (the code calls it an `Issue`) has these parts:

| Field | Meaning |
|---|---|
| **checker** | which checker found it (`heap`) |
| **issue type** | what kind of problem (`use-after-free`). A stable id, safe to use in CI config |
| **severity** | `P1` fix before shipping; `P2` minor offence; `P3` warning |
| **procedure** | the function it is in |
| **location** | file, line, column |
| **message** | one sentence |
| **soundness** | how much to trust it (below) |
| **trace** | the story, step by step |
| **approximations** | everything the analysis assumed to get here |
| **artifacts** | which programs (artifacts) it appears in |
| **id** | a stable 12-digit hash of the checker, issue type, procedure and message. It leaves out the line number on purpose, so the same finding keeps its id when code above it moves |

Two of these are what make QED's output different from a simple warning list.

### The trace

> Design rule 8: traces are a domain concern, not a reporting afterthought.

A message like "null here" is hard to act on. A person wants to know: *where did
it come from, how did it get here, where did it go wrong?* So the trace is built
**by the domain as it runs**. The heap state remembers where each address was
allocated and where it was freed, and the fault reads that back:

```
f.c:4:13: allocated here
f.c:5:12: freed here
f.c:5:21: used here
```

A trace cannot be added after the fact to a domain that did not keep the
information.

### The approximations

This is the field a wrong finding is diagnosed from. A finding is wrong because
some assumption was too coarse, so QED lists every assumption that applied:

| Approximation | In plain words |
|---|---|
| `ModelUsed` | a library function was described by a model, not analyzed from source |
| `MissingSummary` | a callee had no summary; its effects are unknown |
| `UnresolvedCall` | a call through a function pointer or virtual call; target unknown |
| `AddressTaken` | a variable's address escaped, so it was tracked conservatively |
| `WidenedLoop` | this finding's path went through a loop that was widened or left by summary, so it is not one real execution |
| `AbstractedCallee` | a call applied a callee summary that itself went through such a loop |
| `NonConvergent` | the analysis never settled; everything from it is a guess |
| `IncompleteInput` | the run did not see everything (partial capture, failed unit) |
| `SearchTruncated` | the bounded search was cut off; findings are real but silence proves nothing |

"None" is a real answer. It means the checker claims the verdict rests on nothing
it knowingly gave up, so if it is still wrong, look for a bug in the checker or
the lowering, not in lost precision.

Approximations belong to the **path** a finding was found on, not to the
procedure. A null dereference that happens before a summarized loop never went
through it, so it does not list it; one that happens after, or inside a callee
that did, does.

## Soundness, on every finding

| Label | What it promises |
|---|---|
| **sound** | if this checker is silent, the property holds. Findings may be false alarms |
| **bounded-complete** | this finding is a real path. Silence beyond the search bound proves nothing |
| **heuristic** | a pattern that is usually right; neither direction is guaranteed |
| **degraded** | would be sound, but this run lacked something (a partial capture, a non-converged fixpoint) |

Users should never have to guess how much to trust a line. QED does not hide
this in documentation; it prints it on the finding.

The label is per finding, not only per checker. The heap checker is
bounded-complete, but a finding whose path went through an abstraction (a loop
left by summary, or a callee that did) is reported as **heuristic**, because
"this is a path that exists" no longer holds for it. Where one site is reached
both by a real path and by an abstracted one, the real one is reported.

## Collecting: the issue log

Phase 8. Each worker has its own `IssueLog`. The driver merges them. The log:

- **Removes duplicates.** The same issue type, procedure, location and message
  reported twice (for example by a header compiled into many units) is kept
  once, with a count of how many were removed. The trace is deliberately not part
  of the comparison: the same bug found along two paths is one bug.
- **Sorts** by severity, then by soundness (so the findings the analyzer can best
  stand behind come first within a priority), then file, line and column. The
  output is the same on every run.
- **Hides off-by-default issue types** unless you named the checker with
  `--checkers`. Hidden counts are printed so you know they exist
  ("12 `maybe-divide-by-zero` finding(s) hidden — off by default").
- **Drops findings inside a model**, and notes which models the others rest on.
- **Tags each finding with its artifact.**

## Anchoring to source

A finding knows an IR location (a file, line and column that the front end
recorded). `qed` then reads the **original source** and quotes the lines, with a
caret under the column. A reader never needs to know that an IR exists.

If the source is no longer there, the finding is still reported, just without
the quote. (Analysis never needed the source. Only the report does.)

## Coverage: what was not looked at

At the end of every run, QED reports what it could not see:

```
what was not analyzed
  112 of 118 procedures had a body
  6 called procedures had no body, so nothing was concluded about them:
      __builtin___memcpy_chk
      ...
```

Why this matters, restated from chapter 2: "No issues found" over a procedure
the front end refused is indistinguishable from a clean answer. Only functions
that are **called from analyzed code** are listed; every C program declares
`malloc`, and listing them all would train you to skip the section.

## Output formats

| Flag | Output | For |
|---|---|---|
| `--format text` (default) | human-readable, with source quotes | the terminal |
| `--format json` | everything, structured | scripts, other tools |
| `--format sarif` | SARIF 2.1.0 | CI annotations, IDE problem panes, other verifiers |

A SARIF result also carries `properties.lead` when the finding is a null
dereference or a division by zero: the property (`class`), the instruction that
violates it (`sink`) and, if there is one, the allocation that can fail
(`source`). The sink is not always the reported line. An unchecked allocation is
reported where the possibly-null pointer is passed on, and the dereference is the
last step of its trace, often in another procedure. A verifier that wants to
decide the finding asserts at the sink. `properties.approximations` lists what the
finding rests on, so a verifier knows which assumptions to attack.

Reports go to **stdout**; diagnostics and logs go to **stderr**, always. So
`qed analyze --format json > out.json` just works.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | ran to completion, nothing to report |
| `1` | ran to completion, found something |
| `2` | did not run to completion: bad input, missing file, a unit failed to load |

Keeping 1 and 2 apart is what lets CI tell "your code has a bug" from "the
analyzer broke". A tool that returns the same code for both is turned off the
first time it breaks.

## When a finding looks wrong

Three tools, in the order to try them:

1. **`--explain <id>`** shows why one finding was reported: the trace, the
   soundness, and "what the analysis had to assume". Use the *id* rather than a
   line number: a line moves when someone edits the file, an id does not.
2. **`--trace <procedure>`** prints the engine's state before and after every
   instruction, so you can watch the analysis decide.
3. **`--diagnostic <path>`** writes a support bundle: the IR (not the source),
   the report, and the run's settings, ready to attach to a bug report. The IR is
   what leaves the machine, not the source.

## Findings across runs

`--findings-db <path>` records each run into a database (`redb`, one file, JSON
values). It answers the questions a person looking at a report really asks: *is
this new? was it fixed last week? did this change introduce it?* The id is what
links the same finding across runs.

The database schema is a **contract**: a reporting tool is meant to open the file
directly, so the schema is versioned, and a database from a different version is
refused, never rewritten. (Unlike the summary cache. A cache is derived data and
can be thrown away. A record of what was found and when is not.)

## What passes out

The text, JSON or SARIF report, and the exit code. That is the end of the
pipeline.

## Where to read more

- [`CLI.md`](../CLI.md) — the command surface.
- [`FINDINGS_DB.md`](../FINDINGS_DB.md) — the database as a contract.
- [`WEB_UI.md`](../WEB_UI.md) — the planned web view over the database
  (deferred).

Next: [summaries and the cache](12-summaries-and-the-cache.md).
