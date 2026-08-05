struct Point { int x; int y; };

int origin_x;

int max(int a, int b) {
  int best;
  if (a > b) { best = a; } else { best = b; }
  return best;
}

int sum_to(int n) {
  int total = 0;
  for (int i = 0; i < n; i++) {
    total += i;
  }
  return total;
}

int norm1(struct Point *p) {
  return p->x + p->y - origin_x;
}

int countdown(int n) {
  while (n > 0) { n = n - 1; }
  return n;
}
