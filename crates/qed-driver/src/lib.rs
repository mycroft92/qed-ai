//! Deciding what to analyze, in what order, and on how many threads.
//!
//! ```text
//!   modules ──► CallGraph ──► Condensation ──► Schedule ──► run
//!                (edges)        (Tarjan)        (waves)    (rayon)
//! ```
//!
//! Four steps, each one testable on its own:
//!
//! 1. [`CallGraph`] — who calls whom, with unresolved calls recorded rather
//!    than dropped.
//! 2. [`Condensation`] — Tarjan's SCCs, which collapse mutual recursion to a
//!    single vertex and leave a DAG. Emitted callees-first.
//! 3. [`Schedule`] — the DAG levelled into waves of independent components.
//! 4. [`run`] — the waves executed, `rayon` across each one.
//!
//! # The recursion policy, decided up front
//!
//! CLAUDE.md fixes this rather than leaving it to be discovered:
//!
//! - A singleton component that does not call itself is analyzed **once**.
//! - A recursive component — several members, or one that calls itself — is
//!   **iterated to a fixpoint over the summary domain**, bounded by
//!   [`Config::max_rounds`].
//!
//! Iteration stops when a round writes no summaries, which
//! [`SummaryStore::generation`] reports directly. A checker that produces no
//! summary therefore converges after one round, which is correct: an
//! intraprocedural analysis has nothing to learn from a second look.
//!
//! # What "parallel" costs
//!
//! Each worker gets its own [`IssueLog`] and merges at the end of the wave.
//! That keeps the report path lock-free, and merging preserves deduplication.
//! The summary store is shared and sharded, so concurrent readers of different
//! callees do not contend.
//!
//! Findings are **sorted before reporting**, so output does not depend on
//! which thread finished first. A parallel analyzer whose report reorders
//! between runs cannot be diffed in CI, which makes it useless there.

pub mod callgraph;
pub mod incremental;
pub mod scc;
pub mod schedule;

pub use callgraph::{CallGraph, CallSite, NodeIndex};
pub use scc::{Component, Condensation};
pub use schedule::Schedule;
pub use incremental::{IncrementalOutcome, Persistence};

use qed_ir::{Module, Procdesc, Procname};
use qed_report::IssueLog;
use qed_summaries::SummaryStore;
use rayon::prelude::*;
use std::collections::HashMap;
use tracing::{debug, info, info_span, warn};

/// Knobs on scheduling.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    /// How many times to re-analyze a recursive component before giving up on
    /// it stabilizing.
    ///
    /// A safety valve, not a tuning parameter: a summary domain with a correct
    /// `widen` converges in a few rounds. Hitting this means the domain does
    /// not force termination, and the result is reported as non-convergent
    /// rather than silently trusted.
    pub max_rounds: u32,

    /// Analyze components within a wave in parallel.
    ///
    /// Turning it off makes runs deterministic in *execution* as well as in
    /// output, which is occasionally what a debugging session needs.
    pub parallel: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            max_rounds: 16,
            parallel: true,
        }
    }
}

/// What one procedure's analysis needs, and where it puts what it learns.
pub struct AnalysisCtx<'a> {
    pub proc: &'a Procdesc,
    pub summaries: &'a SummaryStore,
    /// Whether this procedure calls something the graph could not resolve. A
    /// checker producing a summary must account for an unknown callee or
    /// declare its finding degraded.
    pub has_unresolved_calls: bool,
    /// Which round of a recursive component's iteration this is. Zero for a
    /// non-recursive component.
    pub round: u32,
    /// Whether this procedure's own body came from a model. Findings inside a
    /// model are noise — nobody wants a dead-store report in a stub.
    pub is_model: bool,
    /// Statically known callees described by a model rather than by source.
    /// A finding here rests on those.
    pub modelled_callees: Vec<Procname>,
}

/// The outcome of a run.
#[derive(Debug, Default)]
pub struct Outcome {
    pub log: IssueLog,
    /// Components that hit `max_rounds` without stabilizing. Non-empty means
    /// some summaries are guesses.
    pub non_convergent: Vec<Procname>,
    pub procedures_analyzed: usize,
    pub waves: usize,
    pub max_parallelism: usize,
}

impl Outcome {
    pub fn converged(&self) -> bool {
        self.non_convergent.is_empty()
    }
}

