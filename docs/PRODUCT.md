# Product roadmap: from analyzer to something sold

[`ROADMAP.md`](ROADMAP.md) says what the *analysis* must be able to find. This
document says what has to exist around it before anyone pays for it: the
features that make findings actionable (the server and web UI are deferred
to [`WEB_UI.md`](WEB_UI.md)), and the certifications that let QED into regulated buyers.

The two documents are independent on purpose. `ROADMAP.md`'s critical path
(`H → M3 → P → S → L`) is a chain of domains; nothing here sits on it, and
nothing here should slow it. This document competes with it for attention, not
for design.

Like `ROADMAP.md`, the status columns are a ledger: a row that moves from
*built* back to *not built* needs a reason in the commit message.

---

## 1. Positioning, and what this document does not cover

The comparison set is Coverity, Klocwork, Polyspace and Astrée. Matching
Coverity's breadth of languages and checkers is not the plan and cannot be.
The defensible position is narrower:

> **A deterministic, soundness-declared C and C++ analyzer, self-hosted, that
> can be qualified for safety-critical use.**

Each word is already a design rule. *Deterministic* is rule 4, *declared
soundness* is rule 7, and *self-hosted* is the two-phase split in `CLAUDE.md`:
phase two reads text and nothing else, so analysis can run where the source
cannot leave. These are things a competitor retrofits and QED has by
construction, which is the reason to lead with them.

**Out of scope here, deliberately:**

- **Build monitoring.** Capturing a real build's compile commands is planned
  separately. This document treats it as an input that will exist; it is the
  largest practical adoption gap and is not re-designed here.
- **MISRA and coding-standard compliance.** Decided to be a *separate tool*
  that uploads to the same web UI (§4). It reuses parts of QED but is not part
  of this toolkit, and nothing in `qed-checkers` should be bent to serve it.
- **Other languages.** Same line as `ROADMAP.md`: after the C and C++
  milestone, not alongside it.

---

## 2. The web UI and server — deferred

Moved to [`WEB_UI.md`](WEB_UI.md), kept as a reference. Development starts
after the core checkers are ready. The one decision that matters sooner:
the findings format is a *contract* ([`FINDINGS_DB.md`](FINDINGS_DB.md)), so
changes to it should keep the producer-agnostic shape described there (§1.2),
which is also what the standards tool (§4) will upload through.

**Build monitoring is likewise deferred.** The approach is kwinject-style
interception of the real build, producing the compile commands and flags the
spec already expects ([`CLI.md`](CLI.md) §3). It is not designed here.

## 3. Product features beyond the UI

Grouped by what a team does with the tool, not by checker. Checker coverage is
`ROADMAP.md`'s subject and is not repeated.

| Feature | Why it is a blocker | State |
|---|---|---|
| **New-issues-only gating** | Teams adopt a tool on an existing codebase only if it does not fail on day one. Needs baselines | partial — history exists, no gate |
| **Suppression with justification** | Needed for audit trails and, later, for qualification evidence | not built (U2) |
| **Findings that survive refactors** | A finding that "fixes and regresses" when a function is moved destroys trust in the history | not built — the fingerprint's quality is the whole question; needs measuring on the benchmark corpora |
| **IDE integration** | Developers fix what they see while typing; an LSP server over the existing findings and SARIF | not built |
| **Custom checks and models** | Every real codebase has its own allocator and its own assertion macro. `MODELS.md` covers procedures; a checker SDK covers the rest | partial — models designed, tier 3 blocked on H |
| **Checker options in config** | Source/sink pairs, thresholds. `CLI.md` §4 sketches the registry-built surface | not built |
| **Reproducible, comparable results** | Same input, same findings, on a laptop and on CI. Already true by rule 4; it has to stay true and be tested as a product property | built; keep tested |
| **Incremental analysis at scale** | A CI budget is minutes. The summary cache is designed for it | partial — step 9 in build order |
| **Performance numbers published** | Buyers ask "how long on a million lines". The benchmarks harness measures coverage, not time | not built |
| **Explanations, and optional AI assistance** | An LLM may *explain* a trace or *suggest* a fix. It must never decide a verdict; the verdict stays deterministic. Optional and off by default in air-gapped installs | not built |
| **Honest coverage reporting** | `CLAUDE.md`'s "refused procedure is invisible, run exits 0" is a product problem too: the UI should show which procedures were not analyzed, per project | not built (U1) |

