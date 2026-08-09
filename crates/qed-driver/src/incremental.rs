//! Analyzing only what a change can have affected.
//!
//! The full run analyzes everything bottom-up. This one starts from the
//! procedures whose IR actually changed and walks **up** the call graph,
//! stopping the moment a recomputed summary comes out the same as the cached
//! one.
//!
//! ```text
//!   1. hash every procedure
//!   2. dirty := those whose SEMANTIC hash moved, plus those never seen
//!   3. warm the rest from the cache
//!   4. walk the waves; analyze a component if any member is dirty
//!   5. when a flushed summary DIFFERS, mark that procedure's callers dirty
//!   6. report findings from what was analyzed
//! ```
//!
//! # Step 5 is the whole feature
//!
//! Without the "differs" test, every transitive caller of every touched line
//! gets re-analyzed — which for an edit to a leaf utility is the entire
//! program, and slower than a full run because of the cache traffic. With it,
//! propagation stops as soon as a summary settles, which is almost always
//! immediately: most edits do not change what a function promises its callers.
//!
//! # Why the walk needs no worklist
//!
//! Waves already run callees before callers. Marking a caller dirty while
//! processing an earlier wave therefore always marks something not yet
//! visited, so one pass over the waves suffices and there is no fixpoint to
//! iterate. Recursion is the exception, and it is already handled inside a
//! component by the round loop.
//!
//! # What is reported
//!
//! Findings from the **re-analyzed set**, not from the changed files. A change
//! in `f` can introduce a bug in its caller `g` without `g` changing a
//! character; file-scoped reporting misses exactly those, which are the ones
//! interprocedural analysis exists to find.

use crate::{AnalysisCtx, Config, Outcome};
use crate::callgraph::{CallGraph, NodeIndex};
use crate::scc::Condensation;
use crate::schedule::Schedule;
use qed_ir::{Module, Procdesc, Procname};
use qed_report::IssueLog;
use qed_summaries::{Cache, ProcId, SummaryStore, hashes};
use std::collections::{HashMap, HashSet};
use tracing::{debug, info, info_span, warn};

/// What an incremental run did, beyond the findings.
#[derive(Debug, Default)]
pub struct IncrementalOutcome {
    pub outcome: Outcome,
    /// Procedures whose IR changed since the cached run.
    pub changed: usize,
    /// Procedures re-analyzed because a callee's summary moved.
    pub affected: usize,
    /// Procedures skipped entirely, their summaries taken from the cache.
    ///
    /// Counted at the *end*, not when the cache is examined: a procedure that
    /// looked reusable and was then pulled in by a callee's changed summary
    /// was not reused, and reporting otherwise overstates what the cache saved.
    pub reused: usize,
    /// Cache entries dropped for procedures that no longer exist.
    pub evicted: usize,
}

impl IncrementalOutcome {
    pub fn analyzed(&self) -> usize {
        self.changed + self.affected
    }
}

/// Persistence hooks, supplied by the checker registry.
///
/// `qed-driver` must not depend on `qed-checkers` — that edge would invert the
/// layering and make scheduling untestable without a checker. So the two
/// operations it needs on type-erased summaries arrive as function pointers
/// the caller has already monomorphized.
#[derive(Clone, Copy)]
pub struct Persistence {
    /// Load a procedure's cached summaries into the store. Returns whether
    /// anything was loaded.
    pub warm: fn(&Cache, &SummaryStore, &ProcId, qed_summaries::Hashes) -> bool,
    /// Write a procedure's summaries through. Returns whether any **differed**
    /// from what the cache already held.
    pub flush: fn(&Cache, &SummaryStore, &ProcId) -> bool,
}

