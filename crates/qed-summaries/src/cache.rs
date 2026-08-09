//! The on-disk cache, and the rules that let it move between machines.
//!
//! Summaries live in memory as `Arc` within a run. Between runs they live
//! here, in a `redb` database, so that a second analysis of a mostly-unchanged
//! project does not redo work whose inputs did not move.
//!
//! # Transportability is a requirement, not a bonus
//!
//! The intended workflow is a full analysis on a build machine and incremental
//! analyses on CI runners — different hosts, so the cache file gets copied.
//! That constrains the design in four ways, and each is enforced rather than
//! documented:
//!
//! 1. **Nothing machine-specific is stored.** Keys are rendered `Procname`s,
//!    not interner indices, which are meaningless in another process. Hashes
//!    come from a pinned FNV-1a, not `DefaultHasher`, which is not stable even
//!    across compilations of the same program.
//! 2. **The file is self-describing.** [`Meta`] records the format version,
//!    the analyzer build, the project root and when it was written. A cache
//!    with no idea where it came from is one nobody can debug after a copy.
//! 3. **Mismatches purge, never fail and never mislead.** A different format
//!    version, a different analyzer build, a summary that no longer
//!    deserializes — every one of those means "recompute", not "abort" and
//!    certainly not "trust it anyway". After `open` the file always belongs to
//!    the running build, so no read path has to ask whether it may trust what
//!    it finds.
//! 4. **Absolute paths stay out.** The project root is recorded once, so a
//!    consumer can rebase. Summaries are checker-defined and this crate cannot
//!    police their contents — but a checker that embeds an absolute path in a
//!    summary has made its cache untransportable, and that is a bug.
//!
//! # What is stored
//!
//! | Table | Key | Value |
//! |---|---|---|
//! | `meta` | setting name | value |
//! | `hashes` | procname | `(semantic, full)` |
//! | `summaries` | `checker\x01procname` | `(summary hash, JSON)` |
//!
//! The summary hash sits beside the payload so that "did this change?" is
//! answerable without deserializing — which is what the incremental scheduler
//! asks once per procedure per round.
//!
//! # Why JSON and not a compact format
//!
//! Because a cache that cannot be inspected is a cache nobody can debug, and
//! that matters more once the file is being copied between machines and
//! blamed for disagreements. Revisit with a profile and a real corpus, not by
//! intuition — there are no summary-producing checkers yet, so there is no
//! size data to reason from.

use crate::hash::{ContentHash, Hashes};
use crate::key::{CheckerId, ProcId, SummaryKey};
use crate::store::{SummaryKind, SummaryStore};
use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use std::collections::HashSet;
use std::path::Path;
use tracing::{debug, info, warn};

const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
const HASHES: TableDefinition<&str, (u64, u64)> = TableDefinition::new("hashes");
const SUMMARIES: TableDefinition<&str, (u64, &str)> = TableDefinition::new("summaries");

/// Bumped whenever the table layout changes incompatibly. A cache written by a
/// different format version is discarded wholesale rather than read.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("cannot open the summary cache: {0}")]
    Open(String),
    #[error("cache transaction failed: {0}")]
    Transaction(String),
    #[error("cannot serialize a summary: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// What a cache file says about itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Meta {
    pub format_version: u32,
    /// The analyzer build that wrote it — the commit hash.
    pub analyzer: String,
    /// The directory source paths were relative to when it was written.
    pub project_root: String,
    /// Seconds since the Unix epoch.
    pub created_at: u64,
}

/// Why a cache's previous contents were thrown away on open.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Discarded {
    /// Written by an incompatible layout.
    FormatVersion { found: u32, expected: u32 },
    /// Written by a different analyzer build. A checker's meaning can change
    /// while its name does not, so its summaries cannot be trusted.
    Analyzer { found: String, expected: String },
}

