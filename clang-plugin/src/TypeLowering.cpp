//===- TypeLowering.cpp ---------------------------------------------------===//

#include "TypeLowering.h"

#include "llvm/Support/Path.h"

#include "clang/AST/Decl.h"
#include "clang/AST/DeclCXX.h"
#include "clang/AST/Mangle.h"
#include "clang/Basic/SourceManager.h"

#include <string>

using namespace clang;

namespace qed {

/// Replace anything outside the IR's identifier alphabet. Operator names
/// (`operator()`, `operator[]`) and some manglings contain characters the
/// grammar does not admit; the mangled disambiguator keeps the result unique,
/// so a lossy but stable substitution is enough.
static std::string sanitize(llvm::StringRef Text) {
  std::string Out;
  Out.reserve(Text.size());
  for (char C : Text) {
    bool Ok = isalnum(static_cast<unsigned char>(C)) || C == '_' || C == '$';
    Out += Ok ? C : '_';
  }
  return Out;
}

std::string TypeLowering::recordName(const RecordDecl *RD) {
  if (!RD)
    return {};
  // Remember it. A type the code refers to belongs in the `Tenv` whether or
  // not it was *declared* in the main file — a struct from a header is still
  // the struct whose fields the checkers reason about. Recording it here
  // catches every route by which a type can be reached, because naming one is
  // unavoidable for anything that ends up in the IR.
  if (RD->isCompleteDefinition())
    Named.push_back(RD);
  if (const auto *TD = RD->getTypedefNameForAnonDecl())
    return TD->getName().str();
  if (!RD->getName().empty())
    return RD->getName().str();

  // A lambda's closure class is unnamed. Name it for where it was written,
  // which is also how it reads best in a report.
  if (const auto *CXX = dyn_cast<CXXRecordDecl>(RD); CXX && CXX->isLambda()) {
    auto Loc = Ctx.getSourceManager().getPresumedLoc(RD->getLocation());
    if (Loc.isValid())
      return "lambda_" + std::to_string(Loc.getLine()) + "_" +
             std::to_string(Loc.getColumn());
  }

  // Anonymous. Derive something stable from the location so two translation
  // units that include the same header agree.
  auto &SM = Ctx.getSourceManager();
  auto Loc = SM.getPresumedLoc(RD->getLocation());
  if (Loc.isInvalid())
    return {};
  std::string Name = "anon_";
  for (const char *P = Loc.getFilename(); P && *P; ++P)
    Name += (isalnum(static_cast<unsigned char>(*P)) ? *P : '_');
  Name += "_" + std::to_string(Loc.getLine());
  return Name;
}

std::string TypeLowering::methodClass(const FunctionDecl *FD) {
  const auto *Method = dyn_cast<CXXMethodDecl>(FD);
  return Method ? recordName(Method->getParent()) : std::string();
}

/// A word naming the translation unit, readable and unique.
///
/// Readable because design rule 3 says the textual IR is meant to be read, and
/// `helper@parse_c_3f2a91b4` tells you which file at a glance. Unique because
/// the basename alone does not distinguish `a/util.c` from `b/util.c`, so the
/// full path is hashed alongside it.
///
/// FNV-1a, pinned, for the same reason `qed-summaries` pins its hash: the name
/// ends up in a cache key that moves between machines, and Rust's
/// `DefaultHasher` is not stable across compilations.
static std::string unitTag(llvm::StringRef Path) {
  uint64_t Hash = 0xcbf29ce484222325ULL;
  for (char C : Path) {
    Hash ^= static_cast<unsigned char>(C);
    Hash *= 0x100000001b3ULL;
  }

  llvm::StringRef Base = llvm::sys::path::filename(Path);
  std::string Tag;
  for (char C : Base)
    Tag += (isalnum(static_cast<unsigned char>(C)) || C == '_') ? C : '_';
  if (Tag.empty() || !(isalpha(static_cast<unsigned char>(Tag[0])) || Tag[0] == '_'))
    Tag = "u_" + Tag;

  char Suffix[17];
  snprintf(Suffix, sizeof(Suffix), "%08x", static_cast<unsigned>(Hash >> 32));
  return Tag + "_" + Suffix;
}

/// Does this procedure belong to one translation unit?
///
/// A `static` function, or one in an anonymous namespace, is a *different*
/// procedure in every unit that compiles it. That matters far more now that
/// whole translation units are lowered including their headers: one
/// `static inline` in a shared header becomes one definition per including
/// unit, and without a qualifier they all claim the same name.
///
/// A non-static `inline` in a header is the **same** procedure under the ODR,
/// so it must *not* be qualified — it has to collapse to one definition.
///
/// Restricted to **free functions** on purpose. Clang reports a lambda's call
/// operator as internal too, because its closure class is local — but a lambda
/// written inside an `inline` header function is one entity across every unit
/// that includes it, so qualifying would wrongly split it. Methods of classes
/// in anonymous namespaces are a genuine gap here, and a narrower one: their
/// mangled name already carries the namespace.
static bool isInternalLinkage(const FunctionDecl *FD) {
  if (llvm::isa<CXXMethodDecl>(FD))
    return false;
  return FD->getFormalLinkage() == Linkage::Internal;
}

std::string TypeLowering::procName(const FunctionDecl *FD) {
  std::string Suffix;
  if (isInternalLinkage(FD)) {
    auto &SM = Ctx.getSourceManager();
    if (const auto *MainFile = SM.getFileEntryForID(SM.getMainFileID())) {
      llvm::StringRef Path = MainFile->tryGetRealPathName();
      if (!Path.empty())
        Suffix = "@" + unitTag(Path);
    }
  }

  std::string Name = FD->getNameAsString();
  if (!Ctx.getLangOpts().CPlusPlus)
    return Name + Suffix;

  std::string Class = methodClass(FD);
  std::string Qualified =
      Class.empty() ? sanitize(Name) : sanitize(Class) + "::" + sanitize(Name);

  if (!Mangler)
    Mangler.reset(ItaniumMangleContext::create(Ctx, Ctx.getDiagnostics()));
  if (!Mangler->shouldMangleDeclName(FD))
    return Qualified + Suffix; // `extern "C"`, `main`, and friends cannot be overloaded

  std::string Mangled;
  llvm::raw_string_ostream OS(Mangled);
  Mangler->mangleName(GlobalDecl(FD), OS);
  OS.flush();
  return Qualified + "<" + Mangled + ">" + Suffix;
}

std::string TypeLowering::lower(QualType QT) {
  if (QT.isNull())
    return {};
  QT = QT.getCanonicalType().getUnqualifiedType();

  if (QT->isVoidType())
    return "void";

  if (const auto *BT = QT->getAs<BuiltinType>()) {
    if (BT->getKind() == BuiltinType::Bool)
      return "bool";
    if (BT->isFloatingPoint()) {
      unsigned Bits = Ctx.getTypeSize(QT);
      if (Bits == 32)
        return "f32";
      if (Bits == 64)
        return "f64";
      return {}; // long double and friends are not modelled
    }
    if (BT->isInteger()) {
      unsigned Bits = Ctx.getIntWidth(QT);
      if (Bits != 8 && Bits != 16 && Bits != 32 && Bits != 64 && Bits != 128)
        return {};
      return (BT->isSignedInteger() ? "i" : "u") + std::to_string(Bits);
    }
    return {};
  }

  // A C++ reference is a pointer that the source promised not to be null.
  // The IR has no separate form for it, and inventing one would buy nothing
  // that an attribute on the value cannot express later.
  if (QT->isFunctionPointerType() || QT->isPointerType() ||
      QT->isReferenceType()) {
    std::string Pointee = lower(QT->getPointeeType());
    return Pointee.empty() ? std::string() : "*" + Pointee;
  }

  if (const auto *CAT = Ctx.getAsConstantArrayType(QT)) {
    std::string Elem = lower(CAT->getElementType());
    if (Elem.empty())
      return {};
    return "[" + std::to_string(CAT->getSize().getZExtValue()) + "]" + Elem;
  }
  if (const auto *AT = QT->getAsArrayTypeUnsafe()) {
    std::string Elem = lower(AT->getElementType());
    return Elem.empty() ? std::string() : "[]" + Elem;
  }

  if (const auto *FPT = QT->getAs<FunctionProtoType>()) {
    std::string Ret = lower(FPT->getReturnType());
    if (Ret.empty())
      return {};
    std::string Text = "fn(";
    for (unsigned I = 0; I < FPT->getNumParams(); ++I) {
      std::string Param = lower(FPT->getParamType(I));
      if (Param.empty())
        return {};
      if (I)
        Text += ", ";
      Text += Param;
    }
    return Text + ") -> " + Ret;
  }
  if (const auto *FNPT = QT->getAs<FunctionNoProtoType>()) {
    std::string Ret = lower(FNPT->getReturnType());
    return Ret.empty() ? std::string() : "fn() -> " + Ret;
  }

  if (const auto *RT = QT->getAs<RecordType>()) {
    // Unions overlay their fields, which the IR's per-field addressing cannot
    // express. Refusing the type is what makes the enclosing procedure come
    // out as a `declare` rather than as a body that quietly treats a union as
    // a struct.
    if (RT->getDecl()->isUnion())
      return {};
    return recordName(RT->getDecl()); // empty when the record cannot be named
  }

  if (const auto *ET = QT->getAs<EnumType>())
    return lower(ET->getDecl()->getIntegerType());

  return {};
}

} // namespace qed
