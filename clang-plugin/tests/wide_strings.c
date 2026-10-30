// A wide string literal used to abort the whole translation unit: Clang's
// StringLiteral::getString asserts that the literal is narrow, and an assertion
// in a plugin is not a refused procedure. The Juliet suite lost 300 test cases
// to it. The literal is storage identity to the analyzer; its width is not
// something it computes with.
#include <stddef.h>

int wide_literal(void) {
  const wchar_t *w = L"wide é";
  const char *n = "narrow";
  return w != NULL && n != NULL;
}
