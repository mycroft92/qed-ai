//===- TypeLowering.h - Clang QualType to QED textual types ---------------===//

#ifndef QED_TYPELOWERING_H
#define QED_TYPELOWERING_H

#include "clang/AST/ASTContext.h"
#include "clang/AST/Type.h"

#include <string>

namespace qed {

/// Renders Clang types as QED textual types, and names the record types it
/// encounters so the module's `type` declarations agree with its uses.
class TypeLowering {
public:
  explicit TypeLowering(clang::ASTContext &Ctx) : Ctx(Ctx) {}

  /// The textual type for `QT`, or an empty string if it cannot be
  /// represented. Callers must treat an empty result as "give up on this
  /// procedure" rather than substituting a guess.
  std::string lower(clang::QualType QT);

  /// The name a record declaration is known by in the IR. Anonymous records
  /// get a stable synthetic name derived from their location.
  std::string recordName(const clang::RecordDecl *RD);

private:
  clang::ASTContext &Ctx;
};

} // namespace qed

#endif // QED_TYPELOWERING_H
