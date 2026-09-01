//! Expressions.
//!
//! Expressions are pure: evaluating one has no effect and reads no memory.
//! Memory is touched only by [`Instr::Load`](crate::instr::Instr::Load) and
//! [`Instr::Store`](crate::instr::Instr::Store), so an expression denotes
//! either a value or an *address*. `Lvar`, `Lfield`, and `Lindex` are the
//! address formers.
//!
//! `Lfield` keeps the field's identity symbolic. Flattening field accesses
//! into mangled region names would make recursive data structures
//! unrepresentable, which rules out most of the checkers worth writing.

use crate::name::{Fieldname, Ident, Procname, Pvar, TypeName};
use crate::typ::Ty;
use std::fmt;

/// A floating-point literal, stored as bits so that expressions stay `Eq` and
/// `Hash`. Two literals are equal exactly when their bit patterns match.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FloatBits(u64);

impl FloatBits {
    pub fn new(value: f64) -> FloatBits {
        FloatBits(value.to_bits())
    }

    pub fn get(self) -> f64 {
        f64::from_bits(self.0)
    }
}

impl fmt::Display for FloatBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.get();
        if value.fract() == 0.0 && value.is_finite() {
            write!(f, "{value:.1}")
        } else {
            write!(f, "{value}")
        }
    }
}

impl fmt::Debug for FloatBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Const {
    Int(i128),
    Float(FloatBits),
    Str(crate::intern::Symbol),
    Null,
    /// A procedure used as a value: a function pointer.
    Fun(Procname),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum UnOp {
    /// Arithmetic negation, `-`.
    Neg,
    /// Bitwise complement, `~`.
    BNot,
    /// Logical negation, `!`.
    LNot,
}

impl UnOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnOp::Neg => "-",
            UnOp::BNot => "~",
            UnOp::LNot => "!",
        }
    }
}

impl fmt::Display for UnOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BAnd,
    BOr,
    BXor,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::BAnd => "&",
            BinOp::BOr => "|",
            BinOp::BXor => "^",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
        }
    }

    /// Binding power, higher binds tighter. Used by the textual printer to
    /// decide where parentheses are required.
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::Mul | BinOp::Div | BinOp::Rem => 10,
            BinOp::Add | BinOp::Sub => 9,
            BinOp::Shl | BinOp::Shr => 8,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 7,
            BinOp::Eq | BinOp::Ne => 6,
            BinOp::BAnd => 5,
            BinOp::BXor => 4,
            BinOp::BOr => 3,
        }
    }
}

impl fmt::Display for BinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

/// How a closure took hold of a variable.
///
/// Not recoverable from the captured expression alone, and load-bearing for
/// anything reasoning about lifetime: a lambda that captures a local **by
/// reference** and outlives its enclosing scope is a dangling read, while the
/// same lambda capturing by value is fine.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum CaptureMode {
    /// The closure holds a copy. `[x]` in C++.
    #[default]
    ByValue,
    /// The closure holds the address, and the original must outlive it.
    /// `[&x]` in C++.
    ByReference,
}

impl CaptureMode {
    pub fn is_by_reference(self) -> bool {
        matches!(self, CaptureMode::ByReference)
    }
}

/// One binding in a closure's environment.
///
/// `pvar` names the binding *inside* the closure body, so the association is
/// explicit rather than positional — a frontend cannot silently misalign a
/// closure's captures against its callee's declarations.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Captured {
    /// The value (or, for a by-reference capture, the address) supplied where
    /// the closure was created.
    pub exp: Exp,
    /// The variable this binds in the closure body. Its kind is
    /// [`PvarKind::Captured`](crate::PvarKind::Captured).
    pub pvar: Pvar,
    pub ty: Ty,
    pub mode: CaptureMode,
}

impl Captured {
    pub fn by_value(pvar: Pvar, ty: Ty, exp: Exp) -> Captured {
        Captured {
            exp,
            pvar,
            ty,
            mode: CaptureMode::ByValue,
        }
    }

