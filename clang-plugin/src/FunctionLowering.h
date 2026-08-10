//===- FunctionLowering.h - Clang function bodies to QED textual IR -------===//
//
// Lowering is all-or-nothing per procedure. When the walker meets a construct
// it does not model, it abandons the body and the module emitter writes a
// `declare` instead of a `define`. A procedure with no body is the IR's honest
// way of saying "this module does not know what this does" — much better than
// a body with a plausible-looking hole in it.
//
//===----------------------------------------------------------------------===//

#ifndef QED_FUNCTIONLOWERING_H
#define QED_FUNCTIONLOWERING_H

#include "TextIR.h"
#include "TypeLowering.h"

#include "clang/AST/ASTContext.h"
#include "clang/AST/Decl.h"
#include "clang/AST/Expr.h"
#include "clang/AST/Stmt.h"

#include <map>
#include <string>
#include <vector>

namespace qed {

class FunctionLowering {
public:
  FunctionLowering(clang::ASTContext &Ctx, TypeLowering &Types)
      : Ctx(Ctx), Types(Types) {}

  /// The `define ...` block for `FD`, or an empty string if its body could not
  /// be lowered. `failureReason()` then says why.
  std::string lower(const clang::FunctionDecl *FD);

  const std::string &failureReason() const { return Failure; }

  /// Lambda classes encountered while lowering the last procedure. Their call
  /// operators are procedures in their own right and must be emitted too.
  std::vector<const clang::CXXRecordDecl *> takePendingLambdas() {
    return std::move(PendingLambdas);
  }

  /// Lower a lambda's call operator, binding its captures. Called by the module
  /// emitter for each class `takePendingLambdas` handed back.
  std::string lowerCallOperator(const clang::CXXRecordDecl *Lambda);

  /// `static` locals met while lowering the last procedure. They are globals,
  /// so the module emitter declares them alongside file-scope variables.
  std::vector<const clang::VarDecl *> takePendingStatics() {
    return std::move(StaticLocals);
  }

  /// The module-level name a variable with global storage is known by.
  ///
  /// A file-scope variable keeps its own name. A `static` local cannot: two
  /// procedures may each declare `static int counter`, and a file-scope
  /// `counter` may exist besides, so the owning procedure qualifies it. `$` is
  /// a legal continuation character in the textual IR and cannot occur in a C
  /// identifier, which is exactly what a mangling separator needs to be.
  ///
  /// Both the use site (`lvalue`) and the declaration site (the module
  /// emitter) go through here — if they ever disagreed the IR would reference
  /// an undeclared global, so there is one implementation and no second copy.
  static std::string globalName(const clang::VarDecl *VD);

private:
  /// How a lambda body refers to one of its captures.
  struct CaptureBinding {
    std::string Name;
    /// By-reference captures hold an address, so a use needs one more
    /// dereference than the binding's own slot.
    bool ByRef = false;
  };

  // -- bookkeeping ---------------------------------------------------------

  /// The shared body of `lower` and `lowerCallOperator`. `SuppressThis` drops
  /// the implicit receiver: a lambda's state is its captures, not a `this`.
  std::string lowerWithCaptures(
      const clang::FunctionDecl *FD,
      const std::map<const clang::VarDecl *, CaptureBinding> &Bindings,
      const std::vector<std::pair<std::string, std::string>> &CaptureDecls,
      bool SuppressThis);

  /// Abandon this procedure. The first reason recorded is the one reported.
  void fail(const std::string &Reason);
  bool failed() const { return !Failure.empty(); }

  std::string fresh();
  std::string freshLabel(const char *Prefix);
  std::string varName(const clang::VarDecl *VD);
  std::string locOf(clang::SourceLocation SLoc);

  unsigned newNode(const std::string &Label, const char *Kind = "");
  void emit(const std::string &Instr);
  void terminate(const std::string &Text);
  bool terminated() const;

