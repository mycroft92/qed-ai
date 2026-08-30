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
//! # Not implemented yet, and by whom
//!
//! `Allocated` (wanted by `use-after-free`, `memory-leak` and `resource-leak`,
//! `docs/HEAP.md` §8 step 3) and `MustBeValid` (written into a *precondition*
//! by abduction, step 4) are absent rather than declared-and-unproduced.
//! `qed-absint/bug_summaries/002` is the record of what an unexecuted path
//! through this crate is worth; a variant nothing writes is the same bet.

use crate::combinators::{Event, Flat, Traced};
use crate::domain::LatticeValue;
use qed_ir::Loc;

/// Which attribute, ignoring what it says. The key of an [`Attrs`] map.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum AttrKey {
    Invalid,
    Uninitialized,
}

/// Why dereferencing an address is a bug.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum InvalidReason {
    /// The variable it addresses left scope. A pointer to it is dangling.
    GoneOutOfScope,
}

impl InvalidReason {
    /// How a report should read. The finding quotes this, so it is phrased as
    /// the end of the sentence "the pointer is invalid because it …".
    pub fn describe(self) -> &'static str {
        match self {
            InvalidReason::GoneOutOfScope => "points at a variable that has gone out of scope",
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
    /// The cell has storage but nothing has been written to it.
    Uninitialized(Traced<()>),
}

impl Attr {
    /// An address invalidated for `reason`, with the event that did it.
    pub fn invalid(reason: InvalidReason, loc: Loc) -> Attr {
        Attr::Invalid(Traced::new(Flat::Value(reason)).record(loc, reason.describe()))
    }

    /// A cell with storage and no contents yet.
    pub fn uninitialized(loc: Loc) -> Attr {
        Attr::Uninitialized(Traced::new(()).record(loc, "declared here, with no value"))
    }

    pub fn key(&self) -> AttrKey {
        match self {
            Attr::Invalid(_) => AttrKey::Invalid,
            Attr::Uninitialized(_) => AttrKey::Uninitialized,
        }
    }

    /// The events that led to this attribute, for a checker turning it into a
    /// report trace.
    pub fn events(&self) -> Vec<&Event> {
        match self {
            Attr::Invalid(traced) => traced.events().collect(),
            Attr::Uninitialized(traced) => traced.events().collect(),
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
            // One inhabitant, so nothing to be more specific about.
            (Attr::Uninitialized(_), Attr::Uninitialized(_)) => true,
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
