//! Liveness, and the dead stores it exposes.
//!
//! A program variable is **live** at a point if some path from there reads it
//! before overwriting it. Liveness runs backward: what is live at a point
//! depends on what happens after it.
//!
//! A `store` to a variable that is not live immediately afterwards is a **dead
//! store** — the value written is thrown away. That is either harmless
//! redundancy or, more often, a bug: the wrong variable was assigned, an error
//! code was ignored, or an update landed after the last read.
//!
//! # Why the domain is lifted
//!
//! The obvious domain is `FiniteSet<Pvar>` — the set of live variables, joined
//! by union. It is also wrong, and the reason is worth understanding before
//! writing any may-analysis:
//!
//! `FiniteSet::is_bottom` is true for the empty set, because the empty set
//! genuinely is the least element of a powerset lattice. But the engine reads
//! `is_bottom` as *"this point is unreachable"* — it stops walking a node and
//! skips the predecessor entirely. For liveness, "nothing is live here" is an
//! ordinary and extremely common state, not an unreachable one.
//!
//! `Lifted<FiniteSet<Pvar>>` adds a fresh bottom below the empty set, so
//! "unreachable" and "nothing live" stop being the same value. See
//! `crates/qed-absint/bug_summaries/001-empty-set-is-not-unreachable.md`.
//!
//! # Soundness
//!
//! Sound with respect to the IR it is given: a variable whose address escapes
//! is treated as always live, so no store to it is ever called dead. False
//! negatives (missed dead stores) are possible; false positives should not be.

use qed_absint::cfg::{Backward, ProcCfg};
use qed_absint::combinators::{FiniteSet, Lifted};
use qed_absint::domains::scalar::escaping_places;
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{Exp, Instr, Loc, Metadata, NodeId, Procdesc, Pvar, PvarKind};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness, TraceStep};
use qed_summaries::SummaryStore;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use tracing::{debug, debug_span, trace};

use crate::Checker;

pub const DEAD_STORE: IssueType = IssueType {
    id: "dead-store",
    severity: Severity::Warning,
    category: "correctness",
    summary: "a value is written to a variable that is never read afterwards",
    default_on: true,
};

/// The set of variables that may be read before being overwritten.
pub type Live = Lifted<FiniteSet<Pvar>>;

#[derive(Default)]
pub struct Liveness;

impl Checker for Liveness {
    const NAME: &'static str = "liveness";
    const SOUNDNESS: Soundness = Soundness::Sound;
    const SUMMARY: &'static str = "finds stores whose value is never read";
    const ISSUE_TYPES: &'static [IssueType] = &[DEAD_STORE];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        let span = debug_span!("liveness", procedure = %proc.name());
        let _entered = span.enter();

        // Reused from the scalar domain rather than reimplemented: the
        // question "whose address is taken" is a property of the IR, not of
        // any one analysis.
        let escaping = escaping_places(proc);
        debug!(escaping = escaping.len(), "address-taken variables");

        let cfg = Backward::new(proc);
        let transfer: LivenessTransfer<Backward> = LivenessTransfer {
            escaping,
            marker: PhantomData,
        };
        let invariants = fixpoint::analyze(&transfer, &cfg);

        if !invariants.converged() {
            // Liveness is a finite-height domain, so this cannot happen from
            // the domain's side. If it ever does, the engine or the CFG is
            // wrong, and reporting on a non-fixpoint would be unsound.
            debug!("liveness did not converge; not reporting");
            return;
        }

        let declared = declaration_sites(proc);
        for node in cfg.nodes() {
            let Some(after) = invariants.pre(node) else {
                continue; // unreachable in the backward view
            };
            report_node(proc, &cfg, node, after, &transfer, &declared, log);
        }
    }
}

