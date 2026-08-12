// Globals declared more than once in a unit.
//
// A global declared in a header and defined in the unit that includes it is
// two `VarDecl`s for one object, and both are children of the translation
// unit. Emitting per declaration wrote `global @x` twice, which is ill-formed
// IR — and a unit that does not parse is invisible to every checker while the
// run still exits 0. It cost the whole `sds` corpus until 2026-08-12.
//
// The header case is inlined here rather than included, because the fixtures
// are compiled without an include path.

// The shape a header gives you: a declaration, then the definition.
extern const char *tag;
const char *tag = "t";

// The reverse order, which C also allows.
int counter = 0;
extern int counter;

// A tentative definition repeated, which is legal C and yields several
// `VarDecl`s for one object.
int retries;
int retries;

int bump(void) {
  counter = counter + 1;
  return counter;
}
