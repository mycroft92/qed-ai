//===- TextIR.h - buffers for emitting QED textual IR ---------------------===//
//
// Small helpers for building textual IR. Nothing here knows anything about
// Clang: this is pure formatting, kept separate so the lowering code reads as
// lowering rather than as string plumbing.
//
//===----------------------------------------------------------------------===//

#ifndef QED_TEXTIR_H
#define QED_TEXTIR_H

#include <string>
#include <utility>
#include <vector>

namespace qed {

/// One basic block, accumulated as text.
struct NodeBuf {
  std::string Label;
  /// `start`, `prune`, `join`, ... Empty means the default (`stmt`).
  std::string Kind;
  /// `!line:col`, or empty when unknown.
  std::string Loc;
  std::vector<std::string> Instrs;
  /// The terminator, without indentation. Always set before emission.
  std::string Terminator = "unreachable";
  std::vector<std::string> Unwind;

  explicit NodeBuf(std::string Label) : Label(std::move(Label)) {}
};

/// Quote a string the way the textual IR expects.
std::string quote(const std::string &Text);

/// `!line:col`, or an empty string when the location is unknown.
std::string locSuffix(unsigned Line, unsigned Col);

} // namespace qed

#endif // QED_TEXTIR_H
