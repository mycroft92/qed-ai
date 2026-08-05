// C++ constructs the lowering does not model yet.

struct Owner {
  int *p;
  Owner() : p(nullptr) {}      // constructors
  ~Owner() { delete p; }       // destructors and `delete`
};

int allocate() { int *p = new int(1); return *p; }

template <typename T> T identity(T x) { return x; }

int use_template(int a) { return identity(a); }

int lambda(int a) { return [a] { return a; }(); }

int fine(int a) { return a + 1; }
