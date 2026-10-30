# 005 — a wide string literal aborted the whole translation unit

- **Found**: 2026-10-24, running the Juliet suite
- **Crate**: `clang-plugin`
- **Status**: fixed
- **Commit**: the Juliet harness commit

## Symptom

`Assertion failed: (isUnevaluated() || getCharByteWidth() == 1) && "This function
is used in places that assume strings use char"`, then Clang's crash banner, then no
IR for the unit. Every `wchar_t` variant of every Juliet case (about 300 files of
the C subset, and Juliet's own `io.c`) was lost to it.

## Root cause

`StringLiteral::getString()` asserts that the literal is narrow. `L"…"` is not, and
an assertion in a plugin is not a refused procedure — it takes the unit with it.

## The fix

`literalBytes` renders a wide literal one code unit per character, with anything not
printable ASCII as `?`. The literal is storage identity to the analyzer, not a value
it computes with. Golden: `clang-plugin/tests/wide_strings.c`.

## Why it was not caught

No fixture used a wide literal, and no benchmark corpus does. This is the failure
`benchmarks/` exists for, found by a corpus that was not chosen for it.

Related, still open: the plugin's refusal count for `union` locals ("unsupported
local variable type: …_unionType", 136 procedures in the Juliet subset).
