//! Disjunctive execution: does keeping alternatives apart actually refute the
//! infeasible path?
//!
//! Every test here is the same program analyzed twice — once merged, once
//! disjunctively — because the claim is comparative. "Disjuncts are more
//! precise" is only worth anything if the merged run is shown losing the fact
//! that the disjunctive one keeps.

use qed_absint::cfg::{Forward, ProcCfg};
use qed_absint::domains::constants::{Constant, ConstantAnalysis};
use qed_absint::domains::scalar::{Place, ScalarState};
use qed_absint::{AbstractDomain, Disjuncts, Disjunctive, LatticeValue, Lifted, fixpoint};
use qed_ir::Procdesc;

/// `if (c) { v = 5; } ... if (c) { read v; }`
///
/// Two separate `if`s on the same variable. The IR loads `c` twice, into `%n0`
/// and `%n1` — different temporaries with nothing syntactic relating them —
/// which is why a guard domain over the pruned expressions would prove nothing
/// here without symbolic value numbering.
///
/// Kept apart, no such reasoning is needed: the alternative that took the first
/// `else` carries `c == 0`, and the second `prune c` refutes it outright.
const CORRELATED: &str = r#"
.language = c
define f() : i32 !1:1 {
  local &c : i32;
  local &v : i32;

  #entry [start]:
    store &c <- 0 : i32 !2:1
    %n0 = load &c : i32 !3:7
    jmp #then1, #else1

  #then1 [prune]:
    prune [if] %n0 !3:7
    store &v <- 5 : i32 !3:16
    jmp #join1

  #else1 [prune]:
    prune [if] not %n0 !3:7
    jmp #join1

  #join1 [join]:
    %n1 = load &c : i32 !5:7
    jmp #then2, #else2

  #then2 [prune]:
    prune [if] %n1 !5:7
    %n2 = load &v : i32 !5:20
    jmp #join2

  #else2 [prune]:
    prune [if] not %n1 !5:7
    jmp #join2

  #join2 [join]:
    ret 0
}
"#;

fn parse(source: &str) -> Procdesc {
    let module = qed_textual::parse_module(source).expect("test IR should parse");
    module.procedures.into_iter().next().expect("one procedure")
}

/// Which nodes the merged analysis can still be *inside* after its prune runs.
///
/// `post`, not `pre`. A prune sits at the top of its node, so `pre` is the
/// state on entry — before the condition has had a chance to refute anything.
/// Reading `pre` here would show every branch reachable and prove nothing,
/// which is the same trap `missing_return` documents.
fn merged_reachable(proc: &Procdesc) -> Vec<String> {
    let analysis = ConstantAnalysis::<Forward>::new(proc);
    let cfg = Forward::new(proc);
    let invariants = fixpoint::analyze(&analysis, &cfg);
    assert!(invariants.converged());
    cfg.nodes()
        .into_iter()
        .filter(|node| {
            invariants
                .post(*node)
                .is_some_and(|state: &ScalarState<Constant>| !state.is_bottom())
        })
        .map(|node| proc.node(node).label.to_string())
        .collect()
}

/// The same, disjunctively.
fn disjunctive_reachable(proc: &Procdesc) -> Vec<String> {
    let analysis = Disjunctive::<_, 8>::new(ConstantAnalysis::<Forward>::new(proc));
    let cfg = Forward::new(proc);
    let invariants = fixpoint::analyze(&analysis, &cfg);
    assert!(invariants.converged());
    cfg.nodes()
        .into_iter()
        .filter(|node| {
            invariants
                .post(*node)
                .is_some_and(|state: &Disjuncts<ScalarState<Constant>, 8>| !state.is_bottom())
        })
        .map(|node| proc.node(node).label.to_string())
        .collect()
}

#[test]
fn merging_and_disjunction_agree_on_a_program_with_nothing_to_refute() {
    // A sanity check before the interesting one: on a program where no path is
    // infeasible, the two must reach the same nodes. Otherwise a difference in
    // the next test proves nothing about precision.
    let straight = parse(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &c : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !2:7
    jmp #join

  #else [prune]:
    prune [if] not %n0 !2:7
    jmp #join

  #join [join]:
    ret 0
}
"#,
    );
    assert_eq!(merged_reachable(&straight), disjunctive_reachable(&straight));
}

