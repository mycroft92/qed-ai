// Constructs the lowering does not model yet. Each function should come out as
// a bodiless `declare`, never as a body with a hole in it.

union Overlay { int i; float f; };

int read_union(union Overlay *u) { return u->i; }

int comma(int a) { return (a = a + 1, a); }

int gnu_elvis(int a) { return a ?: 1; }

int variadic(int n, ...);

int variadic(int n, ...) { return n; }

int fine(int a) { return a + 1; }
