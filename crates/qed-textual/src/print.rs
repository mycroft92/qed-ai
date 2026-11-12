//! Printer for the textual IR.
//!
//! The output is *canonical*: printing a parsed module reproduces the input
//! byte for byte when the input was itself canonical. That property is what
//! makes the `.qed` files in `tests/ir/` usable as golden files.

use qed_ir::cfg::{JumpTarget, Node, NodeKind, ProcAttributes, Procdesc, Terminator};
use qed_ir::exp::{Const, Exp};
use qed_ir::instr::{CallFlags, Instr, Metadata};
use qed_ir::name::{Annotation, Pvar};
use qed_ir::tenv::StructDecl;
use qed_ir::{Loc, Module, Ty};
use std::fmt::Write;

/// Render a module in canonical form.
pub fn print_module(module: &Module) -> String {
    let mut out = String::new();
    Printer { out: &mut out }.module(module);
    out
}

/// Render a single expression — handy in tests and debug output.
pub fn print_exp(exp: &Exp) -> String {
    let mut out = String::new();
    Printer { out: &mut out }.exp(exp, 0);
    out
}

struct Printer<'a> {
    out: &'a mut String,
}

impl Printer<'_> {
    fn push(&mut self, text: &str) {
        self.out.push_str(text);
    }

    fn module(&mut self, module: &Module) {
        let _ = writeln!(self.out, ".language = {}", module.language);
        if let Some(file) = module.source_file {
            let _ = writeln!(self.out, ".source = {}", quote(file.as_str()));
        }

        for decl in module.tenv.structs() {
            self.push("\n");
            self.struct_decl(decl);
        }

        for global in &module.globals {
            self.push("\n");
            let internal = if global.internal { "static " } else { "" };
            let readonly = if global.readonly { "const " } else { "" };
            let _ = write!(
                self.out,
                "global {internal}{readonly}{} : {}",
                global.pvar, global.ty
            );
            if let Some(init) = global.init {
                let _ = write!(self.out, " = {init}");
            }
            self.loc(global.loc);
            self.push("\n");
        }

        for attrs in &module.declarations {
            self.push("\n");
            self.annotations(&attrs.annotations, "");
            let _ = write!(self.out, "declare {}", attrs.name);
            self.formals(&attrs.formals);
            let _ = write!(self.out, " : {}", attrs.ret_ty);
            self.loc(attrs.loc);
            self.push("\n");
        }

        for proc in &module.procedures {
            self.push("\n");
            self.procedure(proc);
        }
    }

    fn annotations(&mut self, annotations: &[Annotation], indent: &str) {
        for annotation in annotations {
            let _ = writeln!(self.out, "{indent}{annotation}");
        }
    }

    fn struct_decl(&mut self, decl: &StructDecl) {
        self.annotations(&decl.annotations, "");
        let _ = write!(self.out, "type {}", decl.name);
        if !decl.supers.is_empty() {
            self.push(" : ");
            for (i, super_name) in decl.supers.iter().enumerate() {
                if i > 0 {
                    self.push(", ");
                }
                let _ = write!(self.out, "{super_name}");
            }
        }
        self.push(" {\n");
        for field in &decl.fields {
            self.annotations(&field.annotations, "  ");
            let _ = writeln!(self.out, "  {} : {};", field.name, field.ty);
        }
        for method in &decl.methods {
            let _ = writeln!(self.out, "  method {method};");
        }
        self.push("}\n");
    }

    fn formals(&mut self, formals: &[(Pvar, Ty)]) {
        self.push("(");
        for (i, (pvar, ty)) in formals.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            let _ = write!(self.out, "{pvar} : {ty}");
        }
        self.push(")");
    }

    fn procedure(&mut self, proc: &Procdesc) {
        let attrs: &ProcAttributes = &proc.attrs;
        self.annotations(&attrs.annotations, "");
        let _ = write!(self.out, "define {}", attrs.name);
        self.formals(&attrs.formals);
        let _ = write!(self.out, " : {}", attrs.ret_ty);
        self.loc(attrs.loc);
        self.push(" {\n");

        self.var_decls("local", &attrs.locals);
        self.var_decls("capture", &attrs.captured);
        if !attrs.locals.is_empty() || !attrs.captured.is_empty() {
            self.push("\n");
        }

        for (i, node) in proc.nodes().iter().enumerate() {
            if i > 0 {
                self.push("\n");
            }
            self.node(proc, node);
        }
        self.push("}\n");
    }

    fn var_decls(&mut self, keyword: &str, vars: &[(Pvar, Ty)]) {
        for (pvar, ty) in vars {
            let _ = writeln!(self.out, "  {keyword} {pvar} : {ty};");
        }
    }

    fn node(&mut self, proc: &Procdesc, node: &Node) {
        let _ = write!(self.out, "  #{}", node.label);
        if !node.params.is_empty() {
            self.push("(");
            for (i, (id, ty)) in node.params.iter().enumerate() {
                if i > 0 {
                    self.push(", ");
                }
                let _ = write!(self.out, "{id} : {ty}");
            }
            self.push(")");
        }
        if node.kind != NodeKind::Stmt {
            let _ = write!(self.out, " [{}]", node.kind.as_str());
        }
        self.loc(node.loc);
        if !node.exn_succs.is_empty() {
            self.push(" unwind ");
            for (i, succ) in node.exn_succs.iter().enumerate() {
                if i > 0 {
                    self.push(", ");
                }
                let _ = write!(self.out, "#{}", proc.node(*succ).label);
            }
        }
        self.push(":\n");

        for instr in &node.instrs {
            self.push("    ");
            self.instr(instr);
            self.push("\n");
        }
        self.push("    ");
        self.terminator(proc, &node.terminator);
        self.push("\n");
    }

    fn instr(&mut self, instr: &Instr) {
        match instr {
            Instr::Load { id, exp, ty, loc } => {
                let _ = write!(self.out, "{id} = load ");
                self.exp(exp, 0);
                let _ = write!(self.out, " : {ty}");
                self.loc(*loc);
            }
            Instr::Store { lhs, ty, rhs, loc } => {
                self.push("store ");
                self.exp(lhs, 0);
                self.push(" <- ");
                self.exp(rhs, 0);
                let _ = write!(self.out, " : {ty}");
                self.loc(*loc);
            }
            Instr::Prune {
                cond,
                true_branch,
                kind,
                loc,
            } => {
                let _ = write!(self.out, "prune [{}] ", kind.as_str());
                if !*true_branch {
                    self.push("not ");
                }
                self.exp(cond, 0);
                self.loc(*loc);
            }
            Instr::Call {
                ret,
                ret_ty,
                callee,
                args,
                flags,
                loc,
            } => {
                if let Some(id) = ret {
                    let _ = write!(self.out, "{id} = ");
                }
                self.push("call ");
                self.call_flags(*flags);
                // A direct call names its callee bare; `fun f` is only needed
                // where a procedure is used as a value.
                match callee {
                    Exp::Const(Const::Fun(name)) => {
                        let _ = write!(self.out, "{name}");
                    }
                    other => self.exp(other, PREC_POSTFIX),
                }
                self.push("(");
                for (i, (arg, ty)) in args.iter().enumerate() {
                    if i > 0 {
                        self.push(", ");
                    }
                    self.exp(arg, 0);
                    let _ = write!(self.out, " : {ty}");
                }
                self.push(")");
                let _ = write!(self.out, " : {ret_ty}");
                self.loc(*loc);
            }
            Instr::Metadata { md, loc } => {
                self.metadata(md);
                self.loc(*loc);
            }
        }
    }

    fn call_flags(&mut self, flags: CallFlags) {
        if flags.is_default() {
            return;
        }
        let mut names = Vec::new();
        if flags.is_virtual {
            names.push("virtual");
        }
        if flags.is_indirect {
            names.push("indirect");
        }
        if flags.no_return {
            names.push("noreturn");
        }
        let _ = write!(self.out, "[{}] ", names.join(", "));
    }

    fn metadata(&mut self, md: &Metadata) {
        match md {
            Metadata::VariableLifetimeBegins { pvar, ty } => {
                let _ = write!(self.out, "var_begin {pvar} : {ty}");
            }
            Metadata::VariableLifetimeEnds { pvar } => {
                let _ = write!(self.out, "var_end {pvar}");
            }
            Metadata::ExitScope { pvars } => {
                self.push("exit_scope ");
                for (i, pvar) in pvars.iter().enumerate() {
                    if i > 0 {
                        self.push(", ");
                    }
                    let _ = write!(self.out, "{pvar}");
                }
            }
            Metadata::Nullify { pvar } => {
                let _ = write!(self.out, "nullify {pvar}");
            }
            Metadata::Abstract => self.push("abstract"),
            Metadata::CatchEntry => self.push("catch_entry"),
        }
    }

    fn terminator(&mut self, proc: &Procdesc, terminator: &Terminator) {
        match terminator {
            Terminator::Jump(targets) => {
                self.push("jmp ");
                for (i, target) in targets.iter().enumerate() {
                    if i > 0 {
                        self.push(", ");
                    }
                    self.jump_target(proc, target);
                }
            }
            Terminator::Ret(None) => self.push("ret"),
            Terminator::Ret(Some(exp)) => {
                self.push("ret ");
                self.exp(exp, 0);
            }
            Terminator::Throw(exp) => {
                self.push("throw ");
                self.exp(exp, 0);
            }
            Terminator::Unreachable => self.push("unreachable"),
        }
    }

    fn jump_target(&mut self, proc: &Procdesc, target: &JumpTarget) {
        let _ = write!(self.out, "#{}", proc.node(target.node).label);
        if !target.args.is_empty() {
            self.push("(");
            for (i, arg) in target.args.iter().enumerate() {
                if i > 0 {
                    self.push(", ");
                }
                self.exp(arg, 0);
            }
            self.push(")");
        }
    }

    fn loc(&mut self, loc: Loc) {
        if loc.is_unknown() {
            return;
        }
        match loc.file {
            Some(file) => {
                let _ = write!(self.out, " !{}:{}:{}", quote(file.as_str()), loc.line, loc.col);
            }
            None => {
                let _ = write!(self.out, " !{}:{}", loc.line, loc.col);
            }
        }
    }

    /// `parent_prec` is the binding power of the enclosing operator;
    /// parentheses go in only where precedence would otherwise change the
    /// meaning.
    fn exp(&mut self, exp: &Exp, parent_prec: u8) {
        match exp {
            Exp::Var(id) => {
                let _ = write!(self.out, "{id}");
            }
            Exp::Const(konst) => self.constant(konst),
            Exp::Lvar(pvar) => {
                let _ = write!(self.out, "{pvar}");
            }
            Exp::UnOp(op, operand) => {
                let _ = write!(self.out, "{}", op.symbol());
                self.exp(operand, PREC_UNARY);
            }
            Exp::BinOp(op, lhs, rhs) => {
                let prec = op.precedence();
                let parenthesize = prec < parent_prec;
                if parenthesize {
                    self.push("(");
                }
                self.exp(lhs, prec);
                let _ = write!(self.out, " {} ", op.symbol());
                // Right operand binds one level tighter so that `a - (b - c)`
                // keeps its parentheses.
                self.exp(rhs, prec + 1);
                if parenthesize {
                    self.push(")");
                }
            }
            Exp::Cast(ty, operand) => {
                let _ = write!(self.out, "({ty}) ");
                self.exp(operand, PREC_UNARY);
            }
            Exp::Lfield(base, ty_name, field) => {
                self.exp(base, PREC_POSTFIX);
                let _ = write!(self.out, ".{ty_name}.{field}");
            }
            Exp::Lindex(base, index) => {
                self.exp(base, PREC_POSTFIX);
                self.push("[");
                self.exp(index, 0);
                self.push("]");
            }
            Exp::Sizeof { ty, dynamic_len } => {
                let _ = write!(self.out, "sizeof({ty}");
                if let Some(len) = dynamic_len {
                    self.push(", ");
                    self.exp(len, 0);
                }
                self.push(")");
            }
            Exp::Closure { name, captured } => {
                let _ = write!(self.out, "closure {name}(");
                for (i, capture) in captured.iter().enumerate() {
                    if i > 0 {
                        self.push(", ");
                    }
                    if capture.mode.is_by_reference() {
                        self.push("ref ");
                    }
                    let _ = write!(self.out, "{} <- ", capture.pvar);
                    self.exp(&capture.exp, 0);
                    let _ = write!(self.out, " : {}", capture.ty);
                }
                self.push(")");
            }
            Exp::Exn(inner) => {
                self.push("exn ");
                self.exp(inner, PREC_UNARY);
            }
        }
    }

    fn constant(&mut self, konst: &Const) {
        match konst {
            Const::Int(value) => {
                let _ = write!(self.out, "{value}");
            }
            Const::Float(bits) => {
                let _ = write!(self.out, "{bits}");
            }
            Const::Str(text) => self.push(&quote(text.as_str())),
            Const::Null => self.push("null"),
            Const::Fun(name) => {
                let _ = write!(self.out, "fun {name}");
            }
        }
    }
}

/// Binding power of prefix operators and casts — tighter than every binary
/// operator.
const PREC_UNARY: u8 = 20;
/// Binding power of `.field` and `[index]`.
const PREC_POSTFIX: u8 = 30;

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
