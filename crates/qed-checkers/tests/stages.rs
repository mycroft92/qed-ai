//! Staged checkers: one passes its findings to another.
//!
//! The mechanism is exercised with toy checkers, since no real refiner exists
//! yet. What these pin is the contract a real one will rely on: the order, the
//! refusal to run a refiner without its upstream, what a refiner is handed,
//! and that the finding remembers who stood behind it.

use qed_checkers::{Checker, Registered, REGISTRY, run_stages, stage_order};
use qed_ir::{Loc, Procdesc};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness, Verdict};
use qed_summaries::SummaryStore;

const CANDIDATE: IssueType = IssueType {
    id: "candidate",
    severity: Severity::P2,
    category: "test",
    summary: "a candidate",
    default_on: true,
};

fn candidate(checker: &'static str, procedure: &Procdesc, line: u32) -> Issue {
    let mut loc = Loc::default();
    loc.line = line;
    Issue::new(
        checker,
        CANDIDATE,
        procedure.name(),
        loc,
        format!("candidate at {line}"),
        Soundness::Heuristic,
    )
}

/// Proposes a candidate on every line the procedure's first node names.
#[derive(Default)]
struct Finder;

impl Checker for Finder {
    const NAME: &'static str = "finder";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "proposes two candidates";
    const ISSUE_TYPES: &'static [IssueType] = &[CANDIDATE];
    fn analyze(&self, proc: &Procdesc, _: &SummaryStore, log: &mut IssueLog) {
        log.report(candidate("finder", proc, 1));
        log.report(candidate("finder", proc, 2));
    }
}

/// Confirms the first candidate, refutes the second.
#[derive(Default)]
struct Confirmer;

impl Checker for Confirmer {
    const NAME: &'static str = "confirmer";
    const SOUNDNESS: Soundness = Soundness::BoundedComplete;
    const SUMMARY: &'static str = "confirms what it can reach";
    const ISSUE_TYPES: &'static [IssueType] = &[CANDIDATE];
    const REFINES: &'static [&'static str] = &["finder"];
    fn analyze(&self, _: &Procdesc, _: &SummaryStore, _: &mut IssueLog) {
        unreachable!("a refiner is called through `refine`");
    }
    fn refine(&self, _: &Procdesc, _: &SummaryStore, upstream: Vec<Issue>, log: &mut IssueLog) {
        for issue in upstream {
            if issue.loc.line == 1 {
                log.report(issue.handed_to("confirmer", Verdict::Confirmed, "a path reaches it"));
            }
        }
    }
}

/// Uses the default `refine`: passes everything through.
#[derive(Default)]
struct Bystander;

impl Checker for Bystander {
    const NAME: &'static str = "bystander";
    const SOUNDNESS: Soundness = Soundness::Heuristic;
    const SUMMARY: &'static str = "refines nothing itself";
    const ISSUE_TYPES: &'static [IssueType] = &[CANDIDATE];
    const REFINES: &'static [&'static str] = &["finder"];
    fn analyze(&self, _: &Procdesc, _: &SummaryStore, _: &mut IssueLog) {}
}

static FINDER: Registered = Registered::of::<Finder>();
static CONFIRMER: Registered = Registered::of::<Confirmer>();
static BYSTANDER: Registered = Registered::of::<Bystander>();

fn proc() -> Procdesc {
    let module = qed_textual::parse_module(
        ".language = c\ndefine f() : void !1:1 {\n  #entry [start]:\n    ret\n}\n",
    )
    .expect("parses");
    module.procedures.into_iter().next().expect("one procedure")
}

fn names(stages: &[&Registered]) -> Vec<&'static str> {
    stages.iter().map(|s| s.name).collect()
}

#[test]
fn a_refiner_is_ordered_after_what_it_refines() {
    let ordered = stage_order(vec![&CONFIRMER, &FINDER]).expect("orders");
    assert_eq!(names(&ordered), ["finder", "confirmer"]);
    // Checkers with no dependency between them keep the order they were given.
    let ordered = stage_order(vec![&FINDER, &BYSTANDER, &CONFIRMER]).expect("orders");
    assert_eq!(names(&ordered), ["finder", "bystander", "confirmer"]);
}

#[test]
fn a_refiner_without_its_upstream_is_refused() {
    let Err(err) = stage_order(vec![&CONFIRMER]) else {
        panic!("a refiner with no upstream must be refused");
    };
    assert!(err.contains("finder") && err.contains("confirmer"), "{err}");
}

#[test]
fn only_what_the_last_stage_stands_behind_is_reported() {
    let proc = proc();
    let mut log = IssueLog::new();
    run_stages(&[&FINDER, &CONFIRMER], &proc, &SummaryStore::new(), &mut log);

    let issues = log.issues();
    assert_eq!(issues.len(), 1, "the refuted candidate is gone: {issues:?}");
    let issue = issues[0];
    assert_eq!(issue.loc.line, 1);
    assert_eq!(issue.checker, "confirmer");
    let chain: Vec<_> = issue.stages.iter().map(|s| (s.checker, s.verdict)).collect();
    assert_eq!(
        chain,
        [("finder", Verdict::Proposed), ("confirmer", Verdict::Confirmed)]
    );
}

#[test]
fn a_refiner_that_does_nothing_passes_its_upstream_through() {
    let proc = proc();
    let mut log = IssueLog::new();
    run_stages(&[&FINDER, &BYSTANDER], &proc, &SummaryStore::new(), &mut log);
    assert_eq!(log.len(), 2);
    assert!(log.issues().iter().all(|i| i.checker == "finder" && i.stages.is_empty()));
}

#[test]
fn a_finding_nobody_refined_carries_no_stage_list() {
    let proc = proc();
    let mut log = IssueLog::new();
    run_stages(&[&FINDER], &proc, &SummaryStore::new(), &mut log);
    let json = serde_json::to_value(log.issues()[0]).expect("serializes");
    assert!(json.get("stages").is_none(), "{json}");
}

#[test]
fn the_registry_lists_every_refiner_after_its_upstream() {
    for (index, checker) in REGISTRY.iter().enumerate() {
        for needed in checker.refines {
            let at = REGISTRY.iter().position(|c| c.name == *needed);
            assert!(
                at.is_some_and(|at| at < index),
                "`{}` refines `{needed}`, which must be registered before it",
                checker.name
            );
        }
    }
}
