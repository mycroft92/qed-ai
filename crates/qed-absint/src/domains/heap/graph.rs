//! The memory graph: what points at what.
//!
//! # The uniform rule
//!
//! Everything else follows from one sentence:
//!
//! > **`Field` and `Index` edges go address → address. `Deref` edges go
//! > address → contents.**
//!
//! So `x.f` is one `Field` edge from the address of `x` to the address of
//! `x.f`, and *reading* it follows a second, `Deref` edge. That is why there is
//! no separate offset concept and no mangled region names:
//! [`Exp::Lfield`](qed_ir::Exp::Lfield) keeps the field symbolic in the IR
//! precisely so the graph can keep field identity as an edge label, and
//! anything that pre-flattens the heap into a statically enumerable partition
//! cannot represent a recursive data structure.
//!
//! # Why these are not `MapDomain`s
//!
//! The obvious spelling is `MapDomain<Access, AbsVal>`, and it does not
//! typecheck for a reason worth keeping: `MapDomain`'s value must be a
//! [`LatticeValue`](crate::LatticeValue), and an
//! [`AbsVal`] is not one. There is no join of two addresses.
//!
//! The two ways to force it are both worse than a plain persistent map.
//! Implementing `LatticeValue for AbsVal` means inventing a join — either a
//! `panic!` that the law tests would find, or an equality-only order that lies
//! about being a lattice. Wrapping it as `MapDomain<Access, Flat<AbsVal>>` is
//! honest and buys a join we have decided not to have (`docs/HEAP.md` §4: the
//! exploration engine drops rather than merges, so `join` on a heap state has
//! no caller), at the cost of unwrapping a `Flat` at every dereference in the
//! analysis.
//!
//! So these are `imbl` maps — HAMT-backed per design rule 6, since a state is
//! cloned per disjunct per instruction and a `BTreeMap` here is the standard
//! way this gets slow — and the ordering they need lives in
//! [`HeapState::leq`](super::HeapState::leq), which cannot be pointwise anyway
//! because it has to work up to a renaming of abstract values.

use super::absval::AbsVal;
use qed_ir::{Fieldname, TypeName};

/// How one address is reached from another.
///
/// Three labels, matching the three address-forming expressions the IR has:
/// [`Lfield`](qed_ir::Exp::Lfield), [`Lindex`](qed_ir::Exp::Lindex), and a
/// [`Load`](qed_ir::Instr::Load) through a pointer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Access {
    /// `base.Struct.field` — from an address to the address of a field.
    ///
    /// The [`TypeName`] is carried because `Exp::Lfield` carries it. Dropping
    /// it would merge `struct a { int x; }` and `struct b { int x; }` at the
    /// same address, which is precisely the C idiom — a cast between layouts —
    /// where you most want them apart.
    Field(TypeName, Fieldname),
    /// `base[index]` — from an address to the address of an element.
    ///
    /// The index is symbolic, not an integer: two indices name the same element
    /// exactly when the path condition cannot separate them. Deciding that in
    /// general wants the solver design rule 4 permits *outside* the fixpoint;
    /// until then [`resolve_index`] resolves the case that covers most real
    /// code, both indices pinned to the same constant, and everything else
    /// stays a distinct edge.
    Index(AbsVal),
    /// `derived --Origin--> base` — a pointer computed from another.
    ///
    /// `(char *)sh + hdrlen` is a new value, but not a new object: it points
    /// into the allocation `sh` does. Without the link the allocation looks
    /// unreachable the moment only the offset pointer is kept — which is how
    /// every length-prefixed buffer in C is written — and a leak checker
    /// reports it. The edge points *back* so that reachability from the derived
    /// pointer reaches what it was derived from, and so a use of `p + 1` after
    /// `free(p)` can find that `p` is invalid.
    Origin,
    /// `copy --Copy--> source` — a structure read whole, and the cell it was
    /// read from.
    ///
    /// The graph keeps fields on addresses, not values, so a struct passed by
    /// value would otherwise lose the fields a callee reads. Unlike
    /// [`Access::Origin`] this is *not* ownership: holding a copy does not make
    /// the source's address reachable (`global = local_struct` must not look
    /// like `global = &local_struct`), so reachability never follows it, and it
    /// is never part of a summary. Only applying a summary reads it.
    Copy,
    /// `*base` — from an address to the value stored there.
    ///
    /// An access rather than a special case, which keeps the graph one uniform
    /// map and is what lets an unknown pointer be given contents lazily rather
    /// than by a branch in the transfer function.
    Deref,
}

/// The edges out of one address.
pub type Edges = imbl::HashMap<Access, AbsVal>;

/// The whole memory graph.
pub type Graph = imbl::HashMap<AbsVal, Edges>;

/// Find an existing `Index` edge naming the same element as `index`.
///
/// Two symbolic indices are the same element only if the path condition says
/// so. `same_constant` is asked whether it does; the caller supplies it,
/// because the path condition lives one layer up.
///
/// Returning `None` where a solver would have said "same" costs precision and
/// never correctness: the write goes to a separate edge, and a later read of
/// the other edge sees the older value. Returning `Some` wrongly would be a
/// wrong answer, which is why the default is to separate.
pub fn resolve_index(
    edges: &Edges,
    index: AbsVal,
    same_constant: impl Fn(AbsVal, AbsVal) -> bool,
) -> Access {
    if edges.contains_key(&Access::Index(index)) {
        return Access::Index(index);
    }
    for access in edges.keys() {
        if let Access::Index(existing) = access
            && same_constant(*existing, index)
        {
            return *access;
        }
    }
    Access::Index(index)
}
