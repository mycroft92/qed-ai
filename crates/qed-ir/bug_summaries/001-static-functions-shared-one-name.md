# 001 — Every unit's `static` function claimed the same name

- **Found**: 2026-08-10, checking what happens to a header's `static inline`
  once whole translation units are lowered
- **Crate**: `qed-ir` (with `qed-textual` and the plugin)
- **Status**: fixed
- **Commit**: the translation-unit identity change

## Symptom

A three-unit project sharing one header:

```
define clamp  in build/validate.qed
define clamp  in build/main.qed
define clamp  in build/tool.qed
```

Three definitions of one `Procname` pooled into one artifact.

```
qed check   → no complaint
qed analyze → no complaint
```

The call graph took whichever module loaded last, every call site in every unit
resolved to that one body, and the summary cache filed all three under a single
key. Nothing said so.

## Root cause

`Procname` was `{ class, name, mangled }`. `mangled` disambiguates *overloads*,
which is a different question from *linkage*, and nothing carried linkage at
all.

That was survivable while the frontend lowered only the main file: a `static`
function in a `.c` was one definition, and a header's `static inline` was
skipped entirely along with the rest of the header. Lowering whole translation
units — the right change, and the one that took `stb_sprintf` from 0 procedures
to 10 — made every including unit produce its own copy, and turned a latent
gap into a live one.

The C rule is not subtle: a `static` function has internal linkage and is a
*different function* in every translation unit that compiles it. Two `.c` files
may each define `static void helper()` meaning entirely different things, and
that is ordinary style rather than a corner case.

## Fix

`Procname` gains `unit: Option<Symbol>`, `None` for external linkage. The
plugin fills it for internal-linkage **free functions**, tagging with the main
file's basename plus a hash of its full path — `clamp@validate_c_2e5a2075` —
so the name is readable (design rule 3) and still distinguishes `a/util.c` from
`b/util.c`.

Three details that are load-bearing:

- **`Display` carries the unit.** `qed-summaries` content-hashes the *rendered*
  name (its `bug_summaries/001`), so a component `Display` drops is a component
  the cache conflates — the same bug one layer down.
- **External linkage is never qualified.** A cross-unit call to `validate` has
  to keep resolving; qualifying it would have broken interprocedural analysis
  across files, which is a far worse bug than the one being fixed. Tested
  explicitly.
- **Methods are excluded.** Clang reports a lambda's call operator as internal
  linkage, because its closure class is local — but a lambda inside an `inline`
  header function is one entity across every including unit, so qualifying it
  would wrongly *split* it. Restricting to free functions covers C's `static`,
  which is the case that was actually broken.

After the fix, artifact `app` analyzes 4 procedures rather than 3: `main.c`'s
`clamp` and `validate.c`'s `clamp` are now correctly two.

## Why the tests did not catch it

Every frontend fixture is a single self-contained file, so no test had two
units at all — and the golden tests compare one unit's IR against itself, where
a missing qualifier is invisible. The multi-unit spec test existed but asserted
only that `clamp` was *lowered*, not that three copies stayed distinct.

Found by asking what `grep -c '^define clamp'` returned across the three units,
which is the same way `qed-summaries/002` was found: by looking at real output
rather than at code.

## Known gap

A method of a class in an anonymous namespace still shares one name across
units. Narrower — the Itanium mangling already carries the namespace — and left
deliberately rather than by oversight.
