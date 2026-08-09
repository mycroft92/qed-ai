// Block scopes and lifetimes as C++ presents them.
//
// The companion to `scopes.c`. C++ adds references (which alias without a
// visible address-of), member assignment through `this`, and lambdas that
// capture — each of which is a way for a store to be live that a naive
// liveness reading would miss.

int sink(int);
void use_ptr(int *);

struct Counter {
  int count;
  int spare;

  // A store to a member through `this` is a store through a pointer, and must
  // never be reported as dead.
  void bump(int by) {
    int local = by;
    count = count + local;
    local = 0; // dead: nothing reads local afterwards
  }

  int total() const { return count + spare; }
};

// -- a reference aliases without an explicit address-of -----------------------

int through_reference(int n) {
  int x = n;
  int &alias = x;
  alias = n + 1; // writes x through the reference
  return x;      // so the store above is live
}

// -- a reference parameter escapes ------------------------------------------

void writes_through_ref(int &out) {
  out = 7; // live: the caller can see it
}

int passes_by_reference(int n) {
  int x = n;
  writes_through_ref(x);
  return x;
}

// -- inner block, dead at the closing brace ---------------------------------

int inner_block(int n) {
  int total = n;
  {
    int scratch = n * 2;
    scratch = n * 3; // dead
  }
  return total;
}

// -- a lambda capturing by value reads at the capture point ------------------

int captured_by_value(int n) {
  int seed = n;
  auto f = [seed](int k) { return seed + k; };
  return f(1);
}

// -- a lambda capturing by reference keeps the variable live -----------------

int captured_by_reference(int n) {
  int acc = 0;
  auto add = [&acc](int k) { acc = acc + k; };
  add(n);
  return acc;
}

// -- a member call keeps the object live ------------------------------------
//
// Local objects need `CXXConstructExpr`, which the plugin does not lower yet;
// those cases live in `cxx_unsupported.cpp` until object lifetime lands. Here
// the object arrives as a reference instead, which needs no constructor.

int uses_member(Counter &c, int n) {
  c.count = n;
  c.spare = 0;
  c.bump(2);
  return c.total();
}

// -- a store through an object reference is not a plain dead store -----------

int writes_member(Counter &c, int n) {
  c.count = n; // a store through `&c`, not to a local
  return 0;
}
