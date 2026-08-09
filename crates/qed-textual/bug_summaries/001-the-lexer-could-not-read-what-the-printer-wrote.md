# 001 — The lexer could not read a float the frontend could write

- **Found**: 2026-08-09, first parse of lowered cJSON
- **Crate**: `qed-textual`
- **Status**: fixed
- **Commit**: the frontend-breadth change

## Symptom

cJSON lowered to 112 procedures, and then would not parse:

```
1416:44: expected `)`, found `E`
```

```
    ret (%n11 <= (%n12 * 2.2204460492503131E-16))
```

`DBL_EPSILON`. The lexer read `2.2204460492503131`, stopped, and found an
identifier `E` where it wanted `)`.

## Root cause

`number()` accepted an optional `.` followed by digits, and nothing else. No
exponent — not `1e10`, not `2.5E-16`, not `3e+8`.

The frontend, meanwhile, emitted whatever Clang printed, and Clang uses
scientific notation for values where it is shorter. So the two halves of the
textual IR disagreed about what a float was, and the disagreement was reachable
from any C file containing a small or large floating-point constant.

There was a second, quieter half. The plugin appends `.0` to a float with no
fractional part so it reads back as a float rather than an integer, and it
tested for an existing exponent with `find('e')` — lowercase only. A literal
like `1E10` would have become `1E10.0`, which is not a number in any syntax.

## Root cause behind the root cause

The round-trip test is `parse → print → parse`, and it starts from **text that
already parses**. That closes the loop over the printer but not over the lexer:
a value the printer can emit but the lexer cannot read is invisible to it,
because such a value can never enter the test in the first place.

The same shape as `clang-plugin/003`. A test suite written in the vocabulary of
the thing it tests cannot find the vocabulary that is missing.

## Fix

`number()` consumes `[eE][+-]?[0-9]+`, and only when digits actually follow, so
the `e` of an identifier immediately after a number is still left alone. Any
number with an exponent is a float regardless of whether it had a `.`.

The plugin's guard became `find_first_of("eE")`.

## Note on printing

Rust's `Display` for `f64` never uses exponent notation, so
`2.2204460492503131E-16` round-trips as
`0.00000000000000022204460492503131` — verbose, but shortest-round-trip and
therefore exact. Left alone deliberately: a printer that emits exponents would
be nicer to read and is a change to golden files across the repository, which
is not worth bundling with a parse fix.
