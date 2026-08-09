//! # Exercise 5 — division by a value that can be zero
//!
//! ```text
//! cargo test -p qed-exercises --test e5_divide_by_zero
//! ```
//!
//! ## The defect
//!
//! ```c
//! int f(int a)          { return a / 0; }        // certain
//! int g(int a, int n)   { return a / n; }        // n could be anything
//! int h(int a)          { int n = 0; return a / n; }   // certain, one step later
//! ```
//!
//! ## What is new
//!
//! This is the first exercise where **widening actually matters**, and the
//! first where you have to make a precision-versus-noise decision that has no
//! right answer.
//!
//! ```c
//! int sum(int n) {
//!   int total = 0;
//!   for (int i = 1; i < n; i++) {
//!     total += 100 / i;      // i ∈ [1, ?]. Can it be zero?
//!   }
//!   return total;
//! }
//! ```
//!
//! `i` starts at 1 and only increases. An interval analysis that widens to
//! `[1, +∞)` keeps zero out and stays quiet. One that widens to `(-∞, +∞)`
//! reports a false positive. Same domain, same program, different widening —
//! and this is where `docs/FIXPOINT.md` §6 stops being abstract.
//!
//! ---
//!
//! ## Step 1 — specify
//!
//! 1. **Domain.** Constants or intervals? Write down a program each one gets
//!    right that the other does not.
//!
//!    > TODO
//!
//! 2. **The reporting rule, in two versions.** Write both, then choose:
//!
//!    > (a) report when the divisor's abstract value **is** exactly zero
//!    > (b) report when the divisor's abstract value **may include** zero
//!
//!    Which is sound? Which is usable? Which will you ship, and what does that
//!    make [`Soundness`](qed_report::Soundness)?
//!
//!    > TODO
//!
//! 3. **Where the divisor lives.** Division appears as
//!    `BinOp(Div | Rem, lhs, rhs)` and can be nested anywhere an expression
//!    can. Where do you look for it, and how do you evaluate `rhs` in the right
//!    state?
//!
//!    > TODO
//!
//! 4. **Prunes are your friend here.** `if (n != 0) return a / n;` is safe, and
//!    the only thing that makes it safe is the `prune` refining `n` on the way
//!    into the branch. Does the domain you picked do that? Check before
//!    assuming — `docs/LATTICES.md` §4 covers what prunes recover.
//!
//!    > TODO
//!
//! 5. **Remainder.** `a % 0` is the same defect. Is it the same *finding*?
//!
//!    > TODO
//!
//! ## Step 2 — the wall
//!
//! One test is marked `#[ignore]`. It is a program this design cannot get
//! right, included so you can see the boundary rather than read about it. Run
//! it with `--ignored`, work out *why* it fails, and write the reason down.
//! That reason is the subject of exercise 6.
//!
//! ## Hints
//!
//! <details>
//!
//! 1. `ScalarAnalysis::<Forward, Interval>::new(proc)`.
//! 2. `Interval` has `may_be(0)`. Read what it does before trusting it.
//! 3. Division appears inside expressions, not as its own instruction. You will
//!    need to walk expressions — `liveness::walk_exp` is one way to do it.
//! 4. A divisor that is a formal is unknown, which is `⊤`, which *may* be zero.
//!    If you report on "may", every `a / n` in the codebase is a finding. That
//!    is the decision in question 2, and it is why real tools ship (a).
//!
//! </details>

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::combinators::Lifted;
use qed_absint::domains::intervals::Interval;
use qed_absint::domains::scalar::{ScalarAnalysis, ScalarEnv};
use qed_absint::fixpoint;
use qed_absint::transfer::TransferFunctions;
use qed_ir::{BinOp, Exp, Instr, Loc, Procdesc};
use qed_report::{Issue, IssueLog, IssueType, Severity, Soundness};
use qed_summaries::SummaryStore;

use qed_checkers::Checker;

pub const DIVIDE_BY_ZERO: IssueType = IssueType {
    id: "divide-by-zero",
    severity: Severity::P1,
    category: "correctness",
    summary: "TODO",
    default_on: true,
};

#[derive(Default)]
pub struct DivideByZero;

impl Checker for DivideByZero {
    const NAME: &'static str = "divide-by-zero";
    const SOUNDNESS: Soundness = Soundness::Heuristic; // TODO
    const SUMMARY: &'static str = "TODO";
    const ISSUE_TYPES: &'static [IssueType] = &[DIVIDE_BY_ZERO];

