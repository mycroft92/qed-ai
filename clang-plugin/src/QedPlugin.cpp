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
      if (!fromMainFile(D))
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
  }

private:
  bool fromMainFile(const Decl *D) const {
    auto &SM = Ctx.getSourceManager();
    return SM.isWrittenInMainFile(SM.getExpansionLoc(D->getLocation()));
  }

  std::string locOf(SourceLocation SLoc) {
    auto PLoc = Ctx.getSourceManager().getPresumedLoc(SLoc);
    if (PLoc.isInvalid())
      return {};
    return locSuffix(PLoc.getLine(), PLoc.getColumn());
  }

  void emitRecord(RecordDecl *RD) {
    if (!RD->isCompleteDefinition() || RD->isUnion())
      return;
    std::string Name = Types.recordName(RD);
    if (Name.empty())
      return;

    std::string Body;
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
    for (const CXXMethodDecl *M : Methods)
      if (M->isThisDeclarationADefinition() && M->hasBody())
        emitFunction(const_cast<CXXMethodDecl *>(M));
  }

  void emitGlobal(VarDecl *VD) {
    if (!VD->hasGlobalStorage())
      return;
    std::string Ty = Types.lower(VD->getType());
    if (Ty.empty()) {
      llvm::errs() << "qed: skipping global `" << VD->getName()
                   << "`: unsupported type\n";
      return;
    }
    Out << "\nglobal @" << VD->getName() << " : " << Ty
        << locOf(VD->getLocation()) << "\n";
  }

  void emitFunction(FunctionDecl *FD) {
    if (FD->isThisDeclarationADefinition() && FD->hasBody()) {
      std::string Text = Functions.lower(FD);
      if (!Text.empty()) {
        Out << "\n" << Text;
        emitPendingLambdas();
        return;
      }
      // A lambda met before the body was abandoned still has a call operator
      // worth emitting; drop it rather than emitting half a closure.
      Functions.takePendingLambdas();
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
