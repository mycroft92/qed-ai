//! Rendering findings.
//!
//! Text for humans, JSON for machines, SARIF for CI and IDEs.
//!
//! The JSON was laid out against SARIF's expectations from the start — a run
//! with tool metadata, results with locations and code-flow steps — so the
//! SARIF renderer at the bottom of this file is a mapping rather than a
//! redesign. It was written last on purpose: its shape is decided by what a
//! finding actually carries, and that was only settled once checkers existed
//! to carry things.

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

        if issue.stages.len() > 1 {
            let _ = writeln!(out, "\n    passed through:");
            for stage in &issue.stages {
                let _ = writeln!(out, "      - {} ({:?}): {}", stage.checker, stage.verdict, stage.note);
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

    // -- SARIF ------------------------------------------------------------
    //
    // Parsed back as JSON rather than matched as text: SARIF is read by tools,
    // and a test that greps for substrings passes on output no consumer can
    // load.

    fn parsed_sarif(log: &IssueLog) -> serde_json::Value {
        serde_json::from_str(&sarif(log, &tool())).expect("SARIF must be valid JSON")
    }

    #[test]
    fn sarif_has_the_envelope_consumers_dispatch_on() {
        let value = parsed_sarif(&sample());
        assert_eq!(value["version"], "2.1.0");
        assert!(value["$schema"].as_str().unwrap().contains("sarif-2.1.0"));
        assert_eq!(value["runs"][0]["tool"]["driver"]["name"], "qed");
        assert_eq!(value["runs"][0]["results"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_result_points_at_a_rule_by_id_and_index() {
        // `ruleIndex` is an index into `driver.rules`, and a wrong one makes a
        // viewer show the wrong rule rather than fail — so it is worth
        // asserting they agree.
        let value = parsed_sarif(&sample());
        let result = &value["runs"][0]["results"][0];
        let index = result["ruleIndex"].as_u64().unwrap() as usize;
        let rules = value["runs"][0]["tool"]["driver"]["rules"].as_array().unwrap();
        assert_eq!(result["ruleId"], "dead-store");
        assert_eq!(rules[index]["id"], "dead-store");
    }

    #[test]
    fn severity_becomes_a_level_and_soundness_does_not() {
        // SARIF has one axis where QED has two. Severity is how bad, which is
        // what `level` means; soundness is how sure, which SARIF cannot say —
        // so it goes to properties rather than being flattened into `level`
        // and silently losing the distinction the report sorts on.
        let value = parsed_sarif(&sample());
        let result = &value["runs"][0]["results"][0];
        assert_eq!(result["level"], "error"); // P1
        assert_eq!(result["properties"]["soundness"], "sound");
    }

    #[test]
    fn the_fingerprint_is_the_finding_id() {
        // Which deliberately excludes the line number, so a finding survives
        // the code above it moving. That is exactly what a partial fingerprint
        // is for, and it is why this is not just the location hashed.
        let log = sample();
        let expected = log.issues()[0].id();
        let value = parsed_sarif(&log);
        assert_eq!(
            value["runs"][0]["results"][0]["partialFingerprints"]["qedFindingId/v1"],
            serde_json::Value::String(expected)
        );
    }

    #[test]
    fn an_unchecked_allocation_leads_to_its_dereference_not_its_report() {
        const T: IssueType = IssueType {
            id: "unchecked-allocation",
            ..TYPE
        };
        let procedure = Procname::simple(Symbol::from("f"));
        let file = Symbol::from("a.c");
        let (alloc, pass, deref) = (Loc::new(file, 2, 5), Loc::new(file, 9, 3), Loc::new(file, 40, 8));
        let mut log = IssueLog::new();
        log.report(
            Issue::new("heap", T, procedure, pass, "passes a null on", Soundness::BoundedComplete)
                .with_trace(vec![
                    TraceStep::new(alloc, procedure, "can fail"),
                    TraceStep::new(pass, procedure, "passed on"),
                    TraceStep::new(deref, procedure, "dereferenced"),
                ]),
        );
        let value = parsed_sarif(&log);
        let lead = &value["runs"][0]["results"][0]["properties"]["lead"];
        assert_eq!(lead["class"], "null-dereference");
        assert_eq!(lead["sink"]["line"], 40);
        assert_eq!(lead["sink"]["column"], 8);
        assert_eq!(lead["source"]["line"], 2);
    }

    #[test]
    fn a_class_no_verifier_can_assert_has_no_lead() {
        let value = parsed_sarif(&sample());
        assert!(value["runs"][0]["results"][0]["properties"]["lead"].is_null());
    }

    #[test]
    fn a_trace_becomes_a_code_flow() {
        let value = parsed_sarif(&sample());
        let step = &value["runs"][0]["results"][0]["codeFlows"][0]["threadFlows"][0]["locations"][0];
        assert_eq!(step["location"]["message"]["text"], "assigned here");
        assert_eq!(
            step["location"]["physicalLocation"]["region"]["startLine"],
            4
        );
    }

    #[test]
    fn an_off_by_default_rule_says_so_in_its_configuration() {
        // So a viewer showing "all rules" agrees with what a default run
        // reports. Without it, `default_on` would be a fact the tool knows and
        // never tells anyone downstream.
        const OFF: IssueType = IssueType {
            id: "maybe-dead-store",
            severity: Severity::P3,
            category: "correctness",
            summary: "maybe",
            default_on: false,
        };
        let mut log = IssueLog::new();
        log.report(Issue::new(
            "liveness",
            OFF,
            Procname::simple(Symbol::from("f")),
            Loc::new(Symbol::from("a.c"), 1, 1),
            "maybe",
            Soundness::Heuristic,
        ));
        let value = parsed_sarif(&log);
        let rule = &value["runs"][0]["tool"]["driver"]["rules"][0];
        assert_eq!(rule["defaultConfiguration"]["enabled"], false);
        assert_eq!(rule["defaultConfiguration"]["level"], "note");
    }

    #[test]
    fn an_empty_run_is_still_a_valid_log() {
        // CI uploads the file whether or not anything was found, and a
        // consumer that cannot parse the clean case fails on the good day.
        let value = parsed_sarif(&IssueLog::new());
        assert_eq!(value["runs"][0]["results"].as_array().unwrap().len(), 0);
        assert_eq!(value["runs"][0]["invocations"][0]["executionSuccessful"], true);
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

// --------------------------------------------------------------------- SARIF

/// SARIF 2.1.0, for CI annotations and IDE problem panes.
///
/// # Why a hand-written serializer
///
/// SARIF is a large specification and QED emits a small, fixed corner of it.
/// A crate that models the whole schema would be a dependency, a version to
/// track, and a layer between a finding and what a reader sees in GitHub — for
/// the sake of fields nothing here produces. What is emitted is the subset
/// consumers actually read, and each choice below is a decision rather than a
/// default.
///
/// # The mapping, and why each way round
///
/// | QED | SARIF | |
/// |---|---|---|
/// | `Severity::P1/P2/P3` | `level: error/warning/note` | severity is *how bad*, and SARIF's level is the same axis |
/// | `Soundness` | `properties.soundness` | SARIF has no notion of confidence, and flattening it into `level` would lose the distinction the report sorts on |
/// | `IssueType::default_on` | `defaultConfiguration.enabled` | so a viewer showing "all rules" agrees with what a default run reports |
/// | `Issue::id()` | `partialFingerprints` | it deliberately excludes the line, so a finding survives the code above it moving — which is exactly what a fingerprint is for |
/// | `TraceStep`s | `codeFlows[0].threadFlows[0].locations` | the shape GitHub and VS Code render as a walkable path |
/// | the assertion a verifier could decide | `properties.lead` | `class` and `sink`, because a finding's primary location is where it is reported and the violated instruction can be elsewhere |
/// | `Approximation`s | `properties.approximations` | where the analysis gave up precision; nothing standard carries it, and dropping it would lose the field a wrong verdict is diagnosed from |
///
/// Locations are absolute `file:` URIs. A relative URI in SARIF is resolved
/// against `originalUriBaseIds`, which means agreeing with whatever CI thinks
/// the checkout root is; absolute is unambiguous, and the consumers that
/// rewrite paths do it either way.
pub fn sarif(log: &IssueLog, tool: &ToolInfo) -> String {
    sarif_with_source(log, tool, &mut SourceMap::new())
}

/// As [`sarif`], with each finding's source line as its region snippet.
pub fn sarif_with_source(log: &IssueLog, tool: &ToolInfo, sources: &mut SourceMap) -> String {
    let issues = log.issues();

    // Every rule referenced, in first-appearance order, so `ruleIndex` is
    // stable for a given report.
    let mut rules: Vec<&crate::IssueType> = Vec::new();
    for issue in &issues {
        if !rules.iter().any(|rule| rule.id == issue.issue_type.id) {
            rules.push(&issue.issue_type);
        }
    }

    let results: Vec<SarifResult> = issues
        .iter()
        .map(|issue| SarifResult {
            rule_id: issue.issue_type.id,
            rule_index: rules
                .iter()
                .position(|rule| rule.id == issue.issue_type.id)
                .unwrap_or(0),
            level: level_of(issue.issue_type.severity),
            message: SarifMessage {
                text: issue.message.clone(),
            },
            locations: vec![sarif_location(&issue.loc, sources)],
            partial_fingerprints: [("qedFindingId/v1".to_string(), issue.id())]
                .into_iter()
                .collect(),
            code_flows: code_flows(issue, sources),
            properties: SarifResultProperties {
                checker: issue.checker,
                procedure: issue.procedure.to_string(),
                soundness: issue.soundness.to_string(),
                category: issue.issue_type.category,
                artifacts: issue.artifacts.clone(),
                approximations: issue
                    .approximations
                    .iter()
                    .map(|approximation| {
                        serde_json::to_value(approximation).unwrap_or(serde_json::Value::Null)
                    })
                    .collect(),
                stages: issue
                    .stages
                    .iter()
                    .map(|stage| serde_json::to_value(stage).unwrap_or(serde_json::Value::Null))
                    .collect(),
                lead: lead_of(issue),
            },
        })
        .collect();

    let report = SarifLog {
        schema: "https://json.schemastore.org/sarif-2.1.0.json",
        version: "2.1.0",
        runs: vec![SarifRun {
            tool: SarifTool {
                driver: SarifDriver {
                    name: tool.name,
                    version: tool.version,
                    semantic_version: tool.version,
                    information_uri: "https://github.com/qed-analysis/qed",
                    rules: rules
                        .iter()
                        .map(|rule| SarifRule {
                            id: rule.id,
                            name: rule.id,
                            short_description: SarifMessage {
                                text: rule.summary.to_string(),
                            },
                            default_configuration: SarifConfiguration {
                                enabled: rule.default_on,
                                level: level_of(rule.severity),
                            },
                            properties: SarifRuleProperties {
                                category: rule.category,
                                // GitHub's code-scanning UI groups and filters
                                // on `tags`, so the category is repeated there
                                // rather than only in a place nothing reads.
                                tags: vec![rule.category],
                                severity: rule.severity.to_string(),
                            },
                        })
                        .collect(),
                },
            },
            // The commit the analyzer was built from, and whether its tree was
            // dirty. A finding that cannot be tied to a build cannot be
            // reproduced, and SARIF has nowhere standard to say it.
            invocations: vec![SarifInvocation {
                execution_successful: true,
                properties: SarifInvocationProperties {
                    commit: tool.commit,
                    dirty: tool.dirty,
                    coverage: log.coverage(),
                    deduplicated: log.deduplicated(),
                },
            }],
            results,
        }],
    };

    serde_json::to_string_pretty(&report)
        .unwrap_or_else(|error| format!("{{\"error\": \"could not serialize report: {error}\"}}"))
}

/// P1 blocks, P2 is worth fixing, P3 is worth knowing. SARIF's three levels
/// carry the same three meanings to every consumer that reads them.
fn level_of(severity: crate::Severity) -> &'static str {
    match severity {
        crate::Severity::P1 => "error",
        crate::Severity::P2 => "warning",
        crate::Severity::P3 => "note",
    }
}

fn sarif_location(loc: &qed_ir::Loc, sources: &mut SourceMap) -> SarifLocation {
    SarifLocation {
        physical_location: SarifPhysicalLocation {
            artifact_location: SarifArtifactLocation {
                uri: uri_of(loc),
            },
            region: SarifRegion {
                // SARIF counts from 1, as the IR does. A zero would be invalid
                // rather than merely odd, so an unknown location is clamped.
                start_line: loc.line.max(1),
                start_column: loc.col.max(1),
                snippet: sources
                    .line(loc)
                    .map(|line| SarifMessage {
                        text: line.trim_end().to_string(),
                    }),
            },
        },
    }
}

fn uri_of(loc: &qed_ir::Loc) -> String {
    match loc.file {
        Some(file) => {
            let path = file.to_string();
            if path.starts_with('/') {
                format!("file://{path}")
            } else {
                path
            }
        }
        // A finding with no file is still worth emitting — it names a
        // procedure — but it cannot claim to be about a file that exists.
        None => "unknown".to_string(),
    }
}

/// The trace, as the one code flow SARIF renderers walk.
/// The assertion a finding asks a verifier to decide, or `None` for a class no
/// verifier has an assertion form for.
///
/// A finding's primary location is where QED *reports* it, which is not always
/// where the property is violated: `unchecked-allocation` is reported at the
/// call that passes a possibly-null pointer on, and the dereference is several
/// frames down, in the last step of the trace. A consumer that asserts at the
/// primary location checks the wrong instruction. The `lead` names the sink
/// explicitly so nothing has to guess it from the trace.
///
/// `class` is a stable vocabulary of properties (`null-dereference`,
/// `divide-by-zero`), not QED's issue ids: several issue types can be one
/// property, and the ids are free to change.
fn lead_of(issue: &Issue) -> Option<SarifLead> {
    let (class, sink, source) = match issue.issue_type.id {
        // The sink is the division itself, which is where it is reported.
        "divide-by-zero" | "maybe-divide-by-zero" => ("divide-by-zero", issue.loc, None),
        // Reported at the dereference.
        "null-dereference" => ("null-dereference", issue.loc, None),
        // Reported where the pointer is passed on; the dereference ends the
        // trace and the allocation that can fail begins it.
        "unchecked-allocation" => {
            let sink = issue.trace.last()?.loc;
            ("null-dereference", sink, issue.trace.first().map(|s| s.loc))
        }
        _ => return None,
    };
    let site = |loc: qed_ir::Loc| SarifLeadSite {
        uri: uri_of(&loc),
        line: loc.line.max(1),
        column: loc.col.max(1),
    };
    Some(SarifLead {
        class,
        sink: site(sink),
        source: source.map(site),
    })
}

fn code_flows(issue: &Issue, sources: &mut SourceMap) -> Vec<SarifCodeFlow> {
    if issue.trace.is_empty() {
        return Vec::new();
    }
    let locations = issue
        .trace
        .iter()
        .map(|step| SarifThreadFlowLocation {
            location: SarifLocationWithMessage {
                physical_location: sarif_location(&step.loc, sources).physical_location,
                message: SarifMessage {
                    text: step.message.clone(),
                },
            },
            nesting_level: step.depth,
        })
        .collect();
    vec![SarifCodeFlow {
        thread_flows: vec![SarifThreadFlow { locations }],
    }]
}

// The wire types. Field names are SARIF's, so they are renamed rather than
// spelled in camelCase here.

#[derive(Serialize)]
struct SarifLog<'a> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    version: &'static str,
    runs: Vec<SarifRun<'a>>,
}

#[derive(Serialize)]
struct SarifRun<'a> {
    tool: SarifTool,
    invocations: Vec<SarifInvocation<'a>>,
    results: Vec<SarifResult>,
}

#[derive(Serialize)]
struct SarifTool {
    driver: SarifDriver,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifDriver {
    name: &'static str,
    version: &'static str,
    semantic_version: &'static str,
    information_uri: &'static str,
    rules: Vec<SarifRule>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRule {
    id: &'static str,
    name: &'static str,
    short_description: SarifMessage,
    default_configuration: SarifConfiguration,
    properties: SarifRuleProperties,
}

#[derive(Serialize)]
struct SarifConfiguration {
    enabled: bool,
    level: &'static str,
}

#[derive(Serialize)]
struct SarifRuleProperties {
    category: &'static str,
    tags: Vec<&'static str>,
    severity: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifInvocation<'a> {
    execution_successful: bool,
    properties: SarifInvocationProperties<'a>,
}

#[derive(Serialize)]
struct SarifInvocationProperties<'a> {
    commit: &'static str,
    dirty: bool,
    coverage: &'a crate::Coverage,
    deduplicated: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResult {
    rule_id: &'static str,
    rule_index: usize,
    level: &'static str,
    message: SarifMessage,
    locations: Vec<SarifLocation>,
    partial_fingerprints: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    code_flows: Vec<SarifCodeFlow>,
    properties: SarifResultProperties,
}

#[derive(Serialize)]
struct SarifResultProperties {
    checker: &'static str,
    procedure: String,
    soundness: String,
    category: &'static str,
    artifacts: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    approximations: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stages: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lead: Option<SarifLead>,
}

#[derive(Serialize)]
struct SarifLead {
    class: &'static str,
    sink: SarifLeadSite,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<SarifLeadSite>,
}

#[derive(Serialize)]
struct SarifLeadSite {
    uri: String,
    line: u32,
    column: u32,
}

#[derive(Serialize)]
struct SarifMessage {
    text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLocation {
    physical_location: SarifPhysicalLocation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLocationWithMessage {
    physical_location: SarifPhysicalLocation,
    message: SarifMessage,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPhysicalLocation {
    artifact_location: SarifArtifactLocation,
    region: SarifRegion,
}

#[derive(Serialize)]
struct SarifArtifactLocation {
    uri: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRegion {
    start_line: u32,
    start_column: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<SarifMessage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifCodeFlow {
    thread_flows: Vec<SarifThreadFlow>,
}

#[derive(Serialize)]
struct SarifThreadFlow {
    locations: Vec<SarifThreadFlowLocation>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifThreadFlowLocation {
    location: SarifLocationWithMessage,
    nesting_level: u32,
}
