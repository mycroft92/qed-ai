//! One module per checker.
//!
//! A checker is a domain, a transfer function, and a rule for turning the
//! resulting invariant map into findings. The framework supplies everything
//! else. See [`tutorials/`](../../../tutorials) for how to write one.
//!
//! # Summaries are opt-in
//!
//! `Checker::analyze` receives the summary store, and a checker that leaves
//! something for its callers also implements `SummaryKind` and is registered
//! with `Registered::with_summary`. `heap`, `divide-by-zero` and `array-bounds` do; the rest
//! are intraprocedural and have no summary type to name.

pub mod array_bounds;
pub mod constant_condition;
pub mod divide_by_zero;
pub mod heap;
pub mod latent;
pub mod liveness;
pub mod missing_return;
pub mod uninitialized;
pub mod unused_parameter;

use qed_ir::Procdesc;
use qed_report::{Issue, IssueLog, IssueType, Soundness};
use qed_summaries::{Cache, Hashes, ProcId, SummaryKind, SummaryStore};

/// What every checker provides.
pub trait Checker: Send + Sync + 'static {
    /// Stable, kebab-case. Appears in `--checkers`, in configuration, and in
    /// every finding.
    const NAME: &'static str;

    /// On what basis this checker's findings rest — CLAUDE.md rule 7. Carried
    /// into every `Issue` it raises.
    const SOUNDNESS: Soundness;

    /// One line, for `qed checkers list`.
    const SUMMARY: &'static str;

    /// Everything this checker may report. Declared so that
    /// `qed checkers describe` can answer without running anything.
    const ISSUE_TYPES: &'static [IssueType];

    /// Analyze one procedure, appending findings to `log` and leaving anything
    /// its callers need in `summaries`.
    ///
    /// The driver has already analyzed every callee it could, so a summary a
    /// callee left behind is there to be read. **A missing one means
    /// *unknown*, never *empty*** — the procedures whose summaries are absent
    /// are disproportionately the ones the analysis could not handle.
    ///
    /// A procedure with no body is not this method's problem — the driver
    /// filters those out before calling.
    fn analyze(&self, proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog);

    /// The checkers whose findings this one is handed, to confirm, enrich or
    /// drop. Empty for a checker that finds things itself.
    ///
    /// A checker that names others here is a **refiner**: the driver runs it
    /// after them, in the same step for the same procedure, and calls
    /// [`refine`](Self::refine) instead of [`analyze`](Self::analyze). It cannot
    /// run without them (`qed analyze --checkers` refuses), and it is listed
    /// after them in [`REGISTRY`] (a test pins that).
    ///
    /// Same step, same procedure is what makes invalidation free: a refiner's
    /// input is its upstream's findings *for this procedure*, which change only
    /// when the procedure or a summary it read changes, and that is exactly when
    /// the driver re-runs every stage on it. A refiner that reads *another
    /// procedure's* verdict has to say so with a summary of its own.
    const REFINES: &'static [&'static str] = &[];

    /// Take the findings upstream raised in `proc`, and report what this stage
    /// stands behind. **Nothing reported is nothing found**: a candidate this
    /// stage drops is refuted, and one it passes on should say, through
    /// [`Issue::handed_to`], what this stage made of it.
    ///
    /// The default confirms nothing and refutes nothing, passing every
    /// candidate through untouched — so a refiner that cannot handle a case
    /// degrades to its upstream's answer rather than to silence.
    fn refine(
        &self,
        proc: &Procdesc,
        summaries: &SummaryStore,
        upstream: Vec<Issue>,
        log: &mut IssueLog,
    ) {
        let _ = (proc, summaries);
        for issue in upstream {
            log.report(issue);
        }
    }
}

/// A checker erased for the registry.
///
/// Rule 9 says no `dyn` on the hot path. This is the registry boundary, which
/// is the one place it is allowed — and even here it is a function pointer
/// rather than a trait object, so the checker's own code stays monomorphized.
#[derive(Clone, Copy)]
pub struct Registered {
    pub name: &'static str,
    pub soundness: Soundness,
    pub summary: &'static str,
    pub issue_types: &'static [IssueType],
    pub run: fn(&Procdesc, &SummaryStore, &mut IssueLog),
    /// The checkers this one refines; see [`Checker::REFINES`].
    pub refines: &'static [&'static str],
    /// Refine upstream's findings for one procedure.
    pub refine: fn(&Procdesc, &SummaryStore, Vec<Issue>, &mut IssueLog),
    /// Load this checker's cached summary for a procedure into the store.
    /// Returns whether there was one to load.
    ///
    /// The store is type-erased, so nothing outside a checker can deserialize
    /// its own payload. These two hooks are monomorphized here, at the same
    /// boundary `run` is, which is what lets `qed-driver` drive persistence
    /// without knowing a single summary type.
    pub warm: fn(&Cache, &SummaryStore, &ProcId, Hashes) -> bool,
    /// Write this checker's summary for a procedure through to the cache.
    /// Returns whether it **differed** from what was already there — the
    /// signal the incremental scheduler propagates to callers.
    pub flush: fn(&Cache, &SummaryStore, &ProcId) -> bool,
}

