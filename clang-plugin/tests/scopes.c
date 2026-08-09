// Block scopes, lifetimes, and the stores that die at a scope boundary.
//
// This fixture exists for the liveness checker, and through it for every
// checker that will read `Metadata`. The interesting lines are the ones where
// a variable's *scope* — not a later assignment — is what ends its life.

int sink(int);
void use_ptr(int *);

// -- a store in an inner block, dead at the closing brace ---------------------

int inner_block_dead_store(int n) {
  int total = n;
  {
    int scratch = n * 2;
    scratch = n * 3; // dead: nothing reads scratch after this
  }
  return total;
}

// -- the same name in two sibling blocks -------------------------------------
//
// Without a scope-end marker the two `tmp`s are indistinguishable, and the
// read in the second block can be mistaken for a read of the first.

int sibling_blocks(int n) {
  {
    int tmp = n; // dead: this tmp is never read
  }
  {
    int tmp = n + 1;
    return tmp;
  }
}

// -- a live store in an inner block ------------------------------------------

int inner_block_live_store(int n) {
  int total = 0;
  {
    int scratch = n * 2;
    total = scratch;
  }
  return total;
}

// -- a loop body scope, re-entered ------------------------------------------

int loop_body_scope(int n) {
  int sum = 0;
  for (int i = 0; i < n; i++) {
    int step = i * 2;
    sum += step;
  }
  return sum;
}

// -- shadowing -------------------------------------------------------------

int shadowed(int n) {
  int x = n;
  {
    int x = n + 1; // shadows the outer x
    sink(x);
  }
  return x; // reads the outer x, which is therefore live
}

// -- early return leaves a scope without falling off the end -----------------

int early_return(int n) {
  int a = n;
  if (n > 0) {
    int b = a * 2;
    return b;
  }
  int c = a * 3; // dead only on the path that gets here and returns 0
  (void)c;
  return 0;
}

// -- an address-taken local is never a dead store ----------------------------

int address_taken(int n) {
  int x = n;
  use_ptr(&x);
  x = n + 1; // NOT dead: use_ptr may have kept the pointer
  return 0;
}
