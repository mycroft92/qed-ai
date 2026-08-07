# The QED textual IR

The textual IR is the contract between frontends and the analyzer, and the
primary surface for tests. It is **human-writable on purpose**: checker tests
are written as IR directly rather than by compiling source, so a test says
exactly what it means and does not drift when a frontend changes.

`print(parse(text)) == text` for every file in canonical form. That is a test
(`tests/roundtrip.rs`), not an aspiration. The examples below are all in
canonical form, so they double as a style guide.

## Lexical rules

- `//` starts a comment that runs to end of line.
- Layout is not significant. Canonical form indents nodes by two spaces and
  instructions by four.
- **Sigils bind to an adjacent word.** `%n0`, `&x`, `@g`, `#label`, and `.attr`
  are single tokens only when the sigil is immediately followed by an
  identifier character. `a % b` is a remainder; `a %b` is a lexing error. The
  printer always emits spaces around binary operators, so canonical files never
  hit this.
- Identifiers are `[A-Za-z_][A-Za-z0-9_$]*`. `$` is admitted inside a word
  because Itanium manglings of lambdas contain it, and a mangled name is what a
  procedure's disambiguator holds.
- Integers are decimal or `0x`-prefixed hex; hex is an input convenience and
  prints back as decimal. Floats need a decimal point.
- Strings are double-quoted with `\"`, `\\`, `\n`, `\t`, `\0` escapes.

## Sigils

| Form | Meaning |
|---|---|
| `%n0` | `Ident` — an SSA temporary |
| `&x` | `Pvar` — a local, formal, or captured variable, as an address |
| `@g` | `Pvar` — a global variable, as an address |
| `#b` | a node label |
| `.attr` | a directive, annotation, or field selector |
| `!12:3` | a source location |

Whether `&x` is a local, a formal, or a capture is decided by the declaration
in scope, not by the syntax — so all three read the same at the use site.

## Types

```
void  bool  i8 i16 i32 i64 i128  u8 u16 u32 u64 u128  f32 f64
*T                  pointer to T
[4]T                array of 4 T
[]T                 array of unknown length
Point               a named struct (declared with `type`)
fn(i32, *i8) -> i32 function type
```

## Module

```
.language = c
.source = "example.c"
```

`.language` is one of `c`, `cpp`, `objc`, `java`, `other`.

## Declarations

```
type Point {
  x : i32;
  y : i32;
}

.Immutable
type Point3 : Point {
  z : i32;
  method Point3::norm;
}

global @origin : Point

declare abort() : void

.NoDiscard
declare alloc(&size : i64) : *i8
```

Method names are written `Class::method`. A frontend-supplied mangling that
disambiguates overloads is written `Class::method<_ZN3Foo3barEi>`.

## Procedure bodies

```
define max(&a : i32, &b : i32) : i32 !3:1 {
  local &best : i32;

  #entry [start]:
    %n0 = load &a : i32
    %n1 = load &b : i32
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 > %n1
    store &best <- %n0 : i32
    jmp #join

  #else [prune]:
    prune [if] not %n0 > %n1
    store &best <- %n1 : i32
    jmp #join

  #join [join]:
    %n2 = load &best : i32
    ret %n2
}
```

- `local` and `capture` declarations come first, one variable per line, and
  establish what `&name` means for the rest of the procedure.
- The first node listed is the entry.
- `[start]`, `[exit]`, `[stmt]`, `[prune]`, `[join]`, `[skip]` set the node
  kind. `[stmt]` is the default and is not printed.
- `unwind #handler` after the node header lists exceptional successors. They
  are kept separate from normal successors.
- Node parameters are the IR's phi nodes: `#join(%n2 : i32):` receives values
  from `jmp #join(%n0)`.

## Instructions

```
%n0 = load <exp> : <ty>                      read memory at an address
store <exp> <- <exp> : <ty>                  write memory at an address
prune [if] <exp>                             assume the condition
prune [if] not <exp>                         assume its negation
%n0 = call f(%n1 : i32) : i32                call, binding a result
call f(%n1 : i32) : void                     call, discarding it
call [virtual] %fp() : void                  with flags
var_begin &x : i32                           metadata
var_end &x
exit_scope &x, &y
nullify &x
abstract
catch_entry
```

Prune kinds are `if`, `while`, `for`, `switch`, `bool`, `catch`.
Call flags are `virtual`, `indirect`, `noreturn`.

A direct callee is written bare (`call helper(...)`); `fun helper` is only
needed where a procedure is used as a *value*.

Instructions may carry a trailing location: `%n0 = load &a : i32 !5:12`.

## Terminators

Each node ends in exactly one. Terminators take the enclosing node's location
rather than carrying their own.

```
jmp #a                  unconditional
jmp #a, #b              the targets' `prune`s decide
jmp #a(%n0, %n1)        passing node parameters
ret <exp>
ret                     void return
throw <exp>
unreachable
```

## Expressions

Expressions are pure. Only `load` and `store` touch memory, so an expression
denotes a value or an address.

```
%n0                     the value of a temporary
17  -3  1.5  "hi"  null
&x  @g                  the address of a variable
%p.Point.x              the address of a field
%a[%i]                  the address of an element
(i32) %n0               cast
sizeof(Point)           size in bytes
sizeof(i32, %n)         size of a dynamically sized allocation
fun helper              a procedure as a value
closure helper(%n0)     a closure over captured values
exn %n0                 an exception value
```

Operators, tightest first: unary `- ~ !`; then `* / %`; `+ -`; `<< >>`;
`< <= > >=`; `== !=`; `&`; `^`; `|`. The printer parenthesizes only where
precedence requires it, so redundant parentheses in input are dropped.

## What the parser does not do

It builds a `Module` and checks nothing beyond syntax and label resolution.
Undefined temporaries, type mismatches, and unreachable nodes all parse
successfully. Catching them is a validation pass's job — and keeping the parser
out of that business is exactly what lets a test write deliberately broken IR.
