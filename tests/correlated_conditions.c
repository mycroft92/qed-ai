// Correlated conditions: the case that decides whether an uninitialized-read
// checker is usable.
//
// Two guards test the same value. The assignment happens under the first, the
// read under the second, so no execution ever reads `a` unassigned — but the
// CFG contains the path *¬(x==1) then (x==1)*, and a set-of-variables analysis
// has no way to record that the two conditions are the same value.
//
// This is the pattern that made GCC's `-Wmaybe-uninitialized` a warning many
// projects switch off. QED does not switch it off; it puts it in a different
// bucket and says which bucket a finding is in.
//
// Expected: one finding, and it must be the *maybe* one.
//
//   correlated_guard   -> maybe-uninitialized-read   (this is a false positive,
//                                                     and is labelled as one)
//   never_assigned     -> uninitialized-read         (a real defect)
//   assigned_on_both   -> silent
//
//   ./scripts/run.sh tests/correlated_conditions.c --checkers uninitialized
//
// Deciding the first case needs path conditions — build-order step 8 — which
// is why the honest answer today is a separate issue type rather than silence.
//
// The same case is pinned as textual IR, where it will not drift when the
// frontend changes how it lowers an `if`:
// `crates/qed-checkers/tests/uninitialized.rs::the_correlated_condition_case_lands_in_maybe`.

// -- the case: same guard twice ----------------------------------------------

int correlated_guard(int x) {
  int a;
  int y = 0;

  if (x == 1) {
    a = 5;
  }

  // ... other work in between, so the two guards are not adjacent
  y = y + 1;

  if (x == 1) {
    y = a + 5;   // no execution reaches here with `a` unassigned
  }

  return y;
}

// -- the contrast: genuinely unassigned on every path ------------------------

int never_assigned(int x) {
  int a;
  if (x == 1) {
    return 0;
  }
  return a + 5;  // nothing assigns `a`, ever
}

// -- the contrast: assigned on both sides ------------------------------------

int assigned_on_both(int x) {
  int a;
  if (x == 1) {
    a = 5;
  } else {
    a = 7;
  }
  return a + 5;
}
