// Use after free, and double free.
//
// `intra_*` keeps the defect inside one procedure; `inter_*` is the same defect
// split across a call boundary. `safe_*` must never be reported.
//
// What the IR must preserve: the `free` call, the value passed to it, and every
// later `load`/`store` reaching the same value. A heap domain marks the address
// `Invalid(FreedAt(loc))` and reports any later access.

void *malloc(unsigned long size);
void free(void *p);

// -- read after free ---------------------------------------------------------

int intra_read_after_free(void) {
  int *p = (int *)malloc(4);
  *p = 1;
  free(p);
  return *p;
}

void release(int *p) {
  free(p);
}

int inter_read_after_free(void) {
  int *p = (int *)malloc(4);
  *p = 1;
  release(p);              // the free happens in the callee
  return *p;
}

// -- write after free --------------------------------------------------------

int intra_write_after_free(void) {
  int *p = (int *)malloc(4);
  free(p);
  *p = 2;
  return 0;
}

int store_through(int *p) {
  *p = 2;
  return 0;
}

int inter_write_after_free(void) {
  int *p = (int *)malloc(4);
  free(p);
  return store_through(p); // the use happens in the callee
}

// -- double free -------------------------------------------------------------

int intra_double_free(void) {
  int *p = (int *)malloc(4);
  free(p);
  free(p);
  return 0;
}

int inter_double_free(void) {
  int *p = (int *)malloc(4);
  release(p);
  release(p);
  return 0;
}

// -- freed on one path only, used unconditionally ----------------------------

int intra_conditional_free(int flag) {
  int *p = (int *)malloc(4);
  if (flag) { free(p); }
  return *p;
}

void release_when(int *p, int flag) {
  if (flag) { free(p); }
}

int inter_conditional_free(int flag) {
  int *p = (int *)malloc(4);
  release_when(p, flag);
  return *p;
}

// -- an alias makes the freed address reachable under a second name ----------

int intra_free_through_alias(void) {
  int *p = (int *)malloc(4);
  int *q = p;
  free(q);
  return *p;
}

// -- correct: nothing touches the memory after the free ----------------------

int safe_intra_use_before_free(void) {
  int *p = (int *)malloc(4);
  *p = 3;
  int value = *p;
  free(p);
  return value;
}

int read_through(int *p) {
  return *p;
}

int safe_inter_use_before_free(void) {
  int *p = (int *)malloc(4);
  *p = 3;
  int value = read_through(p);
  free(p);
  return value;
}
