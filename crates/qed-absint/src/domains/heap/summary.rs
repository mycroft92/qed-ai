//! What a procedure does to memory, as data a caller can apply.
//!
//! `docs/HEAP.md` §5. A summary is a bounded list of [`Spec`]s, one per way the
//! procedure can return. Each is a precondition (what the caller must have
//! supplied), a postcondition (what is true on return), and a return value,
//! all in terms of the procedure's own abstract values.
//!
//! # Why this is plain data, not a [`HeapState`]
//!
//! A summary outlives the run: it goes into the incremental cache and has to
//! compare equal when nothing changed, so that "did this summary change?" is
//! answerable and dependents are invalidated only when it did. A `HeapState` is
//! the wrong shape for that. Its values are numbered in the order the
//! exploration happened to meet them, its field labels are interned ids that
//! mean nothing in the next run, and its maps iterate in no fixed order.
//!
//! So a spec is extracted into a **wire form**: values renumbered by a
//! deterministic walk from the procedure's inputs, labels as strings, every
//! list in a fixed order. Two runs that mean the same thing produce the same
//! bytes. Applying a summary rebuilds states from it.
//!
//! # Applying one is the frame rule, by substitution
//!
//! Reasoning about a callee without knowing the caller's heap is the idea the
//! whole compositional line rests on. In practice, at a call:
//!
//! 1. **Match.** Map the callee's input values to the caller's: the argument
//!    for each formal, the caller's own cell for each global. Then follow the
//!    precondition's edges through the caller's graph, materializing any the
//!    caller does not have yet — which, if the caller's value came from *its*
//!    caller, records the demand one level up. That is how preconditions
//!    compose.
//! 2. **Check.** Narrow the caller's values by the precondition's ranges; a
//!    spec whose ranges contradict the caller's is not the one that runs and is
//!    dropped. Then check the obligations: the callee dereferences something,
//!    and if the caller's value for it is released, out of scope, or null, the
//!    latent bug in the callee is now a manifest one at this call.
//! 3. **Write.** Apply the postcondition's edges, attributes and ranges. What
//!    the spec does not mention is untouched, which is the frame.
//!
//! # What it does not do
//!
//! It is not abduction of *aliasing*. A spec's precondition has no two inputs
//! sharing a value, so a callee that behaves differently when two parameters
//! alias is described by the non-aliased case only.

use super::absval::AbsVal;
use super::attrs::{AllocKind, Attr, AttrKey, InvalidReason};
use super::fault::Fault;
use super::graph::Access;
use super::{HeapAnalysis, HeapState, Place, StepResult};
use crate::combinators::{Event, Flat, Traced};
use crate::domain::{AbstractDomain, HasTop, LatticeValue};
use crate::domains::interval_set::IntervalSet;
use crate::domains::intervals::{Bound, Interval};
use crate::domains::scalar::ScalarValue;
use crate::explore::{ExitKind, Exploration, Exit};
use qed_ir::{Exp, Fieldname, Ident, Loc, Procdesc, Procname, Pvar, Symbol, Ty, TypeName};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// How many disjuncts one summary keeps. Past it the rest are dropped and the
/// summary says so; every call site multiplies by this, so it stays small.
pub const MAX_SPECS: usize = 16;

// ---------------------------------------------------------------- the traits

/// A scalar value that can be written down and read back.
///
/// The heap domain is generic over its value domain, but a summary has to be
/// serializable, and "an interval set" is the one thing that needs a concrete
/// form. This is the whole of what the summary needs to know about it.
pub trait Portable: ScalarValue {
    /// `(lo, hi)` pairs, `None` meaning unbounded in that direction.
    fn to_ranges(&self) -> Vec<(Option<i128>, Option<i128>)>;
    fn from_ranges(ranges: &[(Option<i128>, Option<i128>)]) -> Self;
    /// Everything both admit.
    fn meet(&self, other: &Self) -> Self;
}

impl<const MAX: usize> Portable for IntervalSet<MAX> {
    fn to_ranges(&self) -> Vec<(Option<i128>, Option<i128>)> {
        self.ranges()
            .iter()
            .filter_map(|range| range.bounds())
            .map(|(lo, hi)| {
                let finite = |bound: Bound| match bound {
                    Bound::Finite(value) => Some(value),
                    _ => None,
                };
                (finite(lo), finite(hi))
            })
            .collect()
    }

