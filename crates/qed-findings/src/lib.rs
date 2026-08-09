//! Findings, kept across runs, for something else to render.
//!
//! # Why a database and not a pile of JSON
//!
//! One run's findings fit in a file, and `qed analyze --format json` already
//! writes one. What a file cannot answer is the question anybody actually has
//! in front of a report:
//!
//! - Is this **new**, or has it been there for three months?
//! - Was it **fixed** last week and has it come back?
//! - How many findings did this change *introduce*, as opposed to inherit?
//!
//! Those are questions about a sequence of runs, and they need the sequence to
//! have been kept. Every finding has a stable id
//! ([`Issue::id`](qed_report::Issue::id)), so tracking one across runs is a
//! matter of writing them down — but only if something wrote them down.
//!
//! # This crate does not render anything
//!
//! Presentation lives in a separate tool, deliberately. This crate's contract
//! is the **schema**, documented in [`docs/FINDINGS_DB.md`], not any API: a
//! reader may open the database directly and is expected to. Every value is
//! JSON so that a consumer in another language needs a `redb` reader and
//! nothing else.
//!
//! What that consumer will want is anticipated here rather than left for it to
//! reconstruct: the findings, their history, the run they came from, and the
//! **source text** they point at — because a report that highlights code has to
//! have the code, and by the time it renders, the working tree may have moved
//! on.
//!
//! [`docs/FINDINGS_DB.md`]: ../../../docs/FINDINGS_DB.md

use qed_report::Issue;
use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use tracing::{debug, info, warn};

/// Bumped when the layout changes incompatibly.
pub const FORMAT_VERSION: u32 = 1;

const META: TableDefinition<&str, &str> = TableDefinition::new("meta");
const RUNS: TableDefinition<u64, &str> = TableDefinition::new("runs");
const FINDINGS: TableDefinition<&str, &str> = TableDefinition::new("findings");
/// `run_id \x01 finding_id → ""`. Presence is the whole value; the key carries
/// the relation, which keeps a range scan over one run cheap.
const RUN_FINDINGS: TableDefinition<&str, &str> = TableDefinition::new("run_findings");
/// Content hash → file text. Deduplicated, because a file unchanged across
/// fifty runs should be stored once.
const SOURCES: TableDefinition<&str, &str> = TableDefinition::new("sources");
/// `run_id \x01 path → content hash`. What each run saw at each path.
const RUN_SOURCES: TableDefinition<&str, &str> = TableDefinition::new("run_sources");

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cannot open the findings database: {0}")]
    Open(String),
    #[error("findings database transaction failed: {0}")]
    Transaction(String),
    #[error("cannot serialize: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// Monotonic, assigned on write. Ordering is the only thing that matters.
pub type RunId = u64;

/// One invocation of the analyzer.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Run {
    pub id: RunId,
    /// Seconds since the Unix epoch.
    pub at: u64,
    pub tool_version: String,
    pub tool_commit: String,
    pub tool_dirty: bool,
    pub argv: Vec<String>,
    pub cwd: String,
    pub checkers: Vec<String>,
    pub findings: usize,
    /// Whether every input was analyzed, or only what a change affected. A
    /// finding absent from an incremental run was not necessarily fixed — it
    /// may simply not have been looked at, and a reader that forgets this will
    /// report phantom fixes.
    pub incremental: bool,
}

/// What became of a finding between the previous run and this one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Not present in the previous run.
    New,
    /// Present in both.
    Open,
    /// Present before, absent now, and this run looked at the code that would
    /// have produced it.
    Fixed,
    /// Fixed at some point, and back.
    Regressed,
}

/// A finding together with everything known about it over time.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Stored {
    pub id: String,
    /// The finding itself, as JSON — the same shape `--format json` emits, so
    /// a reader already parsing reports needs no second parser.
    pub issue: serde_json::Value,
    pub first_seen: RunId,
    pub last_seen: RunId,
    /// How many runs it has appeared in. A finding seen once in fifty runs is
    /// worth looking at differently from one seen fifty times.
    pub occurrences: u32,
    pub status: Status,
}

/// The findings database.
pub struct FindingsDb {
    db: Database,
}

impl FindingsDb {
    pub fn open(path: impl AsRef<Path>) -> Result<FindingsDb, StoreError> {
        let path = path.as_ref();
        let db = Database::create(path).map_err(|e| StoreError::Open(e.to_string()))?;

        let write = db
            .begin_write()
            .map_err(|e| StoreError::Transaction(e.to_string()))?;
        {
            write.open_table(META).map_err(tx)?;
            write.open_table(RUNS).map_err(tx)?;
            write.open_table(FINDINGS).map_err(tx)?;
            write.open_table(RUN_FINDINGS).map_err(tx)?;
            write.open_table(SOURCES).map_err(tx)?;
            write.open_table(RUN_SOURCES).map_err(tx)?;
        }
        write.commit().map_err(tx)?;

        let store = FindingsDb { db };
        store.check_format(path)?;
        Ok(store)
    }

