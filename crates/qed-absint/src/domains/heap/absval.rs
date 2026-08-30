//! Abstract values, which are also abstract addresses.

use std::cell::Cell;
use std::fmt;

/// An abstract value: *some value we do not know*. Also how an address is
/// named, and the conflation is deliberate.
///
/// The alternative is two newtypes, `AbsAddr` and `AbsVal`, with the type
/// system enforcing which is which. It does not survive contact with C. A value
/// loaded out of memory is routinely dereferenced again (`p->next->next`); a
/// pointer stored into a struct is a value on one line and an address on the
/// next. Two newtypes buy a conversion at every dereference and a coercion
/// function that is total — a type distinction that does not distinguish
/// anything.
///
/// What names an address is **position**: an `AbsVal` on the left of an edge in
/// the [`Graph`](super::Graph) is being used as an address. Nothing else marks
/// it.
///
/// A `u32` newtype per design rule 5, so the maps keyed by it compare and hash
/// integers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AbsVal(u32);

impl AbsVal {
    /// The raw number. Meaningful only within one procedure's analysis, and
    /// only for ordering and printing — never serialize it.
    pub fn index(self) -> u32 {
        self.0
    }

    /// Rebuild from a raw number. Used by canonical renaming, which needs to
    /// construct a numbering rather than draw one from a generator.
    pub(super) fn from_index(index: u32) -> AbsVal {
        AbsVal(index)
    }
}

impl fmt::Display for AbsVal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.0)
    }
}

impl fmt::Debug for AbsVal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// The source of fresh abstract values for one procedure's analysis.
///
/// # Why one generator per procedure, and not per state
///
/// Every path through a procedure draws from the same counter, so an `AbsVal`
/// means the same thing in every state the analysis holds at once. Putting the
/// counter *inside* the state is the obvious alternative and is worse: cloning
/// a state at a branch would clone the counter too, both branches would go on
/// to hand the same number to different values, and two states that had to be
/// compared would disagree about what `v7` was.
///
/// # Determinism
///
/// Design rule 4: the same `Procdesc` must produce the same findings on any
/// machine. Numbering here depends only on the order in which the analysis asks
/// for values, which is fixed by the traversal order — so it is reproducible,
/// and the summary cache can move between machines.
///
/// That rests on one generator being driven by one thread. Parallelism in QED
/// is across procedures (`qed-driver` schedules SCCs with `rayon`), each with
/// its own generator, so this holds; a `Cell` rather than an atomic is the
/// honest way to say the type does not support anything else.
#[derive(Debug, Default)]
pub struct AbsValGen {
    next: Cell<u32>,
}

impl AbsValGen {
    pub fn new() -> AbsValGen {
        AbsValGen::default()
    }

    /// A value distinct from every other this generator has produced.
    pub fn fresh(&self) -> AbsVal {
        let index = self.next.get();
        self.next.set(index + 1);
        AbsVal(index)
    }

    /// How many values have been handed out. A cheap proxy for the size of the
    /// symbolic state, and what a budget on it would read.
    pub fn count(&self) -> u32 {
        self.next.get()
    }
}
