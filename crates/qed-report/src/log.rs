//! Collecting findings, and deciding which of them a reader sees.

use crate::issue::{Issue, Severity};
use qed_ir::Symbol;
use std::collections::HashSet;

/// Where checkers put their findings.
///
/// Deduplicating here rather than in each checker is deliberate: the same bug
/// reached along two paths is one bug, and every checker would otherwise have
/// to reinvent the same suppression.
#[derive(Clone, Debug, Default)]
pub struct IssueLog {
    issues: Vec<Issue>,
    seen: HashSet<(&'static str, String, String, String)>,
    suppressed: usize,
    coverage: Coverage,
}

impl IssueLog {
    pub fn new() -> IssueLog {
        IssueLog::default()
    }

    /// What the run could not look at. Rendered with the findings, because a
    /// report of what was found means little without it.
    pub fn coverage(&self) -> &Coverage {
        &self.coverage
    }

    pub fn set_coverage(&mut self, coverage: Coverage) {
        self.coverage = coverage;
    }

    /// Keep only findings the analysis is at least this confident about.
    ///
    /// Returns how many were dropped, and the caller is expected to say so.
    /// A filter that silently shrinks a report is a way of not knowing things;
    /// one that says "42 lower-confidence findings hidden" is a way of
    /// choosing not to look right now.
    pub fn require_confidence(&mut self, floor: crate::Soundness) -> usize {
        let before = self.issues.len();
        self.issues.retain(|issue| issue.soundness <= floor);
        let dropped = before - self.issues.len();
        if dropped > 0 {
            self.seen = self.issues.iter().map(|issue| issue.dedup_key()).collect();
        }
        dropped
    }

    /// Say which artifact these findings were found in.
    ///
    /// Set after an artifact's analysis rather than at report time, because
    /// the artifact is the *scope the analysis ran in* — the same procedure
    /// analyzed under two artifacts is two analyses, and a finding from one of
    /// them is not evidence about the other.
    pub fn tag_artifact(&mut self, artifact: &str) {
        for issue in &mut self.issues {
            issue.artifacts = vec![artifact.to_string()];
        }
    }

    /// Record a finding. Returns whether it was new.
    pub fn report(&mut self, issue: Issue) -> bool {
        if !self.seen.insert(issue.dedup_key()) {
            self.suppressed += 1;
            return false;
        }
        self.issues.push(issue);
        true
    }

    /// Findings in report order: most severe first, then by source position,
    /// so that output is stable across runs and diffable in CI.
    pub fn issues(&self) -> Vec<&Issue> {
        let mut out: Vec<&Issue> = self.issues.iter().collect();
        out.sort_by(|a, b| {
            a.issue_type
                .severity
                .cmp(&b.issue_type.severity)
                // Then by confidence. Severity says how bad if real, soundness
                // says how sure — and a P1 list whose first entries are the
                // ones the analyzer can actually stand behind is the whole
                // point of keeping the two axes apart.
                .then_with(|| a.soundness.cmp(&b.soundness))
                .then_with(|| {
                    a.loc
                        .file
                        .map(|f| f.to_string())
                        .cmp(&b.loc.file.map(|f| f.to_string()))
                })
                .then_with(|| a.loc.line.cmp(&b.loc.line))
                .then_with(|| a.loc.col.cmp(&b.loc.col))
                .then_with(|| a.issue_type.id.cmp(b.issue_type.id))
        });
        out
    }

    pub fn is_empty(&self) -> bool {
        self.issues.is_empty()
    }

    pub fn len(&self) -> usize {
        self.issues.len()
    }

    /// How many duplicates were folded away. Worth logging: a large number
    /// usually means a checker is reporting inside a loop body.
    pub fn deduplicated(&self) -> usize {
        self.suppressed
    }

    pub fn count_at_least(&self, severity: Severity) -> usize {
        self.issues
            .iter()
            .filter(|issue| issue.issue_type.severity <= severity)
            .count()
    }

