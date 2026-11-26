//! QED's core intermediate representation.
//!
//! The IR is **semantically inert**: it describes what a program says, never
//! what an analysis concludes about it. There is no transfer function here, no
//! weakest precondition, no solver-shaped construct. Meaning is supplied by
//! whoever consumes the IR.
//!
//! It also sits deliberately above machine level. Field names, types, lvalues,
//! and calls all survive, because checkers report at source level and because
//! type information is what makes dispatch resolution possible.
//!
//! # Shape
//!
//! ```text
//! Module
//!  ├─ Tenv          struct/class declarations
//!  ├─ Global*       module-level variables
//!  └─ Procdesc*     one CFG per procedure
//!      └─ Node*     instructions + a Terminator + exception successors
//!          └─ Instr Load | Store | Prune | Call | Metadata
//!              └─ Exp   pure; Lvar/Lfield/Lindex form addresses
//! ```

pub mod cfg;
pub mod exp;
pub mod instr;
pub mod intern;
pub mod loc;
pub mod module;
pub mod name;
pub mod tenv;
pub mod typ;
pub mod validate;

pub use cfg::{JumpTarget, Node, NodeId, NodeKind, ProcAttributes, Procdesc, Terminator};
pub use exp::{BinOp, CaptureMode, Captured, Const, Exp, FloatBits, UnOp};
pub use instr::{CallFlags, Instr, Metadata, PruneKind};
pub use intern::Symbol;
pub use loc::Loc;
pub use module::{Global, Module, global_constants, global_constants_in};
pub use name::{Annotation, Fieldname, Ident, Language, Procname, Pvar, PvarKind, TypeName};
pub use tenv::{FieldDecl, StructDecl, Tenv};
pub use typ::{FloatTy, IntTy, Ty, TyKind};
pub use validate::{Diagnostic, Severity, validate};