  // -- statements ----------------------------------------------------------

  void stmt(const clang::Stmt *S);
  void compoundStmt(const clang::CompoundStmt *S);
  void declStmt(const clang::DeclStmt *S);
  void ifStmt(const clang::IfStmt *S);
  void whileStmt(const clang::WhileStmt *S);
  void doStmt(const clang::DoStmt *S);
  void forStmt(const clang::ForStmt *S);
  void switchStmt(const clang::SwitchStmt *S);
  void labelStmt(const clang::LabelStmt *S);
  void returnStmt(const clang::ReturnStmt *S);

  // -- expressions ---------------------------------------------------------

  /// Text denoting the *value* of `E`, hoisting any loads or calls into the
  /// current node first.
  std::string rvalue(const clang::Expr *E);
  /// Text denoting the *address* of `E`.
  std::string lvalue(const clang::Expr *E);
  /// Lower `E` for its side effects, discarding any value.
  void discard(const clang::Expr *E);

  std::string call(const clang::CallExpr *E, bool WantValue);
  std::string assign(const clang::BinaryOperator *E);
  std::string typeOf(const clang::Expr *E);

  /// `&&` and `||`, which need real control flow: the right operand must not
  /// be evaluated when the left one already decides the answer.
  std::string shortCircuit(const clang::BinaryOperator *E);
  /// `c ? a : b`, by the same construction.
  std::string conditional(const clang::ConditionalOperator *E);
  /// Declare a fresh local to carry a value across a control-flow join.
  std::string synthLocal(const std::string &Ty, const char *Prefix);
  /// `Text` compared against the zero of `E`'s type, yielding 0 or 1.
  std::string nonzero(const clang::Expr *E, const std::string &Text);
  /// The node label a `goto` target is known by.
  std::string labelNode(const clang::LabelDecl *LD);
  /// The value bound to something of type `Target`. Binding a reference takes
  /// the initializer's *address*, not its value.
  std::string valueFor(const clang::Expr *E, clang::QualType Target);

  /// Store `Init` into the storage at `Addr`, which holds a `Ty`.
  ///
  /// A scalar initializer is one `store`. An aggregate one — `{1, 2}` — is not
  /// a value the IR has any way to denote, so it becomes a store per member,
  /// addressed through `Lfield` and `Lindex` exactly as an ordinary assignment
  /// would be. That keeps field identity intact, which is the whole reason
  /// `Lfield` stays symbolic (CLAUDE.md, "Level 1").
  void initialize(const std::string &Addr, clang::QualType Ty,
                  const clang::Expr *Init);
  /// The aggregate cases of `initialize`, once the initializer is known to be
  /// a list and has been put in semantic form.
  void initializeRecord(const std::string &Addr, const clang::RecordDecl *RD,
                        const clang::InitListExpr *List);
  void initializeArray(const std::string &Addr, clang::QualType Ty,
                       const clang::InitListExpr *List);
  /// Write the zero of `Ty` at `Addr`, recursing through aggregates.
  ///
  /// C zero-fills whatever an initializer list leaves out, and saying so
  /// explicitly is worth more than it costs: a checker that cannot see the
  /// zero has to treat the storage as uninitialized, and would then report a
  /// read of it.
  void zeroInitialize(const std::string &Addr, clang::QualType Ty,
                      clang::SourceLocation SLoc);
  /// A ceiling on the stores one declaration's initializer may expand into.
  ///
  /// `static uint8_t table[65536] = {0}` is ordinary embedded C and would
  /// otherwise emit 65536 stores into a single node, which costs more in every
  /// downstream fixpoint than the information is worth. Past the budget the
  /// remaining elements are simply not written, and unwritten storage reads as
  /// unknown — the conservative direction, and the same thing that happens for
  /// any array the frontend cannot see through.
  static constexpr unsigned kInitializerBudget = 64;
  /// How many more member stores this declaration may emit.
  unsigned InitBudget = 0;

