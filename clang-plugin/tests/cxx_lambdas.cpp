// C++ lambdas, lowered to the IR's first-class closure form.
//
// A lambda becomes `closure <call operator>(<bindings>)`, and calling one is an
// indirect call through the closure value. The closure class Clang models it
// with is *not* what reaches the IR: the structural lowering needs object
// construction and throws away the fact that the thing is a closure, which is
// exactly what a checker reasoning about captured lifetimes needs.

int no_captures(int x) {
  auto f = [](int a) { return a + 1; };
  return f(x);
}

int capture_by_value(int seed) {
  auto f = [seed](int a) { return a + seed; };
  return f(1);
}

// The capture holds an address, so a use costs one extra load and a write
// through it is visible to the caller.
int capture_by_reference(int seed) {
  int total = 0;
  auto f = [&total](int a) { total = total + a; return total; };
  f(seed);
  return total;
}

int mixed_captures(int a, int b) {
  int sum = 0;
  auto f = [a, &sum](int x) { sum = sum + a + x; return sum; };
  f(b);
  f(b);
  return sum;
}

struct Box {
  int value;

  // `[this]` binds the *enclosing* receiver, not the closure object.
  int scaled(int k) {
    auto f = [this, k](int x) { return value * k + x; };
    return f(1);
  }
};

// A lambda declared inside another lambda's body.
int nested(int seed) {
  auto outer = [seed](int a) {
    auto inner = [a](int b) { return a + b; };
    return inner(seed);
  };
  return outer(2);
}

// Discarding a closure's result must not make the call look `void`.
int discarded_result(int n) {
  int total = 0;
  auto bump = [&total](int a) { total = total + a; return total; };
  bump(n);
  return total;
}
