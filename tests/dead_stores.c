// Cases that MUST be reported, one finding each.
//
// The mirror image of aliasing.c: nothing here has its address taken, so the
// checker can reason exactly and every store below is genuinely thrown away.
//
// Expected: six dead-store findings — note `clobbered_before_return` has two.
//
//   ./scripts/run.sh dead_stores
//   ./scripts/trace.sh dead_stores overwritten_immediately

int sink(int);

// -- overwritten before any read ---------------------------------------------

int overwritten_immediately(int n) {
  int y = n * 2;   // DEAD: overwritten on the next line
  y = n * 3;
  return y;
}

// -- written and never read at all -------------------------------------------

int never_read(int n) {
  int unused = n + 1;   // DEAD
  return 0;
}

// -- dead on every branch ----------------------------------------------------

int dead_on_all_paths(int c) {
  int x;
  x = 1;           // DEAD: neither branch reads it
  if (c) {
    return 2;
  }
  return 3;
}

// -- dead at the end of an inner scope ---------------------------------------
//
// Only detectable because the frontend emits `exit_scope`: nothing else says
// the variable stops being readable at the closing brace.

int dead_at_scope_end(int n) {
  int total = n;
  {
    int scratch;
    scratch = n * 2;   // DEAD: the block ends here
  }
  return total;
}

// -- the last write before returning something else --------------------------

int clobbered_before_return(int n) {
  int r = sink(n);   // DEAD: overwritten below before any read.
                     // The call still happens — only the stored value is dead.
  r = n;             // DEAD: nothing reads r afterwards
  return 0;
}
