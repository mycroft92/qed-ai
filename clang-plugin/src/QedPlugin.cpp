//===- QedPlugin.cpp - Clang plugin emitting QED textual IR ---------------===//
//
// The plugin walks the Clang AST and writes textual IR. That is all it does.
// No analysis, no lowering decision that needs whole-program knowledge, no
// cleverness: if something here could be done by a Rust crate reading the
// emitted text, it belongs there instead.
//
// Usage:
//   clang -fplugin=./qed-emit-ir.dylib \
//         -Xclang -plugin-arg-qed-emit-ir -Xclang out=prog.qed \
//         -fsyntax-only prog.c
//
//===----------------------------------------------------------------------===//

#include "FunctionLowering.h"
#include "TextIR.h"
#include "TypeLowering.h"

#include "clang/AST/ASTConsumer.h"
#include "clang/AST/ASTContext.h"
#include "clang/AST/Decl.h"
#include "clang/AST/DeclCXX.h"
#include "clang/AST/DeclTemplate.h"
#include "clang/Frontend/CompilerInstance.h"
#include "clang/Frontend/FrontendPluginRegistry.h"
#include "llvm/Support/FileSystem.h"
#include "llvm/Support/raw_ostream.h"

#include <memory>
#include <set>
#include <string>
#include <vector>

using namespace clang;

namespace qed {

std::string quote(const std::string &Text) {
  std::string Out;
  Out.reserve(Text.size() + 2);
  Out += '"';
  for (char C : Text) {
    switch (C) {
    case '"':  Out += "\\\""; break;
    case '\\': Out += "\\\\"; break;
    case '\n': Out += "\\n"; break;
    case '\t': Out += "\\t"; break;
    case '\0': Out += "\\0"; break;
    default:   Out += C; break;
    }
  }
  Out += '"';
  return Out;
}

std::string locSuffix(unsigned Line, unsigned Col) {
  if (Line == 0)
    return {};
  return " !" + std::to_string(Line) + ":" + std::to_string(Col);
}

namespace {

class ModuleEmitter {
public:
  ModuleEmitter(ASTContext &Ctx, llvm::raw_ostream &Out)
      : Ctx(Ctx), Out(Out), Types(Ctx), Functions(Ctx, Types) {}

  void run() {
    Out << ".language = " << (Ctx.getLangOpts().CPlusPlus ? "cpp" : "c") << "\n";
    auto &SM = Ctx.getSourceManager();
    if (const auto *MainFile = SM.getFileEntryForID(SM.getMainFileID()))
      Out << ".source = " << quote(MainFile->tryGetRealPathName().str()) << "\n";

    for (Decl *D : Ctx.getTranslationUnitDecl()->decls()) {
      if (!inThisUnit(D))
        continue;
      if (auto *RD = dyn_cast<RecordDecl>(D))
        emitRecord(RD);
      else if (auto *VD = dyn_cast<VarDecl>(D))
        emitGlobal(VD);
      else if (auto *FD = dyn_cast<FunctionDecl>(D))
        emitFunction(FD);
      else if (auto *FTD = dyn_cast<FunctionTemplateDecl>(D))
        // Bodies of instantiations are not modelled, but their signatures are
        // worth emitting so call sites name something the module declares.
        for (FunctionDecl *Spec : FTD->specializations())
          emitDeclaration(Spec);
    }

    // Types the code refers to but did not declare here — chiefly anything
    // from a header. Last, because the walk above is what discovers them.
    emitReferencedRecords();
  }

private:
  /// Is this declaration part of the code under analysis?
  ///
  /// Everything the compiler was given for this translation unit is, and that
  /// includes the project's own headers. Filtering to the *main file* was the
  /// obvious rule and the wrong one: a single-header library defines all its
  /// functions in the header, and `static inline` helpers in project headers
  /// are ordinary style in embedded C. Under the main-file rule `stb_sprintf`
  /// lowered to zero procedures — not badly, but to nothing at all.
  ///
  /// The line that actually matters is the *system* header, which is where the
  /// standard library lives. Lowering that would mean dragging the whole of
  /// libc++ in behind one `#include <string>`, and it is not the code anyone
  /// asked to analyze.
  ///
  /// Note what this does not solve: a `static` function in a header is a
  /// *different function* in each translation unit that includes it, and a
  /// non-static inline one is the same function lowered repeatedly. Both need
  /// translation-unit identity in `Procname` to be distinguished, so for now
  /// several units covering the same header produce colliding names. Within a
  /// unit — which is what the plugin is given — this is exactly right.
  bool inThisUnit(const Decl *D) const {
    auto &SM = Ctx.getSourceManager();
    SourceLocation Loc = SM.getExpansionLoc(D->getLocation());
    if (Loc.isInvalid())
      return false;
    return !SM.isInSystemHeader(Loc);
  }

