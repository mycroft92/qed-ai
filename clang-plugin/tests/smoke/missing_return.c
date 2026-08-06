// Falling off the end of a value-returning function.
//
// The lowering already marks these: a non-void procedure whose entry falls
// through terminates in `unreachable`, so the bug site is *in the IR* rather
// than something a checker has to infer. That makes this the one family in the
// suite a checker could report today.
//
// `inter_*` variants are the same defect where the missing return is in a
// callee whose result the caller then uses. `safe_*` must never be reported.

// -- no return at all --------------------------------------------------------

int intra_no_return(int a) {
  int b = a + 1;
  (void)b;
}

int falls_off_the_end(int a) {
  int b = a + 1;
  (void)b;
}

int inter_no_return(int a) {
  return falls_off_the_end(a) + 1;
}

// -- return on one branch only -----------------------------------------------

int intra_one_branch_returns(int a) {
  if (a > 0) { return 1; }
}

int returns_only_when_positive(int a) {
  if (a > 0) { return 1; }
}

int inter_one_branch_returns(int a) {
  return returns_only_when_positive(a);
}

// -- return only inside a loop that may not run ------------------------------

int intra_return_in_loop_only(int n) {
  for (int i = 0; i < n; i++) {
    if (i == 3) { return i; }
  }
}

int find_three(int n) {
  for (int i = 0; i < n; i++) {
    if (i == 3) { return i; }
  }
}

int inter_return_in_loop_only(int n) {
  return find_three(n);
}

// -- return after a switch with no default -----------------------------------

int intra_switch_without_default(int a) {
  switch (a) {
    case 0: return 10;
    case 1: return 20;
  }
}

// -- correct -----------------------------------------------------------------

int safe_all_paths_return(int a) {
  if (a > 0) { return 1; }
  return 0;
}

void safe_void_falls_through(int a) {
  (void)a;
}
