# 004 — The `Tenv` was missing every type declared in a header

- **Found**: 2026-08-09, first run over cJSON
- **Crate**: `clang-plugin`
- **Status**: fixed
- **Commit**: the frontend-breadth change

## Symptom

cJSON lowered completely, then `qed check` warned on procedure after
procedure:

```
warning: 106:12: cJSON_GetStringValue: type `cJSON` is not declared in this module
warning: 221:9:  cJSON_InitHooks: type `cJSON_Hooks` is not declared in this module
```

The IR referred to `cJSON` throughout — in formals, in `Lfield` bases, in local
declarations — and never declared it.

## Root cause

`ModuleEmitter::run` walks the translation unit's declarations and skips
anything not `isWrittenInMainFile`. For **procedures** that rule is right and
load-bearing: without it, every inline function in every system header would be
lowered, and a single `#include <string>` would drag in the whole of libc++.

The rule was simply applied to records as well, where it is wrong for an
obvious reason once stated: a `struct` is normally declared in the header and
used in the `.c` file. `cJSON` is declared in `cJSON.h`, so it was skipped —
while all 112 procedures that mention it were emitted.

The same fault hid a second case. A lambda's closure class is declared inside a
function body, so it is not a top-level declaration at all, and seven of eight
lambda types in the C++ fixtures were undeclared.

## Fix

`TypeLowering::recordName` records every complete definition it names, and the
emitter drains that list after the main walk, iterating to a fixpoint —
declaring a record names the types of its fields, which may reach further
records still.

Two details that matter:

- **Types yes, bodies no.** Records discovered this way are emitted with
  `WithBodies=false`, so a header's record contributes its shape to the `Tenv`
  without its inline method bodies being lowered. This is what keeps the
  original rule's benefit while fixing its overreach.
- **Lambdas contribute no fields.** A closure class has one unnamed field per
  capture, and unnamed fields are refused. But QED does not lower a lambda to
  its closure *class* — it lowers to the IR's own first-class closure, whose
  captures live on the value. Those fields describe a representation this IR
  does not use, so the record is emitted with an empty body and its call
  operator hanging off it.

## Why the tests did not catch it

Every frontend fixture is a single self-contained file that declares its own
structs. Nothing in the suite had a header, because nothing needed one — which
is exactly the shape of program that cannot exhibit this bug.

`qed check` had been warning about it correctly all along. There was simply no
input that triggered it until real code arrived.

## Leftover

`stb_sprintf` still reports 0 procedures, for the other half of the same rule:
its functions are `static` and defined **in the header**. Fixing that needs
translation-unit identity in `Procname` first, or the same `static inline`
helper lowered from two `.c` files becomes two conflicting definitions of one
name. Tracked in `benchmarks/README.md`.
