# The Clang frontend plugin

A Clang plugin that walks the C/C++ AST and writes QED textual IR.

**It emits text and nothing else.** No analysis, no lowering decision that needs
whole-program knowledge, no cleverness. If something here could be done by a
Rust crate reading the emitted text, it belongs there instead — the plugin
emits fully parenthesized expressions rather than reimplementing precedence,
for exactly that reason.

## Why the AST and not LLVM IR

LLVM IR has already discarded the field names, types, lvalues, and source
structure that checkers report on, and optimization artifacts corrupt the
semantics an analyzer sees. `libclang` is not sufficient either: it exposes a
lossy view of the AST, and C++ needs the real `clang::Stmt`/`clang::Decl`
hierarchy.

## Build

```sh
cmake -S clang-plugin -B clang-plugin/build \
      -DCMAKE_PREFIX_PATH="$(brew --prefix llvm)" \
      -DCMAKE_BUILD_TYPE=Release
cmake --build clang-plugin/build
```

Needs a Clang installation with development headers and CMake packages
(`lib/cmake/clang`). The system Clang on macOS does not ship them; Homebrew's
`llvm` does.

## Run

```sh
$(brew --prefix llvm)/bin/clang \
  -fplugin=clang-plugin/build/qed-emit-ir.so \
  -Xclang -plugin-arg-qed-emit-ir -Xclang out=prog.qed \
  -fsyntax-only prog.c

cargo run --bin qed -- check prog.qed
```

`out=-` writes to stdout. With no `out=`, the plugin writes `<input>.qed`.

The plugin must be loaded by the *same* Clang it was built against — a version
mismatch shows up as a load failure or a crash, not a diagnostic.

## Tests

`crates/qed-cli/tests/frontend_c.rs` compiles every `.c` / `.cpp` fixture in
`tests/`, parses and validates the result, and compares it against the `.qed`
golden. The goldens hold the **canonical** form, so they are what
`qed check --print` produces, not the plugin's raw output.

`tests/smoke/` is a separate suite of deliberately buggy programs — null
dereference, out-of-bounds access, missing return, use after free, leaks,
uninitialised reads, division by zero — each with paired `intra_` and `inter_`
variants of the same defect plus `safe_` controls. It asserts that the plugin
lowers defective code faithfully, not that anything detects the bugs; see
`tests/smoke/README.md`. Run one with `cargo test --test smoke null_deref`, or
read its IR with `./clang-plugin/smoke.sh null_deref`.

The test skips itself when the plugin has not been built, so `cargo test` still
works without a Clang development install. `QED_BLESS=1` rewrites the goldens.

## What is modelled

Locals and formals live in memory and are read with `load` and written with
`store`, so no SSA construction is needed for program variables; temporaries
are single-assignment by construction.

| Modelled | Not yet |
|---|---|
| `if`, `while`, `do`, `for`, `switch`, `break`, `continue`, `goto`, labels, `return` | GNU case ranges, computed `goto` |
| `&&`, `||`, `?:` — via a synthetic local across the join | the GNU `a ?: b` shorthand |
| assignment, compound assignment, `++`/`--` | `,`, statement expressions |
| arithmetic, comparison, bitwise, casts, `sizeof` | |
| calls, indirect calls, function pointers | variadics |
| structs, fields, arrays, pointers, globals, enums | unions, bitfields |
| C++ classes, base classes, methods, virtual dispatch, references, overloads | constructors, destructors, `new`/`delete`, templates, exceptions |
| lambdas and their captures, by value, by reference, and `[this]` | generic lambdas, init-captures |

Two invariants in the control-flow lowering are easy to get wrong and worth
stating, because both produce IR that validates cleanly while asserting
something false:

- **A loop's `break` target must sit after the exit prune, not on it.** The
  exit node begins with `prune not <condition>`; reaching it via `break` does
  not establish that the condition failed. Each loop therefore has a separate
  `_after` join node, and `break` targets that.
- **A `switch` case needs a `hit` node separate from its `body` node.** The
  body is also the fallthrough target of the previous case, where the case's
  equality does *not* hold, so the prune cannot live in the body.

## C++

A method's receiver is an ordinary formal named `this`, so nothing downstream
of the walker has to know it is looking at a method. Procedure names carry the
Itanium mangling — `Shape::area<_ZN5Shape4areaEv>` — because overloading means
a class and a name are not enough to identify a procedure. A virtual call is
flagged `[virtual]`; a qualified one (`b->Base::f()`) is not, since it names
its target statically.

References lower to pointers, which costs one extra `load` at each use: the
variable holds an address, so its lvalue is one dereference further in than its
own slot. The IR has no separate reference form, and inventing one would buy
nothing that an attribute on the value cannot express later.

Template *bodies* are not lowered, but each instantiation's signature is
emitted as a `declare`, so a call site names something the module declares
rather than an unknown.

### Lambdas

A lambda lowers to the IR's own closure form, not to the closure *class* Clang
models it with:

```
store &f <- closure lambda_23_12::operator__<_ZZ...clEi>(ref &total <- &total : *i32) : lambda_23_12
%n0 = load &f : lambda_23_12
call [indirect] %n0(%n1 : i32) : i32
```

The structural lowering — a record with a field per capture plus an
`operator()` method — would be faithful and useless: it needs object
construction, which this frontend refuses, and it discards the fact that the
thing is a closure, which is precisely what a checker reasoning about captured
lifetimes needs. Calling one is an indirect call through the closure value, so
a domain that tracked the closure can resolve the target.

The call operator is emitted as a procedure whose environment is declared with
`capture`, and it takes **no** `this` formal — a lambda's state is its captures.
`[this]` binds the *enclosing* receiver, typed from the closure class's capture
field rather than from the call operator, whose own `this` is the closure
object. By-reference captures hold an address, so a use inside the body costs
one more load than a by-value one.

Clang's AST makes this easier than it sounds: inside a lambda body a use of a
captured variable is still a `DeclRefExpr` to the *original* `VarDecl`, since
the rewrite to a member access only happens in CodeGen.

Lowering is **all-or-nothing per procedure**. On meeting anything unmodelled,
the walker abandons the body and the emitter writes a `declare` instead of a
`define`, with the reason as a comment and on stderr. A procedure with no body
is the IR's honest way of saying "this module does not know what this does",
which is far better than a body with a plausible-looking hole in it.