    fn from_ranges(ranges: &[(Option<i128>, Option<i128>)]) -> Self {
        let mut out = IntervalSet::<MAX>::bottom();
        for (lo, hi) in ranges {
            let range = Interval::Range {
                lo: lo.map_or(Bound::NegInf, Bound::Finite),
                hi: hi.map_or(Bound::PosInf, Bound::Finite),
            };
            out = out.join(&IntervalSet::single(range));
        }
        out
    }

    fn meet(&self, other: &Self) -> Self {
        IntervalSet::meet(self, other)
    }
}

/// Where the summaries of statically known callees come from.
///
/// A trait rather than a map so the domain does not depend on the summary
/// store (a checker implements it over the store), and a generic parameter
/// rather than a trait object because this is the hot path.
pub trait Callees {
    fn summary(&self, callee: &Procname) -> Option<Arc<HeapSummary>>;
}

/// No callee has a summary: every call is unknown.
#[derive(Clone, Copy, Default, Debug)]
pub struct NoCallees;

impl Callees for NoCallees {
    fn summary(&self, _callee: &Procname) -> Option<Arc<HeapSummary>> {
        None
    }
}

// ------------------------------------------------------------------ the data

/// What one procedure does to memory.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct HeapSummary {
    pub specs: Vec<Spec>,
    /// Whether the exploration that produced this ran out of budget, or more
    /// specs existed than [`MAX_SPECS`]. A reader of anything derived from it
    /// should know it describes some of the ways the procedure can run.
    pub truncated: bool,
}

/// One way the procedure can return.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Spec {
    pub pre: Region,
    pub post: Region,
    /// The formals and globals this spec talks about.
    pub inputs: Vec<Input>,
    /// The returned value, numbered in the same space as the regions.
    pub ret: Option<u32>,
    /// Set when this spec describes a run in which an allocation failed.
    ///
    /// The failed allocation itself is not reachable from anything a caller can
    /// see, so it cannot travel as part of the heap. But a null that only
    /// exists because `malloc` returned null should be told apart from a null
    /// that is the program's own, and that distinction has to cross the call.
    /// The caller re-creates the marker from this.
    pub failure: Option<WireAttr>,
    /// Set when the path this spec describes crossed an abstraction (a loop left
    /// by summary, or a callee's spec that did). A caller applying it inherits
    /// the label, so a finding built on it does not read as a real path.
    #[serde(default)]
    pub abstracted: bool,
}

