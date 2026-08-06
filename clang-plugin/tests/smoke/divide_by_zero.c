// Division and remainder by zero.
//
// `intra_*` and `inter_*` are the same defect either side of a call boundary.
// `safe_*` must never be reported — the guarded cases are what separate a good
// checker from a noisy one.
//
// What the IR must preserve: the divisor expression of every `/` and `%`, and
// the `prune`s that constrain it. An interval domain decides most of these.

// -- literal zero divisor ----------------------------------------------------

int intra_divide_by_literal_zero(int a) {
  return a / 0;
}

int divide(int a, int d) {
  return a / d;
}

int inter_divide_by_literal_zero(int a) {
  return divide(a, 0);
}

// -- remainder ---------------------------------------------------------------

int intra_modulo_by_zero(int a) {
  return a % 0;
}

int modulo(int a, int d) {
  return a % d;
}

int inter_modulo_by_zero(int a) {
  return modulo(a, 0);
}

// -- the divisor is a variable that holds zero -------------------------------

int intra_divide_by_zeroed_variable(int a) {
  int d = 0;
  return a / d;
}

int inter_divide_by_zeroed_variable(int a) {
  int d = 0;
  return divide(a, d);
}

// -- unconstrained divisor: reportable only as a *possible* division by zero -

int intra_divide_by_parameter(int a, int d) {
  return a / d;
}

int inter_divide_by_parameter(int a, int d) {
  return divide(a, d);
}

// -- the guard is on the wrong side, so the bug survives it ------------------

int intra_wrongly_guarded(int a, int d) {
  if (d != 0) { return 0; }
  return a / d;
}

int inter_wrongly_guarded(int a, int d) {
  if (d != 0) { return 0; }
  return divide(a, d);
}

// -- the divisor reaches zero on the last iteration --------------------------

int intra_divide_by_loop_variable(int a, int n) {
  int total = 0;
  for (int i = n; i >= 0; i--) {
    total += a / i;
  }
  return total;
}

// -- correct: the check dominates the division -------------------------------

int safe_intra_guarded(int a, int d) {
  if (d == 0) { return 0; }
  return a / d;
}

int divide_after_check(int a, int d) {
  if (d == 0) { return 0; }
  return a / d;
}

int safe_inter_guarded(int a, int d) {
  return divide_after_check(a, d);
}
