// Constructs the lowering does not model yet. Each function should come out as
// a bodiless `declare` with a note, never as a body with a hole in it.

int short_circuit(int a, int b) { return a && b; }

int ternary(int a) { return a ? 1 : 0; }

int with_switch(int a) {
  switch (a) { case 1: return 1; default: return 0; }
}

int fine(int a) { return a + 1; }
