//===- TypeLowering.h - Clang QualType to QED textual types ---------------===//

#ifndef QED_TYPELOWERING_H
#define QED_TYPELOWERING_H

#include "clang/AST/ASTContext.h"
#include "clang/AST/Mangle.h"
#include "clang/AST/Type.h"

#include <memory>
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

  /// The IR procedure name for `FD`: `name` in C, `Class::name<mangled>` in
  /// C++. The mangling is what distinguishes overloads, so identity has to
  /// include it wherever the language allows two procedures to share a name.
  std::string procName(const clang::FunctionDecl *FD);

  /// The record a method belongs to, or an empty string for a free function.
  std::string methodClass(const clang::FunctionDecl *FD);

  /// Complete record definitions named since the last call.
  ///
  /// The module emitter walks the *main file's* declarations, which is right
  /// for procedures — nobody wants every inline function in every header
  /// lowered — but wrong for types: a `struct` declared in a header and used
  /// by the code here is a type the checkers need. Draining this after the
  /// walk declares exactly the types the module actually refers to.
  std::vector<const clang::RecordDecl *> takeNamedRecords() {
    return std::move(Named);
  }

private:
  clang::ASTContext &Ctx;
  std::unique_ptr<clang::MangleContext> Mangler;
  std::vector<const clang::RecordDecl *> Named;
};

} // namespace qed

#endif // QED_TYPELOWERING_H
