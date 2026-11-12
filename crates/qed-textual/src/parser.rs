//! Recursive-descent parser for the textual IR.

use crate::error::{ParseError, Pos};
use crate::lexer::{Tok, Token, tokenize};
use qed_ir::cfg::{JumpTarget, Node, NodeId, NodeKind, ProcAttributes, Procdesc, Terminator};
use qed_ir::exp::{BinOp, CaptureMode, Captured, Const, Exp, FloatBits, UnOp};
use qed_ir::instr::{CallFlags, Instr, Metadata, PruneKind};
use qed_ir::name::{
    Annotation, Fieldname, Ident, Language, Procname, Pvar, PvarKind, TypeName,
};
use qed_ir::tenv::{FieldDecl, StructDecl};
use qed_ir::typ::FloatTy;
use qed_ir::{Global, Loc, Module, Symbol, Ty};
use std::collections::HashMap;

type Result<T> = std::result::Result<T, ParseError>;

/// Parse a module from textual IR.
pub fn parse_module(source: &str) -> Result<Module> {
    let tokens = tokenize(source)?;
    Parser {
        tokens,
        at: 0,
        pvar_kinds: HashMap::new(),
    }
    .module()
}

/// Words that introduce an expression and can therefore never name a type.
const EXP_KEYWORDS: [&str; 5] = ["null", "fun", "closure", "exn", "sizeof"];

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    /// Program-variable kinds in scope, so `&x` resolves to the right `Pvar`.
    /// Populated from the current procedure's formals, locals, and captures.
    pvar_kinds: HashMap<Symbol, PvarKind>,
}

impl Parser {
    // ---- token helpers -----------------------------------------------------

    fn peek(&self) -> &Tok {
        &self.tokens[self.at].tok
    }

    fn peek_at(&self, offset: usize) -> &Tok {
        match self.tokens.get(self.at + offset) {
            Some(token) => &token.tok,
            None => &Tok::Eof,
        }
    }

    fn pos(&self) -> Pos {
        self.tokens[self.at].pos
    }

    fn bump(&mut self) -> Tok {
        let tok = self.tokens[self.at].tok.clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        tok
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(ParseError::new(self.pos(), message))
    }

    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == tok {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, tok: Tok) -> Result<()> {
        if self.peek() == &tok {
            self.bump();
            Ok(())
        } else {
            self.error(format!(
                "expected {}, found {}",
                tok.describe(),
                self.peek().describe()
            ))
        }
    }

    fn eat_word(&mut self, word: &str) -> bool {
        match self.peek() {
            Tok::Word(found) if found.as_str() == word => {
                self.bump();
                true
            }
            _ => false,
        }
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(self.peek(), Tok::Word(found) if found.as_str() == word)
    }

    fn expect_word(&mut self) -> Result<Symbol> {
        match self.bump() {
            Tok::Word(word) => Ok(word),
            other => {
                self.at -= 1;
                self.error(format!("expected a name, found {}", other.describe()))
            }
        }
    }

    fn expect_int(&mut self) -> Result<i128> {
        match self.bump() {
            Tok::Int(value) => Ok(value),
            other => {
                self.at -= 1;
                self.error(format!("expected an integer, found {}", other.describe()))
            }
        }
    }

    fn expect_label(&mut self) -> Result<Symbol> {
        match self.bump() {
            Tok::Label(label) => Ok(label),
            other => {
                self.at -= 1;
                self.error(format!("expected a node label, found {}", other.describe()))
            }
        }
    }

    // ---- module ------------------------------------------------------------

