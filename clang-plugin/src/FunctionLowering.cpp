//===- FunctionLowering.cpp -----------------------------------------------===//

#include "FunctionLowering.h"

#include "clang/AST/ASTContext.h"
#include "clang/AST/Expr.h"
#include "clang/AST/ExprCXX.h"
#include "clang/AST/DeclCXX.h"
#include "clang/AST/OperationKinds.h"
#include "clang/Basic/OperatorKinds.h"
#include "clang/Basic/SourceManager.h"
#include "llvm/ADT/SmallString.h"

#include <sstream>

using namespace clang;

namespace qed {

/// What a string literal says, at any character width.
///
/// `StringLiteral::getString` asserts that the literal is narrow, and an
/// assertion in a Clang plugin is not a refused procedure: it kills the whole
/// translation unit. Every `L"..."` did that, and the Juliet suite found it —
/// 300 test cases lost to `wprintf(L"%ls\n", ...)` and friends. A wide literal
/// is rendered one code unit per character, with anything that is not printable
/// ASCII as `?`: the text is storage identity for the analyzer, not a value it
/// computes with.
static std::string literalBytes(const StringLiteral *Lit) {
  if (Lit->getCharByteWidth() == 1)
    return Lit->getString().str();
  std::string Out;
  for (unsigned I = 0; I < Lit->getLength(); ++I) {
    uint32_t Unit = Lit->getCodeUnit(I);
    Out += (Unit >= 0x20 && Unit < 0x7f) ? static_cast<char>(Unit) : '?';
  }
  return Out;
}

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

std::string FunctionLowering::globalName(const VarDecl *VD) {
  if (!VD->isStaticLocal())
    return VD->getName().str();
  std::string Owner = "fn";
  if (const auto *FD =
          dyn_cast_or_null<FunctionDecl>(VD->getParentFunctionOrMethod()))
    Owner = FD->getNameAsString();
  return Owner + "$" + VD->getName().str();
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
  case Stmt::SwitchStmtClass:
    return switchStmt(cast<SwitchStmt>(S));
  case Stmt::LabelStmtClass:
    return labelStmt(cast<LabelStmt>(S));
  case Stmt::GotoStmtClass: {
    const LabelDecl *Target = cast<GotoStmt>(S)->getLabel();
    // Leaving a block ends the lifetime of everything it declared, however you
    // leave it. `break` and `continue` already unwind; so does `return`. A
    // `goto` differs only in that its target depth comes from a pre-pass rather
    // than from a stack of enclosing loops.
    //
    // A jump *into* a deeper scope unwinds nothing: the recorded depth is then
    // greater than the current one and `unwindScopesTo` does nothing, which is
    // right — entering a scope is `var_begin`'s business, not this.
    auto Found = LabelDepths.find(Target);
    if (Found != LabelDepths.end())
      unwindScopesTo(Found->second, S->getBeginLoc());
    return terminate("jmp #" + labelNode(Target));
  }
  case Stmt::ReturnStmtClass:
    return returnStmt(cast<ReturnStmt>(S));
  case Stmt::NullStmtClass:
    return;
  case Stmt::BreakStmtClass:
    if (Loops.empty())
      return fail("`break` outside a loop");
    // Every scope between here and the loop closes on the way out.
    unwindScopesTo(Loops.back().ScopeDepth, S->getBeginLoc());
    return terminate("jmp #" + Loops.back().BreakLabel);
  case Stmt::ContinueStmtClass:
    if (Loops.empty() || Loops.back().ContinueLabel.empty())
      return fail("`continue` outside a loop");
    unwindScopesTo(Loops.back().ScopeDepth, S->getBeginLoc());
    return terminate("jmp #" + Loops.back().ContinueLabel);
  default:
    break;
  }

  if (const auto *E = dyn_cast<Expr>(S))
    return discard(E);

  fail(std::string("unsupported statement: ") + S->getStmtClassName());
}

void FunctionLowering::openScope() { Scopes.emplace_back(); }

void FunctionLowering::recordLabelDepths(const Stmt *S, size_t Depth) {
  if (!S)
    return;

  if (const auto *Label = dyn_cast<LabelStmt>(S)) {
    LabelDepths[Label->getDecl()] = Depth;
    recordLabelDepths(Label->getSubStmt(), Depth);
    return;
  }

  // Mirror `openScope`: a compound statement opens one, and a `for` opens one
  // of its own for the initializer. Any divergence here unwinds the wrong
  // number of levels, silently.
  size_t Inner = Depth;
  if (isa<CompoundStmt>(S) || isa<ForStmt>(S))
    ++Inner;

  for (const Stmt *Child : S->children())
    recordLabelDepths(Child, Inner);
}

void FunctionLowering::emitScopeExit(size_t Index, SourceLocation SLoc) {
  const std::vector<std::string> &Vars = Scopes[Index];
  if (Vars.empty())
    return;

  // Declaration order, so a reader of the IR sees them listed the way the
  // source declared them. Destruction order is the reverse, but `exit_scope`
  // is a set of lifetimes ending together, not a sequence of destructor calls
  // — those become ordinary `call` instructions when object lifetime lands.
  std::string Text = "exit_scope ";
  for (size_t At = 0; At < Vars.size(); ++At) {
    if (At)
      Text += ", ";
    Text += "&" + Vars[At];
  }
  emit(Text + locOf(SLoc));
}

void FunctionLowering::closeScope(SourceLocation SLoc) {
  // A terminated node is unreachable code; appending to it would produce
  // instructions after a `ret`, which the validator rejects.
  if (!terminated())
    emitScopeExit(Scopes.size() - 1, SLoc);
  Scopes.pop_back();
}

void FunctionLowering::unwindScopesTo(size_t Depth, SourceLocation SLoc) {
  if (terminated())
    return;
  for (size_t At = Scopes.size(); At > Depth; --At)
    emitScopeExit(At - 1, SLoc);
}

void FunctionLowering::compoundStmt(const CompoundStmt *S) {
  openScope();
  for (const Stmt *Child : S->body()) {
    if (failed())
      break;
    // Code after a `return`, `break`, or `goto` is unreachable — unless it
    // carries a label, which starts a fresh node something can jump to.
    if (terminated() && !isa<LabelStmt>(Child))
      break;
    stmt(Child);
  }
  if (failed()) {
    Scopes.pop_back();
    return;
  }
  closeScope(S->getEndLoc());
}

