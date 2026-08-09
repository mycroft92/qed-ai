//! What a finding is.
//!
//! The shape here is fixed by [`docs/CLI.md`](../../../docs/CLI.md): four
//! fields exist from the first release even where their values are trivial
//! today, because an output schema with consumers is the hardest thing to
//! change later.

use qed_ir::{Loc, Procname};
use serde::Serialize;
use std::fmt;

/// How much a reader should let a finding ruin their day.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Almost certainly a bug.
    Error,
    /// Suspicious; a reader should look.
    Warning,
    /// Worth knowing, not worth blocking on.
    Advice,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Advice => "advice",
        })
    }
}

/// On what basis a finding is claimed — CLAUDE.md rule 7.
///
/// This is carried into every finding rather than documented per checker,
/// because the reader deciding whether to act on one report should not have to
/// go and look up the checker that produced it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Soundness {
    /// Rests on a sound over-approximation: if the checker is silent, the
    /// property holds. False positives are possible; false negatives are not.
    Sound,
    /// Rests on a bounded search: exhaustive up to some limit (disjunct count,
    /// unrolling depth), and silent beyond it.
    BoundedComplete,
    /// Rests on a pattern that is usually right. Neither direction guaranteed.
    Heuristic,
    /// Sound in principle, but this run rested on incomplete input — a partial
    /// capture, an unresolved callee, a non-convergent fixpoint.
    Degraded,
}

impl fmt::Display for Soundness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Soundness::Sound => "sound",
            Soundness::BoundedComplete => "bounded-complete",
            Soundness::Heuristic => "heuristic",
            Soundness::Degraded => "degraded",
        })
    }
}

/// A kind of finding, declared once by the checker that raises it.
///
/// Checkers declare these as constants; the registry collects them so that
/// `qed checkers describe` can list what a checker may report without running
/// it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub struct IssueType {
    /// Stable, kebab-case, and never reused for a different meaning — it ends
    /// up in suppression files and CI configuration.
    pub id: &'static str,
    pub severity: Severity,
    /// Coarse grouping for report filtering: `correctness`, `performance`,
    /// `maintainability`.
    pub category: &'static str,
    /// One line, shown in listings.
    pub summary: &'static str,
    /// Whether this fires unless explicitly enabled.
    pub default_on: bool,
}

/// One step in the story of a finding.
///
/// CLAUDE.md rule 8: provenance is threaded by the domain from the start, not
/// reconstructed at report time. A step names a program point and says what
/// happened there.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TraceStep {
    #[serde(serialize_with = "serialize_loc")]
    pub loc: Loc,
    /// The procedure this step is in. Always the reporting procedure today;
    /// once summaries exist, steps cross procedure boundaries.
    #[serde(serialize_with = "serialize_procname")]
    pub procedure: Procname,
    pub message: String,
    /// Nesting depth, for renderers that indent. Zero for a flat trace.
    pub depth: u32,
}

impl TraceStep {
    pub fn new(loc: Loc, procedure: Procname, message: impl Into<String>) -> TraceStep {
        TraceStep {
            loc,
            procedure,
            message: message.into(),
            depth: 0,
        }
    }
}

/// A finding.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Issue {
    /// The checker's `NAME`.
    pub checker: &'static str,
    pub issue_type: IssueType,
    #[serde(serialize_with = "serialize_procname")]
    pub procedure: Procname,
    #[serde(serialize_with = "serialize_loc")]
    pub loc: Loc,
    pub message: String,
    pub soundness: Soundness,
    /// The artifacts this finding is reachable in. Always `["default"]` until
    /// a spec supplies real ones — see `docs/CLI.md`. The analyzer never
    /// learns what produces these ids.
    pub artifacts: Vec<String>,
    /// How the finding was arrived at. May be empty, but a checker that can
    /// produce one and does not is failing rule 8.
    pub trace: Vec<TraceStep>,
}

impl Issue {
    /// A finding with no trace, in the default artifact.
    pub fn new(
        checker: &'static str,
        issue_type: IssueType,
        procedure: Procname,
        loc: Loc,
        message: impl Into<String>,
        soundness: Soundness,
    ) -> Issue {
        Issue {
            checker,
            issue_type,
            procedure,
            loc,
            message: message.into(),
            soundness,
            artifacts: vec![crate::DEFAULT_ARTIFACT.to_string()],
            trace: Vec::new(),
        }
    }

    pub fn with_trace(mut self, trace: Vec<TraceStep>) -> Issue {
        self.trace = trace;
        self
    }

    /// The key two findings must agree on to be considered the same.
    ///
    /// Deliberately excludes the trace: the same bug found along two paths is
    /// one bug, and reporting it twice trains readers to ignore the tool.
    pub(crate) fn dedup_key(&self) -> (&'static str, String, String, String) {
        (
            self.issue_type.id,
            self.procedure.to_string(),
            self.loc.to_string(),
            self.message.clone(),
        )
    }
}

/// `Loc` and `Procname` are interned handles, so they serialize as their
/// rendered form rather than as the `u32` a consumer cannot resolve.
fn serialize_loc<S: serde::Serializer>(loc: &Loc, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut out = s.serialize_struct("Loc", 3)?;
    out.serialize_field("file", &loc.file.map(|f| f.to_string()))?;
    out.serialize_field("line", &loc.line)?;
    out.serialize_field("column", &loc.col)?;
    out.end()
}

fn serialize_procname<S: serde::Serializer>(name: &Procname, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&name.to_string())
}
