# 3 — A checker from scratch

Tutorials 1 and 2 read existing code. This one writes a new checker end to
end: **unused parameter** — a formal that no path in the procedure ever reads.

It is deliberately close to liveness, so the shape is familiar, but different
enough that nothing can be copied without thinking.

---

## The plan

| | |
|---|---|
| Question | is any formal never read? |
| Direction | backward — "is it read *later*" is a backward question |
| Domain | `Lifted<FiniteSet<Pvar>>`, same as liveness |
| Reported at | the procedure's entry, once per unread formal |
| Soundness | `Sound` — escaping formals are excluded |

The interesting difference from liveness: liveness asks a question *per store*,
this asks one question *per procedure*, at the entry node. That changes where
you read the invariant map, and nothing else.

## Step 1 — the issue type

```rust
// crates/qed-checkers/src/unused_param.rs
use qed_report::{IssueType, Severity};

pub const UNUSED_PARAMETER: IssueType = IssueType {
    id: "unused-parameter",
    severity: Severity::Advice,
    category: "maintainability",
    summary: "a parameter is never read",
    default_on: false,
};
```

`Advice`, not `Warning`: an unused parameter is frequently deliberate
(interface conformance, a callback signature). `default_on: false` for the same
reason — a checker that fires constantly on correct code gets switched off, and
then so does everything next to it.

## Step 2 — reuse the domain and transfer

Liveness already computes exactly what is needed. Reuse it rather than writing
a second copy that will drift:

```rust
use crate::liveness::{Live, live_in};
```

`live_in` is already exported from `liveness.rs` for exactly this purpose:

```rust
/// The live set on entry to every node, or `None` if the analysis did not
/// reach a fixpoint.
pub fn live_in(proc: &Procdesc) -> Option<HashMap<NodeId, Live>>
```

Returning `Option` rather than the map directly forces the caller to deal with
non-convergence instead of silently reporting on guesses.

## Step 3 — the checker

```rust
use qed_absint::combinators::Lifted;
use qed_ir::{Procdesc, PvarKind};
use qed_report::{Issue, IssueLog, IssueType, Soundness};
use qed_summaries::SummaryStore;
use crate::Checker;
use crate::liveness::live_in;

#[derive(Default)]
pub struct UnusedParam;

impl Checker for UnusedParam {
    const NAME: &'static str = "unused-param";
    const SOUNDNESS: Soundness = Soundness::Sound;
    const SUMMARY: &'static str = "finds parameters that are never read";
    const ISSUE_TYPES: &'static [IssueType] = &[UNUSED_PARAMETER];

    // Intraprocedural: the store is taken and not read. Every checker is
    // handed it, because the driver has already analyzed the callees.
    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let Some(live) = live_in(proc) else {
            return; // did not converge; reporting would be unsound
        };

        // What is live on entry to the procedure is exactly what some path
        // reads before writing — which for a formal means "the caller's
        // argument is actually used".
        //
        // `live_in` is keyed by node and holds `LiveIn(n)`, so the entry
        // node's entry is the answer. Note it is built from the engine's
        // `post` map, not `pre`: this traversal runs backward, so `pre[n]` is
        // the state *after* `n` in source order. See `docs/LATTICES.md` §9.10.
        let Some(Lifted::Value(live_at_entry)) = live.get(&proc.start()) else {
            return;
        };

        for (pvar, _ty) in proc.attrs.formals.iter() {
            if pvar.kind != PvarKind::Formal {
                continue;
            }
            if live_at_entry.contains(pvar) {
                continue; // read somewhere
            }
            log.report(Issue::new(
                Self::NAME,
                UNUSED_PARAMETER,
                proc.name(),
                proc.attrs.loc,
                format!("parameter `{}` is never read", pvar.name),
                Self::SOUNDNESS,
            ));
        }
    }
}
```

## Step 4 — register it

One line in `crates/qed-checkers/src/lib.rs`:

```rust
pub mod unused_param;

pub const REGISTRY: &[Registered] = &[
    Registered::of::<liveness::Liveness>(),
    Registered::of::<unused_param::UnusedParam>(),
];
```

`qed checkers list` picks it up immediately. Because `default_on` is false, it
does not run unless asked:

```bash
qed analyze --checkers unused-param file.qed
```

## Step 5 — the tests that matter

Write the **negatives first**. A checker's value is decided by how often it is
wrong, and the positives are the easy half.

```rust
#[test]
fn a_parameter_read_on_one_path_is_used() { /* ... */ }

#[test]
fn a_parameter_whose_address_escapes_is_not_reported() { /* ... */ }

#[test]
fn a_parameter_only_written_is_still_unused() {
    // `x = 1` in the body does not make the *caller's* argument used.
}

#[test]
fn a_declaration_with_no_body_is_not_reported() {
    // Nothing was read because there is nothing to read it.
}
```

Then the positive:

```rust
#[test]
fn a_parameter_never_mentioned_is_reported() {
    let found = unused(r#"
.language = c
define f(&used : i32, &ignored : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &used : i32 !2:10
    ret %n0
}
"#);
    assert_eq!(found, ["ignored"]);
}
```

## What this exercise teaches

**Most checkers are a reuse of an existing analysis plus a different question
asked of the invariant map.** Liveness asks per store; this asks per formal at
the entry node. The domain, the transfer function, and the CFG view are
identical.

That is the intended economics of the framework. If a new checker is making you
write a new domain, ask first whether an existing one already computes the
facts and you are just reading them at a different point.

## Where to go next

Three checkers that each force something new:

| Checker | What it forces |
|---|---|
| **Uninitialized read** | forward direction, `InvertedSet` for must-information |
| **Constant condition** | reuse the constant domain, report at `Prune` |
| **Unreachable code** | read `is_reachable` off the invariant map; almost no transfer function |

Anything that has to reason about the heap — null dereference, use after free,
leaks — waits for the heap domain (build-order step 7). Do not try to
approximate it with a scalar domain; the result will be unsound in ways that
are hard to see.