  /// A lambda becomes a first-class closure: the call operator's procedure name
  /// plus the environment it carries.
  std::string lambda(const clang::LambdaExpr *E);

  /// The capture a `DeclRefExpr` names when lowering a lambda body, or null
  /// when it names an ordinary variable.
  const CaptureBinding *capturedBinding(const clang::VarDecl *VD) const;

  clang::ASTContext &Ctx;
  TypeLowering &Types;

  std::string Failure;
  unsigned NextTemp = 0;
  unsigned NextLabel = 0;

  std::vector<NodeBuf> Nodes;
  unsigned Cur = 0;
  std::vector<bool> Terminated;

  std::vector<std::pair<std::string, std::string>> Locals;
  /// `capture` declarations, when lowering a lambda's call operator.
  std::vector<std::pair<std::string, std::string>> Captured;
  std::map<const clang::VarDecl *, std::string> VarNames;
  std::map<std::string, unsigned> NameUses;
  std::map<const clang::LabelDecl *, std::string> LabelNodes;

  /// When lowering a lambda's call operator, the variables the enclosing
  /// lambda captured. A use of one inside the body is a `Pvar` of kind
  /// `Captured`, not a reference to the original local.
  std::map<const clang::VarDecl *, CaptureBinding> Captures;

  /// Lambda classes met while lowering, whose call operators still need
  /// emitting. The module emitter drains this after each procedure.
  std::vector<const clang::CXXRecordDecl *> PendingLambdas;

  /// `static` locals met while lowering, which the emitter declares as
  /// globals. Drained after each procedure, like `PendingLambdas`.
  std::vector<const clang::VarDecl *> StaticLocals;

  /// Targets for `break` and `continue`, innermost last.
  struct LoopTargets {
    std::string BreakLabel;
    std::string ContinueLabel;
    /// How many scopes were open when the loop was entered. `break` and
    /// `continue` leave every scope inner to this one.
    size_t ScopeDepth = 0;
  };
  std::vector<LoopTargets> Loops;

  // -- scopes --------------------------------------------------------------
  //
  // Every variable declared in a block dies when the block closes, and a
  // checker cannot know that unless the IR says so. `exit_scope` is what says
  // it. Without these markers a local appears, to any consumer, to live until
  // the procedure returns — which is wrong for anything reasoning about the
  // lifetime of a stack address.

  /// Variables declared in each open scope, innermost last.
  std::vector<std::vector<std::string>> Scopes;

  void openScope();
  /// Close the innermost scope, emitting `exit_scope` for what it declared.
  void closeScope(clang::SourceLocation SLoc);

  /// How many scopes are open at each label, worked out before lowering.
  ///
  /// A `goto` leaves every scope between where it is and where its label is,
  /// and C says those lifetimes end — the same rule `break`, `continue` and
  /// `return` already follow. But a *forward* `goto` names a label that has not
  /// been lowered yet, so the depth cannot be read off the scope stack when the
  /// jump is emitted. This pre-pass walks the body once and records it.
  ///
  /// It must count exactly what `openScope` counts: every `CompoundStmt`, and
  /// the synthetic scope a `for` opens for its initializer. Counting anything
  /// else unwinds the wrong number of levels.
  std::map<const clang::LabelDecl *, size_t> LabelDepths;
  void recordLabelDepths(const clang::Stmt *S, size_t Depth);
  /// Emit `exit_scope` for every scope inner to `Depth`, innermost first,
  /// without popping. Used before a jump that leaves several scopes at once.
  void unwindScopesTo(size_t Depth, clang::SourceLocation SLoc);
  /// Emit one `exit_scope` for `Scopes[Index]`, if it declared anything.
  void emitScopeExit(size_t Index, clang::SourceLocation SLoc);
};

} // namespace qed

#endif // QED_FUNCTIONLOWERING_H
