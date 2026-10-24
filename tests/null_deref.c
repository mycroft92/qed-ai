// Null dereference, within a procedure and across one.
//
// The interprocedural case is the point: neither `get_default` nor
// `read_default` is wrong on its own, and the bug exists only in their
// composition. That is the class of defect summaries exist to catch.
//
// Expected: three null-dereference findings — `deref_local_null`,
// `read_default`, and `null_on_one_path`. The other two must stay silent.
//
// The third used to be a near-miss. The checker that first read this file
// reported only what was null on *every* path, and called anything less a
// maybe not worth a reader's time. The heap checker reports paths, and the path
// through `c` really exists: it is a bug on that path, which is what the
// finding says.
//
//   ./scripts/run.sh null_deref --checkers heap

int *maybe_allocate(void);

// -- a null that never leaves the procedure ----------------------------------

int deref_local_null(void) {
  int *p = 0;
  return *p;          // REPORTED: p is null on every path
}

// -- null arriving from a callee ---------------------------------------------

int *get_default(void) {
  return 0;           // always returns null; recorded in its summary
}

int read_default(void) {
  int *p = get_default();
  return *p;          // REPORTED: only visible with get_default's summary
}

// -- a callee that does not always return null -------------------------------

int read_maybe(void) {
  int *p = maybe_allocate();
  return *p;          // not reported: "may be null" is not "is null"
}

// -- reassigned before the dereference ----------------------------------------

int reassigned_first(void) {
  int *p = 0;
  p = maybe_allocate();
  return *p;          // not reported: the null was overwritten
}

// -- null on one branch only --------------------------------------------------

int null_on_one_path(int c) {
  int *p;
  if (c) {
    p = 0;
  } else {
    p = maybe_allocate();
  }
  return *p;          // REPORTED: null on the path where `c` is set
}
