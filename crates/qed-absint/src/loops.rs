//! Loop shapes: which loops have a trip count the CFG alone determines.
//!
//! A [`Wto`] says where the loops are. This says what a loop *does*, for the
//! one shape that is common enough to matter and decidable without a domain: a
//! **counted loop**, whose guard compares a variable against a constant and
//! whose body moves that variable by a constant step.
//!
//! ```text
//! for (i = 0; i < 100; i++) { a[i] = 0; }
//! ```
//!
//! Given the counter's value on any arrival at the head, the loop's exit value
//! follows by arithmetic ([`CountedLoop::exit_value`]), and everything else the
//! loop may have changed is a syntactic fact about its body
//! ([`CountedLoop::writes`]). Together those are a loop *summary*: the state at
//! the exit is the state at entry with the counter set and the written places
//! forgotten. It is an over-approximation, because it forgets what the body
//! wrote rather than computing it.
//!
//! This module only *recognizes* shapes. It does not know which engine will use
//! them, or what a "state" is: the heap explorer uses them to leave a loop it
//! would otherwise cut off at the unroll bound, and a fixpoint domain could use
//! the same facts to widen to the exit value instead of to infinity.
//!
//! # What is recognized, and why so little
//!
//! A loop is counted only if **all** of these hold; otherwise it is reported in
//! [`LoopShapes::rejected`] with the first reason that failed, so the cut-off
//! loops stay visible and the worklist is ordered by real code.
//!
//! - the head ends in a two-way branch whose arms begin with `prune`, one
//!   staying in the loop and one leaving it;
//! - the guard is `counter <op> constant` (either order), and the counter is
//!   read by a `load` of a local or formal variable in the head;
//! - the loop has **no other way out**: no `ret`, `throw`, exception edge, or
//!   jump to a node outside the component. A `break` is a second exit, and a
//!   summary that jumped to the guard's exit would silently drop its path;
//! - exactly one store to the counter in the whole component, of the form
//!   `counter ± constant` computed from a `load` of the counter in the same
//!   node, and the counter's address is never used any other way. If it could
//!   be reached through a pointer, a call or a store could change it;
//! - the step moves toward the bound, so the loop terminates;
//! - the counter's type can hold every value it takes, so the arithmetic here
//!   is the arithmetic the program does (no wrap-around).
//!
//! Nested loops are each judged on their own; an outer loop's
//! [`writes`](CountedLoop::writes) include everything its inner loops write.

use crate::domains::scalar::{evaluate, flip, negate};
use crate::wto::{Wto, WtoComponent};
use qed_ir::{
    BinOp, Const, Exp, Ident, Instr, Metadata, NodeId, Procdesc, Pvar, PvarKind, Terminator, TyKind,
};
use std::collections::BTreeSet;

/// A loop whose trip count is determined by its counter.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CountedLoop {
    /// The loop head: the node the guard is tested at.
    pub head: NodeId,
    /// The node control reaches when the guard fails. It is outside the loop,
    /// and begins with the `prune` that asserts the guard's negation.
    pub exit: NodeId,
    /// Every node of the loop, nested loops included.
    pub nodes: BTreeSet<NodeId>,
    pub counter: Pvar,
    /// The loop continues while `counter <guard> bound`.
    pub guard: BinOp,
    pub bound: i128,
    /// What one iteration adds to the counter; never zero.
    pub step: i128,
    /// What the body may write other than the counter.
    pub writes: Writes,
}

/// The places a loop body may change, as far as its text says.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Writes {
    /// Variables stored to directly, or through a field or index of them.
    pub pvars: BTreeSet<Pvar>,
    /// Pointer variables whose pointee the body stores through, as in
    /// `p[i] = x` or `*p = x` with `p` itself unchanged by the loop. What `p`
    /// points to is a region of memory the summary can name; see
    /// [`HeapAnalysis::leave_loop`](crate::domains::heap::HeapAnalysis::leave_loop).
    pub through: BTreeSet<Pvar>,
    /// A store through an address the body does not keep fixed: a pointer that
    /// is computed, or one the loop itself moves.
    pub indirect: bool,
    /// The body calls something, and a call may write anything reachable.
    pub calls: bool,
}

impl Writes {
    /// Whether every place the body may write is one the summary can name:
    /// a variable, or what an unchanging pointer variable points to.
    pub fn is_exact(&self) -> bool {
        !self.indirect && !self.calls
    }
}

