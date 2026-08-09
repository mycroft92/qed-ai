// Cases that must NOT be reported.
//
// Every function here contains a store that looks dead to a naive reading and
// is not, because the value is read back through a pointer. They exist to pin
// the escape handling in the liveness checker: `alias_read` gens every
// address-taken variable at any instruction that can read through a pointer.
//
// Expected: no findings at all.
//
//   ./scripts/run.sh aliasing
//   ./scripts/trace.sh aliasing read_through_alias

void use_ptr(int *);
int  read_ptr(const int *);

// -- read back through a local alias -----------------------------------------

int read_through_alias(void) {
  int x;
  int *p = &x;
  x = 5;        // live: `return *p` reads it
  return *p;
}

// -- the address leaves via a call -------------------------------------------

int passed_to_a_callee(void) {
  int x = 0;
  use_ptr(&x);  // may read or write x, and may keep the pointer
  x = 7;        // live as far as we can tell: the callee may have stashed &x
  return 0;
}

// -- written before the callee sees it ---------------------------------------

int written_then_read_by_callee(void) {
  int x;
  x = 3;             // live: read_ptr reads it through the pointer
  return read_ptr(&x);
}

// -- an alias created in a loop ----------------------------------------------

int alias_in_a_loop(int n) {
  int acc = 0;
  int *p = &acc;
  for (int i = 0; i < n; i++) {
    acc = acc + i;   // live: read through p after the loop
  }
  return *p;
}

// -- two variables, only one aliased -----------------------------------------
//
// `tracked` is never address-taken, so the checker still reasons about it
// exactly. Only `aliased` is opaque. A dead store to `tracked` here would be
// reported; there isn't one.

int only_one_escapes(int n) {
  int aliased;
  int tracked;
  int *p = &aliased;
  aliased = n;
  tracked = n * 2;
  return *p + tracked;
}
