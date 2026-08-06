# The smoke suite

Deliberately buggy C and C++ programs, run through the Clang plugin.

**These fixtures do not test bug detection.** QED has no checkers yet. What the
suite asserts is that the plugin lowers defective code *faithfully*: the IR
parses, it is well-formed, and it still contains the evidence a checker will
need. That catches the failure mode which would otherwise go unnoticed until
the first checker is written — a lowering that quietly drops the very construct
the bug lives in.

It is also the corpus the first domains get written against, which is why each
file says, at the top, what the IR must preserve for that bug family.

## The `intra_` / `inter_` / `safe_` convention

Every defect appears at least twice:

| Prefix | Meaning |
|---|---|
| `intra_` | the whole defect sits inside one procedure |
| `inter_` | the *same* defect, split across a call boundary |
| `safe_`  | correct code of the same shape; reporting it is a false positive |

The pairing is the point. An `intra_` case needs only a domain and a fixpoint;
its `inter_` twin additionally needs a callee summary. Together they say
precisely which machinery a checker is exercising, and a checker that finds the
`intra_` case but not the `inter_` one has an interprocedural gap rather than a
domain gap.

The `safe_` cases matter just as much. A null-dereference checker that reports
`safe_intra_guarded` is not a slightly noisy checker, it is a broken one, and
without controls in the suite nothing would say so.

## Fixtures

| File | Family |
|---|---|
| `null_deref.c` | null dereference: literal, one-path, through a field, via argument |
| `array_bounds.c` | constant overrun, negative index, off-by-one loop, parameter index |
| `missing_return.c` | falling off the end of a value-returning function |
| `use_after_free.c` | read/write after free, double free, aliased free |
| `memory_leak.c` | leaked on every path, on the error path, by overwrite; ownership transfer |
| `uninitialized.c` | read before write, written on one branch, partial struct |
| `divide_by_zero.c` | literal zero, zeroed variable, unconstrained divisor, wrong guard |
| `cxx_dispatch.cpp` | the same shapes through virtual dispatch and references |

## Running

```sh
cargo test --test smoke                 # the whole suite
cargo test --test smoke null_deref      # one fixture
cargo test --test smoke -- --nocapture  # with output
```

To *read* the IR rather than test it:

```sh
./clang-plugin/smoke.sh                     # list the fixtures
./clang-plugin/smoke.sh null_deref          # print one
./clang-plugin/smoke.sh null_deref memory_leak
./clang-plugin/smoke.sh --raw null_deref    # the plugin's own text, unparenthesised
./clang-plugin/smoke.sh --all
```

`QED_BLESS=1 cargo test --test smoke` rewrites the `.qed` goldens. Read the
diff before committing it — blessing a wrong answer is how a golden suite rots.

## What is checkable today

One family: **`missing_return`**. The lowering already marks it — a non-void
procedure that can fall off the end terminates in `unreachable`, reachable from
its entry — so `missing_return_is_marked_in_the_ir` asserts that directly,
including that the `safe_` cases are *not* marked. Every other family waits on
`qed-absint`.
