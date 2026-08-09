//! Rendering findings.
//!
//! Text for humans, JSON for machines. SARIF is next and is deliberately not
//! here yet: its shape should be settled against a checker that exists, and
//! the JSON below is already laid out with SARIF's expectations in mind (a
//! run with tool metadata, results with locations and code-flow steps).

use crate::issue::Issue;
use crate::log::IssueLog;
use crate::source::SourceMap;
use serde::Serialize;
use std::fmt::Write as _;

/// Who produced a report.
///
/// Carried into every machine-readable output so a finding can be traced back
/// to the exact analyzer that made it. A finding that cannot be tied to a
/// commit cannot be reproduced, and the binary is the only thing that knows
/// its own provenance — so the CLI supplies this rather than `qed-report`
/// reaching for it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ToolInfo {
    pub name: &'static str,
    /// `major.minor.patch`.
    pub version: &'static str,
    pub commit: &'static str,
    /// Whether the working tree was dirty when the binary was built. A finding
    /// from a dirty build is not reproducible from any commit.
    pub dirty: bool,
}

#[derive(Serialize)]
struct Report<'a> {
    /// Bumped when the output shape changes incompatibly.
    schema_version: u32,
    tool: &'a ToolInfo,
    results: Vec<Result_<'a>>,
    summary: Summary<'a>,
}

/// An issue plus the source it is about.
///
/// Consumers — an IDE, a review bot, a human reading the JSON — should not have
/// to go and read the file to render something useful, and by the time they
/// read the report the file may not be where the analyzer found it.
#[derive(Serialize)]
struct Result_<'a> {
    /// Stable across runs and machines, so a support ticket can name one.
    id: String,
    #[serde(flatten)]
    issue: &'a Issue,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_line: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    trace_source: Vec<Option<String>>,
}

#[derive(Serialize)]
struct Summary<'a> {
    total: usize,
    deduplicated: usize,
    /// What the run could not look at. A machine consumer needs this for the
    /// same reason a human does: a result set means nothing without knowing
    /// what it was drawn from.
    coverage: &'a crate::Coverage,
}

/// One JSON object for the whole run, pretty-printed so it diffs usefully.
pub fn json(log: &IssueLog, tool: &ToolInfo) -> String {
    json_with_source(log, tool, &mut SourceMap::new())
}

/// As [`json`], with the source line for the finding and for each trace step.
pub fn json_with_source(log: &IssueLog, tool: &ToolInfo, sources: &mut SourceMap) -> String {
    let results: Vec<Result_> = log
        .issues()
        .into_iter()
        .map(|issue| Result_ {
            id: issue.id(),
            source_line: sources.line(&issue.loc).map(|l| l.trim_end().to_string()),
            trace_source: issue
                .trace
                .iter()
                .map(|step| sources.line(&step.loc).map(|l| l.trim_end().to_string()))
                .collect(),
            issue,
        })
        .collect();

    let report = Report {
        schema_version: 1,
        tool,
        results,
        summary: Summary {
            total: log.len(),
            deduplicated: log.deduplicated(),
            coverage: log.coverage(),
        },
    };
    // The types below are all plain data; serialization cannot fail, but the
    // fallback keeps `unwrap` out of the crate per the conventions.
    serde_json::to_string_pretty(&report)
        .unwrap_or_else(|error| format!("{{\"error\": \"could not serialize report: {error}\"}}"))
}

/// Human-readable output, without source anchoring.
///
/// Prefer [`text_with_source`]: a reader who has to open the file themselves to
/// find out what the finding is about will not bother.
pub fn text(log: &IssueLog, tool: &ToolInfo) -> String {
    render(log, tool, &mut SourceMap::new(), false)
}

/// Human-readable output with the offending source quoted.
///
/// This is the form a user should be able to act on without knowing that an IR
/// exists: the message, the code it is about, and every step of the trace shown
/// against its own line of source.
pub fn text_with_source(log: &IssueLog, tool: &ToolInfo, sources: &mut SourceMap) -> String {
    render(log, tool, sources, true)
}

