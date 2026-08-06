// Null pointer dereference.
//
// Every defect appears twice: `intra_*` keeps it inside one procedure, `inter_*`
// splits the same defect across a call boundary. The pair is the point — the
// intra case needs only a domain and a fixpoint, the inter case additionally
// needs a callee summary, so together they say exactly which machinery a
// checker is exercising. `safe_*` cases must never be reported.
//
// What the IR must preserve: which `load` reads through which value, and the
// `prune` that decides whether a guarded path is taken.

void *malloc(unsigned long size);

struct Holder { int *inner; };

// -- unconditional null ------------------------------------------------------

int intra_literal_null(void) {
  int *p = 0;
  return *p;
}

int *null_source(void) {
  return 0;
}

int inter_literal_null(void) {
  int *p = null_source();
  return *p;
}

// -- null on one path only ---------------------------------------------------

int intra_null_on_one_path(int flag) {
  int *p = 0;
  int local = 7;
  if (flag) { p = &local; }
  return *p;
}

int *null_when_zero(int flag) {
  if (flag) { return (int *)malloc(4); }
  return 0;
}

int inter_null_on_one_path(int flag) {
  int *p = null_when_zero(flag);
  return *p;
}

// -- guarded: the check dominates the dereference, so neither is a bug -------

int safe_intra_guarded(int *p) {
  if (p == 0) { return -1; }
  return *p;
}

int deref_after_check(int *p) {
  if (p == 0) { return -1; }
  return *p;
}

int safe_inter_guarded(int *p) {
  return deref_after_check(p);
}

// -- null reached through a field --------------------------------------------

int intra_null_field(void) {
  struct Holder h;
  h.inner = 0;
  return *h.inner;
}

int deref_field(struct Holder *h) {
  return *h->inner;
}

int inter_null_field(void) {
  struct Holder h;
  h.inner = 0;
  return deref_field(&h);
}

// -- null passed as an argument ----------------------------------------------

int deref_argument(int *p) {
  return *p;
}

int inter_null_argument(void) {
  return deref_argument(0);
}

int safe_inter_nonnull_argument(void) {
  int local = 3;
  return deref_argument(&local);
}