That last row deserves emphasis. A dashboard that says "0 findings" over a
project where 40% of procedures were refused is the worst thing this product
could display, and it is precisely what a naive UI would show. Coverage per
run is part of the run bundle from U0.

---

## 4. The standards tool, and what that implies for QED

MISRA, AUTOSAR C++ and CERT are checkable rule sets with a different shape
from a defect: most are *syntactic or type-level*, decided per declaration or
per expression, with no fixpoint behind them. That is the argument for
separating them, and it holds. Mixing them in would put a rule-by-rule
compliance matrix inside a crate whose design rule is that a checker is a
domain plus a transfer function.

What the separation requires of **this** repository, not the other one:

- The standards tool consumes `qed-ir`, `qed-textual` and the frontend. The
  IR keeps field names, types and lvalues for exactly this reason. **If a rule
  needs something the IR discards, that is a finding about the IR, to be
  weighed against `IR.md`'s test for a proposed addition** — not a reason to
  add a variant for one tool.
- Some rules *do* want the analysis (MISRA's dynamic-behaviour rules overlap
  with null dereference, bounds, uninitialized reads). The standards tool
  should consume QED's findings through the same contract as the UI does, and
  map them, rather than linking checker internals. That keeps rule 2 intact in
  both directions.
- It uploads through U0's contract as a second `producer`. This is why the
  contract is producer-agnostic rather than QED-shaped, and it is the cheapest
  possible test of that decision: if the second producer needs a schema change,
  the contract was wrong, and finding out at U0 is far cheaper than at U3.
- **CWE** (and a cross-reference to other taxonomies) stays as metadata on
  QED's own issue types in `qed-report`. Which standards *rules* map to which
  QED findings is the standards tool's data, not QED's.

*An assumption to confirm:* CERT C/C++ is placed with MISRA in the separate
tool, since it is also a rule-set compliance product. If it is better treated
as a defect taxonomy, it moves back.

---

## 5. Certification and assurance

The earlier conversation framed this as two things; both need more work than a
feature list suggests, so this section is longer.

### 5.1 Product qualification

For safety-critical customers the question is not "is the tool certified" but
**"can I use it as a verification tool in my safety case, and what does that
cost me."** That is tool qualification, and the vendor's job is to make the
answer cheap.

| Standard | Domain | Mechanism |
|---|---|---|
| ISO 26262 (part 8) | automotive | tool classification (TI/TD → TCL); vendor supplies a qualification kit or a third-party report |
| IEC 61508 (part 3) | industrial | tool class T1–T3; certification by an assessor |
| DO-178C / DO-330 | avionics | tool qualification levels, driven by the customer's software level |
| EN 50128 | rail | tool classes T1–T3 |
| IEC 62304 | medical | tool validation as part of the manufacturer's process |

Third-party assessment (TÜV SÜD, TÜV Rheinland, or similar) is what turns "we
say it is suitable" into something a customer's assessor accepts without
re-deriving it. Which standards to pursue first depends on where the first
customers are; automotive is the largest market and the best-trodden path.

**What it asks of the codebase.** The honest list, with where QED stands:

| Requirement | Where QED stands |
|---|---|
| Documented, stated intended use and limits | the declared `Soundness` per checker is a head start; a *claims document* per checker does not exist |
| Claims that are actually true | **the gating item.** Most checkers today are heuristic or partial (must-null with no heap, locals-only uninitialized). A sound claim waits on wave 1 and following |
| Deterministic, reproducible builds of the tool | analysis results are deterministic by rule 4; release builds are not yet pinned or reproducible |
| Requirements-to-test traceability | not built. Checker tests written in textual IR make this unusually tractable: each is already a small specification |
| Validation suite with recorded results | `benchmarks/` and findings baselines are the seed; add NIST Juliet and published false-negative figures |
| Known-issues list, maintained and versioned | `bug_summaries/` is this in everything but format, and the practice is already enforced. Export it |
| Change control and review | branch-per-feature and the green-before-merge rule are the raw material; formalize |
| Coverage of the tool's own code | not measured |

