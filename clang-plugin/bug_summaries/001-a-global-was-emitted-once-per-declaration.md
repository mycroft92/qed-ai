# 001 — a global declared twice cost the whole translation unit

- **Found**: 2026-08-12, adding findings baselines to `benchmarks/`
- **Crate**: `clang-plugin`
- **Status**: fixed
- **Commit**: the findings-baselines slice

## Symptom

`qed analyze` refused the `sds` corpus outright:

```
error: 42:13: global `@SDS_NOINIT` is declared more than once
```

Nothing was analyzed. 47 lowered procedures — 95.9% coverage, the best of any
corpus — produced no findings, and the benchmark harness printed an empty
checker section and moved on. The run exited 0.

`sds.h` declares `extern const char *SDS_NOINIT;` and `sds.c` defines it. Both
are ordinary C, and the pair appears in most C libraries.

## Root cause

`ModuleEmitter::run` walks `TranslationUnitDecl->decls()` and calls
`emitGlobal` for every `VarDecl` with global storage. Clang's AST holds **one
`VarDecl` per declaration**, not per object: the `extern` from the header and
the definition in the unit are two nodes, and both are children of the
translation unit. So the emitter wrote `global @SDS_NOINIT` twice.

The IR is right to refuse it. A module that declares one global twice is
ill-formed, and `qed-textual`'s well-formedness pass says so. The bug is that
the frontend produced it.

Tentative definitions (`int retries;` twice at file scope, legal C) and a
definition-then-`extern` ordering are the same shape and were equally broken.

## Why it was not caught

Three separate safety nets each had a hole, and the shape of the hole is the
same in all three.

**The fixtures had no such global.** Every `.c` in `clang-plugin/tests/`
declares its globals once, because they are written to exercise a construct
rather than to look like real code. This is the failure mode `benchmarks/`
exists for, restated: a frontend's own fixtures are written in the vocabulary
of what already works.

**The benchmark harness swallowed it.** The checker output was piped through
`| sed` with `|| true` after it, so a non-zero exit and a diagnostic on stderr
both vanished. A corpus that could not be analyzed looked exactly like a corpus
with no findings.

**Coverage did not notice.** Coverage measures *lowering*, and lowering
succeeded — 47 of 49 procedures had bodies. The unit was well-formed as far as
the frontend was concerned and rejected one layer later, which is precisely the
gap between "the frontend could read it" and "a checker could run on it".

## The fix, and the design decision it rests on

`emitGlobal` keeps a set of canonical declarations and emits the first sighting
only.

**The decision: the unit of emission is the *object*, not the declaration.**
`VarDecl::getCanonicalDecl` is the object's identity, and anything the emitter
writes once per entity must key on it. The same reasoning already applies to
records (`EmittedRecords`) — this was the same rule, not applied to globals.

Two consequences recorded in the harness rather than here: a failed analysis
now fails the benchmark run loudly and writes no baseline, and the corpora are
analyzed as separate units rather than as one concatenated file.

## What would break it again

- Adding another `emitX` that writes one entry per `Decl` visited. Anything
  emitted once per entity keys on the canonical declaration; per-declaration is
  correct only for things that genuinely are per-declaration.
- Restoring `| sed ... || true` around the analysis in `benchmarks/run.sh`, or
  any other pipeline that discards its exit status. A silent failure in a
  measurement harness is worse than no harness, because it reports success.
- Deleting `clang-plugin/tests/globals.c` as redundant with the goldens. The
  golden shows the current behaviour; the test in
  `crates/qed-cli/tests/frontend_c.rs` asserts the invariant, and a golden can
  be re-blessed without anyone reading the diff.
