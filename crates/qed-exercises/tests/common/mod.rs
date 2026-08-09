//! Shared harness. Every exercise's tests use these two helpers.

#![allow(dead_code)]

use qed_checkers::Checker;
use qed_report::IssueLog;
use qed_summaries::SummaryStore;

/// Run `C` over every defined procedure in `source` and return the reported
/// `(procedure, line)` pairs, sorted.
pub fn findings<C: Checker + Default>(source: &str) -> Vec<(String, u32)> {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    let errors: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(
        errors.is_empty(),
        "the test IR is ill-formed, which is a bug in the test:\n  {}",
        errors.join("\n  ")
    );

    let summaries = SummaryStore::new();
    let mut log = IssueLog::new();
    for proc in &module.procedures {
        if proc.attrs.is_defined {
            C::default().analyze(proc, &summaries, &mut log);
        }
    }
    let mut out: Vec<(String, u32)> = log
        .issues()
        .iter()
        .map(|issue| (issue.procedure.to_string(), issue.loc.line))
        .collect();
    out.sort();
    out
}

/// Assert nothing was reported, printing what was if something is.
pub fn quiet<C: Checker + Default>(source: &str) {
    let found = findings::<C>(source);
    assert!(
        found.is_empty(),
        "expected no findings, got {found:?}\n\
         A checker is only useful if it is quiet on correct code."
    );
}

/// Assert exactly these procedures reported, ignoring lines.
pub fn reported<C: Checker + Default>(source: &str, expected: &[&str]) {
    let found = findings::<C>(source);
    let mut names: Vec<String> = found.iter().map(|(name, _)| name.clone()).collect();
    names.dedup();
    let want: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
    assert_eq!(names, want, "\nreported: {found:?}");
}
