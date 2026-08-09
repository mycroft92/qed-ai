# 001 — content hashes were taken over interner indices, not names

- **Found**: 2026-08-09, by the three-file incremental integration test
- **Crate**: `qed-summaries`
- **Status**: fixed
- **Commit**: the incremental-analysis change

## Symptom

The incremental integration test edits one of three files and expects the other
two to be reused from the cache. Instead every procedure came back dirty:

```
qed: analyzed 3 procedure(s) (3 changed, 0 affected), reused 0 from cache
```

Re-running with *no* change at all behaved correctly — 0 changed, 3 reused —
which is what made the failure confusing. The cache worked perfectly right up
until it had to do the one job it exists for.

## Root cause

`content_hash` walked the `Procdesc` and called `.hash()` on its parts. Almost
every part of the IR is an interned handle:

```rust
pub struct Symbol(u32);   // an index into a global arena
```

`Symbol`, `Ident`, `Pvar`, `Ty`, `Procname`, `TypeName` and `Fieldname` all
derive `Hash` over that `u32`. **Interning order depends on what was parsed and
in what order.** `config_v2.qed` declares one extra local, so it interns one
extra symbol, so every name interned after it — in *other files* — gets a
different index, and therefore a different hash.

Editing any one file changed the content hash of every procedure in the
program.

## Why it was not caught

The unit tests parse a single module and hash it twice within one process:
interning order is identical, so they pass. They also compare a procedure
against an edited copy of *itself*, which changes the hash for the right reason
and hides the wrong one.

The defect needs two files and an edit to one of them to appear at all. It was
found by the first test with that shape, which is an argument for writing the
integration test before trusting the unit tests.

Note that the crate's own documentation already stated the principle —
"`ProcId` carries the rendered name, not the interned handle, because interner
indices are meaningless in another process" — and the hashing code next to it
did the opposite. Writing the rule down is not the same as following it.

## The fix, and the design decision it rests on

Every interned entity is hashed through its `Display` form, via a `shown`
helper that also writes a separator byte so `ab` + `c` cannot collide with `a`
+ `bc`. `Exp`, `Instr`, `Metadata` and `Terminator` are now walked structurally
rather than `.hash()`ed, because their derived hashes reach interned handles.

**The decision: no interned handle is ever hashed, compared, or serialized for
anything that outlives the process.** Handles are for speed *within* a run.
Anything crossing a run boundary — a cache key, a content hash, a report field
— uses the rendered form.

`NodeId` is exempt and stays a raw index: it numbers nodes within one
procedure, not into a global arena, so it means the same thing wherever it is
read.

## What would break it again

- Adding a field to `Instr`, `Exp`, `Metadata` or `Terminator` and hashing it
  with `.hash()` because it is shorter. The structural walks are `match`
  statements precisely so a new variant fails to compile; a new *field* on an
  existing variant will not, so check that the field is not an interned handle.
- "Optimizing" `shown` back into a direct `.hash()` after profiling shows
  string formatting in the hash path. It will show up there. The formatting is
  the point.
- Introducing any new interned type and deriving `Hash` on it without adding it
  to this rule.
- Serializing a `Symbol`, `Pvar` or `Ty` into the cache as a number.
