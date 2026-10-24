//! What is known about an address beyond what points at it.
//!
//! An edge in the [`Graph`](super::Graph) says where a pointer goes. An
//! attribute says something about the address itself — that it has been
//! released, that nothing has been written to it yet, that the caller is
//! obliged to supply something valid there. Every checker in roadmap wave 1
//! reads these rather than the edges.
//!
//! # Keyed by discriminant, and this is the trap
//!
//! The obvious encoding is a set of attributes, `InvertedSet<Attr>` — a
//! must-set, since an attribute records something that *definitely* holds and
//! merging two paths may keep only what both agree on.
//!
//! It is wrong, and wrong in a way that is hard to see from the type.
//! `Invalid(freed at line 10)` and `Invalid(freed at line 20)` are distinct set
//! elements, so intersecting them yields *neither* — and a pointer freed on
//! both paths merges to "not invalid". Every leak and use-after-free checker
//! built on it would go quiet exactly where the bug is on both branches.
//!
//! Keying on the discriminant and giving the payload its own lattice gives the
//! right answer: [`Flat`] joins two different free sites to `Flat::Top`, which
//! reads as **"invalid, reason unknown"** rather than "valid". Weaker, and
//! true.
//!
//! That is a decision about *representation*, and it is why this module exists
//! now, ahead of the merge operation that would exploit it. Merging heap states
//! is deliberately unimplemented (`docs/HEAP.md` §4), so there is nothing here
//! that intersects two attribute maps; when something needs one, the shape it
//! needs is already in place.
//!
//! # Where each one is written
//!
//! | | written by | read by |
//! |---|---|---|
//! | `Invalid` | `free`/`close`, a variable leaving scope, a failed allocation | `use-after-free`, `use-after-scope`, `null-dereference` |
//! | `Allocated` | `__qed_alloc` / `__qed_open` | `memory-leak`, `resource-leak` |
//! | `Uninitialized` | a variable coming into scope, an allocation | `uninitialized-memory-read` |
//! | `MustBeValid` | abduction, into the *precondition* only | applying a summary |
//!
//! `MustBeValid` is an obligation, not a fact: it says the caller must supply
//! something valid at this address. It lives in the precondition's attribute
//! map and never in a procedure's own post-state, so the same type can serve
//! both and summary application stays one graph operation.

use crate::combinators::{Event, Flat, Traced};
use crate::domain::LatticeValue;
use qed_ir::Loc;

/// Which attribute, ignoring what it says. The key of an [`Attrs`] map.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum AttrKey {
    Invalid,
    Allocated,
    Uninitialized,
    MustBeValid,
}

/// Why dereferencing an address is a bug.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InvalidReason {
    /// The variable it addresses left scope. A pointer to it is dangling.
    GoneOutOfScope,
    /// Released by `free` (or `delete`).
    Freed,
    /// Released by closing a resource: `fclose`, `close`.
    Closed,
    /// The allocator reported failure and returned null.
    AllocationFailed,
}

impl InvalidReason {
    /// The trace event recorded when this happens: what a reader sees at the
    /// line where it did.
    pub fn happened(self) -> &'static str {
        match self {
            InvalidReason::GoneOutOfScope => "the variable goes out of scope here",
            InvalidReason::Freed => "freed here",
            InvalidReason::Closed => "closed here",
            InvalidReason::AllocationFailed => "this call can fail and return null",
        }
    }
}

/// What an allocation is, so that one mechanism serves `memory-leak` and
/// `resource-leak`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AllocKind {
    /// Heap memory: released by `free`.
    Memory,
    /// A handle: a `FILE *`, a descriptor. Released by closing it.
    Resource,
}

impl AllocKind {
    pub fn describe(self) -> &'static str {
        match self {
            AllocKind::Memory => "allocated here",
            AllocKind::Resource => "opened here",
        }
    }
}

impl InvalidReason {
    /// How a report should read. The finding quotes this, so it is phrased as
    /// the end of the sentence "the pointer is invalid because it …".
    pub fn describe(self) -> &'static str {
        match self {
            InvalidReason::GoneOutOfScope => "points at a variable that has gone out of scope",
            InvalidReason::Freed => "was freed",
            InvalidReason::Closed => "was closed",
            InvalidReason::AllocationFailed => "is null because the allocation failed",
        }
    }
}