void FunctionLowering::declStmt(const DeclStmt *S) {
  for (const Decl *D : S->decls()) {
    const auto *VD = dyn_cast<VarDecl>(D);
    if (!VD) {
      if (isa<RecordDecl>(D) || isa<EnumDecl>(D) || isa<TypedefNameDecl>(D))
        continue; // declared at module level by the emitter
      return fail(std::string("unsupported declaration: ") + D->getDeclKindName());
    }
    // A `static` local is a global that happens to be *named* inside a
    // procedure: one instance for the whole program, initialized once, and
    // outliving every call. So it gets no `var_begin`, no `exit_scope`, and —
    // importantly — no initializing store here. Emitting one would reset it on
    // entry, which is precisely the opposite of what `static` means and would
    // make a counter look like a constant to every checker. The module emitter
    // declares it instead; uses resolve through `hasGlobalStorage()` in
    // `lvalue`.
    if (VD->isStaticLocal()) {
      StaticLocals.push_back(VD);
      continue;
    }
    // `extern int x;` in a block names a module-level global. Nothing to
    // declare, nothing to initialize.
    if (VD->hasExternalStorage())
      continue;

    std::string Ty = Types.lower(VD->getType());
    if (Ty.empty())
      return fail("unsupported local variable type: " + VD->getType().getAsString());

    std::string Name = varName(VD);
    Locals.emplace_back(Name, Ty);
    emit("var_begin &" + Name + " : " + Ty + locOf(VD->getLocation()));
    // A declaration outside any block — the condition variable of an `if`,
    // say — has no scope to attach to. Those are refused elsewhere, but not
    // crashing here is cheaper than relying on that.
    if (!Scopes.empty())
      Scopes.back().push_back(Name);

    if (const Expr *Init = VD->getInit()) {
      InitBudget = kInitializerBudget;
      initialize("&" + Name, VD->getType(), Init);
      if (failed())
        return;
    }
  }
}

// --------------------------------------------------------- initializer lists

void FunctionLowering::initialize(const std::string &Addr, QualType Ty,
                                  const Expr *Init) {
  if (failed())
    return;

  // What C leaves out of an initializer list, Clang's *semantic* form fills in
  // with one of these. Reaching one means "and the rest is zero".
  if (isa<ImplicitValueInitExpr>(Init->IgnoreParens()))
    return zeroInitialize(Addr, Ty, Init->getBeginLoc());

  const auto *List = dyn_cast<InitListExpr>(Init->IgnoreParens());
  if (!List) {
    // The ordinary case: a scalar, a reference binding, or `char s[] = "hi"`,
    // where the initializer is a `StringLiteral` and not a list at all.
    std::string Slot = Types.lower(Ty);
    if (Slot.empty())
      return fail("unsupported initializer type: " + Ty.getAsString());
    std::string Value = valueFor(Init, Ty);
    if (failed())
      return;
    emit("store " + Addr + " <- " + Value + " : " + Slot +
         locOf(Init->getBeginLoc()));
    return;
  }

  // Designated initializers (`.field = v`, `[3] = v`) are reordered into
  // declaration order in the semantic form, with the gaps filled. Reading that
  // form rather than the syntactic one handles them with no special case —
  // which matters, because designated initializers are everywhere in embedded
  // C.
  if (!List->isSemanticForm())
    if (const InitListExpr *Semantic = List->getSemanticForm())
      List = Semantic;

  if (const RecordDecl *RD = Ty->getAsRecordDecl())
    return initializeRecord(Addr, RD, List);
  if (Ctx.getAsArrayType(Ty))
    return initializeArray(Addr, Ty, List);
  // `int x = {1}` — a braced scalar. The list has exactly one element and
  // means the same as the element.
  if (List->getNumInits() == 1)
    return initialize(Addr, Ty, List->getInit(0));
  fail("initializer list for an unsupported type: " + Ty.getAsString());
}

void FunctionLowering::initializeRecord(const std::string &Addr,
                                        const RecordDecl *RD,
                                        const InitListExpr *List) {
  // A union initializer writes one member, and which member is live is exactly
  // the fact the IR has no way to record. Lowering it as a store to the first
  // field would claim something false about every other field.
  if (RD->isUnion())
    return fail("union initializer lists are not modelled");
  if (const auto *CXX = dyn_cast<CXXRecordDecl>(RD))
    if (CXX->getNumBases() != 0)
      return fail("aggregate initialization of a derived class");

  std::string Record = Types.recordName(RD);
  if (Record.empty())
    return fail("initializer list for an unnameable record");

  unsigned Index = 0;
  for (const FieldDecl *Field : RD->fields()) {
    if (Field->isBitField())
      return fail("initializer list for a record with bitfields");
    if (Field->getName().empty())
      return fail("initializer list for a record with an unnamed field");
    // Clang's semantic form normally supplies every member, so running out
    // means an anonymous member or a form this walk does not understand.
    // Leaving the rest unwritten reads as "unknown", which is the safe
    // direction: no checker will claim a value that was never stored.
    if (Index >= List->getNumInits())
      return;
    initialize(Addr + "." + Record + "." + Field->getName().str(),
               Field->getType(), List->getInit(Index++));
    if (failed())
      return;
  }
}

void FunctionLowering::initializeArray(const std::string &Addr, QualType Ty,
                                       const InitListExpr *List) {
  const ArrayType *Array = Ctx.getAsArrayType(Ty);
  QualType Element = Array->getElementType();

  for (unsigned I = 0; I != List->getNumInits(); ++I) {
    if (InitBudget == 0)
      return;
    --InitBudget;
    initialize(Addr + "[" + std::to_string(I) + "]", Element, List->getInit(I));
    if (failed())
      return;
  }

  // `int a[8] = {1}` — one written element and a filler standing for the
  // other seven. The filler is one expression however many elements it covers,
  // so it has to be expanded here.
  const Expr *Filler = List->getArrayFiller();
  if (!Filler)
    return;
  const auto *Constant = dyn_cast<ConstantArrayType>(Array);
  if (!Constant)
    return;
  uint64_t Total = Constant->getSize().getLimitedValue();
  for (uint64_t I = List->getNumInits(); I < Total; ++I) {
    if (InitBudget == 0)
      return;
    --InitBudget;
    initialize(Addr + "[" + std::to_string(I) + "]", Element, Filler);
    if (failed())
      return;
  }
}

