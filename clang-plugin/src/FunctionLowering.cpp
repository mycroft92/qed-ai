//===- FunctionLowering.cpp -----------------------------------------------===//

#include "FunctionLowering.h"

#include "clang/AST/ASTContext.h"
#include "clang/AST/Expr.h"
#include "clang/AST/OperationKinds.h"
#include "clang/Basic/SourceManager.h"
#include "llvm/ADT/SmallString.h"

#include <sstream>

using namespace clang;

namespace qed {

// ---------------------------------------------------------------- bookkeeping

void FunctionLowering::fail(const std::string &Reason) {
  if (Failure.empty())
    Failure = Reason;
}

std::string FunctionLowering::fresh() { return "%n" + std::to_string(NextTemp++); }

std::string FunctionLowering::freshLabel(const char *Prefix) {
  return std::string(Prefix) + "_" + std::to_string(NextLabel++);
}

std::string FunctionLowering::varName(const VarDecl *VD) {
  auto It = VarNames.find(VD);
  if (It != VarNames.end())
    return It->second;

  std::string Base = VD->getName().str();
  if (Base.empty())
    Base = "tmp";
  std::string Name = Base;
  unsigned &Uses = NameUses[Base];
  if (Uses > 0)
    Name = Base + "_" + std::to_string(Uses);
  ++Uses;
  VarNames[VD] = Name;
  return Name;
}

std::string FunctionLowering::locOf(SourceLocation SLoc) {
  auto PLoc = Ctx.getSourceManager().getPresumedLoc(SLoc);
  if (PLoc.isInvalid())
    return {};
  return locSuffix(PLoc.getLine(), PLoc.getColumn());
}

unsigned FunctionLowering::newNode(const std::string &Label, const char *Kind) {
  NodeBuf Node(Label);
  Node.Kind = Kind;
  Nodes.push_back(std::move(Node));
  Terminated.push_back(false);
  return static_cast<unsigned>(Nodes.size() - 1);
}

void FunctionLowering::emit(const std::string &Instr) {
  if (failed() || Terminated[Cur])
    return;
  Nodes[Cur].Instrs.push_back(Instr);
}

void FunctionLowering::terminate(const std::string &Text) {
  if (Terminated[Cur])
    return;
  Nodes[Cur].Terminator = Text;
  Terminated[Cur] = true;
}

bool FunctionLowering::terminated() const { return Terminated[Cur]; }

// ----------------------------------------------------------------- statements

void FunctionLowering::stmt(const Stmt *S) {
  if (failed() || !S)
    return;

  switch (S->getStmtClass()) {
  case Stmt::CompoundStmtClass:
    return compoundStmt(cast<CompoundStmt>(S));
  case Stmt::DeclStmtClass:
    return declStmt(cast<DeclStmt>(S));
  case Stmt::IfStmtClass:
    return ifStmt(cast<IfStmt>(S));
  case Stmt::WhileStmtClass:
    return whileStmt(cast<WhileStmt>(S));
  case Stmt::DoStmtClass:
    return doStmt(cast<DoStmt>(S));
  case Stmt::ForStmtClass:
    return forStmt(cast<ForStmt>(S));
  case Stmt::ReturnStmtClass:
    return returnStmt(cast<ReturnStmt>(S));
  case Stmt::NullStmtClass:
    return;
  case Stmt::BreakStmtClass:
    if (Loops.empty())
      return fail("`break` outside a loop");
    return terminate("jmp #" + Loops.back().BreakLabel);
  case Stmt::ContinueStmtClass:
    if (Loops.empty())
      return fail("`continue` outside a loop");
    return terminate("jmp #" + Loops.back().ContinueLabel);
  default:
    break;
  }

  if (const auto *E = dyn_cast<Expr>(S))
    return discard(E);

  fail(std::string("unsupported statement: ") + S->getStmtClassName());
}

void FunctionLowering::compoundStmt(const CompoundStmt *S) {
  for (const Stmt *Child : S->body()) {
    if (failed() || terminated())
      return;
    stmt(Child);
  }
}

void FunctionLowering::declStmt(const DeclStmt *S) {
  for (const Decl *D : S->decls()) {
    const auto *VD = dyn_cast<VarDecl>(D);
    if (!VD) {
      if (isa<RecordDecl>(D) || isa<EnumDecl>(D) || isa<TypedefNameDecl>(D))
        continue; // declared at module level by the emitter
      return fail(std::string("unsupported declaration: ") + D->getDeclKindName());
    }
    if (VD->hasExternalStorage() || VD->isStaticLocal())
      return fail("static or extern local variables are not modelled");

    std::string Ty = Types.lower(VD->getType());
    if (Ty.empty())
      return fail("unsupported local variable type: " + VD->getType().getAsString());

    std::string Name = varName(VD);
    Locals.emplace_back(Name, Ty);
    emit("var_begin &" + Name + " : " + Ty + locOf(VD->getLocation()));

    if (const Expr *Init = VD->getInit()) {
      std::string Value = rvalue(Init);
      if (failed())
        return;
      emit("store &" + Name + " <- " + Value + " : " + Ty + locOf(Init->getBeginLoc()));
    }
  }
}

void FunctionLowering::ifStmt(const IfStmt *S) {
  if (S->getInit() || S->getConditionVariable())
    return fail("`if` with an initializer or condition variable");

  std::string Cond = rvalue(S->getCond());
  if (failed())
    return;

  std::string ThenLabel = freshLabel("if_then");
  std::string ElseLabel = freshLabel("if_else");
  unsigned ThenIdx = newNode(ThenLabel, "prune");
  unsigned ElseIdx = newNode(ElseLabel, "prune");
  terminate("jmp #" + ThenLabel + ", #" + ElseLabel);

  std::string Loc = locOf(S->getCond()->getBeginLoc());

  Cur = ThenIdx;
  emit("prune [if] " + Cond + Loc);
  stmt(S->getThen());
  bool ThenFalls = !terminated();
  unsigned ThenTail = Cur;

  Cur = ElseIdx;
  emit("prune [if] not " + Cond + Loc);
  if (S->getElse())
    stmt(S->getElse());
  bool ElseFalls = !terminated();
  unsigned ElseTail = Cur;

  if (failed())
    return;

  if (!ThenFalls && !ElseFalls) {
    // Both arms leave the procedure; nothing follows is reachable.
    Cur = ThenTail;
    return;
  }

  std::string JoinLabel = freshLabel("if_join");
  unsigned JoinIdx = newNode(JoinLabel, "join");
  if (ThenFalls) {
    Nodes[ThenTail].Terminator = "jmp #" + JoinLabel;
    Terminated[ThenTail] = true;
  }
  if (ElseFalls) {
    Nodes[ElseTail].Terminator = "jmp #" + JoinLabel;
    Terminated[ElseTail] = true;
  }
  Cur = JoinIdx;
}

void FunctionLowering::whileStmt(const WhileStmt *S) {
  if (S->getConditionVariable())
    return fail("`while` with a condition variable");

  std::string HeadLabel = freshLabel("while_head");
  unsigned HeadIdx = newNode(HeadLabel, "join");
  terminate("jmp #" + HeadLabel);

  Cur = HeadIdx;
  std::string Cond = rvalue(S->getCond());
  if (failed())
    return;
  unsigned BranchIdx = Cur;

  std::string BodyLabel = freshLabel("while_body");
  std::string ExitLabel = freshLabel("while_exit");
  unsigned BodyIdx = newNode(BodyLabel, "prune");
  unsigned ExitIdx = newNode(ExitLabel, "prune");
  Nodes[BranchIdx].Terminator = "jmp #" + BodyLabel + ", #" + ExitLabel;
  Terminated[BranchIdx] = true;

  std::string Loc = locOf(S->getCond()->getBeginLoc());

  Cur = BodyIdx;
  emit("prune [while] " + Cond + Loc);
  Loops.push_back({ExitLabel, HeadLabel});
  stmt(S->getBody());
  Loops.pop_back();
  terminate("jmp #" + HeadLabel);

  Cur = ExitIdx;
  emit("prune [while] not " + Cond + Loc);
}

void FunctionLowering::doStmt(const DoStmt *S) {
  std::string BodyLabel = freshLabel("do_body");
  std::string CondLabel = freshLabel("do_cond");
  std::string ExitLabel = freshLabel("do_exit");
  unsigned BodyIdx = newNode(BodyLabel, "join");
  terminate("jmp #" + BodyLabel);

  Cur = BodyIdx;
  Loops.push_back({ExitLabel, CondLabel});
  stmt(S->getBody());
  Loops.pop_back();
  terminate("jmp #" + CondLabel);

  unsigned CondIdx = newNode(CondLabel);
  Cur = CondIdx;
  std::string Cond = rvalue(S->getCond());
  if (failed())
    return;
  unsigned BranchIdx = Cur;

  std::string AgainLabel = freshLabel("do_again");
  unsigned AgainIdx = newNode(AgainLabel, "prune");
  unsigned ExitIdx = newNode(ExitLabel, "prune");
  Nodes[BranchIdx].Terminator = "jmp #" + AgainLabel + ", #" + ExitLabel;
  Terminated[BranchIdx] = true;

  std::string Loc = locOf(S->getCond()->getBeginLoc());
  Cur = AgainIdx;
  emit("prune [while] " + Cond + Loc);
  terminate("jmp #" + BodyLabel);

  Cur = ExitIdx;
  emit("prune [while] not " + Cond + Loc);
}

void FunctionLowering::forStmt(const ForStmt *S) {
  if (S->getConditionVariable())
    return fail("`for` with a condition variable");

  if (S->getInit())
    stmt(S->getInit());
  if (failed())
    return;

  std::string HeadLabel = freshLabel("for_head");
  unsigned HeadIdx = newNode(HeadLabel, "join");
  terminate("jmp #" + HeadLabel);

  Cur = HeadIdx;
  std::string BodyLabel = freshLabel("for_body");
  std::string StepLabel = freshLabel("for_step");
  std::string ExitLabel = freshLabel("for_exit");

  std::string Cond;
  std::string Loc;
  if (S->getCond()) {
    Cond = rvalue(S->getCond());
    if (failed())
      return;
    Loc = locOf(S->getCond()->getBeginLoc());
  }
  unsigned BranchIdx = Cur;

  unsigned BodyIdx = newNode(BodyLabel, S->getCond() ? "prune" : "");
  unsigned ExitIdx = newNode(ExitLabel, "prune");
  Nodes[BranchIdx].Terminator =
      S->getCond() ? "jmp #" + BodyLabel + ", #" + ExitLabel : "jmp #" + BodyLabel;
  Terminated[BranchIdx] = true;

  Cur = BodyIdx;
  if (S->getCond())
    emit("prune [for] " + Cond + Loc);
  Loops.push_back({ExitLabel, StepLabel});
  stmt(S->getBody());
  Loops.pop_back();
  terminate("jmp #" + StepLabel);

  unsigned StepIdx = newNode(StepLabel);
  Cur = StepIdx;
  if (S->getInc())
    discard(S->getInc());
  terminate("jmp #" + HeadLabel);

  Cur = ExitIdx;
  if (S->getCond())
    emit("prune [for] not " + Cond + Loc);
}

void FunctionLowering::returnStmt(const ReturnStmt *S) {
  if (const Expr *Value = S->getRetValue()) {
    std::string Text = rvalue(Value);
    if (failed())
      return;
    terminate("ret " + Text);
  } else {
    terminate("ret");
  }
}

// ---------------------------------------------------------------- expressions

std::string FunctionLowering::typeOf(const Expr *E) {
  std::string Ty = Types.lower(E->getType());
  if (Ty.empty())
    fail("unsupported type: " + E->getType().getAsString());
  return Ty;
}

void FunctionLowering::discard(const Expr *E) {
  E = E->IgnoreParens();
  if (const auto *Call = dyn_cast<CallExpr>(E)) {
    call(Call, /*WantValue=*/false);
    return;
  }
  rvalue(E);
}

std::string FunctionLowering::lvalue(const Expr *E) {
  if (failed())
    return "0";
  E = E->IgnoreParens();

  if (const auto *Ref = dyn_cast<DeclRefExpr>(E)) {
    const auto *VD = dyn_cast<VarDecl>(Ref->getDecl());
    if (!VD) {
      fail("reference to a non-variable declaration in an lvalue");
      return "0";
    }
    if (VD->hasGlobalStorage())
      return "@" + VD->getName().str();
    return "&" + varName(VD);
  }

  if (const auto *Member = dyn_cast<MemberExpr>(E)) {
    const auto *Field = dyn_cast<FieldDecl>(Member->getMemberDecl());
    if (!Field) {
      fail("unsupported member access");
      return "0";
    }
    std::string Record = Types.recordName(Field->getParent());
    if (Record.empty() || Field->getName().empty()) {
      fail("member access through an unnameable record");
      return "0";
    }
    std::string Base = Member->isArrow() ? rvalue(Member->getBase())
                                         : lvalue(Member->getBase());
    return Base + "." + Record + "." + Field->getName().str();
  }

  if (const auto *Sub = dyn_cast<ArraySubscriptExpr>(E)) {
    std::string Base = rvalue(Sub->getBase());
    std::string Index = rvalue(Sub->getIdx());
    return Base + "[" + Index + "]";
  }

  if (const auto *Un = dyn_cast<UnaryOperator>(E))
    if (Un->getOpcode() == UO_Deref)
      return rvalue(Un->getSubExpr());

  fail(std::string("unsupported lvalue: ") + E->getStmtClassName());
  return "0";
}

std::string FunctionLowering::call(const CallExpr *E, bool WantValue) {
  const FunctionDecl *Callee = E->getDirectCallee();

  std::string CalleeText;
  bool Indirect = false;
  if (Callee) {
    CalleeText = Callee->getNameAsString();
  } else {
    CalleeText = rvalue(E->getCallee());
    Indirect = true;
  }
  if (failed())
    return "0";

  std::string Args;
  for (unsigned I = 0; I < E->getNumArgs(); ++I) {
    const Expr *Arg = E->getArg(I);
    std::string Value = rvalue(Arg);
    std::string Ty = typeOf(Arg);
    if (failed())
      return "0";
    if (I)
      Args += ", ";
    Args += Value + " : " + Ty;
  }

  std::string RetTy = typeOf(E);
  if (failed())
    return "0";

  std::string Flags = Indirect ? "[indirect] " : "";
  std::string Loc = locOf(E->getBeginLoc());

  if (!WantValue || E->getType()->isVoidType()) {
    emit("call " + Flags + CalleeText + "(" + Args + ") : " + RetTy + Loc);
    return "0";
  }
  std::string Result = fresh();
  emit(Result + " = call " + Flags + CalleeText + "(" + Args + ") : " + RetTy + Loc);
  return Result;
}

std::string FunctionLowering::assign(const BinaryOperator *E) {
  std::string Target = lvalue(E->getLHS());
  std::string Ty = typeOf(E->getLHS());
  if (failed())
    return "0";

  std::string Value;
  if (E->getOpcode() == BO_Assign) {
    Value = rvalue(E->getRHS());
  } else {
    // `a op= b` reads `a` once, then stores the combined value.
    std::string Old = fresh();
    emit(Old + " = load " + Target + " : " + Ty + locOf(E->getBeginLoc()));
    std::string Rhs = rvalue(E->getRHS());
    if (failed())
      return "0";
    const char *Op = nullptr;
    switch (E->getOpcode()) {
    case BO_AddAssign: Op = "+"; break;
    case BO_SubAssign: Op = "-"; break;
    case BO_MulAssign: Op = "*"; break;
    case BO_DivAssign: Op = "/"; break;
    case BO_RemAssign: Op = "%"; break;
    case BO_ShlAssign: Op = "<<"; break;
    case BO_ShrAssign: Op = ">>"; break;
    case BO_AndAssign: Op = "&"; break;
    case BO_OrAssign:  Op = "|"; break;
    case BO_XorAssign: Op = "^"; break;
    default:
      fail("unsupported compound assignment");
      return "0";
    }
    Value = Old + " " + Op + " " + Rhs;
  }
  if (failed())
    return "0";

  emit("store " + Target + " <- " + Value + " : " + Ty + locOf(E->getBeginLoc()));
  return Value;
}

std::string FunctionLowering::rvalue(const Expr *E) {
  if (failed() || !E)
    return "0";
  E = E->IgnoreParens();

  if (const auto *Lit = dyn_cast<IntegerLiteral>(E)) {
    llvm::SmallString<32> Text;
    Lit->getValue().toString(Text, 10, E->getType()->isSignedIntegerType());
    return Text.str().str();
  }
  if (const auto *Lit = dyn_cast<CharacterLiteral>(E))
    return std::to_string(Lit->getValue());
  if (const auto *Lit = dyn_cast<FloatingLiteral>(E)) {
    llvm::SmallString<32> Text;
    Lit->getValue().toString(Text);
    std::string Out = Text.str().str();
    if (Out.find('.') == std::string::npos && Out.find('e') == std::string::npos)
      Out += ".0";
    return Out;
  }
  if (const auto *Lit = dyn_cast<StringLiteral>(E))
    return quote(Lit->getString().str());

  if (const auto *Cast = dyn_cast<ImplicitCastExpr>(E)) {
    switch (Cast->getCastKind()) {
    case CK_LValueToRValue: {
      std::string Address = lvalue(Cast->getSubExpr());
      std::string Ty = typeOf(Cast);
      if (failed())
        return "0";
      std::string Result = fresh();
      emit(Result + " = load " + Address + " : " + Ty + locOf(E->getBeginLoc()));
      return Result;
    }
    case CK_ArrayToPointerDecay:
      return lvalue(Cast->getSubExpr());
    case CK_FunctionToPointerDecay: {
      const auto *Ref = dyn_cast<DeclRefExpr>(Cast->getSubExpr()->IgnoreParens());
      if (Ref)
        if (const auto *FD = dyn_cast<FunctionDecl>(Ref->getDecl()))
          return "fun " + FD->getNameAsString();
      return rvalue(Cast->getSubExpr());
    }
    case CK_NoOp:
      return rvalue(Cast->getSubExpr());
    case CK_NullToPointer:
									     return "null";
    default: {
      std::string Inner = rvalue(Cast->getSubExpr());
      std::string Ty = typeOf(Cast);
      if (failed())
        return "0";
      return "(" + Ty + ") " + Inner;
    }
    }
  }

  if (const auto *Cast = dyn_cast<ExplicitCastExpr>(E)) {
    std::string Inner = rvalue(Cast->getSubExpr());
    std::string Ty = typeOf(Cast);
    if (failed())
      return "0";
    return "(" + Ty + ") " + Inner;
  }

  if (const auto *Call = dyn_cast<CallExpr>(E))
    return call(Call, /*WantValue=*/true);

  if (const auto *Bin = dyn_cast<BinaryOperator>(E)) {
    if (Bin->isAssignmentOp())
      return assign(Bin);

    const char *Op = nullptr;
    switch (Bin->getOpcode()) {
    case BO_Add: Op = "+"; break;
    case BO_Sub: Op = "-"; break;
    case BO_Mul: Op = "*"; break;
    case BO_Div: Op = "/"; break;
    case BO_Rem: Op = "%"; break;
    case BO_Shl: Op = "<<"; break;
    case BO_Shr: Op = ">>"; break;
    case BO_And: Op = "&"; break;
    case BO_Or:  Op = "|"; break;
    case BO_Xor: Op = "^"; break;
    case BO_EQ:  Op = "=="; break;
    case BO_NE:  Op = "!="; break;
    case BO_LT:  Op = "<"; break;
    case BO_LE:  Op = "<="; break;
    case BO_GT:  Op = ">"; break;
    case BO_GE:  Op = ">="; break;
    case BO_LAnd:
    case BO_LOr:
      fail("`&&` and `||` need short-circuit control flow");
      return "0";
    default:
      fail(std::string("unsupported binary operator `") +
           BinaryOperator::getOpcodeStr(Bin->getOpcode()).str() + "`");
      return "0";
    }
    std::string Lhs = rvalue(Bin->getLHS());
    std::string Rhs = rvalue(Bin->getRHS());
    if (failed())
      return "0";
    return "(" + Lhs + " " + Op + " " + Rhs + ")";
  }

  if (const auto *Un = dyn_cast<UnaryOperator>(E)) {
    switch (Un->getOpcode()) {
    case UO_Plus:
      return rvalue(Un->getSubExpr());
    case UO_Minus:
      return "-" + rvalue(Un->getSubExpr());
    case UO_Not:
      return "~" + rvalue(Un->getSubExpr());
    case UO_LNot:
      return "!" + rvalue(Un->getSubExpr());
    case UO_AddrOf:
      return lvalue(Un->getSubExpr());
    case UO_Deref: {
      std::string Address = rvalue(Un->getSubExpr());
      std::string Ty = typeOf(Un);
      if (failed())
        return "0";
      std::string Result = fresh();
      emit(Result + " = load " + Address + " : " + Ty + locOf(E->getBeginLoc()));
      return Result;
    }
    case UO_PreInc:
    case UO_PreDec:
    case UO_PostInc:
    case UO_PostDec: {
      std::string Address = lvalue(Un->getSubExpr());
      std::string Ty = typeOf(Un->getSubExpr());
      if (failed())
        return "0";
      std::string Old = fresh();
      std::string Loc = locOf(E->getBeginLoc());
      emit(Old + " = load " + Address + " : " + Ty + Loc);
      bool Increment = Un->isIncrementOp();
      std::string Updated = "(" + Old + (Increment ? " + 1)" : " - 1)");
      emit("store " + Address + " <- " + Updated + " : " + Ty + Loc);
      return Un->isPrefix() ? Updated : Old;
    }
    default:
      fail("unsupported unary operator");
      return "0";
    }
  }

  if (const auto *Trait = dyn_cast<UnaryExprOrTypeTraitExpr>(E)) {
    if (Trait->getKind() != UETT_SizeOf) {
      fail("only `sizeof` is modelled among the type traits");
      return "0";
    }
    QualType Arg = Trait->isArgumentType() ? Trait->getArgumentType()
                                           : Trait->getArgumentExpr()->getType();
    std::string Ty = Types.lower(Arg);
    if (Ty.empty()) {
      fail("unsupported `sizeof` operand: " + Arg.getAsString());
      return "0";
    }
    return "sizeof(" + Ty + ")";
  }

  if (isa<GNUNullExpr>(E))
    return "null";

  fail(std::string("unsupported expression: ") + E->getStmtClassName());
  return "0";
}

// --------------------------------------------------------------------- driver

std::string FunctionLowering::lower(const FunctionDecl *FD) {
  Failure.clear();
  NextTemp = NextLabel = 0;
  Nodes.clear();
  Terminated.clear();
  Locals.clear();
  VarNames.clear();
  NameUses.clear();
  Loops.clear();

  std::string RetTy = Types.lower(FD->getReturnType());
  if (RetTy.empty()) {
    fail("unsupported return type: " + FD->getReturnType().getAsString());
    return {};
  }

  std::string Formals;
  for (unsigned I = 0; I < FD->getNumParams(); ++I) {
    const ParmVarDecl *P = FD->getParamDecl(I);
    std::string Ty = Types.lower(P->getType());
    if (Ty.empty()) {
      fail("unsupported parameter type: " + P->getType().getAsString());
      return {};
    }
    std::string Name = varName(P);
    if (I)
      Formals += ", ";
    Formals += "&" + Name + " : " + Ty;
  }
  if (FD->isVariadic()) {
    fail("variadic functions are not modelled");
    return {};
  }

  Cur = newNode("entry", "start");
  stmt(FD->getBody());
  if (failed())
    return {};

  // A function that runs off the end returns nothing observable.
  if (!Terminated[Cur])
    terminate(FD->getReturnType()->isVoidType() ? "ret" : "unreachable");

  std::ostringstream Out;
  Out << "define " << FD->getNameAsString() << "(" << Formals << ") : " << RetTy
      << locOf(FD->getLocation()) << " {\n";
  for (const auto &Local : Locals)
    Out << "  local &" << Local.first << " : " << Local.second << ";\n";
  if (!Locals.empty())
    Out << "\n";

  for (size_t I = 0; I < Nodes.size(); ++I) {
    const NodeBuf &Node = Nodes[I];
    if (I)
      Out << "\n";
    Out << "  #" << Node.Label;
    if (!Node.Kind.empty())
      Out << " [" << Node.Kind << "]";
    Out << Node.Loc << ":\n";
    for (const auto &Instr : Node.Instrs)
      Out << "    " << Instr << "\n";
    Out << "    " << Node.Terminator << "\n";
  }
  Out << "}\n";
  return Out.str();
}

} // namespace qed
