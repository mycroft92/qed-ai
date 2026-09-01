//! Instructions.
//!
//! Five forms, and no more. Every effect a program can have is a `Load`, a
//! `Store`, a `Prune`, a `Call`, or `Metadata`. Control flow is not an
//! instruction — it lives in the node's [`Terminator`](crate::cfg::Terminator).
//!
//! `Metadata` is not decorative. Liveness, dead-store, use-after-scope, and
//! C++ destructor reasoning read nothing else, and a frontend that omits it
//! silently disables those checkers.

use crate::exp::Exp;
use crate::loc::Loc;
use crate::name::{Ident, Pvar};
use crate::typ::Ty;

/// Which source construct a [`Instr::Prune`] came from. Purely informational —
/// the framework never branches on it, but reports read much better with it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum PruneKind {
    #[default]
    If,
    While,
    For,
    Switch,
    /// A `&&` or `||` short circuit.
    Boolean,
    ExceptionHandler,
}

impl PruneKind {
    pub fn parse(text: &str) -> Option<PruneKind> {
        Some(match text {
            "if" => PruneKind::If,
            "while" => PruneKind::While,
            "for" => PruneKind::For,
            "switch" => PruneKind::Switch,
            "bool" => PruneKind::Boolean,
            "catch" => PruneKind::ExceptionHandler,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PruneKind::If => "if",
            PruneKind::While => "while",
            PruneKind::For => "for",
            PruneKind::Switch => "switch",
            PruneKind::Boolean => "bool",
            PruneKind::ExceptionHandler => "catch",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct CallFlags {
    /// Dispatched on the runtime type of the receiver.
    pub is_virtual: bool,
    /// The callee expression is not a constant procedure name.
    pub is_indirect: bool,
    /// Control never returns from this call.
    pub no_return: bool,
}

impl CallFlags {
    pub fn is_default(self) -> bool {
        self == CallFlags::default()
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Metadata {
    /// `pvar` comes into scope here.
    VariableLifetimeBegins { pvar: Pvar, ty: Ty },
    /// `pvar` goes out of scope here.
    VariableLifetimeEnds { pvar: Pvar },
    /// These variables leave scope together, in declaration order.
    ExitScope { pvars: Vec<Pvar> },
    /// `pvar` is definitely dead; its storage may be forgotten.
    Nullify { pvar: Pvar },
    /// A frontend hint that this is a good place to widen.
    Abstract,
    /// The entry point of an exception handler.
    CatchEntry,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Instr {
    /// Read memory: `id = load exp : ty`, where `exp` is an address.
    Load {
        id: Ident,
        exp: Exp,
        ty: Ty,
        loc: Loc,
    },
    /// Write memory: `store lhs <- rhs : ty`, where `lhs` is an address.
    Store {
        lhs: Exp,
        ty: Ty,
        rhs: Exp,
        loc: Loc,
    },
    /// Assume `cond` holds. Reaching a node whose prune fails means the path
    /// is infeasible. `true_branch` records which side of the source-level
    /// branch this is, for reporting.
    Prune {
        cond: Exp,
        true_branch: bool,
        kind: PruneKind,
        loc: Loc,
    },
    /// Invoke `callee`. The callee is an expression, so direct calls, function
    /// pointers, virtual dispatch, and closures are all one construct.
    ///
    /// `ret_ty` is the callee's return type and is recorded even when `ret` is
    /// `None`. Discarding a result does not make the call `void`, and a checker
    /// that needs the signature should not have to go looking for the callee to
    /// find it.
    Call {
        ret: Option<Ident>,
        ret_ty: Ty,
        callee: Exp,
        args: Vec<(Exp, Ty)>,
        flags: CallFlags,
        loc: Loc,
    },
    Metadata { md: Metadata, loc: Loc },
}

impl Instr {
    pub fn loc(&self) -> Loc {
        match self {
            Instr::Load { loc, .. }
            | Instr::Store { loc, .. }
            | Instr::Prune { loc, .. }
            | Instr::Call { loc, .. }
            | Instr::Metadata { loc, .. } => *loc,
        }
    }

    /// The SSA temporary this instruction defines, if any.
    pub fn defines(&self) -> Option<Ident> {
        match self {
            Instr::Load { id, .. } => Some(*id),
            Instr::Call { ret: Some(id), .. } => Some(*id),
            _ => None,
        }
    }

    /// Apply `f` to every expression and **sub-expression** this instruction
    /// contains.
    ///
    /// [`visit_exps`](Self::visit_exps) reaches only the operands an
    /// instruction holds directly; this composes it with
    /// [`Exp::visit`](crate::Exp::visit) to reach the whole tree. Checkers
    /// looking for a construct that can nest — a division, an index, a field —
    /// want this one, and re-deriving it is how three of them ended up with
    /// three slightly different recursions.
    pub fn visit_subexps(&self, f: &mut impl FnMut(&Exp)) {
        self.visit_exps(&mut |exp| exp.visit(&mut *f));
    }

    /// Apply `f` to every expression this instruction contains, in evaluation
    /// order.
    pub fn visit_exps(&self, f: &mut impl FnMut(&Exp)) {
        match self {
            Instr::Load { exp, .. } => f(exp),
            Instr::Store { lhs, rhs, .. } => {
                f(rhs);
                f(lhs);
            }
            Instr::Prune { cond, .. } => f(cond),
            Instr::Call { callee, args, .. } => {
                f(callee);
                for (arg, _) in args {
                    f(arg);
                }
            }
            Instr::Metadata { .. } => {}
        }
    }
}
