# Models: describing what QED cannot analyze

Every real program calls things whose source is not there — `malloc`, `memcpy`,
a vendor SDK, a register write behind inline asm. An analyzer that treats all of
them as unknown is sound and useless; one that guesses is fast and wrong. The
answer is to *describe* them, and this document is how.

---

## 1. There is no universal knowledge base

The tempting design is one table of facts about library functions, consulted by
every checker. It does not work, and the reason is worth stating before anything
else:

**A model is written in the vocabulary of the analysis that reads it.**

What the heap domain needs to know about `free` is a separation-logic
specification. What a taint analysis needs is that the pointer is no longer a
sink. What liveness needs is nothing at all. Those are not three views of one
fact; they are three different facts.

Klocwork's knowledge base looks unified from outside. Underneath it is a union
of per-analysis tables. Designing for one shared format fights that, so QED
does not — it splits models into three tiers by *what kind of fact* is being
recorded, and each tier has a different home.

---

## 2. The three tiers

| Tier | Records | Lives in | Read by |
|---|---|---|---|
| 1 | behaviour expressible in the IR | a `.qed` file | everything, via ordinary analysis |
| 2 | a fact about the declaration | `ProcAttributes` / `CallFlags` | whoever cares |
| 3 | a specification in a domain's own terms | intrinsics inside a tier-1 body | the domain that knows the intrinsic |

### Tier 1 — behaviour, as ordinary IR

When the effect is expressible in operations the IR already has:

```
.language = c
define abs(&n : i32) : i32 !0:0 {
  #entry [start]:
    %n0 = load &n : i32 !0:0
    jmp #neg, #pos
  ...
}
```

The textual IR is human-writable by design (CLAUDE.md rule 3), and this is the
second thing that buys — the first being checker tests. A model is a `.qed`
file, loaded alongside the program's own units. The call graph sees it, the
scheduler analyzes callees first, and summaries land before any caller needs
them.

### Tier 2 — attributes on the declaration

Facts about a procedure that C itself records: `noreturn`, `pure`, `const`,
`nonnull` parameters, `malloc`-like. Clang and GCC already carry these as
declaration attributes, and the frontend can simply pass them through.

**This does not violate rule 1.** "This function never returns" is a fact about
the program, not a conclusion of an analysis. The *interpretation* — that code
after such a call is unreachable, or that the returned storage is disjoint from
everything else — stays in the checker. That split is what lets the IR carry the
information while remaining inert.

### Tier 3 — specifications, via intrinsics

Some behaviour has no expression in an inert IR. `malloc` returns *fresh*
storage; `free` invalidates; `memcpy` reads `n` bytes through a pointer. Those
are heap-domain notions, and the IR must not learn them.

The mechanism is a **small, fixed set of intrinsic procedure names** that the IR
carries as ordinary calls and checkers recognise:

```
  __qed_alloc(size)      fresh, disjoint storage — or null
  __qed_free(p)          invalidate
  __qed_assume(cond)     refine, with no source-level branch
  __qed_nondet()         an unknown value
```

Models are then written in IR *using* intrinsics:

```
define malloc(&n : u64) : *void !0:0 {
  #entry [start]:
    %r = call __qed_alloc(&n : u64) : *void !0:0
    ret %r
}
```

The hard-coded surface stays about six names in Rust. Everything else is
editable, reviewable, version-controlled `.qed` — fixing a wrong `memcpy` model
is an edit, not a release.

---

## 3. Why one model serves every checker

The rule that makes the intrinsic design pay:

> **An unrecognised intrinsic degrades to "unknown call", never to an error.**

A checker interprets the intrinsics it knows and treats the rest as opaque —
which is the sound default it already applies to any unmodelled callee. So a
single body serves every analysis:

- The heap domain reads `__qed_alloc`.
- A taint domain reads nothing there, and treats it as an unknown call.
- Liveness sees an ordinary call and does not care.

When a taint domain arrives later, `__qed_taint_untrusted` is *added* to the
same body. Nothing else changes. Intrinsics grow as domains arrive, and existing
models get enriched rather than rewritten.

**So there is no per-checker model repository.** One `models/` tree, one
definition per function. Per-checker repositories would be needed only if models
were specifications in each domain's own language — which is precisely the
design not chosen.

---

## 4. Precedence

Three things can describe one procedure. Exactly one wins, and which is
recorded rather than inferred.

| | Source | Applies to |
|---|---|---|
| 1 | a real definition in the analysis base | every checker; the model is unused |
| 2 | a model body | every checker |
| 3 | a seeded summary for `(function, checker)` | **that checker only**; replaces 2's summary for it |

### A real definition always wins

If the program defines `malloc` — a custom allocator, a test double — that is
what runs. "No definition" means no *analyzable* definition: a procedure the
frontend refused arrives as a bodiless `declare`, and a model covers it, which
is the behaviour wanted.

