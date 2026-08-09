//! What a summary is filed under.
//!
//! Two things identify a summary: which procedure it describes, and which
//! checker produced it. Both have to be cheap to hash — the store is consulted
//! once per call site — and the procedure half has to survive being written to
//! disk and read back in another process.

use qed_ir::Procname;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

/// A procedure's identity, stable across runs.
///
/// `Procname` is interned, so its numeric value is meaningful only within the
/// process that built the arena. A cache entry written by one run and read by
/// the next needs something that does not depend on interner state, so the key
/// carries the rendered name.
///
/// Interning it back is the reader's job, not the store's.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct ProcId(String);

impl ProcId {
    pub fn of(name: Procname) -> ProcId {
        ProcId(name.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Rebuild from the stored form. The cache round-trips procedure names as
    /// text, so this is the inverse of [`as_str`](Self::as_str).
    pub fn from_encoded(text: &str) -> ProcId {
        ProcId(text.to_string())
    }
}

impl std::fmt::Display for ProcId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which checker a summary belongs to.
///
/// A `&'static str` rather than `TypeId`: `TypeId` is not stable across
/// compilations, so it cannot key a cache that outlives the process. The
/// checker's `NAME` already has to be stable — it appears in configuration —
/// so it does the job for both the in-memory map and the cache.
///
/// It is not `Deserialize`: a borrowed `'static` name cannot come back from
/// disk. Keys are reconstructed by the caller, which knows its own `NAME`,
/// and [`SummaryKey::encode`] is what actually crosses the storage boundary.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize)]
pub struct CheckerId(pub &'static str);

/// The full key.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct SummaryKey {
    pub proc: ProcId,
    pub checker: CheckerId,
}

impl SummaryKey {
    pub fn new(proc: ProcId, checker: CheckerId) -> SummaryKey {
        SummaryKey { proc, checker }
    }

    /// The string form used as the database key. Stable, and readable in a
    /// database dump, which matters the first time a cache misbehaves.
    pub fn encode(&self) -> String {
        format!("{}\u{1}{}", self.checker.0, self.proc.0)
    }
}

impl Hash for SummaryKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.checker.hash(state);
        self.proc.hash(state);
    }
}

/// Which shard a key belongs to.
///
/// A plain FNV-1a over the encoded key: the store is sharded so that
/// procedures analyzed in parallel rarely contend, and the hash needs to be
/// fast and deterministic rather than cryptographic.
pub(crate) fn shard_of(key: &SummaryKey, shards: usize) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.checker.0.as_bytes().iter().chain(key.proc.0.as_bytes()) {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    (hash % shards as u64) as usize
}