  std::string locOf(SourceLocation SLoc) {
    auto PLoc = Ctx.getSourceManager().getPresumedLoc(SLoc);
    if (PLoc.isInvalid())
      return {};
    return locSuffix(PLoc.getLine(), PLoc.getColumn());
  }

  /// Types the module refers to but does not declare in its own file.
  ///
  /// Emitted after the main walk, and iterated to a fixpoint because declaring
  /// one record names the types of its fields, which may reach further records
  /// still. `WithBodies=false`: a header's record contributes its shape to the
  /// `Tenv`, not the bodies of its inline methods — lowering those would drag
  /// in the whole of libc++ behind a single `std::string`.
  void emitReferencedRecords() {
    for (unsigned Round = 0; Round != 8; ++Round) {
      std::vector<const RecordDecl *> Pending = Types.takeNamedRecords();
      bool Progress = false;
      for (const RecordDecl *RD : Pending)
        if (!EmittedRecords.count(RD->getCanonicalDecl())) {
          emitRecord(const_cast<RecordDecl *>(RD), /*WithBodies=*/false);
          Progress = true;
        }
      if (!Progress)
        return;
    }
  }

  void emitRecord(RecordDecl *RD, bool WithBodies = true) {
    if (!RD->isCompleteDefinition() || RD->isUnion())
      return;
    if (!EmittedRecords.insert(RD->getCanonicalDecl()).second)
      return;
    std::string Name = Types.recordName(RD);
    if (Name.empty())
      return;

    // A lambda's closure class has one unnamed field per capture. QED does not
    // lower a lambda to its closure *class* — it lowers to the IR's own
    // first-class closure, whose captures live on the value (see
    // `FunctionLowering::lambda`). So those fields describe a representation
    // this IR does not use, and the record exists only to name the type its
    // call operator hangs off.
    const auto *CXXDecl = dyn_cast<CXXRecordDecl>(RD);
    bool IsLambda = CXXDecl && CXXDecl->isLambda();

    std::string Body;
    if (!IsLambda)
      for (const FieldDecl *Field : RD->fields()) {
        std::string Ty = Types.lower(Field->getType());
        if (Ty.empty() || Field->getName().empty()) {
          llvm::errs() << "qed: skipping type `" << Name << "`: field `"
                       << Field->getName() << "` has an unsupported type\n";
          return;
        }
        Body += "  " + Field->getName().str() + " : " + Ty + ";\n";
      }

    std::string Supers;
    std::vector<const CXXMethodDecl *> Methods;
    if (const auto *CXX = dyn_cast<CXXRecordDecl>(RD)) {
      for (const CXXBaseSpecifier &Base : CXX->bases()) {
        const auto *BaseDecl = Base.getType()->getAsCXXRecordDecl();
        std::string BaseName = BaseDecl ? Types.recordName(BaseDecl) : "";
        if (BaseName.empty()) {
          llvm::errs() << "qed: skipping type `" << Name
                       << "`: unnameable base class\n";
          return;
        }
        Supers += (Supers.empty() ? " : " : ", ") + BaseName;
      }
      for (const CXXMethodDecl *M : CXX->methods()) {
        if (isa<CXXConstructorDecl>(M) || isa<CXXDestructorDecl>(M) ||
            M->isStatic() || M->isImplicit())
          continue;
        Methods.push_back(M);
        Body += "  method " + Types.procName(M) + ";\n";
      }
    }

    Out << "\ntype " << Name << Supers << " {\n" << Body << "}\n";

    // Methods defined inside the class body are children of the record, not of
    // the translation unit, so they are emitted here.
    if (WithBodies)
      for (const CXXMethodDecl *M : Methods)
        if (M->isThisDeclarationADefinition() && M->hasBody())
          emitFunction(const_cast<CXXMethodDecl *>(M));
  }