/// The live set on entry to every node, or `None` if the analysis did not
/// reach a fixpoint.
///
/// Exposed so that other checkers can ask liveness questions without
/// duplicating the transfer function — an unused-parameter check is this map
/// read at [`Procdesc::start`], and nothing else. Returning `Option` rather
/// than the map forces the caller to confront non-convergence instead of
/// silently reporting on guesses.
pub fn live_in(proc: &Procdesc) -> Option<HashMap<NodeId, Live>> {
    let cfg = Backward::new(proc);
    let transfer: LivenessTransfer<Backward> = LivenessTransfer {
        escaping: escaping_places(proc),
        marker: PhantomData,
    };
    let invariants = fixpoint::analyze(&transfer, &cfg);
    if !invariants.converged() {
        return None;
    }

    // `post`, not `pre`. The engine names states by *traversal* order, and this
    // traversal runs backward, so `pre[n]` is the state after `n` in source
    // order — `LiveOut(n)` — and `post[n]` is `LiveIn(n)`. Reading `pre` here
    // and calling it "live in" gives every caller the answer to a question it
    // did not ask, and does so silently. See `docs/LATTICES.md` §9.10.
    Some(
        cfg.nodes()
            .into_iter()
            .filter_map(|node| invariants.post(node).map(|state| (node, state.clone())))
            .collect(),
    )
}

// ------------------------------------------------------------------ transfer

struct LivenessTransfer<C> {
    /// Variables whose address is taken somewhere. A store to one of these can
    /// be read through the escaped pointer, so it is never dead.
    escaping: HashSet<Pvar>,
    /// The CFG view is a type parameter rather than a field, so the engine
    /// monomorphizes and rule 9 holds.
    marker: PhantomData<fn() -> C>,
}

impl<C: ProcCfg> TransferFunctions for LivenessTransfer<C> {
    type Domain = Live;
    type Cfg = C;

    fn initial(&self, cfg: &Self::Cfg, _entry: NodeId) -> Live {
        // At every exit, whatever outlives the procedure is live. Locals do
        // not; globals and by-reference captures do, because a caller can
        // observe them after the procedure returns.
        let mut live = FiniteSet::empty();
        for pvar in all_variables(cfg.procdesc()) {
            if outlives_procedure(&pvar) {
                live = live.insert(pvar);
            }
        }
        Lifted::Value(live)
    }

    fn exec_instr(
        &self,
        pre: Live,
        _cfg: &Self::Cfg,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> Live {
        let Lifted::Value(live) = pre else {
            return Lifted::Bottom;
        };
        Lifted::Value(self.step(live, instr))
    }
}

impl<C> LivenessTransfer<C> {
    /// One instruction's effect, in backward order: kill what it writes, then
    /// generate what it reads.
    ///
    /// Order matters. `store &x <- x + 1` both writes and reads `x`; killing
    /// before generating leaves `x` live, which is correct. Doing it the other
    /// way round would call that store dead.
    fn step(&self, live: FiniteSet<Pvar>, instr: &Instr) -> FiniteSet<Pvar> {
        let mut live = live;
        match instr {
            Instr::Store { lhs, rhs, .. } => {
                if let Some(pvar) = self.killed_by_store(lhs) {
                    live = live.remove(&pvar);
                } else {
                    // A computed address: the expression itself is a read.
                    // The *target* is written, not read, so no alias read here
                    // — and since we cannot say which variable it writes, it
                    // kills nothing either.
                    live = self.generate(live, lhs);
                }
                live = self.generate(live, rhs);
            }
            Instr::Load { exp, .. } => {
                live = self.generate(live, exp);
                if !matches!(exp, Exp::Lvar(_)) {
                    live = self.alias_read(live);
                }
            }
            Instr::Prune { cond, .. } => live = self.generate(live, cond),
            Instr::Call { callee, args, .. } => {
                live = self.generate(live, callee);
                for (arg, _) in args {
                    live = self.generate(live, arg);
                }
                // A callee can read anything it can reach.
                live = self.alias_read(live);
            }
            Instr::Metadata { md, .. } => live = self.step_metadata(live, md),
        }
        live
    }

    /// An instruction that may read through a pointer reads **every** variable
    /// whose address has escaped.
    ///
    /// This is what makes the analysis sound rather than the reporting rule.
    /// A read through an alias mentions no variable at all — `%n1 = load %n0`
    /// names only a temporary — so without this the `gen` set is strictly
    /// smaller than the set of variables actually read, the computed live set
    /// is too small, and any client that reports on "not live" over-reports.
    ///
    /// It is blunt: an escaped variable becomes live at nearly every
    /// instruction. That is honest, because the analysis genuinely does not
    /// know which one a pointer refers to. Narrowing it means a points-to
    /// analysis, which is a different (and much larger) piece of work.
    fn alias_read(&self, live: FiniteSet<Pvar>) -> FiniteSet<Pvar> {
        let mut live = live;
        for pvar in &self.escaping {
            live = live.insert(*pvar);
        }
        live
    }