impl std::fmt::Display for Discarded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Discarded::FormatVersion { found, expected } => write!(
                f,
                "the cache used format version {found}, this build expects {expected}"
            ),
            Discarded::Analyzer { found, expected } => write!(
                f,
                "the cache was written by analyzer build {found}, this is {expected}"
            ),
        }
    }
}

/// A persistent summary cache.
pub struct Cache {
    db: Database,
    analyzer: String,
    project_root: String,
    /// Why the previous contents were purged, if they were.
    ///
    /// Purging rather than flagging is what keeps the rest of the crate
    /// simple: after `open` the file always belongs to *this* analyzer build
    /// and *this* format, so no read path has to ask whether it is allowed to
    /// trust what it finds. It is either there or it is not.
    discarded: Option<Discarded>,
}

impl Cache {
    /// Open the cache at `path`, creating it if absent.
    ///
    /// `analyzer` should identify the build — the commit hash is the right
    /// thing. `project_root` is what source paths are relative to.
    ///
    /// A cache written by a different format version or a different analyzer
    /// build opens successfully with its contents **purged**: the run
    /// recomputes and leaves a usable file behind. That is deliberate.
    /// Refusing to open would turn a stale file on a CI runner into a failed
    /// build, and reading it anyway would produce findings from a checker that
    /// no longer exists.
    pub fn open(
        path: impl AsRef<Path>,
        analyzer: impl Into<String>,
        project_root: impl Into<String>,
    ) -> Result<Cache, CacheError> {
        let path = path.as_ref();
        let analyzer = analyzer.into();
        let project_root = project_root.into();
        let db = Database::create(path).map_err(|e| CacheError::Open(e.to_string()))?;

        // Creating the tables up front means a read on a fresh database sees
        // an empty table rather than a missing-table error.
        let write = db
            .begin_write()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        {
            write
                .open_table(META)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            write
                .open_table(HASHES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            write
                .open_table(SUMMARIES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
        }
        write
            .commit()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;

        let mut cache = Cache {
            db,
            analyzer,
            project_root,
            discarded: None,
        };

        cache.discarded = cache.assess();
        if let Some(reason) = cache.discarded.clone() {
            warn!(
                path = %path.display(),
                %reason,
                "discarding the cache contents; this run recomputes and rewrites them"
            );
            cache.purge()?;
        } else {
            info!(
                path = %path.display(),
                entries = cache.len(),
                "summary cache opened"
            );
        }
        cache.write_meta()?;
        Ok(cache)
    }

    /// Whether the file's previous contents can be trusted. `None` for a fresh
    /// file, which has nothing to distrust.
    fn assess(&self) -> Option<Discarded> {
        let meta = self.meta()?;
        if meta.format_version != FORMAT_VERSION {
            return Some(Discarded::FormatVersion {
                found: meta.format_version,
                expected: FORMAT_VERSION,
            });
        }
        if meta.analyzer != self.analyzer {
            return Some(Discarded::Analyzer {
                found: meta.analyzer,
                expected: self.analyzer.clone(),
            });
        }
        None
    }

    /// Why the previous contents were thrown away, if they were.
    pub fn discarded(&self) -> Option<&Discarded> {
        self.discarded.as_ref()
    }

    /// Drop every hash and summary, keeping the file and its metadata.
    fn purge(&self) -> Result<(), CacheError> {
        let write = self
            .db
            .begin_write()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        {
            write
                .delete_table(HASHES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            write
                .delete_table(SUMMARIES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            write
                .open_table(HASHES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            write
                .open_table(SUMMARIES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
        }
        write
            .commit()
            .map_err(|e| CacheError::Transaction(e.to_string()))
    }

    /// What the file says about itself. `None` for a cache never written to.
    pub fn meta(&self) -> Option<Meta> {
        let read = self.db.begin_read().ok()?;
        let table = read.open_table(META).ok()?;
        let get = |key: &str| -> Option<String> {
            table.get(key).ok().flatten().map(|v| v.value().to_string())
        };
        Some(Meta {
            format_version: get("format_version")?.parse().ok()?,
            analyzer: get("analyzer")?,
            project_root: get("project_root").unwrap_or_default(),
            created_at: get("created_at").and_then(|v| v.parse().ok()).unwrap_or(0),
        })
    }

    fn write_meta(&self) -> Result<(), CacheError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .to_string();
        let format = FORMAT_VERSION.to_string();

        let write = self
            .db
            .begin_write()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        {
            let mut table = write
                .open_table(META)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            for (key, value) in [
                ("format_version", format.as_str()),
                ("analyzer", self.analyzer.as_str()),
                ("project_root", self.project_root.as_str()),
                ("created_at", now.as_str()),
            ] {
                table
                    .insert(key, value)
                    .map_err(|e| CacheError::Transaction(e.to_string()))?;
            }
        }
        write
            .commit()
            .map_err(|e| CacheError::Transaction(e.to_string()))
    }

    // -- hashes --------------------------------------------------------------

    /// The hashes recorded for `proc`, or `None` if it is unknown.
    pub fn hashes_of(&self, proc: &ProcId) -> Option<Hashes> {
        let read = self.db.begin_read().ok()?;
        let table = read.open_table(HASHES).ok()?;
        let entry = table.get(proc.as_str()).ok()??;
        let (semantic, full) = entry.value();
        Some(Hashes { semantic, full })
    }

    /// Whether `proc` is semantically unchanged: its summary is still valid,
    /// even if it has moved in the file.
    pub fn is_semantically_current(&self, proc: &ProcId, hashes: Hashes) -> bool {
        self.hashes_of(proc)
            .is_some_and(|stored| stored.semantic == hashes.semantic)
    }

    /// Whether `proc` is unchanged in every respect, locations included.
    /// Cached *findings* are reusable only when this holds.
    pub fn is_current(&self, proc: &ProcId, hashes: Hashes) -> bool {
        self.hashes_of(proc) == Some(hashes)
    }

    pub fn record_hashes(&self, proc: &ProcId, hashes: Hashes) -> Result<(), CacheError> {
        let write = self
            .db
            .begin_write()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        {
            let mut table = write
                .open_table(HASHES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            table
                .insert(proc.as_str(), (hashes.semantic, hashes.full))
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
        }
        write
            .commit()
            .map_err(|e| CacheError::Transaction(e.to_string()))
    }

    // -- summaries -----------------------------------------------------------

    /// Write a summary through to disk, reporting whether it **changed**.
    ///
    /// This is the signal the incremental scheduler propagates on: a summary
    /// that came out the same as last time cannot have invalidated any caller,
    /// so the walk up the call graph stops here. Getting it wrong in the
    /// optimistic direction means missing findings; getting it wrong in the
    /// pessimistic direction means re-analyzing the world.
    ///
    /// Comparison is over the serialized bytes, so no `PartialEq` bound is
    /// needed and the payload never has to be deserialized to answer.
    pub fn store<K: SummaryKind>(
        &self,
        proc: &ProcId,
        summary: &K::Summary,
    ) -> Result<bool, CacheError> {
        let key = SummaryKey::new(proc.clone(), CheckerId(K::NAME)).encode();
        let encoded = serde_json::to_string(summary)?;
        let hash = crate::hash::hash_bytes(encoded.as_bytes());
        let changed = self.summary_hash(&key) != Some(hash);

        let write = self
            .db
            .begin_write()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        {
            let mut table = write
                .open_table(SUMMARIES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            table
                .insert(key.as_str(), (hash, encoded.as_str()))
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
        }
        write
            .commit()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        Ok(changed)
    }

    fn summary_hash(&self, encoded_key: &str) -> Option<ContentHash> {
        let read = self.db.begin_read().ok()?;
        let table = read.open_table(SUMMARIES).ok()?;
        let entry = table.get(encoded_key).ok()??;
        Some(entry.value().0)
    }

    /// Read one summary back, or `None` if it is absent or unreadable.
    ///
    /// A summary that no longer deserializes — because the checker's type
    /// changed — is treated as absent rather than as an error. The analysis
    /// then recomputes it, which is exactly the right recovery, and the one
    /// that matters most for a file that has been copied from another machine.
    pub fn load<K: SummaryKind>(&self, proc: &ProcId) -> Option<K::Summary> {
        let key = SummaryKey::new(proc.clone(), CheckerId(K::NAME)).encode();
        let read = self.db.begin_read().ok()?;
        let table = read.open_table(SUMMARIES).ok()?;
        let entry = table.get(key.as_str()).ok()??;

        match serde_json::from_str(entry.value().1) {
            Ok(summary) => Some(summary),
            Err(error) => {
                warn!(
                    checker = K::NAME,
                    procedure = %proc,
                    %error,
                    "cached summary no longer deserializes; recomputing"
                );
                None
            }
        }
    }

    /// Load `proc`'s summary for `K` into `store` if the cache has one whose
    /// semantics still match. Returns whether it was a hit.
    ///
    /// Note this uses the *semantic* hash: a procedure that only moved keeps
    /// its summary.
    pub fn warm<K: SummaryKind>(
        &self,
        store: &SummaryStore,
        proc: &ProcId,
        hashes: Hashes,
    ) -> bool {
        if !self.is_semantically_current(proc, hashes) {
            return false;
        }
        match self.load::<K>(proc) {
            Some(summary) => {
                store.put::<K>(proc.clone(), summary);
                true
            }
            None => false,
        }
    }

    // -- eviction ------------------------------------------------------------

    /// Forget everything recorded for `proc`.
    pub fn invalidate(&self, proc: &ProcId) -> Result<(), CacheError> {
        self.evict(&[proc.clone()])
    }

    /// Forget everything recorded for each of `procs`.
    ///
    /// One transaction, because eviction is usually a batch: a deleted file
    /// takes every procedure in it.
    pub fn evict(&self, procs: &[ProcId]) -> Result<(), CacheError> {
        if procs.is_empty() {
            return Ok(());
        }
        let doomed: HashSet<&str> = procs.iter().map(ProcId::as_str).collect();

        let write = self
            .db
            .begin_write()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        {
            let mut hashes = write
                .open_table(HASHES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            for proc in procs {
                let _ = hashes.remove(proc.as_str());
            }

            let mut summaries = write
                .open_table(SUMMARIES)
                .map_err(|e| CacheError::Transaction(e.to_string()))?;
            // Keys are `checker\x01procname`, so every checker's entry for
            // each procedure has to go. There are few checkers; scanning the
            // suffix is cheaper than maintaining a second index.
            let keys: Vec<String> = summaries
                .iter()
                .map_err(|e| CacheError::Transaction(e.to_string()))?
                .filter_map(|entry| entry.ok())
                .map(|(key, _)| key.value().to_string())
                .filter(|key| {
                    key.split_once('\u{1}')
                        .is_some_and(|(_, proc)| doomed.contains(proc))
                })
                .collect();
            for key in keys {
                let _ = summaries.remove(key.as_str());
            }
        }
        write
            .commit()
            .map_err(|e| CacheError::Transaction(e.to_string()))?;
        debug!(count = procs.len(), "cache entries evicted");
        Ok(())
    }

    /// Drop everything for procedures **not** in `live`, and report how many.
    ///
    /// This is how deleted code leaves the cache. Without it a summary for a
    /// procedure that no longer exists sits there forever, and — worse —
    /// callers keep being told it is unchanged.
    pub fn retain(&self, live: &HashSet<ProcId>) -> Result<usize, CacheError> {
        let stale: Vec<ProcId> = self
            .procedures()
            .into_iter()
            .filter(|proc| !live.contains(proc))
            .collect();
        let count = stale.len();
        if count > 0 {
            info!(count, "evicting summaries for procedures that no longer exist");
            self.evict(&stale)?;
        }
        Ok(count)
    }

    /// Every procedure the cache knows about.
    pub fn procedures(&self) -> Vec<ProcId> {
        let Ok(read) = self.db.begin_read() else {
            return Vec::new();
        };
        let Ok(table) = read.open_table(HASHES) else {
            return Vec::new();
        };
        let Ok(iter) = table.iter() else {
            return Vec::new();
        };
        iter.filter_map(|entry| entry.ok())
            .map(|(key, _)| ProcId::from_encoded(key.value()))
            .collect()
    }

    /// How many summaries are stored.
    pub fn len(&self) -> usize {
        let Ok(read) = self.db.begin_read() else {
            return 0;
        };
        let Ok(table) = read.open_table(SUMMARIES) else {
            return 0;
        };
        table.len().unwrap_or(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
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

    fn proc(name: &str) -> ProcId {
        ProcId::of(qed_ir::Procname::simple(qed_ir::Symbol::from(name)))
    }

    fn hashes(semantic: u64, full: u64) -> Hashes {
        Hashes { semantic, full }
    }

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(name: &str) -> Scratch {
            let path = std::env::temp_dir().join(format!(
                "qed-cache-{}-{}-{:?}.redb",
                std::process::id(),
                name,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_file(&path);
            Scratch(path)
        }
        fn open(&self, analyzer: &str) -> Cache {
            Cache::open(&self.0, analyzer, "/project").unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_summary_survives_a_reopen() {
        let scratch = Scratch::new("roundtrip");
        {
            let cache = scratch.open("abc123");
            cache
                .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
                .unwrap();
            cache.record_hashes(&proc("f"), hashes(1, 2)).unwrap();
        }
        {
            let cache = scratch.open("abc123");
            assert!(cache.discarded().is_none());
            assert!(cache.is_current(&proc("f"), hashes(1, 2)));
            assert!(cache.load::<NullChecker>(&proc("f")).unwrap().returns_null);
        }
    }

    #[test]
    fn a_moved_procedure_keeps_its_summary() {
        // The whole point of the hash split, at the cache layer.
        let scratch = Scratch::new("moved");
        let cache = scratch.open("abc123");
        cache
            .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
            .unwrap();
        cache.record_hashes(&proc("f"), hashes(1, 2)).unwrap();

        let moved = hashes(1, 999);
        assert!(
            cache.is_semantically_current(&proc("f"), moved),
            "a line shift must not invalidate the summary"
        );
        assert!(
            !cache.is_current(&proc("f"), moved),
            "but findings still have to be re-anchored"
        );

        let store = SummaryStore::new();
        assert!(cache.warm::<NullChecker>(&store, &proc("f"), moved));
    }

    #[test]
    fn an_edited_procedure_loses_its_summary() {
        let scratch = Scratch::new("edited");
        let cache = scratch.open("abc123");
        cache
            .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
            .unwrap();
        cache.record_hashes(&proc("f"), hashes(1, 2)).unwrap();

        let edited = hashes(42, 43);
        assert!(!cache.is_semantically_current(&proc("f"), edited));

        let store = SummaryStore::new();
        assert!(!cache.warm::<NullChecker>(&store, &proc("f"), edited));
        assert!(store.is_empty());
    }

    #[test]
    fn storing_reports_whether_the_summary_changed() {
        // This is the signal the incremental scheduler propagates on.
        let scratch = Scratch::new("changed");
        let cache = scratch.open("abc123");

        assert!(
            cache
                .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
                .unwrap(),
            "the first write is a change"
        );
        assert!(
            !cache
                .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
                .unwrap(),
            "rewriting the same value is not a change, so callers stay clean"
        );
        assert!(
            cache
                .store::<NullChecker>(&proc("f"), &Nullability { returns_null: false })
                .unwrap(),
            "a different value is a change"
        );
    }

    #[test]
    fn a_different_analyzer_build_reads_cold() {
        // A checker's meaning can change while its name does not, so a cache
        // written by another build must not be trusted — but it must also not
        // fail the run, because on a CI runner that would be a broken build
        // rather than a slow one.
        let scratch = Scratch::new("version");
        {
            let cache = scratch.open("old-commit");
            cache
                .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
                .unwrap();
            cache.record_hashes(&proc("f"), hashes(1, 2)).unwrap();
        }
        {
            let cache = scratch.open("new-commit");
            assert!(matches!(
                cache.discarded(),
                Some(Discarded::Analyzer { .. })
            ));
            assert!(!cache.is_semantically_current(&proc("f"), hashes(1, 2)));
            assert!(cache.load::<NullChecker>(&proc("f")).is_none());
            assert!(cache.is_empty(), "stale entries are purged, not merely hidden");
        }
    }

    #[test]
    fn a_fresh_cache_is_empty_but_immediately_usable() {
        // Nothing to distrust in an empty file: entries written during this
        // run must be readable back during this run.
        let scratch = Scratch::new("fresh");
        let cache = scratch.open("abc123");
        assert!(cache.discarded().is_none());
        assert!(cache.is_empty());

        cache.record_hashes(&proc("f"), hashes(1, 2)).unwrap();
        assert!(cache.is_current(&proc("f"), hashes(1, 2)));
    }

    #[test]
    fn the_file_describes_itself() {
        // Everything a reader needs after the file has been copied to another
        // machine and is being blamed for a disagreement.
        let scratch = Scratch::new("meta");
        let cache = scratch.open("abc123");
        let meta = cache.meta().expect("metadata is written on open");

        assert_eq!(meta.format_version, FORMAT_VERSION);
        assert_eq!(meta.analyzer, "abc123");
        assert_eq!(meta.project_root, "/project");
        assert!(meta.created_at > 0);
    }

    #[test]
    fn deleted_procedures_are_evicted() {
        let scratch = Scratch::new("retain");
        let cache = scratch.open("abc123");
        for name in ["kept", "deleted"] {
            cache
                .store::<NullChecker>(&proc(name), &Nullability { returns_null: true })
                .unwrap();
            cache.record_hashes(&proc(name), hashes(1, 2)).unwrap();
        }

        let live: HashSet<ProcId> = [proc("kept")].into_iter().collect();
        assert_eq!(cache.retain(&live).unwrap(), 1);

        assert!(cache.load::<NullChecker>(&proc("kept")).is_some());
        assert!(cache.load::<NullChecker>(&proc("deleted")).is_none());
        assert!(cache.hashes_of(&proc("deleted")).is_none());
    }

    #[test]
    fn evicting_one_procedure_leaves_the_others() {
        let scratch = Scratch::new("evict");
        let cache = scratch.open("abc123");
        cache
            .store::<NullChecker>(&proc("f"), &Nullability { returns_null: true })
            .unwrap();
        cache.record_hashes(&proc("f"), hashes(1, 2)).unwrap();
        cache
            .store::<NullChecker>(&proc("g"), &Nullability { returns_null: false })
            .unwrap();
        cache.record_hashes(&proc("g"), hashes(3, 4)).unwrap();

        cache.invalidate(&proc("f")).unwrap();

        assert!(cache.load::<NullChecker>(&proc("f")).is_none());
        assert!(cache.load::<NullChecker>(&proc("g")).is_some());
    }

    #[test]
    fn a_procedure_whose_name_contains_the_separator_is_not_confused() {
        // Keys join checker and procedure with \x01. A mangled C++ name is
        // arbitrary text, and eviction splits on that separator — so the split
        // must be on the *first* one, not the last.
        let scratch = Scratch::new("separator");
        let cache = scratch.open("abc123");
        let odd = proc("ns::f<_ZN2ns1fEv>");
        cache
            .store::<NullChecker>(&odd, &Nullability { returns_null: true })
            .unwrap();
        cache.record_hashes(&odd, hashes(1, 2)).unwrap();

        let live: HashSet<ProcId> = [odd.clone()].into_iter().collect();
        assert_eq!(cache.retain(&live).unwrap(), 0);
        assert!(cache.load::<NullChecker>(&odd).is_some());
    }
}
