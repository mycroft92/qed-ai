# 002 — A `static` defined in many units was dropped from the constants table

- **Found**: 2026-11-26, wiring global constants into the `uninitialized` checker
  moved CWE457 only 57 → 48 on Juliet
- **Crate**: `qed-ir` (`global_constants`)
- **Status**: fixed

## Symptom

`static const int STATIC_CONST_FALSE = 0;` was read as its literal when a file was
analyzed alone, and as an unknown when it was analyzed beside the rest of Juliet.
Good-function findings barely moved after the constants work shipped.

## Root cause

`global_constants` dropped any name that was declared in more than one module
where one declaration was internal, on the reasoning that two units' `static int
limit` are two objects. True, and irrelevant when every copy is a fixed constant
with the same value: whichever copy a procedure reads, the answer is the same. A
Juliet artifact has hundreds of units each defining `STATIC_CONST_TRUE`, so the
rule removed essentially all of them, from the heap analysis as well as the scalar
one.

## Fix

Keep the name when every declaration of it is fixed, initialized and agrees; drop
it when any declaration is not (written, a different value, or a bodiless
`extern` of the same name). Juliet good-function findings 166 → 83, recall
unchanged, corpora unchanged. Tests: `two_units_with_a_static_constant_of_one_value_keep_it`,
`a_static_constant_beside_a_unit_that_can_change_it_is_left_out`.

## Lesson

A benchmark that analyzes one file at a time and a product that analyzes an
artifact are different programs. The first measurement of a cross-unit feature
should be made on the pooled artifact.