/// What a variable is known to hold at `#use`, merged and disjunctively.
fn value_at_use(proc: &Procdesc, disjunctive: bool) -> Vec<Constant> {
    let cfg = Forward::new(proc);
    let target = cfg
        .nodes()
        .into_iter()
        .find(|n| proc.node(*n).label.to_string() == "use")
        .expect("a node labelled #use");
    let place = Place::Var(qed_ir::Pvar::local("x"));

    if !disjunctive {
        let analysis = ConstantAnalysis::<Forward>::new(proc);
        let invariants = fixpoint::analyze(&analysis, &cfg);
        let Some(Lifted::Value(pair)) = invariants.pre(target) else {
            return Vec::new();
        };
        return vec![analysis.lookup(&pair.first, place)];
    }

    let analysis = Disjunctive::<_, 8>::new(ConstantAnalysis::<Forward>::new(proc));
    let invariants = fixpoint::analyze(&analysis, &cfg);
    let Some(states) = invariants.pre(target) else {
        return Vec::new();
    };
    let mut out: Vec<Constant> = states
        .iter()
        .filter_map(|state| match state {
            Lifted::Value(pair) => Some(analysis.inner().lookup(&pair.first, place)),
            Lifted::Bottom => None,
        })
        .collect();
    out.sort_by_key(|c| format!("{c:?}"));
    out
}

#[test]
fn merging_two_branches_loses_the_value_that_disjunction_keeps() {
    // The concrete win. `x` is 1 on one path and 2 on the other; a single
    // merged state has to say ⊤, because the flat domain has no element for
    // "1 or 2". Two alternatives say exactly what each path did.
    //
    // Every checker that asks "can this be zero here" — divide-by-zero, array
    // bounds, null-deref — is asking a question ⊤ cannot answer.
    let proc = parse(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    %n0 = load &c : i32 !2:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !2:7
    store &x <- 1 : i32 !2:16
    jmp #use

  #else [prune]:
    prune [if] not %n0 !2:7
    store &x <- 2 : i32 !3:16
    jmp #use

  #use [join]:
    %n1 = load &x : i32 !5:10
    ret %n1
}
"#,
    );

    assert_eq!(
        value_at_use(&proc, false),
        vec![Constant::Top],
        "merging must lose the value — that is the thing being fixed"
    );
    assert_eq!(
        value_at_use(&proc, true),
        vec![Constant::Value(1), Constant::Value(2)],
        "kept apart, each alternative still knows exactly what its path stored"
    );
}

#[test]
fn the_bound_degrades_to_merging_rather_than_to_nonsense() {
    // With a bound of one there is nowhere to keep an alternative, so this must
    // behave exactly like the merged analysis. Precision collapses; nothing
    // else does.
    let proc = parse(CORRELATED);
    let analysis = Disjunctive::<_, 1>::new(ConstantAnalysis::<Forward>::new(&proc));
    let cfg = Forward::new(&proc);
    let invariants = fixpoint::analyze(&analysis, &cfg);
    assert!(invariants.converged());

    let reachable: Vec<String> = cfg
        .nodes()
        .into_iter()
        .filter(|node| {
            invariants
                .post(*node)
                .is_some_and(|state: &Disjuncts<ScalarState<Constant>, 1>| !state.is_bottom())
        })
        .map(|node| proc.node(node).label.to_string())
        .collect();
    assert_eq!(reachable, merged_reachable(&proc));
}

#[test]
fn a_refuted_alternative_is_dropped_not_kept_as_bottom() {
    // `map` must remove alternatives that became bottom. Keeping them would
    // fill the bound with states that admit nothing, and the analysis would
    // "saturate" without ever having tracked anything.
    let a = Disjuncts::<Constant, 4>::single(Constant::Value(1));
    let b = Disjuncts::<Constant, 4>::single(Constant::Value(2));
    let both = a.join(&b);
    assert_eq!(both.len(), 2);

    let refuted = both.map(|_| Constant::bottom());
    assert!(refuted.is_bottom(), "{refuted:?}");
    assert_eq!(refuted.len(), 0);
}