Three of those eight (known issues, change control, validation) are mostly
*packaging work on discipline already practised here*. That is the strongest
argument that qualification is reachable, and it is why `bug_summaries/` should
keep being written the way it is.

**When to start.** Not before the checker set it would qualify is stable. A
qualification kit describes a specific tool version's behaviour; re-deriving it
every wave is waste. The reasonable trigger is **after waves 1–3**: heap,
preconditions and symbolic values are the memory-safety and arithmetic classes
that safety-critical customers care about first, and they are the ones where a
sound claim can be argued. Start the *non-technical* parts earlier (claims
document, traceability, reproducible builds) since they do not depend on that.

**What qualification does not mean,** worth saying to prospects directly: it is
not a statement that the tool finds every defect. It is a statement of what the
tool does and does not do, with evidence. A tool that states its false-negative
conditions precisely is more qualifiable than one that claims completeness,
which is where declared soundness pays off.

### 5.2 Company and supply-chain assurance

Procurement asks for these regardless of product quality.

| Item | When | Notes |
|---|---|---|
| **Secure development attestation** (NIST SSDF, SP 800-218; CISA self-attestation for US federal) | before the first federal or large-enterprise sale | mostly documenting existing practice |
| **SBOM for QED itself**, signed and reproducible releases | with the first packaged release | `cargo` makes the SBOM cheap; reproducibility is the real work |
| **Licence hygiene** | now | the tool links Clang (via the plugin) and a set of Rust crates; an audit before distribution beats one during due diligence |
| **SOC 2 Type II** (ISO 27001 later) | only when a *hosted* component exists | a self-hosted-only product mostly does not need it; do not pay for it early |
| **Export classification** (EAR) | before first export sale | cheap, easy to forget |
| **FedRAMP** | deferred | only relevant to hosted federal use; very expensive |
| **EU Cyber Resilience Act** | track | a demand driver (customers need evidence of code analysis) and a constraint on QED as a product with digital elements |

Self-hosting is the lever here. Every item above that is expensive (SOC 2,
FedRAMP) is expensive because *someone else's data lives on your
infrastructure*. A product whose phase two runs on text the customer controls
avoids most of it, and that should be an explicit sales point rather than an
accident.

### 5.3 Credibility benchmarks (not certificates)

NIST Juliet / SATE results, plus the OWASP and CWE mappings, are what a
sceptical technical buyer asks for first. They are cheap to run once the
checkers exist, and they double as qualification validation evidence (§5.1), so
they are done once and reused.

---

## 6. Ordering against `ROADMAP.md`

| When | What |
|---|---|
| **Now, in parallel with wave 1** | Claims documents; licence audit; reproducible release builds |
| **After the core checkers** | Web UI and server ([`WEB_UI.md`](WEB_UI.md)), contract U0 first; build monitoring |
| **After waves 1–3** | Start the qualification engagement with a frozen checker set; publish Juliet numbers; standards tool as a second producer |
| **Whenever a customer asks** | web UI U4 (SSO, RBAC, audit); SOC 2 if a hosted option appears |
| **Late** | Web UI U5 insight; IDE; AI-assisted explanation |

A triage workflow over `dead-store` alone is a demo; the UI earns its cost
once wave 1's findings exist, which is why it waits.

---

## 7. Open decisions

Recorded rather than guessed. Each changes what gets built next.

1. **First regulated market.** Automotive is the default assumption in §5.1.
   If the first customers are in rail, medical or avionics, the mechanism and
   the evidence differ.
2. **Server store.** SQLite-first is recommended in `WEB_UI.md` §1.2; it is a decision, not
   a finding, until someone with a real deployment size weighs in.
3. **Where the standards tool lives.** A separate repository is assumed. If it
   shares crates, the dependency direction must be one-way (it depends on
   QED, never the reverse), per rule 2.
4. **Hosted offering, or self-hosted only.** This is the single biggest
   determinant of the §5.2 cost, and it should be decided deliberately rather
   than by the first customer request.

---

## 8. Maintaining this document

Move a row when it is built, and say in the commit message what was learned.
When a decision in §7 is made, delete it from the list and put the decision —
with the reason — where it takes effect. Anything that changes the findings
contract is also a change to [`FINDINGS_DB.md`](FINDINGS_DB.md), and both are
updated in the same commit.