    pub fn by_reference(pvar: Pvar, ty: Ty, exp: Exp) -> Captured {
        Captured {
            exp,
            pvar,
            ty,
            mode: CaptureMode::ByReference,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Exp {
    /// The value of an SSA temporary.
    Var(Ident),
    Const(Const),
    UnOp(UnOp, Box<Exp>),
    BinOp(BinOp, Box<Exp>, Box<Exp>),
    Cast(Ty, Box<Exp>),
    /// The address of a program variable.
    Lvar(Pvar),
    /// The address of a field: `base.Struct.field`, where `base` is an address.
    Lfield(Box<Exp>, TypeName, Fieldname),
    /// The address of an array element: `base[index]`.
    Lindex(Box<Exp>, Box<Exp>),
    /// `sizeof(T)`, or `sizeof(T, n)` for a dynamically sized allocation.
    Sizeof { ty: Ty, dynamic_len: Option<Box<Exp>> },
    /// A closure: the procedure `name` together with the environment it
    /// carries. Calling it is an ordinary [`Call`](crate::Instr::Call) whose
    /// callee expression evaluates to this.
    Closure {
        name: Procname,
        captured: Vec<Captured>,
    },
    /// An exception value in flight.
    Exn(Box<Exp>),
}

impl Exp {
    pub fn int(value: i128) -> Exp {
        Exp::Const(Const::Int(value))
    }

    pub fn null() -> Exp {
        Exp::Const(Const::Null)
    }

    pub fn var(name: impl Into<crate::intern::Symbol>) -> Exp {
        Exp::Var(Ident::new(name))
    }

    pub fn lvar(pvar: Pvar) -> Exp {
        Exp::Lvar(pvar)
    }

    pub fn unop(op: UnOp, operand: Exp) -> Exp {
        Exp::UnOp(op, Box::new(operand))
    }

    pub fn binop(op: BinOp, lhs: Exp, rhs: Exp) -> Exp {
        Exp::BinOp(op, Box::new(lhs), Box::new(rhs))
    }

    pub fn cast(ty: Ty, operand: Exp) -> Exp {
        Exp::Cast(ty, Box::new(operand))
    }

    pub fn field(base: Exp, ty: TypeName, field: Fieldname) -> Exp {
        Exp::Lfield(Box::new(base), ty, field)
    }

    pub fn index(base: Exp, index: Exp) -> Exp {
        Exp::Lindex(Box::new(base), Box::new(index))
    }

    pub fn exn(value: Exp) -> Exp {
        Exp::Exn(Box::new(value))
    }

    /// Every SSA temporary read by this expression, in traversal order.
    pub fn idents(&self) -> Vec<Ident> {
        let mut found = Vec::new();
        self.visit(&mut |exp| {
            if let Exp::Var(id) = exp {
                found.push(*id);
            }
        });
        found
    }

    /// Every program variable whose address this expression takes.
    pub fn pvars(&self) -> Vec<Pvar> {
        let mut found = Vec::new();
        self.visit(&mut |exp| {
            if let Exp::Lvar(pvar) = exp {
                found.push(*pvar);
            }
        });
        found
    }

    /// The program variable whose storage this address expression denotes, if
    /// it denotes one.
    ///
    /// `&x` is `Lvar(x)`; `&x.field` and `&a[i]` are that under `Lfield` and
    /// `Lindex`, and all three hand out a route to `x`'s storage. A `Cast` may
    /// sit on top — `(void *)&x` — and changes nothing about what is reachable.
    ///
    /// Distinct from [`pvars`](Self::pvars), which finds every variable the
    /// expression *mentions*: `a[i]` mentions both `a` and `i`, and only `a` is
    /// what the address denotes.
    ///
    /// Deliberately not what every checker matching `Lvar` wants. A store's
    /// left-hand side, for instance, kills `x` only when it is *exactly*
    /// `Lvar(x)` — a store to `x.f` writes part of `x` and kills nothing — so a
    /// checker that peels here where it should not will be wrong in a way this
    /// method cannot warn about.
    pub fn addressed_pvar(&self) -> Option<Pvar> {
        match self {
            Exp::Lvar(pvar) => Some(*pvar),
            Exp::Lfield(base, ..) | Exp::Lindex(base, _) | Exp::Cast(_, base) => {
                base.addressed_pvar()
            }
            _ => None,
        }
    }

    /// Apply `f` to this expression and every sub-expression, outermost first.
    pub fn visit(&self, f: &mut impl FnMut(&Exp)) {
        f(self);
        match self {
            Exp::Var(_) | Exp::Const(_) | Exp::Lvar(_) => {}
            Exp::UnOp(_, operand) | Exp::Cast(_, operand) | Exp::Exn(operand) => operand.visit(f),
            Exp::BinOp(_, lhs, rhs) | Exp::Lindex(lhs, rhs) => {
                lhs.visit(f);
                rhs.visit(f);
            }
            Exp::Lfield(base, _, _) => base.visit(f),
            Exp::Sizeof { dynamic_len, .. } => {
                if let Some(len) = dynamic_len {
                    len.visit(f);
                }
            }
            Exp::Closure { captured, .. } => {
                for capture in captured {
                    capture.exp.visit(f);
                }
            }
        }
    }
}
