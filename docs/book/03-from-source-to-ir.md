# 3. From source to IR

This chapter covers phases 1 and 2, the only part of QED that needs a compiler.

## The problem

QED does not read C. It reads a small, simple language of its own, the **IR**
(chapter 4). Something has to translate. That something is called a **front
end**, and it is the part of QED closest to the messy real world, so QED keeps
it small and walls it off.

## Phase 1: describing the build

A C program is not one file. It is many files, each compiled with its own flags
(`-I` for include paths, `-D` for macros, `-std` for the language version), and
then linked into one or more programs.

Flags change meaning. If your build used `-DFEATURE_X`, then lowering `parse.c`
*without* that flag produces the IR of a program nobody ever built. So QED never
guesses. It reads a record of what the compiler did, called a **spec**.

A spec is a JSON file with two lists:

```json
{
  "version": 1,
  "units": [
    {"id": "u_parse", "workdir": "/src/proj", "source": "lib/parse.c",
     "argv": ["clang", "-c", "-Iinclude", "-DFEATURE_X", "lib/parse.c", "-o", "build/parse.o"],
     "object": "build/parse.o", "ir": "build/parse.qed"},
    {"id": "u_main", "workdir": "/src/proj", "source": "src/main.c",
     "argv": ["clang", "-c", "-Iinclude", "-DFEATURE_X", "src/main.c", "-o", "build/main.o"],
     "object": "build/main.o", "ir": "build/main.qed"}
  ],
  "artifacts": [
    {"id": "app", "kind": "executable", "members": ["u_parse", "u_main"]}
  ]
}
```

- A **unit** is one translation unit: a source file *plus* the exact command that
  compiled it. `argv` is a list, never a joined string, because shell quoting
  does not survive being written down and paths contain spaces.
- An **artifact** is something the build produced by linking units together: an
  executable, a library. Its `members` are the units that went into it.

### Why the artifact matters

`parse.c` calls `validate()`, which lives in `check.c`. Looking at `parse.c` alone,
`validate` is only a *declaration*: a name with no body. Nothing interprocedural
can be answered one file at a time. So QED analyzes **the artifact**, the set of
units that were linked together, as a single program.

A unit can belong to two artifacts, for example a library linked into two
programs. It is then analyzed twice, once in each, which is correct: those are
two different programs, and a call that is unknown in one may be defined in the
other.

### Who writes the spec?

Today: you, or a script. It is plain JSON. A tool that *watches* a real build
and writes the spec for you (in the style of Bear or `intercept-build`) is
planned and deliberately kept as a separate program, so the analyzer does not
need to know how builds are observed. The `external` field lists libraries that
were linked but not captured, so a callee that resolves there is recorded as
*unknown*, not *missing*.

When you give `qed analyze` loose files instead of a spec, it makes a spec on
the spot, with one unit and one artifact called `default`. Single-file mode and
whole-build mode are the same code path, which stops them from drifting apart.

## Phase 2: lowering

`qed build --spec build.json` takes each unit and lowers it. **Lowering** means
translating the source into the IR.

### How: a Clang plugin

The translator is a plugin for Clang, the C/C++ compiler, written in C++ and
kept in `clang-plugin/`. QED drives it as a subprocess, one unit at a time, with
the unit's real compile command. Clang parses the file; the plugin walks the
resulting syntax tree and writes text.

Why a plugin on Clang's real syntax tree, and not something simpler?

- **LLVM IR** (what Clang produces for a code generator) has already thrown away
  field names, types, and source structure. A checker needs those to say
  "`config->name` is null", and optimization has already rewritten the code.
- **libclang** (Clang's stable C library) shows only part of the tree. C++ needs
  all of it.

So the plugin must run *inside* Clang, which is why it is a subprocess: a file
that crashes Clang then costs one unit, not the whole run.

### The one rule of the plugin

> **The plugin emits text, and nothing else.** No analysis. No decision that
> needs to know the rest of the program.

If a piece of C++ in the plugin could be done by a Rust crate reading the text,
it is in the wrong place. For example, the plugin writes fully parenthesized
expressions so that no precedence rules are needed in C++; the text printer
handles them once, in Rust.

### What the plugin does to your code

It makes the code simpler in specific ways so that later phases need not handle C's
quirks:

- `if`, `while`, `for`, `switch`, `break`, `goto` all become **nodes and jumps**.
- `&&`, `||`, `?:` become explicit branches, because they only evaluate their
  right side sometimes.
- Local variables stay **in memory**: `i = i + 1` is a load and a store. This
  avoids building SSA form, and it keeps the variable's address (needed to know
  what a pointer might point at).
- Each branch condition becomes a **`prune`** at the top of the branch it guards
  (chapter 4).
- Variable scopes get **markers** (`var_begin`, `var_end`), because "use after
  scope" can only be found if the IR says when a variable dies.
- `static` functions get the translation unit in their name, because two files
  can each have their own `static int helper()`.

### All or nothing

Lowering a function is **all-or-nothing**. If the plugin meets a construct it
cannot yet model, it does not guess and does not leave a hole. It drops the
whole body and writes a bare declaration. A body with a hole in it would be
worse: checkers would trust it.

This is the right choice and it has one dangerous side effect, which the book
mentioned in chapter 2: **a function the plugin refused is invisible to every
checker**. So `qed build` prints what it dropped, and why:

```
lowered 47 of 47 units: 892 of 907 procedures (98.3%)

procedures with no body, by cause:
     11  variadic functions are not modelled
      4  member access through an unnameable record
```

That list is the front end's to-do list, ordered by how many procedures each
missing feature costs.

### What passes to the next phase

One `.qed` file per unit, written where the spec's `ir` field says. Plain text,
readable by a person, checkable by a program.

```
f.c ──► clang-plugin ──► f.qed
```

From here on, nothing needs the compiler, the headers, or the source (the
source is read again only to quote lines in the final report, and its absence
just means no quote).

### What phase 2 does not do

- It does not analyze. It cannot tell you a pointer is null.
- It does not look at more than one unit at a time. Linking is a matter for
  phase 4.
- It is not complete for C++. Classes, methods, base classes, `this`, virtual
  calls, references and mangled overloads work. Constructors, destructors,
  `new` and `delete` do not yet, and wait on the heap work being finished.

## Where to read more

- [`clang-plugin/README.md`](../../clang-plugin/README.md) — building and
  running the plugin.
- [`CLI.md`](../CLI.md) §3 — the spec, in detail.
- [`crates/qed-frontend-c`](../../crates/qed-frontend-c) — the Rust side that
  drives the subprocess.

Next: [the IR](04-the-ir.md).
