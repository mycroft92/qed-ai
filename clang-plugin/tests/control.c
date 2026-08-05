int classify(int a, int b) {
  int r;
  switch (a) {
    case 0:
      r = 10;
      break;
    case 1:
    case 2:
      r = 20;
      break;
    default:
      r = b;
  }
  return r;
}

int guarded(int *p, int n) {
  if (p != 0 && n > 0) { return *p; }
  return -1;
}

int either(int a, int b) { return a || b; }

int pick(int a) { return a > 0 ? a : -a; }

int with_goto(int n) {
  int i = 0;
again:
  i = i + 1;
  if (i < n) goto again;
  return i;
}

int skip_evens(int n) {
  int total = 0;
  for (int i = 0; i < n; i++) {
    if (i % 2 == 0) continue;
    if (i > 100) break;
    total += i;
  }
  return total;
}

int forever(int n) {
  int i = 0;
  for (;;) {
    if (i >= n) break;
    i++;
  }
  return i;
}