**Shadowing is reported.** Someone who writes a model and sees no effect is owed
an explanation:

```
info: model for `malloc` shadowed by a definition in src/alloc.c
```

An override (`--prefer-model`) is deliberately not built yet. It will be wanted
eventually — a hand-optimised `memcpy` full of pointer arithmetic is less
analyzable than a three-line model, and other tools prefer models for libc even
with source available — but adding it before anything needs it invents policy
without evidence.

### Load-time invariants

Enforced, not left to convention:

- **At most one model body per procedure.** Two is a load error, never
  last-wins — silent last-wins is how you end up debugging why `malloc` behaves
  differently depending on directory iteration order.
- **At most one seeded summary per `(procedure, checker)`.**

---

## 5. Trust

A wrong model silently poisons every caller of the function it describes, and in
most tools it is invisible in the finding. QED records it:

```rust
Approximation::ModelUsed { function: String }
```

Any finding from a procedure whose analysis consulted a model carries it, and it
surfaces in the report and in `--explain`:

```
what the analysis had to assume
  - this rests on the model of `memcpy`
  - `guard` has its address taken, so its value is tracked conservatively
```

So a wrong verdict traceable to a bad model **says so**, instead of being
mystifying. This is the failure mode of Klocwork- and Coverity-style knowledge
bases, and it is cheap to avoid given the approximations machinery already
exists.

Models are also **tested like checkers**: a `.qed` test per model, pinning its
behaviour, so a model change that breaks a caller fails loudly.

A model module may also declare globals. `global const @GLOBAL_CONST_TRUE : i32 = 1`
in a model stands in for the definition in a file that cannot be lowered, and the
constant reaches every unit of the artifact (`benchmarks/juliet/models/support.qed`).

Findings *inside* a model are suppressed. Nobody wants a dead-store report in a
stub.

---

## 6. The escape hatch

A hand-written summary, loaded into the `SummaryStore` before a run —
`SummaryKind::Summary` is already `Serialize + DeserializeOwned`, so the
mechanism exists.

Reserved for what intrinsics cannot reach, and reached for last: it is
per-checker, it is brittle to a summary type changing, and it is the one tier
that is not human-readable as *behaviour*. If it starts growing, that is
evidence an intrinsic is missing.

---

## 7. Status and order

| | State |
|---|---|
| `noreturn` propagation (tier 2) | **built** |
| `--models <dir>`, precedence, suppression (tier 1) | **built** |
| `ModelUsed` approximation | **built** |
| intrinsics + `models/libc.qed` (tier 3) | **built** — see below |
| built-in models, `--no-default-models` | **built** |
| seeded summaries | not built |
| `--prefer-model` override | not built |

Tier 3 waited deliberately, and the wait paid: `__qed_alloc`'s signature is a
claim about what the heap domain needs, and writing it after the domain meant
fitting the vocabulary to a real consumer rather than to a guess.

### What was built

Seven intrinsics, in `qed-absint`'s `domains::heap::Intrinsic`:

| Intrinsic | Meaning |
|---|---|
| `__qed_alloc()` | fresh storage with no contents — **or null**. Both are real paths |
| `__qed_open()` | a fresh handle, or null |
| `__qed_free(p)` | release storage. `free(NULL)` does nothing; a maybe-null `p` forks into both |
| `__qed_close(p)` | release a handle. Closing null is a bug, unlike freeing it |
| `__qed_init(p)` | the storage `p` points at now has contents |
| `__qed_nondet()` | an unconstrained value |
| `__qed_assume(cond)` | refine, with no source-level branch |

Eight C library functions are modelled in [`models/libc.qed`](../models/libc.qed)
using them: `malloc`, `calloc`, `realloc`, `strdup`, `free`, `fopen`, `fclose`.
The file is compiled into the binary and loaded at the **lowest precedence**: a
model you supply for the same procedure replaces the built-in one instead of
clashing with it, since "two models define `malloc`" is an error a person who
never asked for the built-in should not have to resolve. `--no-default-models`
turns the built-ins off.

An unrecognised `__qed_` name is an unknown call, never an error (§3), so these
bodies can be read by a domain that knows only some of them.

**What a model's summary carries.** A model is analyzed like any other
procedure, so its *summary* comes out of exploring its body: `malloc`'s has two
specs, one returning fresh non-null storage and one returning null. Events that
originate inside a model have no source position and are anchored at the call
site, which is why a trace reads "allocated here" at the line that called
`malloc`.

**Known gaps.** `memcpy`, `memset` and friends are not modelled, so a call to
one is unknown — its arguments' contents are forgotten and any allocation
passed to it is treated as escaped. That is safe and costs findings. C++
`new`/`delete` wait on wave 4.