void FunctionLowering::zeroInitialize(const std::string &Addr, QualType Ty,
                                      SourceLocation SLoc) {
  if (failed() || InitBudget == 0)
    return;

  if (const RecordDecl *RD = Ty->getAsRecordDecl()) {
    if (RD->isUnion())
      return; // as above: nothing true to say about which member is live
    std::string Record = Types.recordName(RD);
    if (Record.empty())
      return;
    for (const FieldDecl *Field : RD->fields()) {
      if (Field->isBitField() || Field->getName().empty())
        return;
      zeroInitialize(Addr + "." + Record + "." + Field->getName().str(),
                     Field->getType(), SLoc);
      if (failed() || InitBudget == 0)
        return;
    }
    return;
  }

  if (const auto *Array = dyn_cast_or_null<ConstantArrayType>(
          Ctx.getAsArrayType(Ty))) {
    uint64_t Total = Array->getSize().getLimitedValue();
    for (uint64_t I = 0; I != Total; ++I) {
      zeroInitialize(Addr + "[" + std::to_string(I) + "]",
                     Array->getElementType(), SLoc);
      if (failed() || InitBudget == 0)
        return;
    }
    return;
  }

  std::string Slot = Types.lower(Ty);
  if (Slot.empty())
    return; // unwritten reads as unknown, which is the conservative direction
  QualType Canonical = Ty.getCanonicalType();
  const char *Zero = Canonical->isPointerType()    ? "null"
                     : Canonical->isRealFloatingType() ? "0.0"
                                                       : "0";
  --InitBudget;
  emit("store " + Addr + " <- " + Zero + " : " + Slot + locOf(SLoc));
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
  std::string AfterLabel = freshLabel("while_after");
  unsigned BodyIdx = newNode(BodyLabel, "prune");
  unsigned ExitIdx = newNode(ExitLabel, "prune");
  Nodes[BranchIdx].Terminator = "jmp #" + BodyLabel + ", #" + ExitLabel;
  Terminated[BranchIdx] = true;

  std::string Loc = locOf(S->getCond()->getBeginLoc());

  Cur = BodyIdx;
  emit("prune [while] " + Cond + Loc);
  // `break` targets the node *after* the exit prune. Jumping straight to the
  // prune node would assert the loop condition failed, which a `break` does
  // not establish.
  Loops.push_back({AfterLabel, HeadLabel, Scopes.size()});
  stmt(S->getBody());
  Loops.pop_back();
  terminate("jmp #" + HeadLabel);

  Cur = ExitIdx;
  emit("prune [while] not " + Cond + Loc);
  terminate("jmp #" + AfterLabel);

  Cur = newNode(AfterLabel, "join");
}

void FunctionLowering::doStmt(const DoStmt *S) {
  std::string BodyLabel = freshLabel("do_body");
  std::string CondLabel = freshLabel("do_cond");
  std::string ExitLabel = freshLabel("do_exit");
  std::string AfterLabel = freshLabel("do_after");
  unsigned BodyIdx = newNode(BodyLabel, "join");
  terminate("jmp #" + BodyLabel);

  Cur = BodyIdx;
  Loops.push_back({AfterLabel, CondLabel, Scopes.size()});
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
  terminate("jmp #" + AfterLabel);

  Cur = newNode(AfterLabel, "join");
}

void FunctionLowering::forStmt(const ForStmt *S) {
  if (S->getConditionVariable())
    return fail("`for` with a condition variable");

  // `for (int i = ...)` declares `i` in a scope of the loop's own, not the
  // enclosing block's. Both the normal exit and every `break` land in the
  // after-node, so closing it there covers all paths out.
  openScope();
  if (S->getInit())
    stmt(S->getInit());
  if (failed()) {
    Scopes.pop_back();
    return;
  }

  std::string HeadLabel = freshLabel("for_head");
  unsigned HeadIdx = newNode(HeadLabel, "join");
  terminate("jmp #" + HeadLabel);

  Cur = HeadIdx;
  std::string BodyLabel = freshLabel("for_body");
  std::string StepLabel = freshLabel("for_step");
  std::string ExitLabel = freshLabel("for_exit");
  std::string AfterLabel = freshLabel("for_after");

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
  // `for (;;)` has no exit prune at all; the only way out is a `break`.
  unsigned ExitIdx = S->getCond() ? newNode(ExitLabel, "prune") : 0;
  Nodes[BranchIdx].Terminator =
      S->getCond() ? "jmp #" + BodyLabel + ", #" + ExitLabel : "jmp #" + BodyLabel;
  Terminated[BranchIdx] = true;

  Cur = BodyIdx;
  if (S->getCond())
    emit("prune [for] " + Cond + Loc);
  Loops.push_back({AfterLabel, StepLabel, Scopes.size()});
  stmt(S->getBody());
  Loops.pop_back();
  terminate("jmp #" + StepLabel);

  unsigned StepIdx = newNode(StepLabel);
  Cur = StepIdx;
  if (S->getInc())
    discard(S->getInc());
  terminate("jmp #" + HeadLabel);

  if (S->getCond()) {
    Cur = ExitIdx;
    emit("prune [for] not " + Cond + Loc);
    terminate("jmp #" + AfterLabel);
  }

  Cur = newNode(AfterLabel, "join");
  closeScope(S->getEndLoc());
}

std::string FunctionLowering::labelNode(const LabelDecl *LD) {
  auto It = LabelNodes.find(LD);
  if (It != LabelNodes.end())
    return It->second;
  std::string Name = "label_" + LD->getName().str();
  LabelNodes[LD] = Name;
  return Name;
}

void FunctionLowering::labelStmt(const LabelStmt *S) {
  std::string Name = labelNode(S->getDecl());
  // A label is always a join: the fallthrough edge plus every `goto`.
  unsigned Idx = newNode(Name, "join");
  terminate("jmp #" + Name);
  Cur = Idx;
  stmt(S->getSubStmt());
}