/// Why a loop is not counted. The first check that failed, in the order the
/// module documentation lists them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rejection {
    /// The head does not end in a branch between staying and leaving.
    NoGuard,
    /// The guard is not a comparison of a loaded variable with a constant.
    GuardNotCounter,
    /// The counter is global, captured, or not read directly by the guard.
    CounterNotLocal,
    /// A `ret`, `throw`, exception edge, `break` or `goto` leaves the loop.
    SecondExit,
    /// No single `counter ± constant` store, or the counter is stored twice.
    NoStep,
    /// The counter's address is used for something other than a load or store.
    CounterEscapes,
    /// The step moves away from the bound, or the loop never ends.
    NotTerminating,
    /// The counter's type cannot hold the values it takes.
    MayWrap,
}

/// Every loop in a procedure, judged.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct LoopShapes {
    pub counted: Vec<CountedLoop>,
    pub rejected: Vec<(NodeId, Rejection)>,
}

impl LoopShapes {
    /// The counted loop headed at `head`, if it is one.
    pub fn at(&self, head: NodeId) -> Option<&CountedLoop> {
        self.counted.iter().find(|l| l.head == head)
    }
}

/// Judge every loop of `proc`, outer loops and inner loops alike.
pub fn analyze(proc: &Procdesc, wto: &Wto) -> LoopShapes {
    let mut shapes = LoopShapes::default();
    for component in wto.components() {
        visit(proc, component, &mut shapes);
    }
    shapes
}

fn visit(proc: &Procdesc, component: &WtoComponent, shapes: &mut LoopShapes) {
    let WtoComponent::Component { head, body } = component else {
        return;
    };
    match recognize(proc, component) {
        Ok(counted) => shapes.counted.push(counted),
        Err(why) => shapes.rejected.push((*head, why)),
    }
    for inner in body {
        visit(proc, inner, shapes);
    }
}

fn recognize(proc: &Procdesc, component: &WtoComponent) -> Result<CountedLoop, Rejection> {
    let head = component.head();
    let nodes: BTreeSet<NodeId> = component.nodes().into_iter().collect();

    // The guard: a two-way branch, one arm in the loop, one out.
    let Terminator::Jump(targets) = &proc.node(head).terminator else {
        return Err(Rejection::NoGuard);
    };
    let [first, second] = targets.as_slice() else {
        return Err(Rejection::NoGuard);
    };
    let (inside, exit) = match (nodes.contains(&first.node), nodes.contains(&second.node)) {
        (true, false) => (first.node, second.node),
        (false, true) => (second.node, first.node),
        _ => return Err(Rejection::NoGuard),
    };
    let Some(Instr::Prune {
        cond, true_branch, ..
    }) = proc.node(inside).instrs.first()
    else {
        return Err(Rejection::NoGuard);
    };
    if !matches!(proc.node(exit).instrs.first(), Some(Instr::Prune { .. })) {
        return Err(Rejection::NoGuard);
    }

    // `counter <op> bound`, with the loop continuing while it holds.
    let Exp::BinOp(op, lhs, rhs) = cond else {
        return Err(Rejection::GuardNotCounter);
    };
    let (temp, op, bound) = match (&**lhs, &**rhs) {
        (Exp::Var(t), c) if constant(c).is_some() => (*t, *op, constant(c).unwrap_or_default()),
        (c, Exp::Var(t)) if constant(c).is_some() => (
            *t,
            flip(*op).ok_or(Rejection::GuardNotCounter)?,
            constant(c).unwrap_or_default(),
        ),
        _ => return Err(Rejection::GuardNotCounter),
    };
    let guard = if *true_branch {
        op
    } else {
        negate(op).ok_or(Rejection::GuardNotCounter)?
    };
    if !matches!(
        guard,
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Ne
    ) {
        return Err(Rejection::GuardNotCounter);
    }

    // The guard reads the counter straight from its variable, in the head.
    let (counter, counter_ty) = loaded_pvar(proc, head, temp).ok_or(Rejection::GuardNotCounter)?;
    if !matches!(counter.kind, PvarKind::Local | PvarKind::Formal) {
        return Err(Rejection::CounterNotLocal);
    }

    // No way out but the guard.
    for &id in &nodes {
        let node = proc.node(id);
        if !node.exn_succs.is_empty() {
            return Err(Rejection::SecondExit);
        }
        match &node.terminator {
            Terminator::Jump(targets) => {
                let leaves = targets.iter().any(|t| !nodes.contains(&t.node));
                if leaves && id != head {
                    return Err(Rejection::SecondExit);
                }
            }
            Terminator::Ret(_) | Terminator::Throw(_) => return Err(Rejection::SecondExit),
            Terminator::Unreachable => {}
        }
    }

    let step = find_step(proc, &nodes, counter)?;
    if uses_counter_address_otherwise(proc, &nodes, counter) {
        return Err(Rejection::CounterEscapes);
    }

    let terminates = match guard {
        BinOp::Lt | BinOp::Le => step > 0,
        BinOp::Gt | BinOp::Ge => step < 0,
        _ => step.abs() == 1,
    };
    if !terminates {
        return Err(Rejection::NotTerminating);
    }

    // Every value the counter takes lies between its start and `bound ± step`;
    // the start is unknown here, so require the bound's neighbourhood to fit.
    let TyKind::Int(int) = counter_ty.kind() else {
        return Err(Rejection::MayWrap);
    };
    let (low, high) = if int.signed {
        (-(1i128 << (int.bits - 1)), (1i128 << (int.bits - 1)) - 1)
    } else {
        (0, (1i128 << int.bits) - 1)
    };
    let past = bound.checked_add(step).ok_or(Rejection::MayWrap)?;
    if [bound, past].iter().any(|v| *v < low || *v > high) {
        return Err(Rejection::MayWrap);
    }

    Ok(CountedLoop {
        head,
        exit,
        writes: writes(proc, &nodes, counter),
        nodes,
        counter,
        guard,
        bound,
        step,
    })
}