/// Something that definitely holds of an address.
///
/// Each variant carries a [`Traced`] payload, because design rule 8 wants the
/// provenance threaded by the domain rather than reconstructed at report time —
/// and this is the granularity that works. "Allocated here", "freed here",
/// "went out of scope here" are the events a report needs. Tracing the
/// [`AbsVal`](super::AbsVal) itself instead would accumulate every arithmetic
/// step the value passed through, hit `MAX_EVENTS` on real code, and truncate
/// away the two events that mattered.
#[derive(Clone, PartialEq, Debug)]
pub enum Attr {
    /// Dereferencing this address is a bug.
    Invalid(Traced<Flat<InvalidReason>>),
    /// Fresh storage that has not been released. Carries what kind it is.
    Allocated(Traced<Flat<AllocKind>>),
    /// The cell has storage but nothing has been written to it.
    Uninitialized(Traced<()>),
    /// An obligation on the caller: something valid must be here. Written only
    /// into a precondition.
    MustBeValid(Traced<()>),
}

impl Attr {
    /// An address invalidated for `reason`, with the event that did it.
    pub fn invalid(reason: InvalidReason, loc: Loc) -> Attr {
        Attr::Invalid(Traced::new(Flat::Value(reason)).record(loc, reason.happened()))
    }

    /// As [`invalid`](Self::invalid), keeping the history `prior` that led up
    /// to it — an allocation released keeps its "allocated here", so the trace
    /// reads allocated → freed → used.
    pub fn invalid_after(reason: InvalidReason, loc: Loc, prior: &[&Event]) -> Attr {
        let mut traced = Traced::new(Flat::Value(reason));
        for event in prior {
            traced = traced.record(event.loc, &event.message);
        }
        Attr::Invalid(traced.record(loc, reason.happened()))
    }

    /// Storage obtained here, not yet released.
    pub fn allocated(kind: AllocKind, loc: Loc) -> Attr {
        Attr::Allocated(Traced::new(Flat::Value(kind)).record(loc, kind.describe()))
    }

    /// The caller must supply something valid, because this procedure
    /// dereferenced it here.
    pub fn must_be_valid(loc: Loc) -> Attr {
        Attr::MustBeValid(Traced::new(()).record(loc, "dereferenced here"))
    }

    /// A cell with storage and no contents yet.
    pub fn uninitialized(loc: Loc) -> Attr {
        Attr::uninitialized_because(loc, "declared here, with no value")
    }

    /// As [`uninitialized`](Self::uninitialized), saying how the cell came to
    /// have no contents: a declaration, an allocation.
    pub fn uninitialized_because(loc: Loc, message: &str) -> Attr {
        Attr::Uninitialized(Traced::new(()).record(loc, message))
    }

    /// The caller must supply something valid, because a callee it passes the
    /// value to dereferences it. `inner` is that callee's own account.
    pub fn must_be_valid_via(loc: Loc, callee: &str, inner: &[&Event]) -> Attr {
        let mut traced = Traced::new(()).record(loc, format!("passed to `{callee}` here"));
        for event in inner {
            traced = traced.record(event.loc, &event.message);
        }
        Attr::MustBeValid(traced)
    }

    /// This attribute with `prior` history in front of its own.
    ///
    /// For the release of storage another procedure allocated: the callee's
    /// summary knows it freed the pointer, and the caller knows where the
    /// pointer came from, and the trace should read both.
    pub fn after(&self, prior: &[&Event]) -> Attr {
        fn rebuild<D: Clone>(value: &D, prior: &[&Event], own: Vec<&Event>) -> Traced<D> {
            prior
                .iter()
                .copied()
                .chain(own)
                .fold(Traced::new(value.clone()), |acc, event| {
                    acc.record(event.loc, &event.message)
                })
        }
        match self {
            Attr::Invalid(t) => Attr::Invalid(rebuild(t.value(), prior, t.events().collect())),
            Attr::Allocated(t) => Attr::Allocated(rebuild(t.value(), prior, t.events().collect())),
            Attr::Uninitialized(t) => {
                Attr::Uninitialized(rebuild(t.value(), prior, t.events().collect()))
            }
            Attr::MustBeValid(t) => {
                Attr::MustBeValid(rebuild(t.value(), prior, t.events().collect()))
            }
        }
    }