/// C's `switch` becomes a chain of two-way tests. Each case gets a `hit` node
/// carrying the equality prune and a separate `body` node, because the body is
/// also the fallthrough target of the previous case — where the equality does
/// *not* hold, and asserting it would be unsound.
void FunctionLowering::switchStmt(const SwitchStmt *S) {
  if (S->getInit() || S->getConditionVariable())
    return fail("`switch` with an initializer or condition variable");

  const auto *Body = dyn_cast_or_null<CompoundStmt>(S->getBody());
  if (!Body)
    return fail("`switch` whose body is not a compound statement");

  std::string Subject = rvalue(S->getCond());
  if (failed())
    return;
  std::string Loc = locOf(S->getCond()->getBeginLoc());

  // Split the body into sections, one per case label, in source order.
  struct Section {
    const SwitchCase *Label; // null for statements before the first label
    std::vector<const Stmt *> Stmts;
    std::string BodyLabel;
  };
  std::vector<Section> Sections;
  Sections.push_back({nullptr, {}, freshLabel("sw_body")});

  for (const Stmt *Child : Body->body()) {
    const Stmt *Current = Child;
    while (const auto *Case = dyn_cast<SwitchCase>(Current)) {
      if (const auto *C = dyn_cast<CaseStmt>(Case))
        if (C->getRHS())
          return fail("GNU case ranges are not modelled");
      Sections.push_back({Case, {}, freshLabel("sw_body")});
      Current = Case->getSubStmt();
    }
    if (!isa<NullStmt>(Current))
      Sections.back().Stmts.push_back(Current);
  }
  if (!Sections.front().Stmts.empty())
    return fail("statements before the first `case` are unreachable");
  Sections.erase(Sections.begin());
  if (Sections.empty())
    return fail("`switch` with no cases");

  std::string ExitLabel = freshLabel("sw_exit");

  // The test chain: miss_i falls to test_{i+1}, and the last miss goes to the
  // default body, or out of the switch when there is none.
  std::string DefaultTarget = ExitLabel;
  for (const Section &Sec : Sections)
    if (isa<DefaultStmt>(Sec.Label))
      DefaultTarget = Sec.BodyLabel;

  std::vector<std::string> HitLabels, MissLabels;
  for (const Section &Sec : Sections) {
    bool IsDefault = isa<DefaultStmt>(Sec.Label);
    HitLabels.push_back(IsDefault ? std::string() : freshLabel("sw_hit"));
    MissLabels.push_back(IsDefault ? std::string() : freshLabel("sw_miss"));
  }

  // Build the chain of test nodes ahead of the bodies so the emitted order
  // reads top to bottom.
  std::vector<unsigned> HitIdx(Sections.size(), 0);
  std::vector<unsigned> MissIdx(Sections.size(), 0);
  std::vector<std::string> CaseValue(Sections.size());

  unsigned Pending = Cur; // the node that jumps into the first test
  for (size_t I = 0; I < Sections.size(); ++I) {
    if (HitLabels[I].empty())
      continue; // `default` is not tested, only fallen into
    const auto *Case = cast<CaseStmt>(Sections[I].Label);
    Expr::EvalResult Eval;
    if (!Case->getLHS()->EvaluateAsInt(Eval, Ctx))
      return fail("`case` label is not a constant expression");
    llvm::SmallString<32> Text;
    Eval.Val.getInt().toString(Text, 10, true);
    CaseValue[I] = Text.str().str();

    HitIdx[I] = newNode(HitLabels[I], "prune");
    MissIdx[I] = newNode(MissLabels[I], "prune");
    Nodes[Pending].Terminator =
        "jmp #" + HitLabels[I] + ", #" + MissLabels[I];
    Terminated[Pending] = true;

    Cur = HitIdx[I];
    emit("prune [switch] " + Subject + " == " + CaseValue[I] + Loc);
    terminate("jmp #" + Sections[I].BodyLabel);

    Cur = MissIdx[I];
    emit("prune [switch] not " + Subject + " == " + CaseValue[I] + Loc);
    Pending = MissIdx[I];
  }
  // Every test missed: take the default, or leave.
  Nodes[Pending].Terminator = "jmp #" + DefaultTarget;
  Terminated[Pending] = true;

  // The bodies, in source order, each falling through to the next.
  for (size_t I = 0; I < Sections.size(); ++I) {
    unsigned Idx = newNode(Sections[I].BodyLabel, "join");
    Cur = Idx;
    // `break` leaves the switch, but `continue` still belongs to the enclosing
    // loop, if there is one.
    std::string Continue = Loops.empty() ? std::string() : Loops.back().ContinueLabel;
    Loops.push_back({ExitLabel, Continue, Scopes.size()});
    for (const Stmt *Child : Sections[I].Stmts) {
      if (failed() || terminated())
        break;
      stmt(Child);
    }
    Loops.pop_back();
    if (failed())
      return;
    std::string Fallthrough =
        I + 1 < Sections.size() ? Sections[I + 1].BodyLabel : ExitLabel;
    terminate("jmp #" + Fallthrough);
  }

  Cur = newNode(ExitLabel, "join");
}