/// Analyze every defined procedure in `modules`, callees first.
///
/// `analyze` is called once per procedure per round. It is `Send + Sync`
/// because rayon runs it on several threads at once.
pub fn run<F>(modules: &[&Module], summaries: &SummaryStore, config: Config, analyze: F) -> Outcome
where
    F: Fn(&AnalysisCtx<'_>, &mut IssueLog) + Send + Sync,
{
    run_with_models(modules, &[], summaries, config, analyze)
}

/// As [`run`], with a set of model units.
///
/// Models are ordinary compile units with one difference in precedence: a
/// procedure the program defines for itself always wins. See
/// [`docs/MODELS.md`](../../../docs/MODELS.md) §4.
pub fn run_with_models<F>(
    modules: &[&Module],
    models: &[&Module],
    summaries: &SummaryStore,
    config: Config,
    analyze: F,
) -> Outcome
where
    F: Fn(&AnalysisCtx<'_>, &mut IssueLog) + Send + Sync,
{
    let span = info_span!("driver", modules = modules.len(), models = models.len());
    let _entered = span.enter();

    let graph =
        CallGraph::build_with_models(modules.iter().copied(), models.iter().copied());
    graph.report_gaps();
    let condensation = Condensation::of(&graph);
    let schedule = Schedule::of(&condensation);

    // One lookup table from name to body, so a worker never scans modules.
    // The program's own bodies first; a model only supplies one the program did
    // not define, which is the precedence rule made concrete.
    let mut bodies: HashMap<Procname, &Procdesc> = modules
        .iter()
        .flat_map(|module| module.procedures.iter())
        .filter(|proc| proc.attrs.is_defined)
        .map(|proc| (proc.name(), proc))
        .collect();
    for proc in models
        .iter()
        .flat_map(|module| module.procedures.iter())
        .filter(|proc| proc.attrs.is_defined)
    {
        bodies.entry(proc.name()).or_insert(proc);
    }

    info!(
        procedures = bodies.len(),
        components = condensation.len(),
        waves = schedule.len(),
        max_parallelism = schedule.max_parallelism(),
        parallel = config.parallel,
        "scheduled"
    );

    let mut outcome = Outcome {
        waves: schedule.len(),
        max_parallelism: schedule.max_parallelism(),
        ..Outcome::default()
    };

    for (index, wave) in schedule.waves().iter().enumerate() {
        let span = info_span!("wave", index, components = wave.len());
        let _entered = span.enter();

        let work = |component: &usize| -> WaveResult {
            analyze_component(
                &graph,
                &condensation,
                &bodies,
                summaries,
                config,
                &analyze,
                *component,
            )
        };

        // Each component produces its own log; merging afterwards keeps the
        // shared report path out of the parallel section entirely.
        let results: Vec<WaveResult> = if config.parallel {
            wave.par_iter().map(work).collect()
        } else {
            wave.iter().map(work).collect()
        };

        for result in results {
            outcome.log.merge(result.log);
            outcome.procedures_analyzed += result.analyzed;
            outcome.non_convergent.extend(result.non_convergent);
        }
    }

    if !outcome.converged() {
        warn!(
            components = outcome.non_convergent.len(),
            "some recursive components did not stabilize; their summaries are guesses"
        );
    }
    info!(
        analyzed = outcome.procedures_analyzed,
        findings = outcome.log.len(),
        "finished"
    );
    outcome
}

struct WaveResult {
    log: IssueLog,
    analyzed: usize,
    non_convergent: Vec<Procname>,
}

fn analyze_component<F>(
    graph: &CallGraph,
    condensation: &Condensation,
    bodies: &HashMap<Procname, &Procdesc>,
    summaries: &SummaryStore,
    config: Config,
    analyze: &F,
    component: usize,
) -> WaveResult
where
    F: Fn(&AnalysisCtx<'_>, &mut IssueLog) + Send + Sync,
{
    let members = &condensation.components()[component];
    let mut log = IssueLog::new();
    let mut analyzed = 0;
    let mut non_convergent = Vec::new();

    let rounds = if members.recursive {
        config.max_rounds
    } else {
        1
    };

    for round in 0..rounds {
        let before = summaries.generation();
        // Findings from a discarded round must not reach the report, so each
        // round collects into its own log and only the last one is kept.
        let mut round_log = IssueLog::new();
        let mut round_analyzed = 0;

        for member in &members.members {
            let name = graph.name(*member);
            let Some(proc) = bodies.get(&name) else {
                // Declared but not defined: something calls it, nothing here
                // can analyze it.
                continue;
            };
            let ctx = AnalysisCtx {
                proc,
                summaries,
                has_unresolved_calls: graph.has_unresolved_calls(*member),
                round,
                is_model: graph.is_modelled(*member),
                modelled_callees: graph.modelled_callees(*member),
            };
            analyze(&ctx, &mut round_log);
            round_analyzed += 1;
        }

        log = round_log;
        analyzed = round_analyzed;

        // Nothing was written, so another round would do the same work and
        // reach the same answer.
        if summaries.generation() == before {
            if round > 0 {
                debug!(component, rounds = round + 1, "recursive component stabilized");
            }
            return WaveResult {
                log,
                analyzed,
                non_convergent,
            };
        }
    }

    if members.recursive {
        warn!(
            component,
            members = members.members.len(),
            max_rounds = config.max_rounds,
            "recursive component hit max_rounds without stabilizing"
        );
        non_convergent.extend(members.members.iter().map(|m| graph.name(*m)));
    }

    WaveResult {
        log,
        analyzed,
        non_convergent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn program(edges: &[(&str, &[&str])]) -> String {
        let mut out = String::from(".language = c\n");
        for (from, tos) in edges {
            out.push_str(&format!("define {from}() : void !1:1 {{\n  #entry [start]:\n"));
            for to in *tos {
                out.push_str(&format!("    call {to}() : void !2:5\n"));
            }
            out.push_str("    ret\n}\n");
        }
        out
    }

    /// Run and record the order procedures were analyzed in.
    fn order_of(source: &str, config: Config) -> (Vec<String>, Outcome) {
        let module = qed_textual::parse_module(source).expect("test IR should parse");
        let seen = Mutex::new(Vec::new());
        let summaries = SummaryStore::new();

        let outcome = run(&[&module], &summaries, config, |ctx, _log| {
            seen.lock().unwrap().push(ctx.proc.name().to_string());
        });
        (seen.into_inner().unwrap(), outcome)
    }

    #[test]
    fn callees_are_analyzed_before_callers() {
        let (order, outcome) = order_of(
            &program(&[("a", &["b"]), ("b", &["c"]), ("c", &[])]),
            Config {
                parallel: false,
                ..Config::default()
            },
        );
        assert_eq!(order, ["c", "b", "a"]);
        assert_eq!(outcome.procedures_analyzed, 3);
        assert!(outcome.converged());
    }

    #[test]
    fn every_defined_procedure_is_analyzed_once() {
        let (order, _) = order_of(
            &program(&[
                ("main", &["a", "b"]),
                ("a", &["shared"]),
                ("b", &["shared"]),
                ("shared", &[]),
            ]),
            Config {
                parallel: false,
                ..Config::default()
            },
        );
        assert_eq!(order.len(), 4, "no procedure analyzed twice: {order:?}");
        // `shared` is a dependency of both `a` and `b`, so it must come first.
        assert_eq!(order[0], "shared");
        assert_eq!(order[3], "main");
    }

    #[test]
    fn parallel_and_sequential_analyze_the_same_set() {
        let source = program(&[
            ("main", &["a", "b", "c"]),
            ("a", &[]),
            ("b", &[]),
            ("c", &[]),
        ]);
        let (mut sequential, _) = order_of(
            &source,
            Config {
                parallel: false,
                ..Config::default()
            },
        );
        let (mut parallel, _) = order_of(&source, Config::default());

        sequential.sort();
        parallel.sort();
        assert_eq!(sequential, parallel);
    }

    #[test]
    fn a_recursive_component_stops_when_nothing_changes() {
        // No summaries are written, so the first round settles it. Without the
        // generation check this would run `max_rounds` times.
        let (order, outcome) = order_of(
            &program(&[("a", &["b"]), ("b", &["a"])]),
            Config {
                parallel: false,
                max_rounds: 16,
            },
        );
        assert_eq!(order.len(), 2, "one round only: {order:?}");
        assert!(outcome.converged());
    }

    #[test]
    fn an_undefined_callee_is_skipped_not_fatal() {
        let source = r#"
.language = c
declare malloc(&p0 : u64) : *void !1:1
define f() : *void !2:1 {
  #entry [start]:
    %n0 = call malloc(8 : u64) : *void !3:5
    ret %n0
}
"#;
        let (order, outcome) = order_of(
            source,
            Config {
                parallel: false,
                ..Config::default()
            },
        );
        assert_eq!(order, ["f"], "malloc has no body to analyze");
        assert!(outcome.converged());
    }

    #[test]
    fn unresolved_calls_reach_the_context() {
        let source = r#"
.language = c
define f(&p : *void) : void !1:1 {
  #entry [start]:
    %n0 = load &p : *void !2:5
    call [indirect] %n0() : void !2:5
    ret
}
"#;
        let module = qed_textual::parse_module(source).unwrap();
        let summaries = SummaryStore::new();
        let flagged = Mutex::new(false);

        run(
            &[&module],
            &summaries,
            Config {
                parallel: false,
                ..Config::default()
            },
            |ctx, _log| {
                if ctx.has_unresolved_calls {
                    *flagged.lock().unwrap() = true;
                }
            },
        );
        assert!(
            flagged.into_inner().unwrap(),
            "a checker must be able to see that a callee was unknown"
        );
    }
}
