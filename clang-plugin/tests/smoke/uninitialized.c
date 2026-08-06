// Reads of variables that no path has written.
//
// `intra_*` reads an uninitialised local in the procedure that declared it;
// `inter_*` passes its address to a callee that does not write it, so the same
// defect now needs the callee's summary. `safe_*` must never be reported.
//
// What the IR must preserve: `var_begin` marks where storage comes into scope
// with nothing in it, and every `store` to that variable. A read with no
// dominating store is the bug.

struct Pair { int a; int b; };

// -- read before any write ---------------------------------------------------

int intra_read_before_write(void) {
  int x;
  return x;
}

int read_through(int *p) {
  return *p;
}

int inter_read_before_write(void) {
  int x;
  return read_through(&x);
}

// -- written on one branch only ----------------------------------------------

int intra_written_on_one_branch(int flag) {
  int x;
  if (flag) { x = 1; }
  return x;
}

void write_when(int *p, int flag) {
  if (flag) { *p = 1; }
}

int inter_written_on_one_branch(int flag) {
  int x;
  write_when(&x, flag);
  return x;
}

// -- written only inside a loop that may run zero times ----------------------

int intra_written_in_loop_only(int n) {
  int x;
  for (int i = 0; i < n; i++) { x = i; }
  return x;
}

void write_n_times(int *p, int n) {
  for (int i = 0; i < n; i++) { *p = i; }
}

int inter_written_in_loop_only(int n) {
  int x;
  write_n_times(&x, n);
  return x;
}

// -- a partially initialised aggregate ---------------------------------------

int intra_partial_struct(void) {
  struct Pair p;
  p.a = 1;
  return p.a + p.b;        // `b` was never written
}

int sum_pair(struct Pair *p) {
  return p->a + p->b;
}

int inter_partial_struct(void) {
  struct Pair p;
  p.a = 1;
  return sum_pair(&p);
}

// -- correct -----------------------------------------------------------------

int safe_intra_all_branches_write(int flag) {
  int x;
  if (flag) { x = 1; } else { x = 2; }
  return x;
}

void write_always(int *p) {
  *p = 1;
}

int safe_inter_callee_writes(void) {
  int x;
  write_always(&x);
  return x;
}