void FunctionLowering::returnStmt(const ReturnStmt *S) {
  if (const Expr *Value = S->getRetValue()) {
    // The return value is computed *before* any scope closes: it may read a
    // variable that is about to die, and `return x;` must not lower to a read
    // of `x` after `x` has left scope.
    std::string Text = rvalue(Value);
    if (failed())
      return;
    unwindScopesTo(0, S->getBeginLoc());
    terminate("ret " + Text);
  } else {
    unwindScopesTo(0, S->getBeginLoc());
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

  // Some implicit casts preserve the lvalue rather than reading it: adding
  // `const`, or adjusting a receiver to a base subobject. The address is
  // unchanged, so look through them.
  if (const auto *Cast = dyn_cast<ImplicitCastExpr>(E)) {
    switch (Cast->getCastKind()) {
    case CK_NoOp:
    case CK_DerivedToBase:
    case CK_UncheckedDerivedToBase:
      return lvalue(Cast->getSubExpr());
    default:
      break;
    }
  }

  if (const auto *Ref = dyn_cast<DeclRefExpr>(E)) {
    const auto *VD = dyn_cast<VarDecl>(Ref->getDecl());
    if (!VD) {
      fail("reference to a non-variable declaration in an lvalue");
      return "0";
    }
    // Inside a lambda body a use of a captured variable names the *capture*,
    // not the original local — which lives in another procedure entirely.
    const CaptureBinding *Captured = capturedBinding(VD);
    std::string Slot = Captured                ? "&" + Captured->Name
                       : VD->hasGlobalStorage() ? "@" + globalName(VD)
                                                : "&" + varName(VD);
    // A by-reference capture holds an address, exactly like a reference
    // variable, so its lvalue is one dereference further in than its slot.
    bool Indirect =
        VD->getType()->isReferenceType() || (Captured && Captured->ByRef);
    if (!Indirect)
      return Slot;

    // A reference variable *holds* an address, so its lvalue is what it points
    // at, one dereference further in than the variable's own slot.
    QualType SlotTy = VD->getType();
    if (Captured && Captured->ByRef)
      SlotTy = Ctx.getPointerType(SlotTy.getNonReferenceType());
    std::string Ty = Types.lower(SlotTy);
    if (Ty.empty()) {
      fail("unsupported reference type: " + SlotTy.getAsString());
      return "0";
    }
    std::string Result = fresh();
    emit(Result + " = load " + Slot + " : " + Ty + locOf(E->getBeginLoc()));
    return Result;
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

  // A string literal is an array lvalue in static storage, so `"hi"` and
  // `&"hi"[0]` denote the same thing. `Const::Str` names that storage, which
  // makes the literal its own address — which is what array-to-pointer decay
  // hands to `printf`, and what `rvalue` already returns for the same node.
  //
  // Both paths agreeing is the point: without this case every procedure
  // containing a logging call was refused outright, and a refused procedure is
  // invisible to every checker.
  if (const auto *Lit = dyn_cast<StringLiteral>(E))
    return quote(literalBytes(Lit));

  // `__func__`, `__FUNCTION__`, `__PRETTY_FUNCTION__`. Clang has already
  // worked out the text; it is a string literal in static storage like any
  // other, and it appears in exactly the assertion and logging macros that
  // string literals were needed for.
  if (const auto *Predefined = dyn_cast<PredefinedExpr>(E))
    if (const StringLiteral *Name = Predefined->getFunctionName())
      return quote(literalBytes(Name));

  // `(struct Point){1, 2}` — an initializer list that needs somewhere to live.
  // Unlike a declaration's initializer it has no variable of its own, so it
  // gets a synthetic local, which is also what gives it an address to be an
  // lvalue at all.
  if (const auto *Compound = dyn_cast<CompoundLiteralExpr>(E)) {
    std::string Ty = Types.lower(Compound->getType());
    if (Ty.empty()) {
      fail("unsupported compound literal type: " +
           Compound->getType().getAsString());
      return "0";
    }
    std::string Name = synthLocal(Ty, "compound");
    emit("var_begin &" + Name + " : " + Ty + locOf(E->getBeginLoc()));
    if (!Scopes.empty())
      Scopes.back().push_back(Name);
    InitBudget = kInitializerBudget;
    initialize("&" + Name, Compound->getType(), Compound->getInitializer());
    return failed() ? "0" : "&" + Name;
  }

  fail(std::string("unsupported lvalue: ") + E->getStmtClassName());
  return "0";
}

std::string FunctionLowering::valueFor(const Expr *E, QualType Target) {
  return Target->isReferenceType() ? lvalue(E) : rvalue(E);
}

/// The type of the receiver a lambda captured with `[this]`, taken from the
/// closure class's capture field rather than from the call operator — whose own
/// `this` is the closure object.
static QualType enclosingThisType(const CXXRecordDecl *Lambda) {
  llvm::DenseMap<const ValueDecl *, FieldDecl *> Fields;
  FieldDecl *ThisField = nullptr;
  Lambda->getCaptureFields(Fields, ThisField);
  return ThisField ? ThisField->getType() : QualType();
}

const FunctionLowering::CaptureBinding *
FunctionLowering::capturedBinding(const VarDecl *VD) const {
  auto It = Captures.find(VD);
  return It == Captures.end() ? nullptr : &It->second;
}

/// A lambda is lowered to the IR's own closure form rather than to the closure
/// *class* Clang models it with.
///
/// The structural lowering — a record with a field per capture, plus an
/// `operator()` method — would be faithful to C++ and useless: it needs object
/// construction (which this frontend refuses) and it throws away the fact that
/// the thing is a closure, which is what a checker reasoning about captured
/// lifetimes needs. The first-class form keeps that, and is what ObjC blocks
/// and Hack closures will lower to as well.
std::string FunctionLowering::lambda(const LambdaExpr *E) {
  const CXXRecordDecl *Class = E->getLambdaClass();
  const CXXMethodDecl *Op = E->getCallOperator();
  if (!Class || !Op) {
    fail("unsupported lambda");
    return "0";
  }
  if (Op->isTemplated() || Op->getDescribedFunctionTemplate()) {
    fail("generic lambdas are not modelled");
    return "0";
  }

  std::string Text = "closure " + Types.procName(Op) + "(";
  bool First = true;
  auto Init = E->capture_init_begin();
  for (auto Capture = E->capture_begin(); Capture != E->capture_end();
       ++Capture, ++Init) {
    if (Capture->capturesVLAType()) {
      fail("a lambda capturing a variable-length array type");
      return "0";
    }

    std::string Name;
    QualType CapturedTy;
    bool ByRef = Capture->getCaptureKind() == LCK_ByRef;

    if (Capture->capturesThis()) {
      // `[this]` binds the *enclosing* receiver — not the closure object, which
      // is what `Op->getThisType()` would give. The capture field carries the
      // right type.
      Name = "this";
      CapturedTy = enclosingThisType(Class);
      if (CapturedTy.isNull()) {
        fail("a lambda capturing `this` outside a method");
        return "0";
      }
      ByRef = false;
    } else if (Capture->capturesVariable()) {
      const auto *VD = dyn_cast<VarDecl>(Capture->getCapturedVar());
      if (!VD) {
        fail("unsupported lambda capture");
        return "0";
      }
      Name = VD->getName().str();
      CapturedTy = VD->getType();
      // A by-reference capture holds the address, so the binding's type is a
      // pointer even though the source names the value.
      if (ByRef)
        CapturedTy = Ctx.getPointerType(CapturedTy.getNonReferenceType());
    } else {
      fail("unsupported lambda capture kind");
      return "0";
    }

    std::string Ty = Types.lower(CapturedTy);
    if (Ty.empty()) {
      fail("unsupported captured type: " + CapturedTy.getAsString());
      return "0";
    }

    // The initializer is evaluated in the *enclosing* scope, where the captured
    // variable is still an ordinary local.
    std::string Value;
    if (Capture->capturesThis()) {
      Value = fresh();
      emit(Value + " = load &this : " + Ty + locOf(E->getBeginLoc()));
    } else if (ByRef) {
      Value = lvalue(*Init);
    } else {
      Value = rvalue(*Init);
    }
    if (failed())
      return "0";

    if (!First)
      Text += ", ";
    First = false;
    Text += std::string(ByRef ? "ref " : "") + "&" + Name + " <- " + Value +
            " : " + Ty;
  }

  PendingLambdas.push_back(Class);
  return Text + ")";
}

std::string FunctionLowering::call(const CallExpr *E, bool WantValue) {
  const FunctionDecl *Callee = E->getDirectCallee();

  std::string CalleeText;
  bool Indirect = false;
  bool Virtual = false;
  std::string Args;

  // Invoking a closure — `f(1)` where `f` holds a lambda — reaches Clang as
  // `operator()`. In the IR it is an indirect call through the closure value,
  // which is what lets a domain that tracked the closure resolve the target.
  if (const auto *OpCall = dyn_cast<CXXOperatorCallExpr>(E);
      OpCall && OpCall->getOperator() == OO_Call) {
    const Expr *Receiver = OpCall->getArg(0);
    std::string Slot = lvalue(Receiver);
    std::string SlotTy = typeOf(Receiver);
    if (failed())
      return "0";
    std::string Loaded = fresh();
    emit(Loaded + " = load " + Slot + " : " + SlotTy + locOf(E->getBeginLoc()));

    std::string Args;
    for (unsigned I = 1; I < OpCall->getNumArgs(); ++I) {
      const Expr *Arg = OpCall->getArg(I);
      std::string Value = rvalue(Arg);
      std::string Ty = typeOf(Arg);
      if (failed())
        return "0";
      if (!Args.empty())
        Args += ", ";
      Args += Value + " : " + Ty;
    }
    std::string RetTy = typeOf(E);
    if (failed())
      return "0";

    if (!WantValue || E->getType()->isVoidType()) {
      emit("call [indirect] " + Loaded + "(" + Args + ") : " + RetTy +
           locOf(E->getBeginLoc()));
      return "0";
    }
    std::string Result = fresh();
    emit(Result + " = call [indirect] " + Loaded + "(" + Args + ") : " + RetTy +
         locOf(E->getBeginLoc()));
    return Result;
  }

  // A method call passes the receiver as an explicit first argument, so the
  // IR has one call form rather than two.
  if (const auto *Member = dyn_cast<CXXMemberCallExpr>(E)) {
    const auto *ME = dyn_cast<MemberExpr>(Member->getCallee()->IgnoreParens());
    const auto *Method = dyn_cast_or_null<CXXMethodDecl>(Member->getMethodDecl());
    if (!ME || !Method) {
      fail("unsupported method call");
      return "0";
    }
    if (Method->isStatic()) {
      fail("static member calls are not modelled");
      return "0";
    }
    std::string Receiver =
        ME->isArrow() ? rvalue(ME->getBase()) : lvalue(ME->getBase());
    std::string ReceiverTy = Types.lower(Method->getThisType());
    if (failed() || ReceiverTy.empty()) {
      fail("unsupported receiver type in a method call");
      return "0";
    }
    Args = Receiver + " : " + ReceiverTy;
    // A qualified call (`b->Base::f()`) names its target statically.
    Virtual = Method->isVirtual() && !ME->hasQualifier();
    CalleeText = Types.procName(Method);
  } else if (Callee) {
    CalleeText = Types.procName(Callee);
  } else {
    CalleeText = rvalue(E->getCallee());
    Indirect = true;
  }
  if (failed())
    return "0";

  for (unsigned I = 0; I < E->getNumArgs(); ++I) {
    const Expr *Arg = E->getArg(I);
    QualType Target = Callee && I < Callee->getNumParams()
                          ? Callee->getParamDecl(I)->getType()
                          : Arg->getType();
    std::string Value = valueFor(Arg, Target);
    std::string Ty = Types.lower(Target);
    if (Ty.empty())
      fail("unsupported argument type: " + Target.getAsString());
    if (failed())
      return "0";
    if (!Args.empty())
      Args += ", ";
    Args += Value + " : " + Ty;
  }

  std::string RetTy = typeOf(E);
  if (failed())
    return "0";

  // `[virtual]` and `[indirect]` are mutually exclusive descriptions of how the
  // callee is reached; `[noreturn]` is orthogonal and can accompany either.
  std::string Flags;
  if (Virtual)
    Flags += "[virtual] ";
  else if (Indirect)
    Flags += "[indirect] ";

  // Clang already knows: `abort`, `exit`, `_Exit`, `longjmp`, anything marked
  // `_Noreturn` or `__attribute__((noreturn))`. Passing it through is tier-2
  // modelling in the sense of `docs/MODELS.md` — a fact about the declaration,
  // recorded by the frontend, interpreted by whoever cares. Without it, code
  // after `abort()` looks reachable to every analysis.
  if (const FunctionDecl *Callee = E->getDirectCallee();
      Callee && Callee->isNoReturn())
    Flags += "[noreturn] ";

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

std::string FunctionLowering::synthLocal(const std::string &Ty, const char *Prefix) {
  std::string Name = std::string(Prefix) + "_" + std::to_string(NextLabel++);
  Locals.emplace_back(Name, Ty);
  return Name;
}

/// Whether `E` already evaluates to 0 or 1, so comparing it against zero would
/// only add noise. In C the comparison and logical operators have type `int`,
/// but their value is always a truth value.
static bool alreadyBoolean(const Expr *E) {
  E = E->IgnoreParenImpCasts();
  if (E->getType().getCanonicalType()->isBooleanType())
    return true;
  if (const auto *Bin = dyn_cast<BinaryOperator>(E))
    return Bin->isComparisonOp() || Bin->isLogicalOp();
  if (const auto *Un = dyn_cast<UnaryOperator>(E))
    return Un->getOpcode() == UO_LNot;
  return false;
}

std::string FunctionLowering::nonzero(const Expr *E, const std::string &Text) {
  if (alreadyBoolean(E))
    return Text;
  QualType QT = E->getType().getCanonicalType();
  return "(" + Text + " != " + (QT->isPointerType() ? "null" : "0") + ")";
}

/// `a && b` and `a || b`. The result travels through a synthetic local because
/// the two arms join, and IR expressions cannot span a control-flow merge.
std::string FunctionLowering::shortCircuit(const BinaryOperator *E) {
  bool IsAnd = E->getOpcode() == BO_LAnd;
  std::string Ty = typeOf(E);
  if (failed())
    return "0";

  std::string Slot = synthLocal(Ty, IsAnd ? "and" : "or");
  std::string Lhs = rvalue(E->getLHS());
  if (failed())
    return "0";
  std::string Loc = locOf(E->getBeginLoc());

  // The answer when the left operand alone decides it.
  emit("store &" + Slot + " <- " + (IsAnd ? "0" : "1") + " : " + Ty + Loc);

  std::string RhsLabel = freshLabel(IsAnd ? "and_rhs" : "or_rhs");
  std::string SkipLabel = freshLabel(IsAnd ? "and_skip" : "or_skip");
  std::string JoinLabel = freshLabel(IsAnd ? "and_join" : "or_join");
  unsigned RhsIdx = newNode(RhsLabel, "prune");
  unsigned SkipIdx = newNode(SkipLabel, "prune");
  terminate("jmp #" + RhsLabel + ", #" + SkipLabel);

  // `&&` evaluates the right operand when the left is true, `||` when false.
  std::string Guard = nonzero(E->getLHS(), Lhs);
  Cur = RhsIdx;
  emit("prune [bool] " + std::string(IsAnd ? "" : "not ") + Guard + Loc);
  std::string Rhs = rvalue(E->getRHS());
  if (failed())
    return "0";
  emit("store &" + Slot + " <- " + nonzero(E->getRHS(), Rhs) + " : " + Ty + Loc);
  terminate("jmp #" + JoinLabel);

  Cur = SkipIdx;
  emit("prune [bool] " + std::string(IsAnd ? "not " : "") + Guard + Loc);
  terminate("jmp #" + JoinLabel);

  Cur = newNode(JoinLabel, "join");
  std::string Result = fresh();
  emit(Result + " = load &" + Slot + " : " + Ty + Loc);
  return Result;
}

std::string FunctionLowering::conditional(const ConditionalOperator *E) {
  std::string Ty = typeOf(E);
  if (failed())
    return "0";
  bool Void = E->getType()->isVoidType();

  std::string Slot = Void ? std::string() : synthLocal(Ty, "cond");
  std::string Cond = rvalue(E->getCond());
  if (failed())
    return "0";
  std::string Loc = locOf(E->getBeginLoc());
  std::string Guard = nonzero(E->getCond(), Cond);

  std::string TrueLabel = freshLabel("cond_true");
  std::string FalseLabel = freshLabel("cond_false");
  std::string JoinLabel = freshLabel("cond_join");
  unsigned TrueIdx = newNode(TrueLabel, "prune");
  unsigned FalseIdx = newNode(FalseLabel, "prune");
  terminate("jmp #" + TrueLabel + ", #" + FalseLabel);

  for (bool Taken : {true, false}) {
    Cur = Taken ? TrueIdx : FalseIdx;
    emit("prune [bool] " + std::string(Taken ? "" : "not ") + Guard + Loc);
    std::string Value = rvalue(Taken ? E->getTrueExpr() : E->getFalseExpr());
    if (failed())
      return "0";
    if (!Void)
      emit("store &" + Slot + " <- " + Value + " : " + Ty + Loc);
    terminate("jmp #" + JoinLabel);
  }

  Cur = newNode(JoinLabel, "join");
  if (Void)
    return "0";
  std::string Result = fresh();
  emit(Result + " = load &" + Slot + " : " + Ty + Loc);
  return Result;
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

  // An enum constant is its value. Clang leaves it as a bare `DeclRefExpr`
  // with no `LValueToRValue` cast, because an enumerator is already an rvalue
  // — so without this case it falls all the way through to "unsupported
  // expression", which took out every procedure in `tinyexpr` that mentioned a
  // token kind. Enum constants name states, error codes and register fields in
  // roughly all embedded C, so this is not a corner.
  if (const auto *Ref = dyn_cast<DeclRefExpr>(E))
    if (const auto *Enumerator = dyn_cast<EnumConstantDecl>(Ref->getDecl())) {
      llvm::SmallString<32> Text;
      Enumerator->getInitVal().toString(Text, 10);
      return Text.str().str();
    }
  if (const auto *Lit = dyn_cast<CharacterLiteral>(E))
    return std::to_string(Lit->getValue());
  if (const auto *Lit = dyn_cast<FloatingLiteral>(E)) {
    llvm::SmallString<32> Text;
    Lit->getValue().toString(Text);
    std::string Out = Text.str().str();
    // Give it a fractional part unless it already has one or an exponent, so
    // the textual IR reads it back as a float rather than an integer. Clang
    // writes the exponent in either case (`1e10`, `2.5E-16`).
    if (Out.find('.') == std::string::npos &&
        Out.find_first_of("eE") == std::string::npos)
      Out += ".0";
    return Out;
  }
  if (const auto *Lit = dyn_cast<StringLiteral>(E))
    return quote(literalBytes(Lit));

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

  if (const auto *Cleanups = dyn_cast<ExprWithCleanups>(E)) {
    // Objects needing cleanup mean destructors run here, and this frontend does
    // not model object lifetime. Refusing is what keeps the omission visible.
    if (Cleanups->getNumObjects() != 0) {
      fail("an expression whose temporaries need destruction");
      return "0";
    }
    return rvalue(Cleanups->getSubExpr());
  }

  if (const auto *Lambda = dyn_cast<LambdaExpr>(E))
    return lambda(Lambda);

  if (isa<BinaryConditionalOperator>(E)) {
    fail("the GNU `?:` shorthand is not modelled");
    return "0";
  }
  if (const auto *Cond = dyn_cast<ConditionalOperator>(E))
    return conditional(Cond);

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
      return shortCircuit(Bin);
    // `a, b` — evaluate the left for its effects, then take the right. Unlike
    // `&&` this needs no control flow, since both sides always run.
    case BO_Comma:
      discard(Bin->getLHS());
      return failed() ? "0" : rvalue(Bin->getRHS());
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

  if (isa<GNUNullExpr>(E) || isa<CXXNullPtrLiteralExpr>(E))
    return "null";
  if (const auto *Lit = dyn_cast<CXXBoolLiteralExpr>(E))
    return Lit->getValue() ? "1" : "0";

  if (isa<CXXThisExpr>(E)) {
    std::string Ty = typeOf(E);
    if (failed())
      return "0";
    std::string Result = fresh();
    emit(Result + " = load &this : " + Ty + locOf(E->getBeginLoc()));
    return Result;
  }

  fail(std::string("unsupported expression: ") + E->getStmtClassName());
  return "0";
}

/// Lower a lambda's call operator as a procedure whose environment is declared
/// with `capture`.
///
/// Clang's AST is convenient here: inside a lambda body a use of a captured
/// variable is still a `DeclRefExpr` to the *original* `VarDecl` — the rewrite
/// to a member access only happens in CodeGen. So binding the captures is a
/// matter of noting which `VarDecl`s they are, and `lvalue` does the rest.
std::string FunctionLowering::lowerCallOperator(const CXXRecordDecl *Lambda) {
  const CXXMethodDecl *Op = Lambda->getLambdaCallOperator();
  if (!Op || !Op->hasBody())
    return {};

  // Collect the bindings before lowering, so uses inside the body resolve.
  std::map<const VarDecl *, CaptureBinding> Bindings;
  std::vector<std::pair<std::string, std::string>> Declarations;
  bool CapturesThis = false;

  for (const LambdaCapture &Capture : Lambda->captures()) {
    if (Capture.capturesThis()) {
      CapturesThis = true;
      std::string Ty = Types.lower(enclosingThisType(Lambda));
      if (Ty.empty())
        return {};
      Declarations.emplace_back("this", Ty);
      continue;
    }
    if (!Capture.capturesVariable())
      return {};
    const auto *VD = dyn_cast<VarDecl>(Capture.getCapturedVar());
    if (!VD)
      return {};

    bool ByRef = Capture.getCaptureKind() == LCK_ByRef;
    QualType SlotTy = VD->getType();
    if (ByRef)
      SlotTy = Ctx.getPointerType(SlotTy.getNonReferenceType());
    std::string Ty = Types.lower(SlotTy);
    if (Ty.empty())
      return {};

    std::string Name = VD->getName().str();
    Bindings[VD] = CaptureBinding{Name, ByRef};
    Declarations.emplace_back(Name, Ty);
  }

  // Always: a lambda's state is its captures, so the closure object is never
  // an implicit formal. `CapturesThis` only says whether one of those captures
  // happens to be the *enclosing* receiver.
  (void)CapturesThis;
  return lowerWithCaptures(Op, Bindings, Declarations, /*SuppressThis=*/true);
}

// --------------------------------------------------------------------- driver

std::string FunctionLowering::lower(const FunctionDecl *FD) {
  return lowerWithCaptures(FD, {}, {}, /*SuppressThis=*/false);
}

std::string FunctionLowering::lowerWithCaptures(
    const FunctionDecl *FD,
    const std::map<const clang::VarDecl *, CaptureBinding> &Bindings,
    const std::vector<std::pair<std::string, std::string>> &CaptureDecls,
    bool SuppressThis) {
  Failure.clear();
  NextTemp = NextLabel = 0;
  Nodes.clear();
  Terminated.clear();
  Locals.clear();
  VarNames.clear();
  NameUses.clear();
  Loops.clear();
  Scopes.clear();
  LabelDepths.clear();
  LabelNodes.clear();
  Captures = Bindings;
  Captured = CaptureDecls;
  for (const auto &Decl : CaptureDecls)
    NameUses[Decl.first] = 1;

  if (isa<CXXConstructorDecl>(FD) || isa<CXXDestructorDecl>(FD)) {
    fail("constructors and destructors are not modelled");
    return {};
  }
  if (FD->isTemplateInstantiation() || FD->getDescribedFunctionTemplate()) {
    fail("templates are not modelled");
    return {};
  }

  std::string RetTy = Types.lower(FD->getReturnType());
  if (RetTy.empty()) {
    fail("unsupported return type: " + FD->getReturnType().getAsString());
    return {};
  }

  std::string Formals;
  // A method's receiver is an ordinary formal named `this`, so the rest of the
  // lowering never has to know it is looking at a method.
  if (const auto *Method = dyn_cast<CXXMethodDecl>(FD);
      Method && !SuppressThis) {
    if (Method->isStatic()) {
      fail("static member functions are not modelled");
      return {};
    }
    std::string ThisTy = Types.lower(Method->getThisType());
    if (ThisTy.empty()) {
      fail("unsupported receiver type");
      return {};
    }
    Formals = "&this : " + ThisTy;
    NameUses["this"] = 1; // so a parameter named `this` cannot collide
  }

  for (unsigned I = 0; I < FD->getNumParams(); ++I) {
    const ParmVarDecl *P = FD->getParamDecl(I);
    std::string Ty = Types.lower(P->getType());
    if (Ty.empty()) {
      fail("unsupported parameter type: " + P->getType().getAsString());
      return {};
    }
    std::string Name = varName(P);
    if (!Formals.empty())
      Formals += ", ";
    Formals += "&" + Name + " : " + Ty;
  }
  if (FD->isVariadic()) {
    fail("variadic functions are not modelled");
    return {};
  }

  // Before lowering: work out how many scopes are open at each label, so a
  // forward `goto` knows how far to unwind when it is emitted. The body itself
  // is a `CompoundStmt`, and `stmt` will open a scope for it, so start at zero
  // and let the walk count that one.
  recordLabelDepths(FD->getBody(), 0);

  Cur = newNode("entry", "start");
  stmt(FD->getBody());
  if (failed())
    return {};

  // A function that runs off the end returns nothing observable.
  if (!Terminated[Cur])
    terminate(FD->getReturnType()->isVoidType() ? "ret" : "unreachable");

  std::ostringstream Out;
  Out << "define " << Types.procName(FD) << "(" << Formals << ") : " << RetTy
      << locOf(FD->getLocation()) << " {\n";
  for (const auto &Local : Locals)
    Out << "  local &" << Local.first << " : " << Local.second << ";\n";
  for (const auto &Capture : Captured)
    Out << "  capture &" << Capture.first << " : " << Capture.second << ";\n";
  if (!Locals.empty() || !Captured.empty())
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
