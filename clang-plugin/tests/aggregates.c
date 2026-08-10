// Constructs that ordinary C uses everywhere and that the frontend refused
// until they were measured against real code: string literals, aggregate
// initializers, `static` locals, and the comma operator.
//
// Each one mattered for the same reason. Lowering is all-or-nothing per
// procedure, so a single unmodelled construct removes the *whole* function
// from every analysis — silently, because a bodiless `declare` is a legitimate
// thing for a module to contain. A logging call was enough to hide a function
// from the checkers entirely.

extern int puts(const char *);
extern int printf(const char *, ...);
extern unsigned long strlen(const char *);

struct Point { int x; int y; };
struct Segment { struct Point from; int tag; };

// -- string literals --------------------------------------------------------
//
// A literal is an array lvalue in static storage, so it denotes its own
// address and array-to-pointer decay is the identity on it.

void logs(void) { puts("hello"); }

const char *literal(void) { return "hello"; }

int through_a_call(void) { return (int)strlen("hi"); }

void formatted(int n) { printf("%d\n", n); }

// -- `static` locals --------------------------------------------------------
//
// A global that happens to be named inside a procedure. It is initialized
// once, not on entry, so the body must contain no initializing store — and the
// name is qualified because two procedures may each declare `counter`.

int counting(void) {
  static int counter = 0;
  counter++;
  return counter;
}

int also_counting(void) {
  static int counter = 7;
  return counter;
}

// -- aggregate initializers -------------------------------------------------
//
// `{1, 2}` is not a value the IR can denote, so it becomes a store per member
// through `Lfield`/`Lindex` — the same addressing an ordinary assignment uses,
// which keeps field identity intact.

int positional(void) {
  struct Point p = {1, 2};
  return p.x + p.y;
}

// Designated initializers arrive in declaration order in Clang's semantic
// form, so `.y` before `.x` still stores x first.
int designated(void) {
  struct Point p = {.y = 5, .x = 3};
  return p.x + p.y;
}

int nested(void) {
  struct Segment s = {{1, 2}, 9};
  return s.from.x + s.tag;
}

// C zero-fills what the list leaves out. Saying so explicitly is what stops a
// later checker treating the untouched members as uninitialized.
int partial_array(void) {
  int values[4] = {1, 2};
  return values[0] + values[3];
}

int zero_fill(void) {
  struct Point p = {0};
  return p.y;
}

char *static_array(void) {
  static char buf[8] = "hi";
  return buf;
}

// -- the comma operator -----------------------------------------------------
//
// Both sides always run, so unlike `&&` this needs no control flow.

int comma(int a) { return (a = a + 1, a); }

// -- enum constants ---------------------------------------------------------
//
// Clang leaves an enumerator as a bare `DeclRefExpr` — it is already an rvalue,
// so there is no `LValueToRValue` cast to hang the lowering off. Without a case
// for it, every procedure mentioning a token kind or a state name is refused.

enum Kind { KIND_NONE = 0, KIND_LEAF = 3, KIND_NODE = 7 };

int classify(int n) { return n > 0 ? KIND_LEAF : KIND_NONE; }

// -- `__func__` -------------------------------------------------------------
//
// A string literal in static storage like any other. It appears in exactly the
// assertion and logging macros that needed string literals in the first place.

const char *whoami(void) { return __func__; }

// -- compound literals ------------------------------------------------------
//
// An initializer list with no variable of its own, so it needs a synthetic
// local — which is also what gives it an address.

int compound(void) {
  struct Point p = *(struct Point *)&(struct Point){4, 6};
  return p.x + p.y;
}
