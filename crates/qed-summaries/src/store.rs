//! The in-memory summary store.
//!
//! # Why `Any`, and why no checker ever sees it
//!
//! Summaries have one type per checker, and the store holds all of them. That
//! needs erasure somewhere. It happens here, behind a typed façade: a checker
//! calls `get::<C>` and `put::<C>` and receives its own `C::Summary`. The
//! `Arc<dyn Any>` never leaves this module.
//!
//! # Why sharded locks
//!
//! Procedures in independent SCCs are analyzed in parallel, and every one of
//! them reads its callees' summaries. One `Mutex` around a single map would
//! serialize exactly the thing parallelism was for. Sixteen shards keyed by
//! hash makes contention rare without the complexity of a lock-free map.
//!
//! # Why `Arc` and not clones
//!
//! A summary is read once per call site and can be large. Handing out `Arc`
//! clones costs a refcount bump; cloning the payload costs a heap walk per
//! call site.

use crate::key::{CheckerId, ProcId, SummaryKey, shard_of};
use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tracing::{debug, trace};

/// The number of independently locked shards.
///
/// Enough that `rayon` on a many-core machine rarely collides, few enough that
/// the fixed overhead is irrelevant.
const SHARDS: usize = 16;

/// What a checker must provide for its summary to be storable.
///
/// Deliberately not tied to the `Checker` trait: `qed-summaries` sits below
/// `qed-checkers` and must not depend on it. A checker implements this for
/// itself, and the two line up by convention rather than by a crate edge that
/// would invert the layering.
pub trait SummaryKind: 'static {
    /// The checker's stable name — the same string as `Checker::NAME`.
    const NAME: &'static str;
    /// The payload. `Send + Sync` because it is shared across rayon threads;
    /// serializable because it outlives the run in the cache.
    type Summary: Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static;
}

type Erased = Arc<dyn Any + Send + Sync>;

/// Summaries for one run.
#[derive(Debug)]
pub struct SummaryStore {
    shards: Vec<RwLock<HashMap<SummaryKey, Erased>>>,
    /// Bumped on every write.
    ///
    /// This is how the driver decides whether a mutually recursive group has
    /// stabilized: analyze the members, and if nothing wrote a summary, the
    /// round changed nothing and iteration can stop. Cheaper and more direct
    /// than comparing the summaries themselves, which would need every payload
    /// to be `PartialEq` through the erasure.
    generation: AtomicU64,
    /// The globals that never change, for the artifact this store serves. Not a
    /// summary: nothing computes it, the build says it. It lives here because
    /// the store is the one thing every checker is handed, and it is as
    /// per-artifact as the summaries are.
    constants: RwLock<Arc<HashMap<qed_ir::Pvar, i128>>>,
    returns: RwLock<Arc<HashMap<qed_ir::Procname, i128>>>,
}

impl Default for SummaryStore {
    fn default() -> SummaryStore {
        SummaryStore::new()
    }
}

impl SummaryStore {
    pub fn new() -> SummaryStore {
        SummaryStore {
            shards: (0..SHARDS).map(|_| RwLock::new(HashMap::new())).collect(),
            generation: AtomicU64::new(0),
            constants: RwLock::new(Arc::default()),
            returns: RwLock::new(Arc::default()),
        }
    }

    /// Record which globals are constants ([`qed_ir::global_constants`]).
    pub fn set_global_constants(&self, constants: HashMap<qed_ir::Pvar, i128>) {
        if let Ok(mut slot) = self.constants.write() {
            *slot = Arc::new(constants);
        }
    }

    /// Record which procedures always return one integer.
    pub fn set_return_constants(&self, returns: HashMap<qed_ir::Procname, i128>) {
        if let Ok(mut slot) = self.returns.write() {
            *slot = Arc::new(returns);
        }
    }

    /// The procedures that always return one integer, and what it is.
    pub fn return_constants(&self) -> Arc<HashMap<qed_ir::Procname, i128>> {
        self.returns
            .read()
            .map(|slot| Arc::clone(&slot))
            .unwrap_or_default()
    }

    /// The globals that never change, and their values. Empty until set.
    pub fn global_constants(&self) -> Arc<HashMap<qed_ir::Pvar, i128>> {
        self.constants
            .read()
            .map(|slot| Arc::clone(&slot))
            .unwrap_or_default()
    }

    /// Store `summary` for `proc`, replacing any previous one.
    ///
    /// Replacement is normal, not exceptional: an SCC is iterated to a
    /// fixpoint over the summary domain, so a procedure's summary is written
    /// once per round.
    pub fn put<K: SummaryKind>(&self, proc: ProcId, summary: K::Summary) {
        let key = SummaryKey::new(proc, CheckerId(K::NAME));
        trace!(checker = K::NAME, procedure = %key.proc, "summary stored");
        self.generation.fetch_add(1, Ordering::Relaxed);
        let shard = shard_of(&key, SHARDS);
        // A poisoned lock means another thread panicked while holding it. The
        // summary it was writing is lost either way, and refusing to continue
        // would turn one checker's panic into a whole-run failure.
        match self.shards[shard].write() {
            Ok(mut map) => {
                map.insert(key, Arc::new(summary) as Erased);
            }
            Err(poisoned) => {
                poisoned.into_inner().insert(key, Arc::new(summary) as Erased);
            }
        }
    }