/// A piece of memory: edges, attributes, and what is known of values.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Region {
    pub edges: Vec<Edge>,
    pub attrs: Vec<AttrAt>,
    pub ranges: Vec<RangeAt>,
    /// Addresses stored through (post only).
    pub written: Vec<u32>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Input {
    pub var: String,
    pub kind: InputKind,
    /// The variable's own cell.
    pub address: u32,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum InputKind {
    /// The `n`th formal parameter.
    Formal(u32),
    Global,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Edge {
    pub from: u32,
    pub label: Label,
    pub to: u32,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Label {
    Field { ty: String, field: String },
    Index(u32),
    Deref,
    Origin,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AttrAt {
    pub value: u32,
    pub attr: WireAttr,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct RangeAt {
    pub value: u32,
    pub ranges: Vec<(Option<i128>, Option<i128>)>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum WireAttr {
    Invalid {
        reason: Option<WireReason>,
        events: Vec<WireEvent>,
    },
    Allocated {
        kind: Option<WireKind>,
        events: Vec<WireEvent>,
    },
    Uninitialized {
        events: Vec<WireEvent>,
    },
    MustBeValid {
        events: Vec<WireEvent>,
    },
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum WireReason {
    GoneOutOfScope,
    Freed,
    Closed,
    AllocationFailed,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum WireKind {
    Memory,
    Resource,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct WireEvent {
    pub file: Option<String>,
    pub line: u32,
    pub col: u32,
    pub message: String,
}

// ---------------------------------------------------------- wire <-> domain

impl WireEvent {
    fn of(event: &Event) -> WireEvent {
        WireEvent {
            file: event.loc.file.map(|file| file.as_str().to_string()),
            line: event.loc.line,
            col: event.loc.col,
            message: event.message.to_string(),
        }
    }

    /// Where it happened, or `call` when the callee did not know: a model has
    /// no source position, and the call site is the most honest place to say
    /// "this is where it happened, as far as the caller can tell".
    fn loc(&self, call: Loc) -> Loc {
        if self.line == 0 {
            return call;
        }
        Loc {
            file: self.file.as_deref().map(Symbol::new),
            line: self.line,
            col: self.col,
        }
    }
}

fn events_of(attr: &Attr) -> Vec<WireEvent> {
    attr.events().into_iter().map(WireEvent::of).collect()
}

impl WireAttr {
    fn of(attr: &Attr) -> WireAttr {
        let events = events_of(attr);
        match attr {
            Attr::Invalid(_) => WireAttr::Invalid {
                reason: attr.invalid_reason().map(|reason| match reason {
                    InvalidReason::GoneOutOfScope => WireReason::GoneOutOfScope,
                    InvalidReason::Freed => WireReason::Freed,
                    InvalidReason::Closed => WireReason::Closed,
                    InvalidReason::AllocationFailed => WireReason::AllocationFailed,
                }),
                events,
            },
            Attr::Allocated(_) => WireAttr::Allocated {
                kind: attr.alloc_kind().map(|kind| match kind {
                    AllocKind::Memory => WireKind::Memory,
                    AllocKind::Resource => WireKind::Resource,
                }),
                events,
            },
            Attr::Uninitialized(_) => WireAttr::Uninitialized { events },
            Attr::MustBeValid(_) => WireAttr::MustBeValid { events },
        }
    }

    fn to_attr(&self, call: Loc) -> Attr {
        fn rebuild<D: Clone>(value: D, events: &[WireEvent], call: Loc) -> Traced<D> {
            events.iter().fold(Traced::new(value), |acc, event| {
                acc.record(event.loc(call), &event.message)
            })
        }
        match self {
            WireAttr::Invalid { reason, events } => {
                let value = match reason {
                    Some(WireReason::GoneOutOfScope) => Flat::Value(InvalidReason::GoneOutOfScope),
                    Some(WireReason::Freed) => Flat::Value(InvalidReason::Freed),
                    Some(WireReason::Closed) => Flat::Value(InvalidReason::Closed),
                    Some(WireReason::AllocationFailed) => {
                        Flat::Value(InvalidReason::AllocationFailed)
                    }
                    None => Flat::top(),
                };
                Attr::Invalid(rebuild(value, events, call))
            }
            WireAttr::Allocated { kind, events } => {
                let value = match kind {
                    Some(WireKind::Memory) => Flat::Value(AllocKind::Memory),
                    Some(WireKind::Resource) => Flat::Value(AllocKind::Resource),
                    None => Flat::top(),
                };
                Attr::Allocated(rebuild(value, events, call))
            }
            WireAttr::Uninitialized { events } => Attr::Uninitialized(rebuild((), events, call)),
            WireAttr::MustBeValid { events } => Attr::MustBeValid(rebuild((), events, call)),
        }
    }
}

// ---------------------------------------------------------------- extraction

/// Values renumbered in discovery order.
#[derive(Default)]
struct Numbering {
    ids: HashMap<AbsVal, u32>,
}

impl Numbering {
    fn id(&mut self, value: AbsVal) -> u32 {
        let next = self.ids.len() as u32;
        *self.ids.entry(value).or_insert(next)
    }

    fn get(&self, value: AbsVal) -> Option<u32> {
        self.ids.get(&value).copied()
    }

    /// Every numbered value, in numbering order.
    fn in_order(&self) -> Vec<(AbsVal, u32)> {
        let mut all: Vec<(AbsVal, u32)> = self.ids.iter().map(|(v, n)| (*v, *n)).collect();
        all.sort_by_key(|(_, n)| *n);
        all
    }
}

/// An order for an address's outgoing edges that does not depend on how the
/// exploration happened to number its values.
fn edge_order<V: ScalarValue>(state: &HeapState<V>, access: Access) -> (u8, &'static str, &'static str, i128, u32) {
    match access {
        Access::Field(ty, field) => (0, ty.0.as_str(), field.0.as_str(), 0, 0),
        Access::Deref => (1, "", "", 0, 0),
        Access::Origin => (4, "", "", 0, 0),
        Access::Copy => (5, "", "", 0, 0),
        Access::Index(index) => match state.constraint(index).as_constant() {
            Some(constant) => (2, "", "", constant, 0),
            None => (3, "", "", 0, index.index()),
        },
    }
}

/// Number everything reachable from `roots`, and describe the edges between.
fn walk<V: ScalarValue>(
    state: &HeapState<V>,
    graph: &super::Graph,
    roots: &[AbsVal],
    numbering: &mut Numbering,
    frame: &HashSet<AbsVal>,
) -> Vec<Edge> {
    let mut edges = Vec::new();
    let mut queue: Vec<AbsVal> = Vec::new();
    let mut seen: HashSet<AbsVal> = HashSet::new();
    for root in roots {
        numbering.id(*root);
        if seen.insert(*root) {
            queue.push(*root);
        }
    }
    let mut head = 0;
    while head < queue.len() {
        let base = queue[head];
        head += 1;
        // A formal's own cell is the procedure's frame: nothing hanging off it
        // is the caller's business.
        if frame.contains(&base) {
            continue;
        }
        let Some(outgoing) = graph.get(&base) else {
            continue;
        };
        let mut ordered: Vec<(&Access, &AbsVal)> = outgoing.iter().collect();
        ordered.sort_by_key(|(access, _)| edge_order(state, **access));
        for (access, target) in ordered {
            // A copy's source is the caller's business and nothing a summary
            // can say; see `Access::Copy`.
            if *access == Access::Copy {
                continue;
            }
            let label = match access {
                Access::Field(ty, field) => Label::Field {
                    ty: ty.0.as_str().to_string(),
                    field: field.0.as_str().to_string(),
                },
                Access::Deref => Label::Deref,
                Access::Origin => Label::Origin,
                Access::Copy => continue,
                Access::Index(index) => Label::Index(numbering.id(*index)),
            };
            let from = numbering.id(base);
            let to = numbering.id(*target);
            edges.push(Edge { from, label, to });
            if seen.insert(*target) {
                queue.push(*target);
            }
        }
    }
    edges
}

impl HeapSummary {
    /// Summarize an exploration: one spec per distinct way it returned.
    ///
    /// Paths that ended in a fault or an exception contribute nothing. A fault
    /// is reported where it happens; an exception edge carries the wrong state
    /// until wave 4 (`qed-absint/bug_summaries/002`).
    pub fn from_exploration<V: Portable>(proc: &Procdesc, exploration: &Exploration<V>) -> HeapSummary {
        let mut specs: Vec<Spec> = Vec::new();
        let mut truncated = !exploration.complete();
        for exit in &exploration.exits {
            if exit.kind != ExitKind::Return {
                continue;
            }
            let spec = Spec::extract(proc, exit);
            if specs.contains(&spec) {
                continue;
            }
            if specs.len() >= MAX_SPECS {
                truncated = true;
                continue;
            }
            specs.push(spec);
        }
        HeapSummary { specs, truncated }
    }
}

impl Spec {
    fn extract<V: Portable>(proc: &Procdesc, exit: &Exit<V>) -> Spec {
        let state = &exit.state;
        let provenance = &state.provenance;
        let mut numbering = Numbering::default();

        // Inputs, formals in order and then globals by name, so the numbering
        // starts the same way for every spec of the same procedure.
        let mut inputs: Vec<(Pvar, AbsVal, InputKind)> = provenance
            .inputs
            .iter()
            .filter_map(|(pvar, address)| {
                let kind = match proc.attrs.formals.iter().position(|(f, _)| f == pvar) {
                    Some(index) => InputKind::Formal(index as u32),
                    None if pvar.kind == qed_ir::PvarKind::Global => InputKind::Global,
                    None => return None,
                };
                Some((*pvar, *address, kind))
            })
            .collect();
        inputs.sort_by(|a, b| {
            let key = |(pvar, _, kind): &(Pvar, AbsVal, InputKind)| match kind {
                InputKind::Formal(index) => (0, *index, String::new()),
                InputKind::Global => (1, 0, pvar.name.as_str().to_string()),
            };
            key(a).cmp(&key(b))
        });

        let wire_inputs: Vec<Input> = inputs
            .iter()
            .map(|(pvar, address, kind)| Input {
                var: pvar.name.as_str().to_string(),
                kind: *kind,
                address: numbering.id(*address),
            })
            .collect();

        let frame: HashSet<AbsVal> = inputs
            .iter()
            .filter(|(_, _, kind)| matches!(kind, InputKind::Formal(_)))
            .map(|(_, address, _)| *address)
            .collect();

        // The precondition: what hangs off the inputs, as the caller supplied it.
        let input_addresses: Vec<AbsVal> = inputs.iter().map(|(_, address, _)| *address).collect();
        let pre_edges = walk(state, &provenance.graph, &input_addresses, &mut numbering, &HashSet::new());

        // The postcondition is rooted in what the caller can see afterwards: the
        // value each formal was given, the globals, and the return value.
        let mut roots: Vec<AbsVal> = Vec::new();
        for (_, address, kind) in &inputs {
            match kind {
                InputKind::Formal(_) => {
                    if let Some(initial) = provenance
                        .graph
                        .get(address)
                        .and_then(|edges| edges.get(&Access::Deref))
                    {
                        roots.push(*initial);
                    }
                }
                InputKind::Global => roots.push(*address),
            }
        }
        if let Some(returned) = exit.returned {
            roots.push(returned);
        }
        let post_edges = walk(state, &state.graph, &roots, &mut numbering, &frame);

        let mut pre = Region {
            edges: pre_edges,
            ..Region::default()
        };
        let mut post = Region {
            edges: post_edges,
            ..Region::default()
        };

        let is_index: HashSet<u32> = pre
            .edges
            .iter()
            .chain(&post.edges)
            .filter_map(|edge| match edge.label {
                Label::Index(id) => Some(id),
                _ => None,
            })
            .collect();

        for (value, id) in numbering.in_order() {
            if frame.contains(&value) {
                continue;
            }
            if let Some(attrs) = provenance.attrs.get(&value) {
                for (_, attr) in sorted_attrs(attrs) {
                    pre.attrs.push(AttrAt {
                        value: id,
                        attr: WireAttr::of(attr),
                    });
                }
            }
            if let Some(attrs) = state.attrs.get(&value) {
                for (_, attr) in sorted_attrs(attrs) {
                    post.attrs.push(AttrAt {
                        value: id,
                        attr: WireAttr::of(attr),
                    });
                }
            }
            let constraint = state.constraint(value);
            if constraint != V::top() {
                let range = RangeAt {
                    value: id,
                    ranges: constraint.to_ranges(),
                };
                // What is known about a value the caller supplied is a
                // condition on the caller; about one the procedure made, a fact
                // it establishes.
                if state.is_abducible(value) {
                    pre.ranges.push(range);
                } else {
                    // An index the procedure made (`a[2]`) still names an
                    // element of storage the *caller* owns, and the caller can
                    // only find that element if it knows which index this is.
                    // So a literal that labels an edge is stated on both sides.
                    if is_index.contains(&id) {
                        pre.ranges.push(range.clone());
                    }
                    post.ranges.push(range);
                }
            }
            if provenance.written.contains(&value) {
                post.written.push(id);
            }
        }

        // The earliest failed allocation on the path, by value number, so the
        // choice does not depend on a map's iteration order.
        let mut failures: Vec<(u32, &Attr)> = state
            .attrs
            .iter()
            .filter_map(|(value, attrs)| {
                let attr = attrs.get(AttrKey::Invalid)?;
                (attr.invalid_reason() == Some(InvalidReason::AllocationFailed))
                    .then_some((value.index(), attr))
            })
            .collect();
        failures.sort_by_key(|(index, _)| *index);
        let failure = failures.first().map(|(_, attr)| WireAttr::of(attr));

        Spec {
            pre,
            post,
            inputs: wire_inputs,
            ret: exit.returned.and_then(|returned| numbering.get(returned)),
            failure,
            abstracted: !state.crossed.is_empty(),
        }
    }
}

fn sorted_attrs(attrs: &super::Attrs) -> Vec<(AttrKey, &Attr)> {
    let mut all: Vec<(AttrKey, &Attr)> = attrs.iter().map(|(key, attr)| (*key, attr)).collect();
    all.sort_by_key(|(key, _)| *key);
    all
}

// ----------------------------------------------------------------- applying

enum Applied<V: ScalarValue> {
    /// The spec ran; here is the state after.
    State(HeapState<V>),
    /// The spec runs, and the callee faults on what the caller gave it.
    Fault(Fault),
    /// The caller's facts contradict the spec's precondition.
    Inapplicable,
}

impl<V: Portable, C: Callees> HeapAnalysis<V, C> {
    /// Apply `summary` at a call, one successor per spec that can run.
    pub(super) fn apply(
        &self,
        state: HeapState<V>,
        summary: &HeapSummary,
        callee: &Procname,
        args: &[(Exp, Ty)],
        ret: Option<Ident>,
        loc: Loc,
    ) -> StepResult<V> {
        let mut state = state;
        let mut values = Vec::with_capacity(args.len());
        for (arg, _) in args {
            let (next, value) = self.eval(state, arg);
            state = next;
            values.push(value);
        }

        let mut result = StepResult::default();
        for spec in &summary.specs {
            match self.apply_spec(state.clone(), spec, callee, &values, ret, loc) {
                Applied::State(next) if spec.abstracted => {
                    result.next.push(next.cross(super::fault::Crossing::Callee(*callee)))
                }
                Applied::State(next) => result.next.push(next),
                Applied::Fault(mut fault) => {
                    fault.via_abstracted |= spec.abstracted;
                    result.faults.push(fault)
                }
                Applied::Inapplicable => {}
            }
        }

        // A summary that stopped short of the whole story cannot be trusted to
        // say "no spec applies, so the call does not return". Treat the call as
        // unknown instead of ending the path on its word.
        if result.next.is_empty() && result.faults.is_empty() && summary.truncated {
            let args_only: Vec<(Exp, Ty)> = args.to_vec();
            return StepResult {
                next: vec![self.unknown_call(state, ret, &args_only)],
                faults: Vec::new(),
            };
        }
        result
    }

    fn apply_spec(
        &self,
        state: HeapState<V>,
        spec: &Spec,
        callee: &Procname,
        arguments: &[AbsVal],
        ret: Option<Ident>,
        loc: Loc,
    ) -> Applied<V> {
        let mut state = state;
        let mut sigma: HashMap<u32, AbsVal> = HashMap::new();
        let mut frame: HashSet<u32> = HashSet::new();
        let mut copies: HashSet<u32> = HashSet::new();

        // 1. Match the inputs.
        for input in &spec.inputs {
            match input.kind {
                InputKind::Formal(index) => {
                    frame.insert(input.address);
                    let initial = spec
                        .pre
                        .edges
                        .iter()
                        .find(|e| e.from == input.address && e.label == Label::Deref)
                        .map(|e| e.to);
                    if let (Some(initial), Some(argument)) = (initial, arguments.get(index as usize)) {
                        sigma.insert(initial, *argument);
                    }
                    // A structure passed by value is a copy of a cell the caller
                    // can name. The callee's reads of its fields hang off the
                    // formal's own cell, so map that cell to the source and let
                    // those edges be matched there. Writes to the copy are not
                    // exported: the postcondition is rooted in the formal's
                    // *value*, never its cell.
                    let reads_fields = spec
                        .pre
                        .edges
                        .iter()
                        .any(|e| e.from == input.address && e.label != Label::Deref);
                    if reads_fields
                        && let Some(source) = arguments
                            .get(index as usize)
                            .and_then(|argument| state.target(*argument, Access::Copy))
                    {
                        sigma.insert(input.address, source);
                        copies.insert(input.address);
                    }
                }
                InputKind::Global => {
                    let (next, cell) = self.lookup(state, Place::Var(Pvar::global(input.var.as_str())));
                    state = next;
                    sigma.insert(input.address, cell);
                }
            }
        }

        // An `Index` edge names its element by a value, and the spec says which
        // value in `pre.ranges`. The edge is looked up below by that value, and a
        // constant index only finds the caller's `a[2]` if it already *is* 2 —
        // so give each index its range before any edge is followed, rather than
        // in step 2, by which time the lookup has missed and made a new cell.
        for edge in spec.pre.edges.iter().chain(&spec.post.edges) {
            if let Label::Index(id) = edge.label
                && let Some(range) = spec.pre.ranges.iter().find(|r| r.value == id)
            {
                let value = self.value_for(&mut sigma, id);
                let met = state.constraint(value).meet(&V::from_ranges(&range.ranges));
                if met.is_bottom() {
                    return Applied::Inapplicable;
                }
                state = state.constrain(value, met);
            }
        }

        for edge in &spec.pre.edges {
            let copied_field = copies.contains(&edge.from) && edge.label != Label::Deref;
            if frame.contains(&edge.from) && !copied_field {
                continue;
            }
            let Some(&from) = sigma.get(&edge.from) else {
                continue;
            };
            let label = self.label_for(&mut sigma, &edge.label);
            let (next, target) = self.access(state, from, label);
            state = next;
            match sigma.get(&edge.to) {
                Some(existing) if *existing != target => return Applied::Inapplicable,
                Some(_) => {}
                None => {
                    sigma.insert(edge.to, target);
                }
            }
        }

        // 2. Ranges first, so a spec whose condition the caller contradicts is
        // dropped before its obligations are held against the caller.
        for range in &spec.pre.ranges {
            let Some(&value) = sigma.get(&range.value) else {
                continue;
            };
            let met = state.constraint(value).meet(&V::from_ranges(&range.ranges));
            // A spec that needs a pointer this path has already followed to be
            // null is not one that can run: following it would have faulted.
            if met.is_bottom() || Self::forced_null(&state, value, &met) {
                return Applied::Inapplicable;
            }
            state = state.constrain(value, met);
        }
        for at in &spec.pre.attrs {
            let WireAttr::MustBeValid { .. } = at.attr else {
                continue;
            };
            let Some(&value) = sigma.get(&at.value) else {
                continue;
            };
            let obligation = at.attr.to_attr(loc);
            match self.check_valid(state, value, loc, Some((callee, &obligation))) {
                Ok(next) => state = next,
                Err(fault) => return Applied::Fault(fault),
            }
        }

        // 3. Write the postcondition.
        for edge in &spec.post.edges {
            let from = self.value_for(&mut sigma, edge.from);
            let label = self.label_for(&mut sigma, &edge.label);
            // `a[2]` written here is the caller's `a[2]`, not a second edge.
            let label = match (label, state.edges(from)) {
                (Access::Index(index), Some(edges)) => {
                    super::graph::resolve_index(edges, index, |x, y| state.same_constant(x, y))
                }
                (other, _) => other,
            };
            let to = self.value_for(&mut sigma, edge.to);
            state = state.set_edge(from, label, to);
        }
        for at in &spec.post.attrs {
            let value = self.value_for(&mut sigma, at.value);
            let mut attr = at.attr.to_attr(loc);
            // Storage a callee allocated is, to this procedure, storage that
            // call handed back. Say so, so the finding can be anchored where
            // this procedure received it rather than inside the callee.
            if matches!(attr, Attr::Allocated(_))
                && attr.events().last().is_none_or(|last| last.loc != loc)
            {
                attr = attr.then(loc, &format!("returned by `{}`", callee.name.as_str()));
            }
            // Released storage is not storage the caller still owns, and the
            // trace should say where the caller got it. What it was computed
            // from is released with it.
            if let Some(reason @ (InvalidReason::Freed | InvalidReason::Closed)) =
                attr.invalid_reason()
            {
                let mut targets = vec![value];
                targets.extend(self.origins(&state, value));
                for target in targets {
                    let prior = state
                        .attrs(target)
                        .and_then(|attrs| attrs.get(AttrKey::Allocated))
                        .map(|allocated| allocated.events())
                        .unwrap_or_default();
                    let released = attr.after(&prior);
                    let _ = reason;
                    state = state
                        .clear_attr(target, AttrKey::Allocated)
                        .set_attr(target, released);
                }
            } else {
                state = state.set_attr(value, attr);
            }
        }
        for range in &spec.post.ranges {
            let value = self.value_for(&mut sigma, range.value);
            state = state.constrain(value, V::from_ranges(&range.ranges));
        }
        for written in &spec.post.written {
            if let Some(&address) = sigma.get(written) {
                state = self.initialized(state.mark_written(address), address);
            }
        }

        // Carry the fact that an allocation failed on this run, as a marker no
        // pointer leads to. Classification and the "on a path where an
        // allocation failed" qualifier read it from the attributes.
        if let Some(failure) = &spec.failure {
            let marker = self.generator.fresh();
            state = state.set_attr(marker, failure.to_attr(loc));
        }

        let returned = match spec.ret {
            Some(id) => self.value_for(&mut sigma, id),
            None => self.generator.fresh(),
        };
        if let Some(id) = ret {
            state = state.bind(Place::Temp(id), returned);
        }
        Applied::State(state)
    }

    fn value_for(&self, sigma: &mut HashMap<u32, AbsVal>, id: u32) -> AbsVal {
        *sigma.entry(id).or_insert_with(|| self.generator.fresh())
    }

    fn label_for(&self, sigma: &mut HashMap<u32, AbsVal>, label: &Label) -> Access {
        match label {
            Label::Field { ty, field } => {
                Access::Field(TypeName::new(ty.as_str()), Fieldname::new(field.as_str()))
            }
            Label::Deref => Access::Deref,
            Label::Origin => Access::Origin,
            Label::Index(id) => Access::Index(self.value_for(sigma, *id)),
        }
    }
}
