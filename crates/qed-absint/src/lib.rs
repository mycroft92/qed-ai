//! Abstract interpretation for QED.
//!
//! A checker is an [`AbstractDomain`] plus a [`TransferFunctions`]. This crate
//! supplies everything else: the lattice combinators to build the domain from,
//! CFG views so one set of transfer functions can run forwards or backwards,
//! the weak topological ordering that decides where to widen, and the fixpoint
//! engine that runs it all.
//!
//! Nothing here knows what a *bug* is. That is `qed-checkers`' business.
//!
//! # The shape of an analysis
//!
//! ```text
//! Procdesc ──► ProcCfg view ──► Wto ──► fixpoint::run ──► InvariantMap
//!  (qed-ir)     Forward /        loop      widen at        pre/post per
//!               Backward         structure  heads          node
//!                    ▲
//!                    └── TransferFunctions: exec_instr, exec_edge, initial
//!                            over some AbstractDomain
//! ```
//!
//! # Getting the laws right
//!
//! The engine's termination rests on `widen` forcing every ascending chain to
//! stabilize, and its soundness on `join` being an upper bound. Both are
//! property-tested in `tests/laws.rs` against every domain in the crate; a new
//! domain should be added to that list on the day it is written, not after the
//! first mysterious hang.

pub mod cfg;
pub mod combinators;
pub mod domain;
pub mod domains;
pub mod explore;
pub mod fixpoint;
pub mod loops;
pub mod replay;
pub mod transfer;
pub mod wto;

pub use cfg::{Backward, Direction, Edges, Forward, ProcCfg};
pub use combinators::{
    BooleanAnd, BooleanOr, CountDomain, Disjuncts, Effort, Event, FiniteSet, Flat, InvertedMap,
    InvertedSet, Lifted, MapDomain, Pair, Traced,
};
pub use domain::{AbstractDomain, HasTop, LatticeValue, join_all};
pub use fixpoint::{Config, InvariantMap, analyze, run};
pub use replay::{Replay, Step};
pub use transfer::{Disjunctive, TransferFunctions};
pub use wto::{Wto, WtoComponent};