impl Registered {
    /// Register a checker that produces no summary.
    pub const fn of<C: Checker + Default>() -> Registered {
        Registered {
            name: C::NAME,
            soundness: C::SOUNDNESS,
            summary: C::SUMMARY,
            issue_types: C::ISSUE_TYPES,
            run: run::<C>,
            refines: C::REFINES,
            refine: refine::<C>,
            warm: no_warm,
            flush: no_flush,
        }
    }

    /// Register a checker that leaves summaries for its callers.
    ///
    /// Separate from [`of`](Self::of) because `Checker` and `SummaryKind` are
    /// distinct traits: an intraprocedural checker has no summary type to
    /// name, and giving it a placeholder one would put an empty row in the
    /// cache for every procedure it ever saw.
    pub const fn with_summary<C: Checker + SummaryKind + Default>() -> Registered {
        Registered {
            name: <C as Checker>::NAME,
            soundness: C::SOUNDNESS,
            summary: C::SUMMARY,
            issue_types: C::ISSUE_TYPES,
            run: run::<C>,
            refines: C::REFINES,
            refine: refine::<C>,
            warm: warm::<C>,
            flush: flush::<C>,
        }
    }
}

fn run<C: Checker + Default>(proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
    C::default().analyze(proc, summaries, log);
}

fn refine<C: Checker + Default>(
    proc: &Procdesc,
    summaries: &SummaryStore,
    upstream: Vec<Issue>,
    log: &mut IssueLog,
) {
    C::default().refine(proc, summaries, upstream, log);
}

/// Run `stages` over one procedure: each finder as it comes, each refiner on
/// what the finders it names raised in this procedure.
///
/// `stages` must be in an order [`stage_order`] accepts. The one place a
/// checker is run, so that staging is not something a caller can forget.
pub fn run_stages(
    stages: &[&Registered],
    proc: &Procdesc,
    summaries: &SummaryStore,
    log: &mut IssueLog,
) {
    for stage in stages {
        if stage.refines.is_empty() {
            (stage.run)(proc, summaries, log);
        } else {
            let upstream = log.take_from(&proc.name(), stage.refines);
            (stage.refine)(proc, summaries, upstream, log);
        }
    }
}

/// `chosen`, reordered so every refiner follows what it refines.
///
/// A refiner whose upstream is not in `chosen` is an error naming what is
/// missing: running it anyway would hand it nothing and report a clean bill
/// from a pipeline that never ran. Otherwise the order is stable — checkers
/// that do not depend on each other stay where they were.
pub fn stage_order(chosen: Vec<&'static Registered>) -> Result<Vec<&'static Registered>, String> {
    for stage in &chosen {
        for needed in stage.refines {
            if !chosen.iter().any(|c| c.name == *needed) {
                return Err(format!(
                    "`{}` refines the findings of `{needed}`, which is not among the checkers \
                     being run; add `{needed}` to --checkers",
                    stage.name
                ));
            }
        }
    }
    let mut ordered: Vec<&'static Registered> = Vec::new();
    let mut pending = chosen;
    while !pending.is_empty() {
        let ready = pending
            .iter()
            .position(|c| c.refines.iter().all(|r| ordered.iter().any(|o| o.name == *r)))
            .ok_or_else(|| "checkers refine each other in a cycle".to_string())?;
        ordered.push(pending.remove(ready));
    }
    Ok(ordered)
}

fn warm<C: SummaryKind>(
    cache: &Cache,
    store: &SummaryStore,
    proc: &ProcId,
    hashes: Hashes,
) -> bool {
    cache.warm::<C>(store, proc, hashes)
}

fn flush<C: SummaryKind>(cache: &Cache, store: &SummaryStore, proc: &ProcId) -> bool {
    match store.get::<C>(proc) {
        Some(summary) => cache.store::<C>(proc, &summary).unwrap_or(true),
        // Nothing was produced. Treat that as "changed" so a caller is not
        // told the world is stable on the strength of an absent summary.
        None => true,
    }
}

fn no_warm(_: &Cache, _: &SummaryStore, _: &ProcId, _: Hashes) -> bool {
    false
}

fn no_flush(_: &Cache, _: &SummaryStore, _: &ProcId) -> bool {
    false
}

/// Every checker the binary knows about.
pub const REGISTRY: &[Registered] = &[
    Registered::of::<liveness::Liveness>(),
    Registered::of::<missing_return::MissingReturn>(),
    Registered::of::<uninitialized::Uninitialized>(),
    Registered::with_summary::<divide_by_zero::DivideByZero>(),
    Registered::of::<unused_parameter::UnusedParameter>(),
    Registered::of::<constant_condition::ConstantCondition>(),
    Registered::with_summary::<array_bounds::ArrayBounds>(),
    Registered::with_summary::<heap::Heap>(),
];

/// Look one up by name.
pub fn find(name: &str) -> Option<&'static Registered> {
    REGISTRY.iter().find(|checker| checker.name == name)
}

/// The checkers that run when none are named explicitly: everything whose
/// issue types are all `default_on`.
pub fn defaults() -> Vec<&'static Registered> {
    REGISTRY
        .iter()
        .filter(|checker| checker.issue_types.iter().any(|ty| ty.default_on))
        .collect()
}