/// Analyze only what the change can have affected.
pub fn run<F>(
    modules: &[&Module],
    summaries: &SummaryStore,
    cache: &Cache,
    persistence: Persistence,
    config: Config,
    analyze: F,
) -> IncrementalOutcome
where
    F: Fn(&AnalysisCtx<'_>, &mut IssueLog) + Send + Sync,
{
    let span = info_span!("incremental", modules = modules.len());
    let _entered = span.enter();

    let graph = CallGraph::build(modules.iter().copied());
    graph.report_gaps();
    let condensation = Condensation::of(&graph);
    let schedule = Schedule::of(&condensation);

    let bodies: HashMap<Procname, &Procdesc> = modules
        .iter()
        .flat_map(|module| module.procedures.iter())
        .filter(|proc| proc.attrs.is_defined)
        .map(|proc| (proc.name(), proc))
        .collect();

    // Everything that exists now. Anything the cache knows and this does not
    // has been deleted, and its summaries must go — otherwise callers are told
    // an absent procedure is unchanged.
    let live: HashSet<ProcId> = bodies.keys().map(|name| ProcId::of(*name)).collect();
    let evicted = cache.retain(&live).unwrap_or_else(|error| {
        warn!(%error, "could not evict deleted procedures; continuing");
        0
    });

    let mut result = IncrementalOutcome {
        evicted,
        ..IncrementalOutcome::default()
    };

    // Partition into dirty and reusable, and warm the reusable ones so that a
    // dirty caller can read its clean callee's summary.
    let mut dirty: HashSet<NodeIndex> = HashSet::new();
    let mut proc_hashes: HashMap<NodeIndex, qed_summaries::Hashes> = HashMap::new();

    for node in graph.nodes() {
        let name = graph.name(node);
        let Some(proc) = bodies.get(&name) else {
            continue;
        };
        let id = ProcId::of(name);
        let hashes = hashes(proc);
        proc_hashes.insert(node, hashes);

        if cache.is_semantically_current(&id, hashes) {
            (persistence.warm)(cache, summaries, &id, hashes);
        } else {
            dirty.insert(node);
            result.changed += 1;
        }
    }

    let defined = proc_hashes.len();
    info!(
        changed = result.changed,
        reusable = defined - result.changed,
        evicted = result.evicted,
        "cache examined"
    );

    for (index, wave) in schedule.waves().iter().enumerate() {
        let span = info_span!("wave", index, components = wave.len());
        let _entered = span.enter();

        // Sequential within the incremental walk: marking callers dirty while
        // processing a wave mutates the set the rest of the wave reads. Waves
        // are already small in an incremental run, so the parallelism given up
        // is worth far less than the simplicity.
        for component in wave {
            let members = &condensation.components()[*component];
            if !members.members.iter().any(|m| dirty.contains(m)) {
                continue;
            }

            for member in &members.members {
                let name = graph.name(*member);
                let Some(proc) = bodies.get(&name) else {
                    continue;
                };
                if !dirty.contains(member) {
                    // Dragged in by a recursive component: it has to be looked
                    // at again alongside the member that did change.
                    result.affected += 1;
                }

                let ctx = AnalysisCtx {
                    proc,
                    summaries,
                    has_unresolved_calls: graph.has_unresolved_calls(*member),
                    round: 0,
                    is_model: graph.is_modelled(*member),
                    modelled_callees: graph.modelled_callees(*member),
                };
                analyze(&ctx, &mut result.outcome.log);
                result.outcome.procedures_analyzed += 1;

                let id = ProcId::of(name);
                let changed = (persistence.flush)(cache, summaries, &id);
                if let Some(hashes) = proc_hashes.get(member)
                    && let Err(error) = cache.record_hashes(&id, *hashes)
                {
                    warn!(%error, procedure = %name, "could not record hashes");
                }

                if changed {
                    // Everything that reads this summary has to look again.
                    // Callers are in later waves, which have not been visited
                    // yet, so marking them here is enough.
                    for caller in graph.callers(*member) {
                        if dirty.insert(caller) {
                            debug!(
                                callee = %name,
                                caller = %graph.name(caller),
                                "summary changed; caller must be re-analyzed"
                            );
                            result.affected += 1;
                        }
                    }
                } else {
                    debug!(procedure = %name, "summary unchanged; callers stay clean");
                }
            }
        }
    }

    let _ = config;
    result.reused = defined.saturating_sub(result.outcome.procedures_analyzed);
    result.outcome.waves = schedule.len();
    result.outcome.max_parallelism = schedule.max_parallelism();

    info!(
        analyzed = result.outcome.procedures_analyzed,
        reused = result.reused,
        findings = result.outcome.log.len(),
        "incremental run finished"
    );
    result
}