    /// A database from an incompatible layout is **left alone and refused**,
    /// not purged.
    ///
    /// The opposite of the summary cache, and deliberately: a summary is
    /// derived data that costs time to rebuild, while this is a record of what
    /// was found and when. Silently discarding six months of history to avoid
    /// an error message is not a trade anybody would accept if asked.
    fn check_format(&self, path: &Path) -> Result<(), StoreError> {
        let found = self.meta("format_version").and_then(|v| v.parse::<u32>().ok());
        match found {
            Some(version) if version != FORMAT_VERSION => Err(StoreError::Open(format!(
                "`{}` uses format version {version}, this build expects {FORMAT_VERSION}. \
                 Point --findings-db somewhere else, or migrate it.",
                path.display()
            ))),
            Some(_) => Ok(()),
            None => {
                let write = self.db.begin_write().map_err(tx)?;
                {
                    let mut table = write.open_table(META).map_err(tx)?;
                    table
                        .insert("format_version", FORMAT_VERSION.to_string().as_str())
                        .map_err(tx)?;
                }
                write.commit().map_err(tx)
            }
        }
    }

    fn meta(&self, key: &str) -> Option<String> {
        let read = self.db.begin_read().ok()?;
        let table = read.open_table(META).ok()?;
        Some(table.get(key).ok()??.value().to_string())
    }

    /// Record a run and everything it found.
    ///
    /// `sources` maps a path to its text; whatever the run pointed at should be
    /// in there, so the report can quote code that has since changed.
    pub fn record(
        &self,
        mut run: Run,
        issues: &[&Issue],
        sources: &HashMap<String, String>,
    ) -> Result<RunId, StoreError> {
        let id = self.next_run_id()?;
        run.id = id;
        run.findings = issues.len();

        let previous = self.latest_run_findings()?;

        let write = self.db.begin_write().map_err(tx)?;
        {
            let mut runs = write.open_table(RUNS).map_err(tx)?;
            runs.insert(id, serde_json::to_string(&run)?.as_str())
                .map_err(tx)?;

            let mut findings = write.open_table(FINDINGS).map_err(tx)?;
            let mut run_findings = write.open_table(RUN_FINDINGS).map_err(tx)?;

            for issue in issues {
                let finding_id = issue.id();
                let existing: Option<Stored> = findings
                    .get(finding_id.as_str())
                    .ok()
                    .flatten()
                    .and_then(|entry| serde_json::from_str(entry.value()).ok());

                let status = match &existing {
                    None => Status::New,
                    Some(_) if previous.contains(&finding_id) => Status::Open,
                    // Known before, absent from the run just before this one:
                    // it went away and came back.
                    Some(_) => Status::Regressed,
                };

                let stored = Stored {
                    id: finding_id.clone(),
                    issue: serde_json::to_value(issue)?,
                    first_seen: existing.as_ref().map(|s| s.first_seen).unwrap_or(id),
                    last_seen: id,
                    occurrences: existing.as_ref().map(|s| s.occurrences + 1).unwrap_or(1),
                    status,
                };
                findings
                    .insert(finding_id.as_str(), serde_json::to_string(&stored)?.as_str())
                    .map_err(tx)?;
                run_findings
                    .insert(format!("{id}\u{1}{finding_id}").as_str(), "")
                    .map_err(tx)?;
            }

            // Anything present last time and absent now is fixed — but only if
            // this run could have seen it. An incremental run looks at a subset,
            // so silence there means nothing.
            if !run.incremental {
                // Read every one out before writing any back: the table cannot
                // be borrowed mutably while a read of it is still alive.
                let mut fixed: Vec<Stored> = Vec::new();
                for gone in previous
                    .iter()
                    .filter(|id| !issues.iter().any(|issue| &issue.id() == *id))
                {
                    if let Some(entry) = findings.get(gone.as_str()).ok().flatten()
                        && let Ok(stored) = serde_json::from_str::<Stored>(entry.value())
                    {
                        fixed.push(Stored {
                            status: Status::Fixed,
                            ..stored
                        });
                    }
                }
                for stored in fixed {
                    findings
                        .insert(stored.id.as_str(), serde_json::to_string(&stored)?.as_str())
                        .map_err(tx)?;
                }
            }

            // Source text, deduplicated by content. A file unchanged over fifty
            // runs is stored once and pointed at fifty times.
            let mut source_table = write.open_table(SOURCES).map_err(tx)?;
            let mut run_sources = write.open_table(RUN_SOURCES).map_err(tx)?;
            for (path, text) in sources {
                let hash = content_hash(text);
                source_table.insert(hash.as_str(), text.as_str()).map_err(tx)?;
                run_sources
                    .insert(format!("{id}\u{1}{path}").as_str(), hash.as_str())
                    .map_err(tx)?;
            }
        }
        write.commit().map_err(tx)?;

        info!(
            run = id,
            findings = issues.len(),
            sources = sources.len(),
            "findings recorded"
        );
        Ok(id)
    }