    fn module(mut self) -> Result<Module> {
        let mut module = Module::new(Language::C);
        let mut pending: Vec<Annotation> = Vec::new();

        loop {
            match self.peek().clone() {
                Tok::Eof => break,
                Tok::Dot(_) if self.peek_at(1) == &Tok::Assign => self.directive(&mut module)?,
                Tok::Dot(_) => pending.push(self.annotation()?),
                Tok::Word(word) => match word.as_str() {
                    "type" => {
                        let decl = self.struct_decl(std::mem::take(&mut pending))?;
                        module.tenv.declare(decl);
                    }
                    "global" => module.globals.push(self.global_decl()?),
                    "declare" => {
                        self.bump();
                        let attrs = self.proc_attrs(std::mem::take(&mut pending), false)?;
                        module.declarations.push(attrs);
                    }
                    "define" => {
                        let proc = self.proc_def(std::mem::take(&mut pending))?;
                        module.procedures.push(proc);
                    }
                    other => {
                        return self.error(format!(
                            "expected `type`, `global`, `declare`, or `define`, found `{other}`"
                        ));
                    }
                },
                other => {
                    return self.error(format!("expected a declaration, found {}", other.describe()));
                }
            }
        }

        if !pending.is_empty() {
            return self.error("annotations must be followed by a declaration");
        }
        Ok(module)
    }

    fn directive(&mut self, module: &mut Module) -> Result<()> {
        let Tok::Dot(name) = self.bump() else {
            unreachable!("caller checked for a directive")
        };
        self.expect(Tok::Assign)?;
        match name.as_str() {
            "language" => {
                let word = self.expect_word()?;
                match Language::parse(word.as_str()) {
                    Some(language) => module.language = language,
                    None => return self.error(format!("unknown source language `{word}`")),
                }
            }
            "source" => match self.bump() {
                Tok::Str(path) => module.source_file = Some(path),
                other => {
                    self.at -= 1;
                    return self
                        .error(format!("expected a quoted path, found {}", other.describe()));
                }
            },
            other => return self.error(format!("unknown directive `.{other}`")),
        }
        Ok(())
    }

    fn annotation(&mut self) -> Result<Annotation> {
        let Tok::Dot(name) = self.bump() else {
            unreachable!("caller checked for an annotation")
        };
        let mut annotation = Annotation::new(name);
        if self.eat(&Tok::LParen) {
            while !self.eat(&Tok::RParen) {
                match self.bump() {
                    Tok::Word(arg) | Tok::Str(arg) => annotation.args.push(arg),
                    other => {
                        self.at -= 1;
                        return self.error(format!(
                            "expected an annotation argument, found {}",
                            other.describe()
                        ));
                    }
                }
                if !self.eat(&Tok::Comma) {
                    self.expect(Tok::RParen)?;
                    break;
                }
            }
        }
        Ok(annotation)
    }

    // ---- declarations ------------------------------------------------------

