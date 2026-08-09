// `goto` and the scopes it leaves.
//
// The cleanup ladder is the dominant error-handling idiom in embedded and
// kernel C, and it is the shape that exposed the frontend's scope handling:
// leaving a block by `goto` ends the lifetime of everything declared in it,
// exactly as `break`, `continue` and `return` do, and the IR has to say so.
//
// `goto` also produces control flow no structured construct can: jumping into
// a loop body gives an irreducible CFG, with two entries to one cycle.

void free_it(void *);
void *acquire(void);

// -- the cleanup ladder ------------------------------------------------------
//
// Both `goto err_b` edges leave the inner block, so both must end `b`.

int cleanup_ladder(int n) {
  void *a = acquire();
  if (!a) goto err_a;
  {
    void *b = acquire();
    if (!b) goto err_b;
    if (n < 0) goto err_b;
    free_it(b);
  }
  free_it(a);
  return 0;

err_b:
  free_it(a);
  return -2;
err_a:
  return -1;
}

// -- a goto that leaves nothing ----------------------------------------------
//
// The label is at the same depth as the jump, so nothing unwinds.

int retry_loop(int n) {
  int tries = 0;
retry:
  tries = tries + 1;
  if (tries < n) goto retry;
  return tries;
}

// -- out of two nested blocks at once ----------------------------------------

int two_levels(int n) {
  int outer = n;
  {
    int mid = n * 2;
    {
      int inner = n * 3;
      if (inner > 100) goto done;
      outer = outer + inner + mid;
    }
  }
done:
  return outer;
}

// -- into a loop body: an irreducible CFG ------------------------------------

int irreducible(int n) {
  int i = 0;
  if (n > 5) goto middle;
  while (i < n) {
    i = i + 1;
  middle:
    i = i + 2;
  }
  return i;
}