    fn next_run_id(&self) -> Result<RunId, StoreError> {
        let read = self.db.begin_read().map_err(tx)?;
        let table = read.open_table(RUNS).map_err(tx)?;
        let last = table
            .iter()
            .map_err(tx)?
            .filter_map(|entry| entry.ok())
            .map(|(key, _)| key.value())
            .max()
            .unwrap_or(0);
        Ok(last + 1)
    }

    fn latest_run_findings(&self) -> Result<Vec<String>, StoreError> {
        let Some(latest) = self.runs()?.last().map(|run| run.id) else {
            return Ok(Vec::new());
        };
        self.finding_ids_in(latest)
    }

    /// Every run, oldest first.
    pub fn runs(&self) -> Result<Vec<Run>, StoreError> {
        let read = self.db.begin_read().map_err(tx)?;
        let table = read.open_table(RUNS).map_err(tx)?;
        let mut out: Vec<Run> = table
            .iter()
            .map_err(tx)?
            .filter_map(|entry| entry.ok())
            .filter_map(|(_, value)| serde_json::from_str(value.value()).ok())
            .collect();
        out.sort_by_key(|run: &Run| run.id);
        Ok(out)
    }

    pub fn finding_ids_in(&self, run: RunId) -> Result<Vec<String>, StoreError> {
        let read = self.db.begin_read().map_err(tx)?;
        let table = read.open_table(RUN_FINDINGS).map_err(tx)?;
        let prefix = format!("{run}\u{1}");
        Ok(table
            .iter()
            .map_err(tx)?
            .filter_map(|entry| entry.ok())
            .map(|(key, _)| key.value().to_string())
            .filter(|key| key.starts_with(&prefix))
            .map(|key| key[prefix.len()..].to_string())
            .collect())
    }

    pub fn finding(&self, id: &str) -> Option<Stored> {
        let read = self.db.begin_read().ok()?;
        let table = read.open_table(FINDINGS).ok()?;
        serde_json::from_str(table.get(id).ok()??.value()).ok()
    }

    /// Every finding ever recorded, newest first by last sighting.
    pub fn findings(&self) -> Result<Vec<Stored>, StoreError> {
        let read = self.db.begin_read().map_err(tx)?;
        let table = read.open_table(FINDINGS).map_err(tx)?;
        let mut out: Vec<Stored> = table
            .iter()
            .map_err(tx)?
            .filter_map(|entry| entry.ok())
            .filter_map(|(_, value)| serde_json::from_str(value.value()).ok())
            .collect();
        out.sort_by(|a: &Stored, b: &Stored| {
            b.last_seen.cmp(&a.last_seen).then(a.id.cmp(&b.id))
        });
        Ok(out)
    }

    /// The text of `path` as a given run saw it.
    ///
    /// This is what lets a report highlight the code a finding is about long
    /// after the working tree has moved on.
    pub fn source(&self, run: RunId, path: &str) -> Option<String> {
        let read = self.db.begin_read().ok()?;
        let hash = read
            .open_table(RUN_SOURCES)
            .ok()?
            .get(format!("{run}\u{1}{path}").as_str())
            .ok()??
            .value()
            .to_string();
        Some(
            read.open_table(SOURCES)
                .ok()?
                .get(hash.as_str())
                .ok()??
                .value()
                .to_string(),
        )
    }

    pub fn len(&self) -> usize {
        let Ok(read) = self.db.begin_read() else {
            return 0;
        };
        read.open_table(FINDINGS)
            .ok()
            .and_then(|table| table.len().ok())
            .unwrap_or(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn tx<E: std::fmt::Display>(error: E) -> StoreError {
    StoreError::Transaction(error.to_string())
}

/// FNV-1a, pinned here for the same reason as everywhere else: a hash written
/// to disk must mean the same thing in the process that reads it back.
fn content_hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Best-effort read of every source file a set of findings points at.
///
/// Missing files are skipped rather than reported: source moves, and a report
/// without a snippet is worth more than a run that failed over one.
pub fn collect_sources(issues: &[&Issue]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for issue in issues {
        let locs = std::iter::once(&issue.loc).chain(issue.trace.iter().map(|step| &step.loc));
        for loc in locs {
            let Some(file) = loc.file else { continue };
            let path = file.to_string();
            if out.contains_key(&path) {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    out.insert(path, text);
                }
                Err(error) => debug!(%path, %error, "source unavailable for the findings database"),
            }
        }
    }
    if out.is_empty() && !issues.is_empty() {
        warn!("no source could be read; the stored findings will have no code to show");
    }
    out
}