/// The variable `temp` was loaded from in `node`, and the type it was read at.
fn loaded_pvar(proc: &Procdesc, node: NodeId, temp: Ident) -> Option<(Pvar, qed_ir::Ty)> {
    proc.node(node)
        .instrs
        .iter()
        .rev()
        .find_map(|instr| match instr {
            Instr::Load {
                id,
                exp: Exp::Lvar(pvar),
                ty,
                ..
            } if *id == temp => Some((*pvar, *ty)),
            _ => None,
        })
}

/// The one store to `counter` in the component, as the constant it adds.
fn find_step(proc: &Procdesc, nodes: &BTreeSet<NodeId>, counter: Pvar) -> Result<i128, Rejection> {
    let mut found = None;
    for &id in nodes {
        for instr in &proc.node(id).instrs {
            let Instr::Store { lhs, rhs, .. } = instr else {
                continue;
            };
            if *lhs != Exp::Lvar(counter) {
                continue;
            }
            if found.is_some() {
                return Err(Rejection::NoStep);
            }
            found = Some(step_of(proc, nodes, rhs, counter).ok_or(Rejection::NoStep)?);
        }
    }
    match found {
        Some(0) | None => Err(Rejection::NoStep),
        Some(step) => Ok(step),
    }
}

/// `t + c`, `c + t` or `t - c`, where `t` was loaded from `counter` in the loop.
///
/// Anywhere in the loop, not only beside the store: with one store to the
/// counter per iteration, a temporary loaded from it earlier in the same
/// iteration still holds its value when the store runs. The head's own load,
/// reused by the step, is the common case.
fn step_of(proc: &Procdesc, nodes: &BTreeSet<NodeId>, rhs: &Exp, counter: Pvar) -> Option<i128> {
    let from_counter = |exp: &Exp| match exp {
        Exp::Var(t) => nodes
            .iter()
            .any(|&node| loaded_pvar(proc, node, *t).is_some_and(|(p, _)| p == counter)),
        _ => false,
    };
    let Exp::BinOp(op, a, b) = rhs else {
        return None;
    };
    match (op, &**a, &**b) {
        (BinOp::Add, v, c) if from_counter(v) => constant(c),
        (BinOp::Add, c, v) if from_counter(v) => constant(c),
        (BinOp::Sub, v, c) if from_counter(v) => constant(c)?.checked_neg(),
        _ => None,
    }
}

/// An integer literal, through the casts C writes around one: `(u64) 100`.
fn constant(exp: &Exp) -> Option<i128> {
    match exp {
        Exp::Const(Const::Int(value)) => Some(*value),
        Exp::Cast(_, inner) => constant(inner),
        _ => None,
    }
}