    /// The summary `K` recorded for `proc`, if there is one.
    ///
    /// `None` means "not analyzed yet, or analyzed and had nothing to say".
    /// Callers must treat it as *unknown*, not as *empty* — the difference is
    /// the difference between a sound analysis and an optimistic one.
    pub fn get<K: SummaryKind>(&self, proc: &ProcId) -> Option<Arc<K::Summary>> {
        let key = SummaryKey::new(proc.clone(), CheckerId(K::NAME));
        let shard = shard_of(&key, SHARDS);
        let map = match self.shards[shard].read() {
            Ok(map) => map,
            Err(poisoned) => poisoned.into_inner(),
        };
        let erased = map.get(&key)?.clone();
        // The key includes the checker, and only `put::<K>` writes under it,
        // so this downcast cannot fail unless two checkers share a NAME —
        // which the registry rejects.
        erased.downcast::<K::Summary>().ok()
    }

    pub fn contains<K: SummaryKind>(&self, proc: &ProcId) -> bool {
        let key = SummaryKey::new(proc.clone(), CheckerId(K::NAME));
        let shard = shard_of(&key, SHARDS);
        match self.shards[shard].read() {
            Ok(map) => map.contains_key(&key),
            Err(poisoned) => poisoned.into_inner().contains_key(&key),
        }
    }

    pub fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|shard| match shard.read() {
                Ok(map) => map.len(),
                Err(poisoned) => poisoned.into_inner().len(),
            })
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many writes have happened. Only differences between two readings
    /// are meaningful; the absolute value is not.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// Drop everything recorded for one procedure, across every checker.
    ///
    /// This is what incremental invalidation calls when a procedure's content
    /// hash changes.
    pub fn invalidate(&self, proc: &ProcId) -> usize {
        let mut removed = 0;
        for shard in &self.shards {
            let mut map = match shard.write() {
                Ok(map) => map,
                Err(poisoned) => poisoned.into_inner(),
            };
            let before = map.len();
            map.retain(|key, _| &key.proc != proc);
            removed += before - map.len();
        }
        if removed > 0 {
            debug!(procedure = %proc, removed, "summaries invalidated");
        }
        removed
    }

    /// Every key currently held, for serialization and for debugging.
    pub fn keys(&self) -> Vec<SummaryKey> {
        let mut out = Vec::new();
        for shard in &self.shards {
            let map = match shard.read() {
                Ok(map) => map,
                Err(poisoned) => poisoned.into_inner(),
            };
            out.extend(map.keys().cloned());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(PartialEq, Eq, Debug, Serialize, Deserialize)]
    struct Nullability {
        returns_null: bool,
    }

    struct NullChecker;
    impl SummaryKind for NullChecker {
        const NAME: &'static str = "nullability";
        type Summary = Nullability;
    }

    #[derive(PartialEq, Eq, Debug, Serialize, Deserialize)]
    struct Purity(bool);

    struct PurityChecker;
    impl SummaryKind for PurityChecker {
        const NAME: &'static str = "purity";
        type Summary = Purity;
    }

    fn proc(name: &str) -> ProcId {
        ProcId::of(qed_ir::Procname::simple(qed_ir::Symbol::from(name)))
    }

    #[test]
    fn a_summary_comes_back_with_its_own_type() {
        let store = SummaryStore::new();
        store.put::<NullChecker>(proc("f"), Nullability { returns_null: true });

        let got = store.get::<NullChecker>(&proc("f")).expect("stored");
        assert!(got.returns_null);
    }

    #[test]
    fn two_checkers_do_not_collide_on_one_procedure() {
        let store = SummaryStore::new();
        store.put::<NullChecker>(proc("f"), Nullability { returns_null: false });
        store.put::<PurityChecker>(proc("f"), Purity(true));

        assert!(!store.get::<NullChecker>(&proc("f")).unwrap().returns_null);
        assert!(store.get::<PurityChecker>(&proc("f")).unwrap().0);
        assert_eq!(store.len(), 2);
    }

    #[test]
    fn an_unanalyzed_procedure_is_unknown_not_empty() {
        let store = SummaryStore::new();
        assert!(store.get::<NullChecker>(&proc("never_seen")).is_none());
        assert!(!store.contains::<NullChecker>(&proc("never_seen")));
    }

    #[test]
    fn rewriting_a_summary_replaces_it() {
        // An SCC iterated to a fixpoint writes each member once per round.
        let store = SummaryStore::new();
        store.put::<NullChecker>(proc("f"), Nullability { returns_null: true });
        store.put::<NullChecker>(proc("f"), Nullability { returns_null: false });

        assert_eq!(store.len(), 1);
        assert!(!store.get::<NullChecker>(&proc("f")).unwrap().returns_null);
    }

    #[test]
    fn invalidating_a_procedure_clears_every_checker() {
        let store = SummaryStore::new();
        store.put::<NullChecker>(proc("f"), Nullability { returns_null: true });
        store.put::<PurityChecker>(proc("f"), Purity(true));
        store.put::<NullChecker>(proc("g"), Nullability { returns_null: true });

        assert_eq!(store.invalidate(&proc("f")), 2);
        assert!(store.get::<NullChecker>(&proc("f")).is_none());
        assert!(store.get::<PurityChecker>(&proc("f")).is_none());
        assert!(store.get::<NullChecker>(&proc("g")).is_some());
    }

    #[test]
    fn the_store_is_usable_from_several_threads() {
        let store = Arc::new(SummaryStore::new());
        let mut handles = Vec::new();
        for thread in 0..8 {
            let store = Arc::clone(&store);
            handles.push(std::thread::spawn(move || {
                for at in 0..64 {
                    let name = format!("p{thread}_{at}");
                    store.put::<NullChecker>(
                        proc(&name),
                        Nullability {
                            returns_null: at % 2 == 0,
                        },
                    );
                    assert!(store.get::<NullChecker>(&proc(&name)).is_some());
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(store.len(), 8 * 64);
    }
}