    /// This attribute with one more, newer event at the end.
    pub fn then(&self, loc: Loc, message: &str) -> Attr {
        match self {
            Attr::Invalid(t) => Attr::Invalid(t.record(loc, message)),
            Attr::Allocated(t) => Attr::Allocated(t.record(loc, message)),
            Attr::Uninitialized(t) => Attr::Uninitialized(t.record(loc, message)),
            Attr::MustBeValid(t) => Attr::MustBeValid(t.record(loc, message)),
        }
    }

    pub fn key(&self) -> AttrKey {
        match self {
            Attr::Invalid(_) => AttrKey::Invalid,
            Attr::Allocated(_) => AttrKey::Allocated,
            Attr::Uninitialized(_) => AttrKey::Uninitialized,
            Attr::MustBeValid(_) => AttrKey::MustBeValid,
        }
    }

    /// Why this address is invalid, if the reason is known.
    pub fn invalid_reason(&self) -> Option<InvalidReason> {
        match self {
            Attr::Invalid(traced) => match traced.value() {
                Flat::Value(reason) => Some(*reason),
                _ => None,
            },
            _ => None,
        }
    }

    /// What kind of allocation this is, if it is one and the kind is known.
    pub fn alloc_kind(&self) -> Option<AllocKind> {
        match self {
            Attr::Allocated(traced) => match traced.value() {
                Flat::Value(kind) => Some(*kind),
                _ => None,
            },
            _ => None,
        }
    }

    /// The events that led to this attribute, for a checker turning it into a
    /// report trace.
    pub fn events(&self) -> Vec<&Event> {
        match self {
            Attr::Invalid(traced) => traced.events().collect(),
            Attr::Allocated(traced) => traced.events().collect(),
            Attr::Uninitialized(traced) => traced.events().collect(),
            Attr::MustBeValid(traced) => traced.events().collect(),
        }
    }

    /// `self ⊑ other` — the same attribute, and at least as specific about it.
    ///
    /// Two different attributes are unordered rather than one being below the
    /// other, which is what keying an [`Attrs`] map by [`AttrKey`] means: an
    /// `Invalid` and an `Uninitialized` sit under different keys and are never
    /// asked to compare. The payload ordering is where [`Flat`] earns its
    /// place — a state that knows *why* an address is invalid is below one that
    /// knows only that it is.
    pub fn leq(&self, other: &Attr) -> bool {
        match (self, other) {
            (Attr::Invalid(ours), Attr::Invalid(theirs)) => ours.leq(theirs),
            (Attr::Allocated(ours), Attr::Allocated(theirs)) => ours.leq(theirs),
            // One inhabitant, so nothing to be more specific about.
            (Attr::Uninitialized(_), Attr::Uninitialized(_)) => true,
            (Attr::MustBeValid(_), Attr::MustBeValid(_)) => true,
            _ => false,
        }
    }
}

/// Everything known about one address, at most one entry per [`AttrKey`].
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Attrs {
    map: imbl::HashMap<AttrKey, Attr>,
}

impl Attrs {
    pub fn new() -> Attrs {
        Attrs::default()
    }

    /// Record `attr`, replacing whatever was known under the same key.
    ///
    /// Replacing is right, and it is what "every allocation is fresh" buys.
    /// Under-approximation never summarizes an address, so every cell is a
    /// singleton and every update is a **strong** update — the thing
    /// recency abstraction (Balakrishnan & Reps) exists to recover for a sound
    /// domain, and the reason `docs/HEAP.md` §10 can defer reading it.
    pub fn set(&self, attr: Attr) -> Attrs {
        Attrs {
            map: self.map.update(attr.key(), attr),
        }
    }

    pub fn get(&self, key: AttrKey) -> Option<&Attr> {
        self.map.get(&key)
    }

    pub fn has(&self, key: AttrKey) -> bool {
        self.map.contains_key(&key)
    }

    pub fn remove(&self, key: AttrKey) -> Attrs {
        Attrs {
            map: self.map.without(&key),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&AttrKey, &Attr)> {
        self.map.iter()
    }

    pub fn keys(&self) -> impl Iterator<Item = &AttrKey> {
        self.map.keys()
    }
}