    /// Fold another log into this one, preserving deduplication. Used once
    /// procedures are analyzed in parallel.
    pub fn merge(&mut self, other: IssueLog) {
        for issue in other.issues {
            self.report(issue);
        }
    }

    /// Drop every finding `keep` rejects.
    ///
    /// Filtering belongs here rather than in each checker so that the
    /// deduplication index stays consistent with the findings — the dedup key
    /// includes the location, and a stale index would let a removed finding
    /// block a later identical one.
    pub fn retain(&mut self, keep: impl Fn(&Issue) -> bool) {
        self.issues.retain(|issue| keep(issue));
        self.seen = self.issues.iter().map(|issue| issue.dedup_key()).collect();
    }

    /// Append approximations to every finding.
    ///
    /// For facts known only to whoever assembled the run rather than to the
    /// checker — that a callee was described by a model, say, which the checker
    /// has no way to distinguish from ordinary source.
    pub fn annotate(&mut self, extra: impl Fn(&Issue) -> Vec<crate::Approximation>) {
        for issue in &mut self.issues {
            let mut more = extra(issue);
            if !more.is_empty() {
                issue.approximations.append(&mut more);
            }
        }
    }

    /// Fill in `file` on every location that does not have one.
    ///
    /// Instruction locations in the IR carry only a line and column; the file
    /// is recorded once per module. A checker sees a `Procdesc` and cannot know
    /// it, so the caller supplies it after analyzing a module and before
    /// merging into a shared log. Without this a finding cannot be tied to a
    /// file, and nothing downstream can quote the source.
    pub fn anchor(&mut self, file: Symbol) {
        self.anchor_by(|_| Some(file));
    }

    /// As [`anchor`](Self::anchor), but choosing the file per finding.
    ///
    /// Once several modules are analyzed in one run, a single default is
    /// wrong: each finding belongs to the module its procedure came from. The
    /// caller holds that mapping — nothing below it does.
    pub fn anchor_by(&mut self, file_of: impl Fn(&Issue) -> Option<Symbol>) {
        for issue in &mut self.issues {
            let Some(file) = file_of(issue) else {
                continue;
            };
            if issue.loc.file.is_none() {
                issue.loc.file = Some(file);
            }
            for step in &mut issue.trace {
                if step.loc.file.is_none() {
                    step.loc.file = Some(file);
                }
            }
        }
        // The dedup key includes the location, so the index is stale now.
        self.seen = self.issues.iter().map(|issue| issue.dedup_key()).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::{IssueType, Soundness};
    use qed_ir::{Loc, Procname, Symbol};

    const TYPE: IssueType = IssueType {
        id: "test-issue",
        severity: Severity::P1,
        category: "correctness",
        summary: "a test issue",
        default_on: true,
    };

    fn issue(line: u32, message: &str) -> Issue {
        Issue::new(
            "test",
            TYPE,
            Procname::simple(Symbol::from("f")),
            Loc::new(Symbol::from("a.c"), line, 1),
            message,
            Soundness::Sound,
        )
    }

    #[test]
    fn identical_findings_are_reported_once() {
        let mut log = IssueLog::new();
        assert!(log.report(issue(10, "same")));
        assert!(!log.report(issue(10, "same")));
        assert_eq!(log.len(), 1);
        assert_eq!(log.deduplicated(), 1);
    }

    #[test]
    fn findings_differing_in_location_are_distinct() {
        let mut log = IssueLog::new();
        log.report(issue(10, "same"));
        log.report(issue(11, "same"));
        assert_eq!(log.len(), 2);
    }

    #[test]
    fn output_order_is_by_source_position() {
        let mut log = IssueLog::new();
        log.report(issue(30, "c"));
        log.report(issue(10, "a"));
        log.report(issue(20, "b"));
        let lines: Vec<u32> = log.issues().iter().map(|i| i.loc.line).collect();
        assert_eq!(lines, [10, 20, 30]);
    }
}

// ------------------------------------------------------------------ coverage

/// What the run could not look at.
///
/// A checker reports what it found. This reports what was never examined,
/// which is the other half of an honest answer and the half tools normally
/// leave out.
///
/// The failure mode it exists for: lowering is all-or-nothing per procedure,
/// so a construct the frontend cannot model does not degrade a body — it
/// removes the procedure from every analysis. Without this, the run prints
/// "No issues found." and exits 0 over code it never read, which is
/// indistinguishable from a clean result and much worse than a false positive.
/// A reader can argue with a false positive; nobody can argue with silence.
///
/// This is the same principle as [`crate::Approximation::ModelUsed`] — say
/// where the gap is, rather than leaving someone to guess why a known bug was
/// not found.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Coverage {
    /// Procedures with a body, which the checkers ran over.
    pub analyzed: usize,
    /// Procedures declared without a body. Some are genuinely external —
    /// `malloc`, a vendor SDK — and some are ours, refused by the frontend.
    pub without_body: usize,
    /// Of those, the ones **called from analyzed code**. This is the number
    /// that matters: an unused declaration costs nothing, while a called one
    /// is a hole in the middle of a result.
    pub called_without_body: Vec<String>,
    /// Procedures whose analysis consulted a model rather than real source.
    pub modelled: usize,
}

impl Coverage {
    /// Procedures the frontend was asked about, whether or not it managed one.
    pub fn total(&self) -> usize {
        self.analyzed + self.without_body
    }

