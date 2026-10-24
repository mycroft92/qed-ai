# The findings server and web UI

**Status: deferred. A reference, not a plan in progress.** Development starts
after the core checkers are ready ([`ROADMAP.md`](ROADMAP.md)). This document
exists so the decisions already reached are not lost, and so the findings
contract ([`FINDINGS_DB.md`](FINDINGS_DB.md)) is not shaped in ways that make
the server harder later. Nothing here is on the critical path.

Split out of [`PRODUCT.md`](PRODUCT.md), which keeps the product features and
certification. Phase names (U0–U5) are referenced from there.

## 1. Why it is a blocker

The findings database already answers *new / open / fixed / regressed* and
keeps the source a finding points at ([`FINDINGS_DB.md`](FINDINGS_DB.md)). What
it is not is a place two people can work in. This is the largest product
blocker.

### 1.1 What exists, and what a server needs that it lacks

| Need | State |
|---|---|
| Stable finding ids, history across runs, new/fixed/regressed | built |
| Trace per finding with per-step locations and procedures | built |
| Source text as the analyzer saw it | built — local only |
| SARIF and JSON export | built |
| Triage state: false positive, won't fix, assignee, comment | **not built** — named as missing in `FINDINGS_DB.md` §8 |
| Blame: which commit introduced it | **not built** — nothing in QED talks to the VCS |
| Multiple projects, branches, users | **not built** |
| Concurrent writers | **not built** — `redb` is one file, one writer |
| Access control, audit | **not built** |

### 1.2 The architectural decisions, stated before the code

**The server stores what producers upload; it does not run analysis.** `qed
analyze` runs in the customer's CI and pushes a *run bundle*. This keeps the
self-hosted promise, keeps the server dull, and is what lets a second producer
(§4) exist at all.

**The ingestion contract is the product's real API.** `FINDINGS_DB.md` is
already framed as a contract rather than a Rust API; the server generalizes
that. Concretely it needs a schema version that is **producer-agnostic**:

- a `producer` identity (`qed`, a standards tool) and a rule namespace, so two
  tools' rule ids cannot collide;
- a **fingerprint** the producer computes, because only the producer knows what
  makes its finding the same finding across edits. The server must never
  re-derive identity;
- `soundness` and `approximations` carried through unchanged, so a finding from
  a heuristic checker never renders as if it were a proof (rule 7);
- an `incremental` flag on the run, honoured as `FINDINGS_DB.md` §3 already
  demands: a finding absent from a partial run is not a fix.

**Triage state lives server-side, keyed by fingerprint.** It must survive
re-analysis and branch changes, and it must be exportable back to the CLI so a
suppression decided in the UI actually suppresses in CI. A suppression that
exists only in the UI is a suppression CI does not see.

**Source is opt-in per project.** `FINDINGS_DB.md` §5 draws the line: the
database contains source, the diagnostic bundle contains IR so it can leave the
machine. A server hosted by the customer can hold source and highlight it. A
server hosted by anyone else must work from locations and traces alone, and
the UI must degrade to that cleanly rather than assume source.

**Storage.** `redb` stays the CLI's local record. The server needs concurrent
writers and ad-hoc queries, so it wants SQLite (single-binary, default) with
Postgres behind the same interface for larger installs. The one-writer
limitation is the reason `redb` is not the server's store, not a judgement
about `redb`.

**Decide once, not per request: the UI never calls the analyzer.** If a
feature seems to need that, it is a feature of the CLI that the UI should read.

### 1.3 Phases

| | Phase | Delivers | Needs |
|---|---|---|---|
| **U0** | Contract | Producer-agnostic run-bundle schema, version policy, fingerprint rules, triage-state schema; `qed analyze --upload` emits it | `FINDINGS_DB.md` v2 |
| **U1** | Read-only server | Ingest, projects and branches, finding list with filters, finding detail with trace and highlighted source, new-versus-baseline view | U0 |
| **U2** | Triage | Status, assignee, comments, suppression with required justification, round-trip of suppressions to the CLI | U1 |
| **U3** | Workflow | CI gate on "new findings only"; PR annotation (GitHub, GitLab, Azure DevOps); blame and ownership from the VCS; Jira | U2 |
| **U4** | Enterprise | SSO (SAML/OIDC), RBAC, audit log, retention, backup, air-gapped install, licence handling | U1 |
| **U5** | Insight | Trends, per-checker precision from triage verdicts, report export | U2 |

U0 comes first and is small, and it is the step that decides whether §4 is
easy or a rewrite. U4 is independent of U2 and U3 and can be built when the
first customer asks for it rather than before.

**A free by-product worth building into U2:** triage verdicts are labelled
data on every checker's precision, from real code. That feeds `ROADMAP.md`'s
"comparable precision" requirement with measurements rather than arguments, and
it is the honest way to decide when `maybe-` checkers can turn on by default.

---
