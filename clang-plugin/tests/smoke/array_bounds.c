// Out-of-bounds array access.
//
// `intra_*` and `inter_*` are the same defect either side of a call boundary.
// `safe_*` cases must never be reported.
//
// What the IR must preserve: the declared array length (it is in the type) and
// the index expression reaching each `Lindex`.

// -- constant index past the end ---------------------------------------------

int intra_const_past_end(void) {
  int xs[4];
  xs[0] = 1;
  return xs[4];
}

int read_at(int *xs, int i) {
  return xs[i];
}

int inter_const_past_end(void) {
  int xs[4];
  xs[0] = 1;
  return read_at(xs, 4);
}

// -- negative index ----------------------------------------------------------

int intra_negative_index(void) {
  int xs[4];
  return xs[-1];
}

int inter_negative_index(void) {
  int xs[4];
  return read_at(xs, -1);
}

// -- off-by-one loop bound ---------------------------------------------------

int intra_off_by_one_loop(void) {
  int xs[8];
  int total = 0;
  for (int i = 0; i <= 8; i++) {   // `<=` should be `<`
    total += xs[i];
  }
  return total;
}

int sum_first_n(int *xs, int n) {
  int total = 0;
  for (int i = 0; i <= n; i++) {   // same `<=` bug, now in the callee
    total += xs[i];
  }
  return total;
}

int inter_off_by_one_loop(void) {
  int xs[8];
  return sum_first_n(xs, 8);
}

// -- correct loops -----------------------------------------------------------

int safe_intra_in_bounds_loop(void) {
  int xs[8];
  int total = 0;
  for (int i = 0; i < 8; i++) {
    total += xs[i];
  }
  return total;
}

int sum_below_n(int *xs, int n) {
  int total = 0;
  for (int i = 0; i < n; i++) {
    total += xs[i];
  }
  return total;
}

int safe_inter_in_bounds_loop(void) {
  int xs[8];
  return sum_below_n(xs, 8);
}

// -- the bound comes from a parameter, so only a relational domain decides ----

int intra_unchecked_index(int i) {
  int xs[4];
  return xs[i];
}

int inter_unchecked_index(int i) {
  int xs[4];
  return read_at(xs, i);
}

// -- out-of-bounds write -----------------------------------------------------

int intra_write_past_end(int n) {
  int xs[2];
  xs[n] = 1;
  return xs[0];
}

void write_at(int *xs, int i, int value) {
  xs[i] = value;
}

int inter_write_past_end(int n) {
  int xs[2];
  write_at(xs, n, 1);
  return xs[0];
}
