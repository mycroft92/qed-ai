struct Shape {
  int tag;
  virtual int area() { return 0; }
  int doubled() { return area() * 2; }
};

struct Square : Shape {
  int side;
  int area() { return side * side; }
};

int total(Shape *s) { return s->area() + s->doubled(); }

int bump(int &r) { r = r + 1; return r; }

int use_ref(int n) {
  int &alias = n;
  alias = alias + 5;
  return bump(n);
}

int overload(int a) { return a; }
int overload(int a, int b) { return a + b; }