    /// Is there anything here a reader needs to know?
    ///
    /// An external declaration nobody calls is not worth a line of output; a
    /// called one is.
    pub fn is_noteworthy(&self) -> bool {
        !self.called_without_body.is_empty() || self.modelled > 0
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::Coverage;

    #[test]
    fn an_uncalled_declaration_is_not_worth_reporting() {
        // Every C program declares `malloc` and `printf`. Naming them on every
        // run trains a reader to skip the section, which defeats the point of
        // having one.
        let quiet = Coverage {
            analyzed: 10,
            without_body: 40,
            called_without_body: Vec::new(),
            modelled: 0,
        };
        assert!(!quiet.is_noteworthy());
        assert_eq!(quiet.total(), 50);
    }

    #[test]
    fn a_called_declaration_is() {
        let loud = Coverage {
            analyzed: 10,
            without_body: 1,
            called_without_body: vec!["vendor_sdk_read".to_string()],
            modelled: 0,
        };
        assert!(loud.is_noteworthy());
    }
}

#[cfg(test)]
mod confidence_tests {
    use super::*;
    use crate::issue::{IssueType, Severity, Soundness};
    use qed_ir::{Loc, Procname, Symbol};

    const TYPE: IssueType = IssueType {
        id: "example",
        severity: Severity::P1,
        category: "correctness",
        summary: "example",
        default_on: true,
    };

    fn issue(message: &str, soundness: Soundness) -> Issue {
        Issue::new(
            "c",
            TYPE,
            Procname::simple(Symbol::from("f")),
            Loc::UNKNOWN,
            message,
            soundness,
        )
    }

    #[test]
    fn equal_severity_sorts_by_confidence() {
        // The reason severity does not need to encode confidence: a P1 list
        // whose first entries are the ones the analyzer can stand behind is
        // reachable by sorting, without giving up the ability to say
        // "low-confidence report of something catastrophic".
        let mut log = IssueLog::new();
        log.report(issue("guessy", Soundness::Heuristic));
        log.report(issue("certain", Soundness::Sound));
        let order: Vec<&str> = log.issues().iter().map(|i| i.message.as_str()).collect();
        assert_eq!(order, vec!["certain", "guessy"]);
    }

    #[test]
    fn filtering_by_confidence_reports_what_it_hid() {
        let mut log = IssueLog::new();
        log.report(issue("certain", Soundness::Sound));
        log.report(issue("guessy", Soundness::Heuristic));
        assert_eq!(log.require_confidence(Soundness::Sound), 1);
        assert_eq!(log.len(), 1);
    }
}
