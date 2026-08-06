// Leaked allocations.
//
// `intra_*` allocates and leaks in one procedure; `inter_*` splits the
// allocation and the leak across a call boundary. `safe_*` must never be
// reported — including the two cases where ownership legitimately escapes,
// which are what stop a leak checker from being useless.
//
// What the IR must preserve: the allocation site, and the fact that no path to
// the procedure's exit passes the address to `free` or lets it escape. The
// `exit_scope` metadata says where a local stops being reachable.

void *malloc(unsigned long size);
void free(void *p);

// -- leaked on every path ----------------------------------------------------

int intra_leak_always(void) {
  int *p = (int *)malloc(4);
  *p = 1;
  return 0;
}

int *allocate(void) {
  return (int *)malloc(4);
}

int inter_leak_always(void) {
  int *p = allocate();     // the allocation happens in the callee
  *p = 1;
  return 0;
}

// -- leaked on the error path only -------------------------------------------

int intra_leak_on_error(int flag) {
  int *p = (int *)malloc(4);
  if (flag) { return -1; }
  free(p);
  return 0;
}

int inter_leak_on_error(int flag) {
  int *p = allocate();
  if (flag) { return -1; }
  free(p);
  return 0;
}

// -- the handle is overwritten before it can be freed ------------------------

int intra_leak_by_overwrite(void) {
  int *p = (int *)malloc(4);
  p = (int *)malloc(4);
  free(p);
  return 0;
}

int inter_leak_by_overwrite(void) {
  int *p = allocate();
  p = allocate();
  free(p);
  return 0;
}

// -- correct: freed on every path --------------------------------------------

int safe_intra_no_leak(int flag) {
  int *p = (int *)malloc(4);
  if (flag) {
    free(p);
    return -1;
  }
  free(p);
  return 0;
}

int safe_inter_no_leak(int flag) {
  int *p = allocate();
  if (flag) {
    free(p);
    return -1;
  }
  free(p);
  return 0;
}

// -- correct: ownership escapes, so the caller is responsible ----------------

int *safe_intra_ownership_returned(void) {
  return (int *)malloc(4);
}

void safe_inter_ownership_out_param(int **out) {
  *out = allocate();
}