    /// Scope metadata is not decorative: it is what makes a store to a
    /// variable that immediately goes out of scope detectable as dead.
    fn step_metadata(&self, live: FiniteSet<Pvar>, md: &Metadata) -> FiniteSet<Pvar> {
        let mut live = live;
        match md {
            // Going backward, this is where the variable stops existing, so
            // nothing before it can be a use.
            Metadata::VariableLifetimeBegins { pvar, .. } => live = live.remove(pvar),
            // Going backward, we meet this before any of the uses inside the
            // scope. Nothing after the scope can read the variable.
            Metadata::VariableLifetimeEnds { pvar } => live = live.remove(pvar),
            Metadata::Nullify { pvar } => live = live.remove(pvar),
            Metadata::ExitScope { pvars } => {
                for pvar in pvars {
                    live = live.remove(pvar);
                }
            }
            Metadata::Abstract | Metadata::CatchEntry => {}
        }
        live
    }

    /// The variable a store kills, if any.
    ///
    /// Only a store *directly* to `Lvar(p)` kills `p`. A store through a
    /// pointer, or into a field or element, may alias anything and kills
    /// nothing — liveness has no alias information and must not pretend to.
    ///
    /// An escaping variable **is** killed here, and that is deliberate. The
    /// store genuinely overwrites it, so `kill = def` holds whether or not
    /// something else holds its address; suppressing the kill would only make
    /// the live set larger than the facts support. Aliasing is accounted for
    /// on the read side, by [`alias_read`](Self::alias_read), which is where
    /// the missing information actually is.
    fn killed_by_store(&self, lhs: &Exp) -> Option<Pvar> {
        match lhs {
            Exp::Lvar(pvar) => Some(*pvar),
            _ => None,
        }
    }

