// The same bug shapes reached through C++ dispatch and references.
//
// `intra_*` and `inter_*` are the same defect either side of a call boundary;
// for the dispatch cases the "call boundary" is a virtual one, where the callee
// is not even known statically. `safe_*` must never be reported.
//
// What the IR must preserve: `[virtual]` on calls whose target depends on the
// runtime type, the receiver passed as an explicit first argument, and the
// extra load that a reference costs.

struct Shape {
  int sides;
  virtual int area() { return 0; }
};

struct Square : Shape {
  int side;
  int area() { return side * side; }
};

struct Buffer {
  int data[4];
};

// -- null receiver -----------------------------------------------------------

int intra_null_receiver(void) {
  Shape *s = nullptr;
  return s->sides;
}

int call_area(Shape *s) {
  return s->area();          // virtual, on a receiver the callee never checks
}

int inter_null_receiver(void) {
  Shape *s = nullptr;
  return call_area(s);
}

// -- null through a reference ------------------------------------------------

int intra_reference_from_null(void) {
  int *p = nullptr;
  int &r = *p;
  return r + 1;
}

int bump(int &r) {
  return r + 1;
}

int inter_reference_from_null(void) {
  int *p = nullptr;
  return bump(*p);
}

// -- out of bounds through a member array ------------------------------------

int intra_member_array_overrun(Buffer *b) {
  return b->data[4];
}

int element_at(Buffer *b, int i) {
  return b->data[i];
}

int inter_member_array_overrun(Buffer *b) {
  return element_at(b, 4);
}

// -- correct -----------------------------------------------------------------

int safe_intra_guarded_receiver(Shape *s) {
  if (s == nullptr) { return 0; }
  return s->area();
}

int area_after_check(Shape *s) {
  if (s == nullptr) { return 0; }
  return s->area();
}

int safe_inter_guarded_receiver(Shape *s) {
  return area_after_check(s);
}

// A qualified call names its target statically, so it is not virtual dispatch
// and a devirtualising checker must not treat it as such.
int safe_intra_qualified_call(Square *sq) {
  if (sq == nullptr) { return 0; }
  return sq->Shape::area();
}
