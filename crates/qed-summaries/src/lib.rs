//! Summaries: what one procedure's analysis tells the analyses of its callers.
//!
//! Three pieces, and the split between them is the point:
//!
//! - [`store`] — the in-memory store for one run. Typed façade over erased
//!   payloads, sharded so that parallel analysis does not serialize on it.
//! - [`cache`] — the same summaries on disk, so a second run of a
//!   mostly-unchanged project does not redo settled work.
//! - [`hash`] — content hashes over the IR, which is what tells the cache
//!   whether an entry still describes the procedure in front of it.
//!
//! # What this crate does not do
//!
//! It does not schedule anything. Deciding what order to analyze procedures
//! in, which SCCs may run in parallel, and when a recursive group has reached
//! a fixpoint is `qed-driver`'s job. This crate answers "what did we learn
//! about `f`?" and nothing else.
//!
//! It also does not know what a summary *means*. A summary is whatever its
//! checker says it is; the store requires only that it be serializable and
//! shareable across threads.
//!
//! # The rule that matters
//!
//! **A missing summary means *unknown*, never *empty*.** `get` returning
//! `None` says "this procedure has not been analyzed, or had nothing to say"
//! — and a checker that reads it as "the callee does nothing" will be
//! unsound in exactly the cases that matter, because the procedures whose
//! summaries are missing are disproportionately the ones the analysis could
//! not handle.

pub mod cache;
pub mod hash;
pub mod key;
pub mod store;

pub use cache::{Cache, CacheError, DEFAULT_ARTIFACT, Discarded, Meta};
pub use hash::{ContentHash, Hashes, content_hash, hash_bytes, hashes, semantic_hash};
pub use key::{CheckerId, ProcId, SummaryKey};
pub use store::{SummaryKind, SummaryStore};
