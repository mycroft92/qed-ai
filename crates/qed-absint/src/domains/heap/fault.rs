//! What the heap domain finds, as data a checker can turn into a report.
//!
//! The domain decides that a dereference is a bug and ends the path there; the
//! checker decides what to call it and how to phrase it. That split is the
//! reason this is a type rather than a callback: the same fault is reported by
//! different issue types depending on the checker reading it, and a path that
//! has faulted must not continue regardless of whether anyone is listening —
//! a second dereference after a null one is not a second bug.
//!
//! # Fatal and not
//!
//! Most faults end the path, because the program would stop or become
//! undefined. A read of uninitialized memory does not: the program carries on
//! with an indeterminate value, and later faults on the same path are real.
//! [`FaultKind::fatal`] says which.

use crate::combinators::Event;
use super::attrs::InvalidReason;
use qed_ir::{Loc, NodeId, Procname};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FaultKind {
    /// A released address is dereferenced.
    UseAfterFree,
    /// A released address is released again.
    DoubleFree,
    /// An address whose variable has left scope is dereferenced.
    UseAfterScope,
    /// The dereferenced value is exactly zero.
    NullDereference,
    /// The dereferenced value is exactly some other constant.
    ConstantAddress,
    /// A cell with no contents is read.
    UninitializedRead,
}

impl FaultKind {
    /// Whether the path ends here.
    pub fn fatal(self) -> bool {
        self != FaultKind::UninitializedRead
    }
}

/// An abstraction a path passed through, which makes it something other than one
/// real execution.
///
/// A finding whose witness crossed none of these is a path that exists. One that
/// crossed any is a path in an over-approximation of the program, and a report
/// should say which.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Crossing {
    /// A counted loop was left by summary instead of by running it. The head.
    Loop(NodeId),
    /// A call applied a callee's spec that was itself derived from a path that
    /// crossed something.
    Callee(Procname),
}

/// A bug found on one path.
#[derive(Clone, PartialEq, Debug)]
pub struct Fault {
    pub kind: FaultKind,
    /// Where the bad access happens — in the procedure being explored.
    pub at: Loc,
    /// Why the address is invalid, when an attribute said so.
    pub reason: Option<InvalidReason>,
    /// For [`FaultKind::ConstantAddress`], the address.
    pub constant: Option<i128>,
    /// How the address came to be bad: allocated here, freed here, went out of
    /// scope here. Oldest first.
    pub events: Vec<Event>,
    /// Set when the access is inside a callee that required the address to be
    /// valid: the call site is `at`, and this names the callee.
    pub via: Option<Procname>,
    /// The callee's own account of where it dereferenced the address.
    pub via_events: Vec<Event>,
    /// Set when the callee spec that produced this fault was itself derived
    /// from abstracted paths. The call site's own state does not show it.
    pub via_abstracted: bool,
}

impl Fault {
    pub fn new(kind: FaultKind, at: Loc) -> Fault {
        Fault {
            kind,
            at,
            reason: None,
            constant: None,
            events: Vec::new(),
            via: None,
            via_events: Vec::new(),
            via_abstracted: false,
        }
    }
}