/// Whether the counter's address appears anywhere but as the address of a load
/// or the target of a store, or the counter's scope is touched in the loop.
fn uses_counter_address_otherwise(
    proc: &Procdesc,
    nodes: &BTreeSet<NodeId>,
    counter: Pvar,
) -> bool {
    let mentions = |exp: &Exp| {
        let mut found = false;
        exp.visit(&mut |e| found |= *e == Exp::Lvar(counter));
        found
    };
    let own = Exp::Lvar(counter);
    for &id in nodes {
        let node = proc.node(id);
        for instr in &node.instrs {
            let escaped = match instr {
                Instr::Load { exp, .. } => *exp != own && mentions(exp),
                Instr::Store { lhs, rhs, .. } => (*lhs != own && mentions(lhs)) || mentions(rhs),
                Instr::Prune { cond, .. } => mentions(cond),
                Instr::Call { callee, args, .. } => {
                    mentions(callee) || args.iter().any(|(a, _)| mentions(a))
                }
                Instr::Metadata { md, .. } => match md {
                    Metadata::VariableLifetimeBegins { pvar, .. }
                    | Metadata::VariableLifetimeEnds { pvar }
                    | Metadata::Nullify { pvar } => *pvar == counter,
                    Metadata::ExitScope { pvars } => pvars.contains(&counter),
                    Metadata::Abstract | Metadata::CatchEntry => false,
                },
            };
            if escaped {
                return true;
            }
        }
        let mut in_terminator = false;
        node.terminator
            .visit_exps(&mut |e| in_terminator |= mentions(e));
        if in_terminator {
            return true;
        }
    }
    false
}

/// What the component may write, other than the counter.
fn writes(proc: &Procdesc, nodes: &BTreeSet<NodeId>, counter: Pvar) -> Writes {
    let mut out = Writes::default();
    for &id in nodes {
        for instr in &proc.node(id).instrs {
            match instr {
                Instr::Store { lhs, .. } => match root(lhs) {
                    Some(pvar) if pvar == counter => {}
                    Some(pvar) => {
                        out.pvars.insert(pvar);
                    }
                    None => match pointer_variable(proc, nodes, lhs) {
                        Some(pvar) => {
                            out.through.insert(pvar);
                        }
                        None => out.indirect = true,
                    },
                },
                Instr::Call { .. } => out.calls = true,
                _ => {}
            }
        }
    }
    // A pointer the loop also writes is not one pointee: `*p++ = x` writes a
    // different cell each iteration, and the cell the summary would forget is
    // only the last one's.
    if out
        .through
        .iter()
        .any(|p| *p == counter || out.pvars.contains(p))
    {
        out.indirect = true;
    }
    out
}

/// The pointer variable an address goes through: `p` in `p[i]`, `p->f` and
/// `*p`, where the pointer was read from `p` somewhere in the loop.
fn pointer_variable(proc: &Procdesc, nodes: &BTreeSet<NodeId>, address: &Exp) -> Option<Pvar> {
    match address {
        Exp::Var(temp) => nodes
            .iter()
            .find_map(|&node| loaded_pvar(proc, node, *temp))
            .map(|(pvar, _)| pvar),
        Exp::Lfield(base, ..) | Exp::Lindex(base, _) => pointer_variable(proc, nodes, base),
        _ => None,
    }
}

/// The variable an address is inside, if it is inside one by name.
fn root(address: &Exp) -> Option<Pvar> {
    match address {
        Exp::Lvar(pvar) => Some(*pvar),
        Exp::Lfield(base, ..) | Exp::Lindex(base, _) => root(base),
        _ => None,
    }
}

impl CountedLoop {
    /// The counter's value when the guard first fails, starting from `current`.
    ///
    /// `None` when the loop would not end from there: a `!=` guard the step
    /// steps over, or arithmetic that does not fit. `current` need not be the
    /// counter's initial value; any arrival at the head will do, which is what
    /// lets an engine leave a loop after unrolling some iterations of it.
    pub fn exit_value(&self, current: i128) -> Option<i128> {
        // `i <= b` is `i < b + 1` and `i >= b` is `i > b - 1`, over integers.
        let (guard, bound) = match self.guard {
            BinOp::Le => (BinOp::Lt, self.bound.checked_add(1)?),
            BinOp::Ge => (BinOp::Gt, self.bound.checked_sub(1)?),
            other => (other, self.bound),
        };
        if !evaluate(guard, current, bound) {
            return Some(current);
        }
        let distance = bound.checked_sub(current)?;
        match guard {
            BinOp::Lt | BinOp::Gt => {
                let steps = div_ceil(distance, self.step)?;
                current.checked_add(steps.checked_mul(self.step)?)
            }
            // The counter reaches `bound` exactly or it never leaves.
            _ => (distance % self.step == 0 && distance / self.step > 0).then_some(bound),
        }
    }

    /// How many more times the body runs from `current`.
    pub fn remaining(&self, current: i128) -> Option<u128> {
        let exit = self.exit_value(current)?;
        Some(((exit - current) / self.step).unsigned_abs())
    }
}

/// `a / b` rounded toward positive infinity, for `b != 0`.
fn div_ceil(a: i128, b: i128) -> Option<i128> {
    let q = a.checked_div(b)?;
    let r = a.checked_rem(b)?;
    Some(if r != 0 && ((r > 0) == (b > 0)) {
        q + 1
    } else {
        q
    })
}