  void emitGlobal(VarDecl *VD) {
    if (!VD->hasGlobalStorage())
      return;
    // One entry per object, not per declaration. A global declared in a header
    // and defined in the unit that includes it is two `VarDecl`s for one
    // object, and both are children of the translation unit — so emitting per
    // declaration writes `global @x` twice, which is ill-formed IR and costs
    // the *whole unit*, not one global. The canonical declaration is the
    // identity of the object; the first one seen is the one written.
    if (!EmittedGlobals.insert(VD->getCanonicalDecl()).second)
      return;
    std::string Ty = Types.lower(VD->getType());
    if (Ty.empty()) {
      llvm::errs() << "qed: skipping global `" << VD->getName()
                   << "`: unsupported type\n";
      return;
    }
    // What the source says the object starts as, and whether it may change.
    // The *definition* carries the initializer: an `extern const int x;` in a
    // header is the first declaration seen, and says nothing of the value.
    // Only an integer constant is written; anything else is left out rather
    // than approximated, because the reader treats a present initializer as
    // fact.
    std::string Qualifier = VD->isExternallyVisible() ? "" : "static ";
    if (VD->getType().isConstQualified())
      Qualifier += "const ";
    std::string Init;
    if (const VarDecl *Def = VD->getDefinition())
      if (const Expr *E = Def->getInit())
        if (!E->isValueDependent() && Def->getType()->isIntegralOrEnumerationType()) {
          Expr::EvalResult Result;
          if (E->EvaluateAsInt(Result, VD->getASTContext()))
            Init = " = " + std::to_string(Result.Val.getInt().getExtValue());
        }
    Out << "\nglobal " << Qualifier << "@" << FunctionLowering::globalName(VD)
        << " : " << Ty << Init << locOf(VD->getLocation()) << "\n";
  }

  /// Declare the `static` locals of the procedure just lowered.
  ///
  /// They are emitted *before* the `define` that uses them so the module reads
  /// in declaration order, and drained unconditionally: a body that failed to
  /// lower references nothing, so its statics would be dead declarations and
  /// would otherwise leak into the next procedure's output.
  void emitPendingStatics(bool Keep) {
    for (const VarDecl *VD : Functions.takePendingStatics())
      if (Keep)
        emitGlobal(const_cast<VarDecl *>(VD));
  }

  void emitFunction(FunctionDecl *FD) {
    if (FD->isThisDeclarationADefinition() && FD->hasBody()) {
      std::string Text = Functions.lower(FD);
      if (!Text.empty()) {
        emitPendingStatics(/*Keep=*/true);
        Out << "\n" << Text;
        emitPendingLambdas();
        return;
      }
      // A lambda met before the body was abandoned still has a call operator
      // worth emitting; drop it rather than emitting half a closure.
      Functions.takePendingLambdas();
      emitPendingStatics(/*Keep=*/false);
      // Honest fallback: a procedure with no body says "this module does not
      // know what this does", which is exactly the situation.
      Out << "\n// " << FD->getNameAsString() << ": " << Functions.failureReason()
          << "\n";
      llvm::errs() << "qed: " << FD->getNameAsString() << " has no body: "
                   << Functions.failureReason() << "\n";
    }
    emitDeclaration(FD);
  }

  /// A lambda's call operator is a procedure in its own right, but it is a
  /// method of a class declared *inside* a function body, so nothing at the
  /// translation-unit level would ever reach it.
  void emitPendingLambdas() {
    auto pending = Functions.takePendingLambdas();
    while (!pending.empty()) {
      std::vector<const CXXRecordDecl *> next;
      for (const CXXRecordDecl *Lambda : pending) {
        if (!Emitted.insert(Lambda).second)
          continue;
        std::string Text = Functions.lowerCallOperator(Lambda);
        if (Text.empty()) {
          llvm::errs() << "qed: dropping a lambda body: "
                       << Functions.failureReason() << "\n";
          Functions.takePendingLambdas();
          continue;
        }
        Out << "\n" << Text;
        // A lambda nested inside another lambda's body.
        for (const CXXRecordDecl *Inner : Functions.takePendingLambdas())
          next.push_back(Inner);
      }
      pending = std::move(next);
    }
  }

