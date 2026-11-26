# The findings database

What `qed analyze --findings-db <path>` writes, and how something else reads it.

This document is a **contract**, not a description. A reporting tool is meant
to open the database directly rather than shell out to `qed`, so the schema —
not any Rust API — is what must stay stable, and it is versioned for that
reason.

---

## 1. Why a database rather than a file per run

`qed analyze --format json` already writes one run's findings. What a file
cannot answer is what a reader in front of a report actually asks:

- Is this **new**, or has it been there for three months?
- Was it **fixed** last week, and has it come back?
- How many findings did this change *introduce*, as opposed to inherit?

Those are questions about a sequence of runs. Every finding already has a
stable id, so tracking one over time only needs the sequence to have been kept.

## 2. Storage

`redb`, one file. Every value is **JSON**, so a consumer needs a `redb` reader
and nothing else — no Rust, no schema library, no code generation.

| Table | Key | Value |
|---|---|---|
| `meta` | setting name | string |
| `runs` | `RunId` (`u64`) | `Run` |
| `findings` | finding id | `Stored` |
| `run_findings` | `<run>\x01<finding id>` | `""` |
| `sources` | content hash | file text |
| `run_sources` | `<run>\x01<path>` | content hash |

`\x01` separates the two halves of a composite key. Split on the **first**
occurrence: a path may contain almost anything, a mangled procedure name
certainly can.

`meta` carries `format_version`. **A database whose version does not match is
refused, never rewritten** — the opposite of the summary cache, and
deliberately. A summary is derived data that costs time to rebuild; this is a
record of what was found and when, and silently discarding six months of it to
avoid an error message is not a trade anyone would accept if asked.

## 3. `Run`

```json
{
  "id": 3,
  "at": 1754732400,
  "tool_version": "0.1.0",
  "tool_commit": "2cff237c631f...",
  "tool_dirty": true,
  "argv": ["qed", "analyze", "--findings-db", "..."],
  "cwd": "/src/proj",
  "checkers": ["liveness", "heap"],
  "findings": 1,
  "incremental": false
}
```

**`incremental` is the field a reader must not ignore.** A finding absent from
an incremental run was not necessarily fixed — it may simply not have been
looked at. Status transitions to `fixed` are only computed on full runs for
this reason, and a UI drawing a timeline should mark incremental runs as
partial rather than treating a gap as a fix.

## 4. `Stored`

```json
{
  "id": "c9986625d4af",
  "issue": { ... },
  "first_seen": 1,
  "last_seen": 3,
  "occurrences": 2,
  "status": "regressed"
}
```

`issue` is the finding, in **exactly the shape `qed analyze --format json`
emits** — `checker`, `issue_type`, `procedure`, `loc`, `message`, `soundness`,
`artifacts`, `trace`, `approximations`, and `stages` when another checker refined
the finding (absent otherwise). A consumer already parsing reports
needs no second parser.

| `status` | Means |
|---|---|
| `new` | Not present in the previous run |
| `open` | Present in both |
| `fixed` | Present before, absent now, and a **full** run looked |
| `regressed` | Fixed at some point, and back |

`occurrences` counts runs it appeared in. One sighting in fifty runs deserves
different treatment from fifty.

## 5. Source text

`sources` holds file contents keyed by content hash; `run_sources` maps a run
and a path to one. Both exist because **a report that highlights code has to
have the code**, and by the time anyone opens the report the working tree has
usually moved on. Reading the file from disk at render time shows the wrong
lines; reading it from here shows what the analyzer saw.

Deduplication is by content, so a file unchanged across fifty runs is stored
once.

Every source a finding points at is stored — the finding's own location and
every trace step's. Files that could not be read are skipped rather than
failing the run.

### This is local, and that is a deliberate distinction

The database contains **source**. The diagnostic bundle
(`--diagnostic`) contains **IR** instead, because that is the artifact designed
to leave the machine — see [`CLI.md`](CLI.md). Keep the distinction: one is the
customer's own record, the other is what they can share without shipping their
code.

## 6. Reading it

```bash
qed findings --db findings.redb runs      # every run, oldest first
qed findings --db findings.redb list      # findings with history
qed findings --db findings.redb show <id> # one finding, as JSON
```

These exist to answer "what changed?" from a terminal and to confirm the store
is working. They are **not** the intended interface for a UI, which should read
the tables.

## 7. What a reporting tool will want, and where it is

| To show | Read |
|---|---|
| The findings of one run | `run_findings` prefixed `<run>\x01`, then `findings` |
| New since last run | `findings` where `status` is `new` or `regressed` |
| A finding's age | `first_seen`, `occurrences` |
| Highlighted code | `run_sources` → `sources` |
| The trace, step by step | `issue.trace`, each with its own `loc` |
| Why it might be wrong | `issue.approximations` |
| Which checkers stood behind it | `issue.stages`, when it was refined |
| Which build said so | `runs[run].tool_commit`, `tool_dirty` |

A trace step carries a `procedure` as well as a `loc`, so navigation across
procedures is already expressible — the data is there before a UI exists to use
it, which is the same reason `artifacts` and `soundness` were in the schema
from the first release.

## 8. What is not here yet

- **Suppression and triage state.** "Won't fix", "false positive", an assignee.
  It belongs in this database rather than in a UI's own storage, and the table
  should be added when the first tool needs it.
- **Blame.** Which commit introduced a finding, as opposed to which run first
  saw it. Needs the VCS, which nothing in QED talks to.
- **Cross-run diffing of the source.** `sources` makes it possible; nothing
  computes it.
