struct Node { int value; struct Node *next; };

int deref(int *p) { return *p; }

int elem(int xs[4], int i) { return xs[i]; }

void set_head(struct Node *n, int v) { n->value = v; }

int helper(int x);

int use_helper(int a) {
  int r = helper(a);
  return r + (int)sizeof(struct Node);
}

int via_pointer(int (*fp)(int), int a) { return fp(a); }

int do_loop(int n) {
  int i = 0;
  do { i++; } while (i < n);
  return i;
}