/// A location with its path shortened against the working directory.
///
/// Absolute paths are what the compiler recorded and what machine consumers
/// need, but a wall of `/Users/…/project/src/` in front of every finding is
/// noise a human has to read past. JSON keeps the full path.
fn short(loc: &qed_ir::Loc) -> String {
    let Some(file) = loc.file else {
        return loc.to_string();
    };
    let raw = file.to_string();
    let shortened = std::env::current_dir()
        .ok()
        .and_then(|cwd| {
            std::path::Path::new(&raw)
                .strip_prefix(&cwd)
                .ok()
                .map(|p| p.display().to_string())
        })
        .unwrap_or(raw);
    format!("{shortened}:{}:{}", loc.line, loc.col)
}

fn render(log: &IssueLog, tool: &ToolInfo, sources: &mut SourceMap, quote: bool) -> String {
    let mut out = String::new();

    if log.is_empty() {
        let _ = writeln!(out, "No issues found.");
        // Especially here. "No issues found" over code the analyzer never read
        // is the one output that most needs qualifying, because it is
        // indistinguishable from a clean result.
        render_coverage(&mut out, log);
        return out;
    }

    for issue in log.issues() {
        let _ = writeln!(
            out,
            "{}: {}: {}",
            short(&issue.loc),
            issue.issue_type.severity,
            issue.message
        );
        let _ = writeln!(
            out,
            "    {} [{}] in {} ({})  id {}",
            issue.checker,
            issue.issue_type.id,
            issue.procedure,
            issue.soundness,
            issue.id()
        );

        if quote {
            // The primary location gets context lines; trace steps get one
            // quoted line each, so a long trace stays readable.
            if let Some(snippet) = sources.snippet(&issue.loc, &issue.message, 1) {
                let _ = writeln!(out);
                for line in snippet.lines() {
                    let _ = writeln!(out, "    {line}");
                }
            }
            if !issue.trace.is_empty() {
                let _ = writeln!(out);
                for step in &issue.trace {
                    let _ = writeln!(out, "    {}: {}", short(&step.loc), step.message);
                    if let Some(line) = sources.line(&step.loc) {
                        let _ = writeln!(out, "        {}", line.trim_end());
                    }
                }
            }
        } else {
            for step in &issue.trace {
                let indent = "    ".repeat(step.depth as usize + 2);
                let _ = writeln!(out, "{indent}{}: {}", short(&step.loc), step.message);
            }
        }

        // The approximations are why a verdict can be wrong, so they are shown
        // with the verdict rather than hidden behind a flag. A reader who
        // disagrees with a finding should be able to see, without asking
        // anyone, what the analysis had to assume to reach it.
        if !issue.approximations.is_empty() {
            let _ = writeln!(out, "\n    this rests on:");
            for approximation in &issue.approximations {
                let _ = writeln!(out, "      - {approximation}");
            }
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(
        out,
        "{} issue{} found by {} {} ({}{})",
        log.len(),
        if log.len() == 1 { "" } else { "s" },
        tool.name,
        tool.version,
        &tool.commit[..tool.commit.len().min(12)],
        if tool.dirty { " dirty" } else { "" }
    );
    if log.deduplicated() > 0 {
        let _ = writeln!(
            out,
            "{} duplicate report(s) folded away.",
            log.deduplicated()
        );
    }
    render_coverage(&mut out, log);
    out
}

#[cfg(test)]
mod coverage_output_tests {
    use super::*;
    use crate::Coverage;

    fn tool() -> ToolInfo {
        ToolInfo { name: "qed", version: "0", commit: "abc", dirty: false }
    }

    #[test]
    fn a_clean_run_over_unread_code_says_so() {
        // The whole point. "No issues found." over a procedure the frontend
        // refused is indistinguishable from a clean result, and that is the
        // one output most in need of qualification.
        let mut log = IssueLog::new();
        log.set_coverage(Coverage {
            analyzed: 3,
            without_body: 1,
            called_without_body: vec!["vendor_read".to_string()],
            modelled: 0,
        });
        let out = text(&log, &tool());
        assert!(out.contains("No issues found."), "{out}");
        assert!(out.contains("what was not analyzed"), "{out}");
        assert!(out.contains("vendor_read"), "{out}");
    }

    #[test]
    fn a_clean_run_over_code_it_could_read_stays_quiet() {
        let log = IssueLog::new();
        let out = text(&log, &tool());
        assert!(out.contains("No issues found."), "{out}");
        assert!(!out.contains("what was not analyzed"), "{out}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::{Issue, IssueType, Severity, Soundness, TraceStep};
    use qed_ir::{Loc, Procname, Symbol};

    const TYPE: IssueType = IssueType {
        id: "dead-store",
        severity: Severity::P1,
        category: "correctness",
        summary: "a value is written and never read",
        default_on: true,
    };

    fn tool() -> ToolInfo {
        ToolInfo {
            name: "qed",
            version: "0.1.0",
            commit: "0123456789abcdef",
            dirty: false,
        }
    }

    fn sample() -> IssueLog {
        let procedure = Procname::simple(Symbol::from("f"));
        let loc = Loc::new(Symbol::from("a.c"), 4, 7);
        let mut log = IssueLog::new();
        log.report(
            Issue::new(
                "liveness",
                TYPE,
                procedure,
                loc,
                "`x` is assigned here and never read",
                Soundness::Sound,
            )
            .with_trace(vec![TraceStep::new(loc, procedure, "assigned here")]),
        );
        log
    }

    #[test]
    fn text_output_carries_the_trace_and_the_build() {
        let rendered = text(&sample(), &tool());
        assert!(rendered.contains("dead-store"));
        assert!(rendered.contains("assigned here"));
        assert!(rendered.contains("sound"));
        assert!(rendered.contains("0123456789ab"));
    }

    #[test]
    fn json_output_has_the_four_committed_fields() {
        let rendered = json(&sample(), &tool());
        for field in ["\"checker\"", "\"artifacts\"", "\"soundness\"", "\"trace\""] {
            assert!(rendered.contains(field), "missing {field} in:\n{rendered}");
        }
        assert!(rendered.contains("\"default\""));
        assert!(rendered.contains("\"schema_version\""));
    }

    #[test]
    fn an_empty_log_says_so() {
        assert!(text(&IssueLog::new(), &tool()).contains("No issues"));
    }
}

/// What the run could not look at.
///
/// Printed after the findings, and after "No issues found." in particular —
/// that line is the one most in need of qualification, since a clean report
/// over unread code looks exactly like a clean report over read code.
///
/// Deliberately quiet when there is nothing to say. Every program calls
/// `malloc` and `printf`, and listing them on every run would train readers to
/// skip the section that matters. Only procedures **called from analyzed
/// code** are named, because an unused declaration costs nothing.
fn render_coverage(out: &mut String, log: &IssueLog) {
    let coverage = log.coverage();
    if !coverage.is_noteworthy() {
        return;
    }

    let _ = writeln!(out, "\nwhat was not analyzed");
    let _ = writeln!(
        out,
        "  {} of {} procedures had a body",
        coverage.analyzed,
        coverage.total()
    );

    if coverage.modelled > 0 {
        let _ = writeln!(
            out,
            "  {} procedure{} described by a model rather than by source",
            coverage.modelled,
            if coverage.modelled == 1 { "" } else { "s" }
        );
    }

    if !coverage.called_without_body.is_empty() {
        let called = &coverage.called_without_body;
        let _ = writeln!(
            out,
            "  {} called procedure{} had no body, so nothing was concluded about {}:",
            called.len(),
            if called.len() == 1 { "" } else { "s" },
            if called.len() == 1 { "it" } else { "them" }
        );
        // A long tail helps nobody; the first names plus a count is enough to
        // tell whether the gap is libc or your own code.
        for name in called.iter().take(10) {
            let _ = writeln!(out, "      {name}");
        }
        if called.len() > 10 {
            let _ = writeln!(out, "      ... and {} more", called.len() - 10);
        }
        let _ = writeln!(
            out,
            "  a call to one of these is treated as unknown: it may do anything,\n  \
             so findings that depend on what it does were not reported.\n  \
             `--models <dir>` describes them (docs/MODELS.md)."
        );
    }
}