    fn generate(&self, live: FiniteSet<Pvar>, exp: &Exp) -> FiniteSet<Pvar> {
        let mut live = live;
        for pvar in variables_in(exp) {
            live = live.insert(pvar);
        }
        live
    }
}

// ------------------------------------------------------------------ reporting

/// Replay one node against the invariant and report the dead stores in it.
///
/// The invariant map holds one state per node, so finding the *instruction*
/// that is dead means re-running the transfer within the node. In a backward
/// analysis `pre(node)` is the state after the node in source order, and the
/// instructions arrive reversed — so walking them in the CFG's own order
/// reconstructs the state after each store, which is exactly the question
/// "is this variable read later?".
fn report_node<C: ProcCfg>(
    proc: &Procdesc,
    cfg: &C,
    node: NodeId,
    after: &Live,
    transfer: &LivenessTransfer<C>,
    declared: &HashMap<Pvar, Loc>,
    log: &mut IssueLog,
) {
    let Lifted::Value(live) = after else {
        return;
    };
    let mut live = live.clone();

    for instr in cfg.instrs(node) {
        // The escape test here is about *noise*, not soundness. Since
        // `alias_read` genuinely accounts for reads through a pointer, an
        // escaped variable that this analysis calls dead really is dead on
        // every path it can see. But "you took its address, passed it
        // somewhere, and the last write is redundant" is a claim that rests
        // on a callee not having stashed the pointer, and reporting it is the
        // kind of finding readers argue with. So it stays suppressed.
        if let Instr::Store { lhs, loc, .. } = instr
            && let Exp::Lvar(pvar) = lhs
            && !transfer.escaping.contains(pvar)
            && !live.contains(pvar)
            && reportable(pvar)
        {
            trace!(variable = %pvar.name, loc = %loc, "dead store");
            log.report(dead_store(proc, *pvar, *loc, declared));
        }
        live = transfer.step(live, instr);
    }
}

fn dead_store(
    proc: &Procdesc,
    pvar: Pvar,
    loc: Loc,
    declared: &HashMap<Pvar, Loc>,
) -> Issue {
    let mut trace = Vec::new();
    if let Some(decl) = declared.get(&pvar)
        && *decl != loc
    {
        trace.push(TraceStep::new(
            *decl,
            proc.name(),
            format!("`{}` declared here", pvar.name),
        ));
    }
    trace.push(TraceStep::new(
        loc,
        proc.name(),
        format!("`{}` written here, and no path reads it afterwards", pvar.name),
    ));

    Issue::new(
        Liveness::NAME,
        DEAD_STORE,
        proc.name(),
        loc,
        format!(
            "the value stored in `{}` is never read",
            pvar.name
        ),
        Liveness::SOUNDNESS,
    )
    .with_trace(trace)
}

/// Whether a dead store to this variable is worth telling anyone about.
///
/// Globals and captures are excluded because they never look dead anyway —
/// [`outlives_procedure`] keeps them live at every exit — but stating it here
/// keeps the reporting rule readable rather than implied.
fn reportable(pvar: &Pvar) -> bool {
    matches!(pvar.kind, PvarKind::Local | PvarKind::Formal)
}

// ------------------------------------------------------------------- helpers

fn outlives_procedure(pvar: &Pvar) -> bool {
    match pvar.kind {
        PvarKind::Global | PvarKind::Captured => true,
        PvarKind::Local | PvarKind::Formal => false,
    }
}

/// Every variable mentioned anywhere in the procedure.
fn all_variables(proc: &Procdesc) -> HashSet<Pvar> {
    let mut out = HashSet::new();
    for node in proc.nodes() {
        for instr in &node.instrs {
            for_each_exp(instr, &mut |exp| {
                out.extend(variables_in(exp));
            });
            if let Instr::Metadata { md, .. } = instr {
                match md {
                    Metadata::VariableLifetimeBegins { pvar, .. }
                    | Metadata::VariableLifetimeEnds { pvar }
                    | Metadata::Nullify { pvar } => {
                        out.insert(*pvar);
                    }
                    Metadata::ExitScope { pvars } => out.extend(pvars.iter().copied()),
                    Metadata::Abstract | Metadata::CatchEntry => {}
                }
            }
        }
    }
    out
}

/// Where each variable was declared, for the trace.
fn declaration_sites(proc: &Procdesc) -> HashMap<Pvar, Loc> {
    let mut out = HashMap::new();
    for node in proc.nodes() {
        for instr in &node.instrs {
            if let Instr::Metadata {
                md: Metadata::VariableLifetimeBegins { pvar, .. },
                loc,
            } = instr
            {
                out.entry(*pvar).or_insert(*loc);
            }
        }
    }
    out
}

/// Every program variable appearing in an expression.
fn variables_in(exp: &Exp) -> Vec<Pvar> {
    let mut out = Vec::new();
    walk_exp(exp, &mut |e| {
        if let Exp::Lvar(pvar) = e {
            out.push(*pvar);
        }
    });
    out
}

fn walk_exp(exp: &Exp, f: &mut impl FnMut(&Exp)) {
    f(exp);
    match exp {
        Exp::UnOp(_, arg) => walk_exp(arg, f),
        Exp::BinOp(_, lhs, rhs) => {
            walk_exp(lhs, f);
            walk_exp(rhs, f);
        }
        Exp::Cast(_, inner) => walk_exp(inner, f),
        Exp::Lfield(base, _, _) => walk_exp(base, f),
        Exp::Lindex(base, index) => {
            walk_exp(base, f);
            walk_exp(index, f);
        }
        Exp::Sizeof {
            dynamic_len: Some(len),
            ..
        } => walk_exp(len, f),
        Exp::Exn(inner) => walk_exp(inner, f),
        Exp::Closure { captured, .. } => {
            for capture in captured {
                walk_exp(&capture.exp, f);
            }
        }
        Exp::Var(_)
        | Exp::Const(_)
        | Exp::Lvar(_)
        | Exp::Sizeof {
            dynamic_len: None, ..
        } => {}
    }
}

fn for_each_exp(instr: &Instr, f: &mut impl FnMut(&Exp)) {
    match instr {
        Instr::Load { exp, .. } => f(exp),
        Instr::Store { lhs, rhs, .. } => {
            f(lhs);
            f(rhs);
        }
        Instr::Prune { cond, .. } => f(cond),
        Instr::Call { callee, args, .. } => {
            f(callee);
            for (arg, _) in args {
                f(arg);
            }
        }
        Instr::Metadata { .. } => {}
    }
}