  void emitDeclaration(FunctionDecl *FD) {
    // A prototype in a header and a definition in the `.c` file are the same
    // procedure. Now that the whole translation unit is walked, both are
    // visible, and emitting the prototype as well would put a bodiless
    // `declare` next to the `define` — which reads as "this module does not
    // know what this does" about a procedure it has fully lowered.
    // `Definition != FD` matters: when a body is *refused*, `emitFunction`
    // falls through to here with the definition itself, and that bodiless
    // `declare` is exactly what should be emitted. Only a separate prototype
    // is redundant.
    if (const FunctionDecl *Definition = FD->getDefinition();
        Definition && Definition != FD && inThisUnit(Definition))
      return;

    std::string RetTy = Types.lower(FD->getReturnType());
    if (RetTy.empty()) {
      llvm::errs() << "qed: dropping `" << FD->getName()
                   << "`: return type has no IR representation\n";
      return;
    }

    std::string Formals;
    if (const auto *Method = dyn_cast<CXXMethodDecl>(FD)) {
      if (Method->isStatic())
        return;
      std::string ThisTy = Types.lower(Method->getThisType());
      if (ThisTy.empty())
        return;
      Formals = "&this : " + ThisTy;
    }

    for (unsigned I = 0; I < FD->getNumParams(); ++I) {
      const ParmVarDecl *P = FD->getParamDecl(I);
      std::string Ty = Types.lower(P->getType());
      if (Ty.empty()) {
        llvm::errs() << "qed: dropping `" << FD->getName() << "`: parameter `"
                     << P->getName() << "` has no IR representation\n";
        return;
      }
      std::string Name = P->getName().empty() ? ("p" + std::to_string(I))
                                              : P->getName().str();
      if (!Formals.empty())
        Formals += ", ";
      Formals += "&" + Name + " : " + Ty;
    }

    std::string Name = Types.procName(FD);
    if (!Declared.insert(Name).second)
      return;
    Out << "\ndeclare " << Name << "(" << Formals << ") : " << RetTy
        << locOf(FD->getLocation()) << "\n";
  }

  ASTContext &Ctx;
  llvm::raw_ostream &Out;
  TypeLowering Types;
  FunctionLowering Functions;
  /// Records already written out, so a type reached by several routes — a
  /// field, a base, a formal — is declared exactly once.
  std::set<const TagDecl *> EmittedRecords;
  /// Globals already written out, keyed by canonical declaration — see
  /// `emitGlobal`. An `extern` in a header plus a definition here is one
  /// object.
  std::set<const VarDecl *> EmittedGlobals;
  std::set<std::string> Declared;
  std::set<const CXXRecordDecl *> Emitted;
};

class QedConsumer : public ASTConsumer {
public:
  explicit QedConsumer(std::string OutPath) : OutPath(std::move(OutPath)) {}

  void HandleTranslationUnit(ASTContext &Ctx) override {
    if (Ctx.getDiagnostics().hasErrorOccurred())
      return;

    if (OutPath.empty() || OutPath == "-") {
      ModuleEmitter(Ctx, llvm::outs()).run();
      return;
    }
    std::error_code EC;
    llvm::raw_fd_ostream Out(OutPath, EC, llvm::sys::fs::OF_Text);
    if (EC) {
      llvm::errs() << "qed: cannot write " << OutPath << ": " << EC.message()
                   << "\n";
      return;
    }
    ModuleEmitter(Ctx, Out).run();
  }

private:
  std::string OutPath;
};

class QedAction : public PluginASTAction {
public:
  std::unique_ptr<ASTConsumer> CreateASTConsumer(CompilerInstance &CI,
                                                 llvm::StringRef InFile) override {
    std::string Path = OutPath;
    if (Path.empty() && InFile != "-")
      Path = InFile.str() + ".qed";
    return std::make_unique<QedConsumer>(Path);
  }

  bool ParseArgs(const CompilerInstance &CI,
                 const std::vector<std::string> &Args) override {
    for (const std::string &Arg : Args) {
      if (Arg.rfind("out=", 0) == 0) {
        OutPath = Arg.substr(4);
        continue;
      }
      CI.getDiagnostics().Report(CI.getDiagnostics().getCustomDiagID(
          DiagnosticsEngine::Error, "unknown qed plugin argument '%0'"))
          << Arg;
      return false;
    }
    return true;
  }

  // Run automatically after the main action, so `-fplugin=` alone is enough.
  PluginASTAction::ActionType getActionType() override {
    return AddAfterMainAction;
  }

private:
  std::string OutPath;
};

} // namespace
} // namespace qed

static clang::FrontendPluginRegistry::Add<qed::QedAction>
    X("qed-emit-ir", "emit QED textual IR");