    fn analyze(&self, proc: &Procdesc, _summaries: &SummaryStore, log: &mut IssueLog) {
        // --- given: plumbing ------------------------------------------------
        let analysis = ScalarAnalysis::<Forward, Interval>::new(proc);
        let cfg = Forward::new(proc);
        let invariants = fixpoint::analyze(&analysis, &cfg);
        if !invariants.converged() {
            return;
        }

        for node in cfg.nodes() {
            let Some(Lifted::Value(entry)) = invariants.pre(node) else {
                continue;
            };
            // Replay so that each instruction is checked in the state *before*
            // it runs, then stepped past.
            let mut state = Lifted::Value(entry.clone());
            for (index, instr) in cfg.instrs(node).into_iter().enumerate() {
                if let Lifted::Value(current) = &state {
                    for (divisor, at) in divisions_in(instr) {
                        let value = analysis.eval(&current.first, &divisor);
                        if reports_as_defective(&value) {
                            report(proc, at, log);
                        }
                    }
                }
                state = analysis.exec_instr(state, &cfg, node, index, instr);
            }
        }
    }
}

// ---------------------------------------------------------------- your turn

/// TODO — the decision from step 1, question 2.
///
/// `value` is the divisor's interval at this program point. Two candidate
/// rules, and `MATH.md` §5 sets out what each costs:
///
/// ```text
///   (a) certain:  the value IS exactly zero
///   (b) possible: the value MAY include zero
/// ```
///
/// (b) is the sound one. It also reports every `a / n` where `n` is a
/// parameter, because an unconstrained parameter is `⊤` and `⊤` may be zero.
/// Whichever you pick, make `SOUNDNESS` above say the same thing.
///
/// `Interval` gives you `as_constant`, `may_be`, and `bounds`.
fn reports_as_defective(value: &Interval) -> bool {
    let _ = value;
    todo!("exercise 5: the reporting rule")
}

// --- given: plumbing --------------------------------------------------------

/// Every division and remainder in an instruction, with its divisor and where
/// it is. Division is nested inside expressions rather than being its own
/// instruction, so this walks them.
fn divisions_in(instr: &Instr) -> Vec<(Exp, Loc)> {
    let (exps, loc): (Vec<&Exp>, Loc) = match instr {
        Instr::Load { exp, loc, .. } => (vec![exp], *loc),
        Instr::Store { lhs, rhs, loc, .. } => (vec![lhs, rhs], *loc),
        Instr::Prune { cond, loc, .. } => (vec![cond], *loc),
        Instr::Call {
            callee, args, loc, ..
        } => (
            std::iter::once(callee)
                .chain(args.iter().map(|(arg, _)| arg))
                .collect(),
            *loc,
        ),
        Instr::Metadata { .. } => (Vec::new(), Loc::UNKNOWN),
    };

    let mut out = Vec::new();
    for exp in exps {
        collect_divisors(exp, loc, &mut out);
    }
    out
}

fn collect_divisors(exp: &Exp, loc: Loc, out: &mut Vec<(Exp, Loc)>) {
    match exp {
        Exp::BinOp(BinOp::Div | BinOp::Rem, lhs, rhs) => {
            out.push(((**rhs).clone(), loc));
            collect_divisors(lhs, loc, out);
            collect_divisors(rhs, loc, out);
        }
        Exp::BinOp(_, lhs, rhs) => {
            collect_divisors(lhs, loc, out);
            collect_divisors(rhs, loc, out);
        }
        Exp::UnOp(_, inner) | Exp::Cast(_, inner) | Exp::Exn(inner) => {
            collect_divisors(inner, loc, out)
        }
        Exp::Lfield(base, _, _) => collect_divisors(base, loc, out),
        Exp::Lindex(base, index) => {
            collect_divisors(base, loc, out);
            collect_divisors(index, loc, out);
        }
        _ => {}
    }
}

fn report(proc: &Procdesc, at: Loc, log: &mut IssueLog) {
    log.report(Issue::new(
        DivideByZero::NAME,
        DIVIDE_BY_ZERO,
        proc.name(),
        at,
        "the divisor here can be zero".to_string(),
        <DivideByZero as Checker>::SOUNDNESS,
    ));
}

#[allow(dead_code)]
fn evaluate(
    analysis: &ScalarAnalysis<Forward, Interval>,
    env: &ScalarEnv<Interval>,
    exp: &Exp,
) -> Interval {
    analysis.eval(env, exp)
}
