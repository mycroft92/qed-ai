//! One module per checker.
//!
//! A checker is a domain, a transfer function, and a rule for turning the
//! resulting invariant map into findings. The framework supplies everything
//! else. See [`tutorials/`](../../../tutorials) for how to write one.
//!
//! # The trait is deliberately small
//!
//! CLAUDE.md sketches a `Checker` with an associated `Summary` and an
//! `AnalysisCtx`. Neither exists here yet, because neither has a consumer:
//! every checker today is intraprocedural, and inventing a summary type before
//! `qed-summaries` exists means designing against nothing. The trait grows a
//! `Summary` when the first interprocedural checker needs one.

pub mod array_bounds;
pub mod constant_condition;
pub mod divide_by_zero;
pub mod liveness;
pub mod missing_return;
pub mod null_deref;
pub mod uninitialized;
pub mod unused_parameter;

use qed_ir::Procdesc;
use qed_report::{IssueLog, IssueType, Soundness};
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
            warm: warm::<C>,
            flush: flush::<C>,
        }
    }
}

fn run<C: Checker + Default>(proc: &Procdesc, summaries: &SummaryStore, log: &mut IssueLog) {
    C::default().analyze(proc, summaries, log);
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
    Registered::with_summary::<null_deref::NullDeref>(),
    Registered::of::<uninitialized::Uninitialized>(),
    Registered::of::<divide_by_zero::DivideByZero>(),
    Registered::of::<unused_parameter::UnusedParameter>(),
    Registered::of::<constant_condition::ConstantCondition>(),
    Registered::of::<array_bounds::ArrayBounds>(),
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