    fn struct_decl(&mut self, annotations: Vec<Annotation>) -> Result<StructDecl> {
        self.expect_word()?; // `type`
        let name = TypeName::new(self.expect_word()?);
        let mut decl = StructDecl::new(name);
        decl.annotations = annotations;

        if self.eat(&Tok::Colon) {
            loop {
                decl.supers.push(TypeName::new(self.expect_word()?));
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }

        self.expect(Tok::LBrace)?;
        let mut field_annotations = Vec::new();
        while !self.eat(&Tok::RBrace) {
            if matches!(self.peek(), Tok::Dot(_)) {
                field_annotations.push(self.annotation()?);
                continue;
            }
            if self.eat_word("method") {
                decl.methods.push(self.procname()?);
                self.expect(Tok::Semi)?;
                continue;
            }
            let field = Fieldname::new(self.expect_word()?);
            self.expect(Tok::Colon)?;
            let ty = self.ty()?;
            self.expect(Tok::Semi)?;
            let mut field_decl = FieldDecl::new(field, ty);
            field_decl.annotations = std::mem::take(&mut field_annotations);
            decl.fields.push(field_decl);
        }
        Ok(decl)
    }

    fn global_decl(&mut self) -> Result<Global> {
        self.expect_word()?; // `global`
        let internal = self.eat_word("static");
        let readonly = self.eat_word("const");
        let Tok::At(name) = self.bump() else {
            self.at -= 1;
            return self.error("a global's name must be written `@name`");
        };
        self.expect(Tok::Colon)?;
        let ty = self.ty()?;
        let init = if self.eat(&Tok::Assign) {
            let negative = self.eat(&Tok::Minus);
            let value = self.expect_int()?;
            Some(if negative { -value } else { value })
        } else {
            None
        };
        let loc = self.optional_loc()?;
        Ok(Global {
            pvar: Pvar::global(name),
            ty,
            loc,
            init,
            readonly,
            internal,
        })
    }

    fn proc_attrs(&mut self, annotations: Vec<Annotation>, is_defined: bool) -> Result<ProcAttributes> {
        let name = self.procname()?;
        self.expect(Tok::LParen)?;
        let mut formals = Vec::new();
        while !self.eat(&Tok::RParen) {
            let pvar = self.pvar_binding(PvarKind::Formal)?;
            self.expect(Tok::Colon)?;
            formals.push((pvar, self.ty()?));
            if !self.eat(&Tok::Comma) {
                self.expect(Tok::RParen)?;
                break;
            }
        }
        self.expect(Tok::Colon)?;
        let ret_ty = self.ty()?;
        let loc = self.optional_loc()?;

        let mut attrs = ProcAttributes::new(name, ret_ty);
        attrs.formals = formals;
        attrs.loc = loc;
        attrs.is_defined = is_defined;
        attrs.annotations = annotations;
        Ok(attrs)
    }

    fn procname(&mut self) -> Result<Procname> {
        let first = self.expect_word()?;
        let mut name = if self.eat(&Tok::ColonColon) {
            Procname::method(TypeName(first), self.expect_word()?)
        } else {
            Procname::simple(first)
        };
        // A mangled name, `f<_Z1fi>`. Only treat `<` this way when the shape
        // matches exactly, so `fun f < 3` still parses as a comparison.
        if self.peek() == &Tok::Lt
            && matches!(self.peek_at(1), Tok::Word(_))
            && self.peek_at(2) == &Tok::Gt
        {
            self.bump();
            name = name.with_mangled(self.expect_word()?);
            self.bump();
        }
        // A translation-unit qualifier, `helper@parse_c_3f2a91b4`. Only
        // internal-linkage procedures carry one: two units that each define a
        // `static helper` define two different procedures, and without this
        // they collapse into one name.
        if let Tok::At(unit) = self.peek().clone() {
            self.bump();
            name = name.in_unit(unit);
        }
        Ok(name)
    }

    fn pvar_binding(&mut self, kind: PvarKind) -> Result<Pvar> {
        match self.bump() {
            Tok::Amp(name) => {
                self.pvar_kinds.insert(name, kind);
                Ok(Pvar::new(name, kind))
            }
            other => {
                self.at -= 1;
                self.error(format!(
                    "expected a variable name written `&name`, found {}",
                    other.describe()
                ))
            }
        }
    }

    /// Resolve a `&name` use against the kinds declared in this procedure.
    fn pvar_use(&mut self, name: Symbol) -> Pvar {
        let kind = self.pvar_kinds.get(&name).copied().unwrap_or(PvarKind::Local);
        Pvar::new(name, kind)
    }

    fn proc_def(&mut self, annotations: Vec<Annotation>) -> Result<Procdesc> {
        self.expect_word()?; // `define`
        self.pvar_kinds.clear();
        let mut attrs = self.proc_attrs(annotations, true)?;
        self.expect(Tok::LBrace)?;

        loop {
            let kind = if self.is_word("local") {
                PvarKind::Local
            } else if self.is_word("capture") {
                PvarKind::Captured
            } else {
                break;
            };
            self.bump();
            loop {
                let pvar = self.pvar_binding(kind)?;
                self.expect(Tok::Colon)?;
                let ty = self.ty()?;
                match kind {
                    PvarKind::Captured => attrs.captured.push((pvar, ty)),
                    _ => attrs.locals.push((pvar, ty)),
                }
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::Semi)?;
        }

        let mut raw_nodes = Vec::new();
        while matches!(self.peek(), Tok::Label(_)) {
            raw_nodes.push(self.node()?);
        }
        self.expect(Tok::RBrace)?;

        if raw_nodes.is_empty() {
            return self.error("a defined procedure needs at least one node");
        }
        self.resolve(attrs, raw_nodes)
    }

    // ---- nodes -------------------------------------------------------------

    fn node(&mut self) -> Result<RawNode> {
        let label = self.expect_label()?;
        let mut params = Vec::new();
        if self.eat(&Tok::LParen) {
            while !self.eat(&Tok::RParen) {
                let Tok::Local(name) = self.bump() else {
                    self.at -= 1;
                    return self.error("a node parameter must be written `%name`");
                };
                self.expect(Tok::Colon)?;
                params.push((Ident::new(name), self.ty()?));
                if !self.eat(&Tok::Comma) {
                    self.expect(Tok::RParen)?;
                    break;
                }
            }
        }

        let mut kind = NodeKind::Stmt;
        if self.eat(&Tok::LBrack) {
            let word = self.expect_word()?;
            match NodeKind::parse(word.as_str()) {
                Some(parsed) => kind = parsed,
                None => return self.error(format!("unknown node kind `{word}`")),
            }
            self.expect(Tok::RBrack)?;
        }

        let loc = self.optional_loc()?;

        let mut unwind = Vec::new();
        if self.eat_word("unwind") {
            loop {
                unwind.push(self.expect_label()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        self.expect(Tok::Colon)?;

        let mut instrs = Vec::new();
        while self.starts_instr() {
            instrs.push(self.instr()?);
        }
        let terminator = self.terminator()?;

        Ok(RawNode {
            label,
            kind,
            loc,
            params,
            instrs,
            terminator,
            unwind,
        })
    }

    fn starts_instr(&self) -> bool {
        match self.peek() {
            Tok::Local(_) => true,
            Tok::Word(word) => matches!(
                word.as_str(),
                "store"
                    | "prune"
                    | "call"
                    | "var_begin"
                    | "var_end"
                    | "exit_scope"
                    | "nullify"
                    | "abstract"
                    | "catch_entry"
            ),
            _ => false,
        }
    }

    fn instr(&mut self) -> Result<Instr> {
        if let Tok::Local(name) = self.peek().clone() {
            self.bump();
            self.expect(Tok::Assign)?;
            let id = Ident::new(name);
            if self.eat_word("load") {
                let exp = self.exp()?;
                self.expect(Tok::Colon)?;
                let ty = self.ty()?;
                let loc = self.optional_loc()?;
                return Ok(Instr::Load { id, exp, ty, loc });
            }
            if self.is_word("call") {
                return self.call(Some(id));
            }
            return self.error("expected `load` or `call` after `=`");
        }

        let word = match self.peek() {
            Tok::Word(word) => *word,
            other => return self.error(format!("expected an instruction, found {}", other.describe())),
        };
        match word.as_str() {
            "store" => {
                self.bump();
                let lhs = self.exp()?;
                self.expect(Tok::LArrow)?;
                let rhs = self.exp()?;
                self.expect(Tok::Colon)?;
                let ty = self.ty()?;
                let loc = self.optional_loc()?;
                Ok(Instr::Store { lhs, ty, rhs, loc })
            }
            "prune" => {
                self.bump();
                let mut kind = PruneKind::If;
                if self.eat(&Tok::LBrack) {
                    let name = self.expect_word()?;
                    match PruneKind::parse(name.as_str()) {
                        Some(parsed) => kind = parsed,
                        None => return self.error(format!("unknown prune kind `{name}`")),
                    }
                    self.expect(Tok::RBrack)?;
                }
                let true_branch = !self.eat_word("not");
                let cond = self.exp()?;
                let loc = self.optional_loc()?;
                Ok(Instr::Prune {
                    cond,
                    true_branch,
                    kind,
                    loc,
                })
            }
            "call" => self.call(None),
            _ => self.metadata(),
        }
    }

    fn call(&mut self, ret_id: Option<Ident>) -> Result<Instr> {
        self.expect_word()?; // `call`
        let mut flags = CallFlags::default();
        if self.eat(&Tok::LBrack) {
            loop {
                let name = self.expect_word()?;
                match name.as_str() {
                    "virtual" => flags.is_virtual = true,
                    "indirect" => flags.is_indirect = true,
                    "noreturn" => flags.no_return = true,
                    other => return self.error(format!("unknown call flag `{other}`")),
                }
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::RBrack)?;
        }

        let callee = self.callee()?;
        self.expect(Tok::LParen)?;
        let mut args = Vec::new();
        while !self.eat(&Tok::RParen) {
            let arg = self.exp()?;
            self.expect(Tok::Colon)?;
            args.push((arg, self.ty()?));
            if !self.eat(&Tok::Comma) {
                self.expect(Tok::RParen)?;
                break;
            }
        }
        self.expect(Tok::Colon)?;
        let ret_ty = self.ty()?;
        let loc = self.optional_loc()?;

        Ok(Instr::Call {
            ret: ret_id,
            ret_ty,
            callee,
            args,
            flags,
            loc,
        })
    }

    /// A call target: either a bare procedure name or any expression.
    fn callee(&mut self) -> Result<Exp> {
        if matches!(self.peek(), Tok::Word(word) if !EXP_KEYWORDS.contains(&word.as_str())) {
            return Ok(Exp::Const(Const::Fun(self.procname()?)));
        }
        self.exp()
    }

    fn metadata(&mut self) -> Result<Instr> {
        let word = self.expect_word()?;
        let md = match word.as_str() {
            "var_begin" => {
                let pvar = self.pvar_operand()?;
                self.expect(Tok::Colon)?;
                Metadata::VariableLifetimeBegins {
                    pvar,
                    ty: self.ty()?,
                }
            }
            "var_end" => Metadata::VariableLifetimeEnds {
                pvar: self.pvar_operand()?,
            },
            "exit_scope" => {
                let mut pvars = vec![self.pvar_operand()?];
                while self.eat(&Tok::Comma) {
                    pvars.push(self.pvar_operand()?);
                }
                Metadata::ExitScope { pvars }
            }
            "nullify" => Metadata::Nullify {
                pvar: self.pvar_operand()?,
            },
            "abstract" => Metadata::Abstract,
            "catch_entry" => Metadata::CatchEntry,
            other => return self.error(format!("unknown instruction `{other}`")),
        };
        let loc = self.optional_loc()?;
        Ok(Instr::Metadata { md, loc })
    }

    fn pvar_operand(&mut self) -> Result<Pvar> {
        match self.bump() {
            Tok::Amp(name) => Ok(self.pvar_use(name)),
            Tok::At(name) => Ok(Pvar::global(name)),
            other => {
                self.at -= 1;
                self.error(format!("expected a variable, found {}", other.describe()))
            }
        }
    }

    fn terminator(&mut self) -> Result<RawTerminator> {
        let word = match self.peek() {
            Tok::Word(word) => *word,
            other => {
                return self.error(format!(
                    "expected `jmp`, `ret`, `throw`, or `unreachable`, found {}",
                    other.describe()
                ));
            }
        };
        self.bump();
        match word.as_str() {
            "jmp" => {
                let mut targets = Vec::new();
                loop {
                    let label = self.expect_label()?;
                    let mut args = Vec::new();
                    if self.eat(&Tok::LParen) {
                        while !self.eat(&Tok::RParen) {
                            args.push(self.exp()?);
                            if !self.eat(&Tok::Comma) {
                                self.expect(Tok::RParen)?;
                                break;
                            }
                        }
                    }
                    targets.push(RawJump { label, args });
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                Ok(RawTerminator::Jump(targets))
            }
            "ret" => {
                if matches!(self.peek(), Tok::Label(_) | Tok::RBrace) {
                    Ok(RawTerminator::Ret(None))
                } else {
                    Ok(RawTerminator::Ret(Some(self.exp()?)))
                }
            }
            "throw" => Ok(RawTerminator::Throw(self.exp()?)),
            "unreachable" => Ok(RawTerminator::Unreachable),
            other => self.error(format!("`{other}` is not a terminator")),
        }
    }

    fn resolve(&mut self, attrs: ProcAttributes, raw_nodes: Vec<RawNode>) -> Result<Procdesc> {
        let mut ids: HashMap<Symbol, NodeId> = HashMap::new();
        for (index, raw) in raw_nodes.iter().enumerate() {
            if ids.insert(raw.label, NodeId(index as u32)).is_some() {
                return self.error(format!("duplicate node label `#{}`", raw.label));
            }
        }
        let lookup = |label: Symbol, parser: &Self| -> Result<NodeId> {
            match ids.get(&label) {
                Some(id) => Ok(*id),
                None => parser.error(format!("no node labelled `#{label}` in this procedure")),
            }
        };

        let mut nodes = Vec::with_capacity(raw_nodes.len());
        for (index, raw) in raw_nodes.into_iter().enumerate() {
            let terminator = match raw.terminator {
                RawTerminator::Jump(targets) => Terminator::Jump(
                    targets
                        .into_iter()
                        .map(|target| {
                            Ok(JumpTarget {
                                node: lookup(target.label, self)?,
                                args: target.args,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?,
                ),
                RawTerminator::Ret(exp) => Terminator::Ret(exp),
                RawTerminator::Throw(exp) => Terminator::Throw(exp),
                RawTerminator::Unreachable => Terminator::Unreachable,
            };
            let exn_succs = raw
                .unwind
                .into_iter()
                .map(|label| lookup(label, self))
                .collect::<Result<Vec<_>>>()?;

            nodes.push(Node {
                id: NodeId(index as u32),
                label: raw.label,
                kind: raw.kind,
                loc: raw.loc,
                params: raw.params,
                instrs: raw.instrs,
                terminator,
                exn_succs,
            });
        }
        Ok(Procdesc::new(attrs, nodes))
    }

    /// One binding in a closure's environment: `[ref] &name <- <exp> : <ty>`.
    fn capture(&mut self) -> Result<Captured> {
        let mode = if self.eat_word("ref") {
            CaptureMode::ByReference
        } else {
            CaptureMode::ByValue
        };
        let Tok::Amp(name) = self.bump() else {
            self.at -= 1;
            return self.error("a capture binds a variable written `&name`");
        };
        // The binding belongs to the closure body, so its kind is fixed
        // regardless of what the *enclosing* procedure calls that name.
        let pvar = Pvar::new(name, PvarKind::Captured);
        self.expect(Tok::LArrow)?;
        let exp = self.exp()?;
        self.expect(Tok::Colon)?;
        let ty = self.ty()?;
        Ok(Captured {
            exp,
            pvar,
            ty,
            mode,
        })
    }

    // ---- types -------------------------------------------------------------

    fn ty(&mut self) -> Result<Ty> {
        match self.peek().clone() {
            Tok::Star => {
                self.bump();
                Ok(self.ty()?.ptr())
            }
            Tok::LBrack => {
                self.bump();
                let len = if let Tok::Int(_) = self.peek() {
                    Some(self.expect_int()? as u64)
                } else {
                    None
                };
                self.expect(Tok::RBrack)?;
                Ok(Ty::array(self.ty()?, len))
            }
            Tok::Word(word) => {
                self.bump();
                Ok(match word.as_str() {
                    "void" => Ty::void(),
                    "bool" => Ty::bool(),
                    "f32" => Ty::float(FloatTy::F32),
                    "f64" => Ty::float(FloatTy::F64),
                    "fn" => {
                        self.expect(Tok::LParen)?;
                        let mut params = Vec::new();
                        while !self.eat(&Tok::RParen) {
                            params.push(self.ty()?);
                            if !self.eat(&Tok::Comma) {
                                self.expect(Tok::RParen)?;
                                break;
                            }
                        }
                        self.expect(Tok::Arrow)?;
                        Ty::fun(params, self.ty()?)
                    }
                    text => match parse_int_ty(text) {
                        Some(ty) => ty,
                        None => Ty::strukt(word),
                    },
                })
            }
            other => self.error(format!("expected a type, found {}", other.describe())),
        }
    }

    fn starts_ty(&self) -> bool {
        match self.peek() {
            Tok::Star | Tok::LBrack => true,
            Tok::Word(word) => !EXP_KEYWORDS.contains(&word.as_str()),
            _ => false,
        }
    }

    // ---- locations ---------------------------------------------------------

    fn optional_loc(&mut self) -> Result<Loc> {
        if self.peek() != &Tok::Bang {
            return Ok(Loc::UNKNOWN);
        }
        if !matches!(self.peek_at(1), Tok::Int(_) | Tok::Str(_)) {
            return Ok(Loc::UNKNOWN);
        }
        self.bump();
        if let Tok::Str(path) = self.peek().clone() {
            self.bump();
            self.expect(Tok::Colon)?;
            let line = self.expect_int()? as u32;
            self.expect(Tok::Colon)?;
            let col = self.expect_int()? as u32;
            return Ok(Loc::new(path, line, col));
        }
        let line = self.expect_int()? as u32;
        self.expect(Tok::Colon)?;
        let col = self.expect_int()? as u32;
        Ok(Loc::at(line, col))
    }

    // ---- expressions -------------------------------------------------------

    fn exp(&mut self) -> Result<Exp> {
        self.exp_bp(0)
    }

    fn exp_bp(&mut self, min_prec: u8) -> Result<Exp> {
        let mut lhs = self.unary()?;
        while let Some(op) = binop_of(self.peek()) {
            let prec = op.precedence();
            if prec < min_prec {
                break;
            }
            self.bump();
            let rhs = self.exp_bp(prec + 1)?;
            lhs = Exp::binop(op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Exp> {
        let op = match self.peek() {
            Tok::Minus => UnOp::Neg,
            Tok::Tilde => UnOp::BNot,
            Tok::Bang => UnOp::LNot,
            _ => return self.postfix(),
        };
        self.bump();
        Ok(Exp::unop(op, self.unary()?))
    }

    fn postfix(&mut self) -> Result<Exp> {
        let mut exp = self.primary()?;
        loop {
            match self.peek().clone() {
                Tok::Dot(ty_name) => {
                    self.bump();
                    let Tok::Dot(field) = self.bump() else {
                        self.at -= 1;
                        return self
                            .error("a field access is written `base.StructName.fieldname`");
                    };
                    exp = Exp::field(exp, TypeName(ty_name), Fieldname(field));
                }
                Tok::LBrack => {
                    self.bump();
                    let index = self.exp()?;
                    self.expect(Tok::RBrack)?;
                    exp = Exp::index(exp, index);
                }
                _ => return Ok(exp),
            }
        }
    }

    fn primary(&mut self) -> Result<Exp> {
        match self.peek().clone() {
            Tok::Local(name) => {
                self.bump();
                Ok(Exp::Var(Ident::new(name)))
            }
            Tok::Amp(name) => {
                self.bump();
                Ok(Exp::Lvar(self.pvar_use(name)))
            }
            Tok::At(name) => {
                self.bump();
                Ok(Exp::Lvar(Pvar::global(name)))
            }
            Tok::Int(value) => {
                self.bump();
                Ok(Exp::Const(Const::Int(value)))
            }
            Tok::Float(value) => {
                self.bump();
                Ok(Exp::Const(Const::Float(FloatBits::new(value))))
            }
            Tok::Str(text) => {
                self.bump();
                Ok(Exp::Const(Const::Str(text)))
            }
            Tok::LParen => {
                self.bump();
                if self.starts_ty() {
                    let ty = self.ty()?;
                    self.expect(Tok::RParen)?;
                    return Ok(Exp::cast(ty, self.unary()?));
                }
                let inner = self.exp()?;
                self.expect(Tok::RParen)?;
                Ok(inner)
            }
            Tok::Word(word) => match word.as_str() {
                "null" => {
                    self.bump();
                    Ok(Exp::Const(Const::Null))
                }
                "fun" => {
                    self.bump();
                    Ok(Exp::Const(Const::Fun(self.procname()?)))
                }
                "closure" => {
                    self.bump();
                    let name = self.procname()?;
                    self.expect(Tok::LParen)?;
                    let mut captured = Vec::new();
                    while !self.eat(&Tok::RParen) {
                        captured.push(self.capture()?);
                        if !self.eat(&Tok::Comma) {
                            self.expect(Tok::RParen)?;
                            break;
                        }
                    }
                    Ok(Exp::Closure { name, captured })
                }
                "exn" => {
                    self.bump();
                    Ok(Exp::exn(self.unary()?))
                }
                "sizeof" => {
                    self.bump();
                    self.expect(Tok::LParen)?;
                    let ty = self.ty()?;
                    let dynamic_len = if self.eat(&Tok::Comma) {
                        Some(Box::new(self.exp()?))
                    } else {
                        None
                    };
                    self.expect(Tok::RParen)?;
                    Ok(Exp::Sizeof { ty, dynamic_len })
                }
                other => self.error(format!(
                    "expected an expression, found `{other}` \
                     (procedure names are written `fun {other}`)"
                )),
            },
            other => self.error(format!("expected an expression, found {}", other.describe())),
        }
    }
}

fn parse_int_ty(text: &str) -> Option<Ty> {
    let (signed, digits) = match text.split_at_checked(1)? {
        ("i", rest) => (true, rest),
        ("u", rest) => (false, rest),
        _ => return None,
    };
    let bits: u16 = digits.parse().ok()?;
    matches!(bits, 8 | 16 | 32 | 64 | 128).then(|| Ty::int(signed, bits))
}

fn binop_of(tok: &Tok) -> Option<BinOp> {
    Some(match tok {
        Tok::Plus => BinOp::Add,
        Tok::Minus => BinOp::Sub,
        Tok::Star => BinOp::Mul,
        Tok::Slash => BinOp::Div,
        Tok::Percent => BinOp::Rem,
        Tok::Shl => BinOp::Shl,
        Tok::Shr => BinOp::Shr,
        Tok::BAnd => BinOp::BAnd,
        Tok::BOr => BinOp::BOr,
        Tok::Caret => BinOp::BXor,
        Tok::EqEq => BinOp::Eq,
        Tok::BangEq => BinOp::Ne,
        Tok::Lt => BinOp::Lt,
        Tok::Le => BinOp::Le,
        Tok::Gt => BinOp::Gt,
        Tok::Ge => BinOp::Ge,
        _ => return None,
    })
}

/// A node whose jump targets are still labels rather than ids. Labels can name
/// nodes that appear later, so resolution is a second pass.
struct RawNode {
    label: Symbol,
    kind: NodeKind,
    loc: Loc,
    params: Vec<(Ident, Ty)>,
    instrs: Vec<Instr>,
    terminator: RawTerminator,
    unwind: Vec<Symbol>,
}

struct RawJump {
    label: Symbol,
    args: Vec<Exp>,
}

enum RawTerminator {
    Jump(Vec<RawJump>),
    Ret(Option<Exp>),
    Throw(Exp),
    Unreachable,
}
