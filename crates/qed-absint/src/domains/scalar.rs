//! A scalar environment, generic over the abstract value it stores.
//!
//! Constant propagation and interval analysis differ only in what a single
//! variable's abstract value *is*. Everything else — which places are worth
//! tracking, how a `load` and a `store` move values around, how a `prune`
//! refines them — is shared, so it is written once here and instantiated twice.
//!
//! # Why an inverted map
//!
//! The environment is an [`InvertedMap`], where a **missing key means top**.
//! That is the correct reading for "what we know about each place": joining
//! `{x ↦ 1}` with `{}` must give `{}`, because the second branch says nothing
//! about `x` and so `x` is unknown afterwards. A plain
//! [`MapDomain`](crate::combinators::MapDomain) — missing means bottom — would
//! produce `{x ↦ 1}` and claim a fact that holds on only one path.
//!
//! # Why the escape pre-pass matters
//!
//! Places whose address is ever taken are simply not tracked. That is not an
//! optimization; it is what makes the rest sound with no alias analysis at all.
//! If `Lvar(p)` never appears as a *value*, no computed address can point at
//! `p`, so a store through an unknown pointer cannot touch it — and the
//! transfer function does not have to invalidate anything on such a store, or
//! on a call.

use crate::cfg::ProcCfg;
use crate::combinators::{InvertedMap, InvertedSet, Lifted, Pair};
use crate::domain::{AbstractDomain, HasTop};
use crate::transfer::TransferFunctions;
use qed_ir::{
    BinOp, Const, Exp, Ident, Instr, Metadata, NodeId, Procdesc, Pvar, Ty, TyKind, UnOp,
};
use std::collections::HashSet;
use std::marker::PhantomData;

/// Something a scalar value can live in.
///
/// `Ord` is derived because the heap domain's canonical numbering walks the
/// stack roots in a fixed order, and rule 4 wants that order to be the same on
/// every machine. It orders by interning index, which is a within-run identity
/// and nothing more.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Place {
    /// An SSA temporary.
    Temp(Ident),
    /// A program variable, addressed by name.
    Var(Pvar),
}

/// The abstract value a [`ScalarAnalysis`] stores per place.
pub trait ScalarValue: AbstractDomain + HasTop {
    /// The value of an integer literal.
    fn constant(value: i128) -> Self;

    /// The literal this denotes, when it denotes exactly one.
    fn as_constant(&self) -> Option<i128>;

    /// Whether this value could be `wanted`.
    fn may_be(&self, wanted: i128) -> bool;

    /// Whether this value could be anything other than zero. Used to decide
    /// whether a bare expression used as a condition settles a branch.
    fn may_be_nonzero(&self) -> bool {
        self.as_constant() != Some(0)
    }

    fn binop(op: BinOp, lhs: &Self, rhs: &Self) -> Self;

    fn unop(op: UnOp, operand: &Self) -> Self;

    /// Refine `value` given that `value op bound` holds.
    ///
    /// Returning `value` unchanged is always sound — it only forgoes the
    /// precision a branch condition would have bought. Returning `bottom` says
    /// the constraint is unsatisfiable, which is how a domain reports a refuted
    /// path.
    fn assume(op: BinOp, value: &Self, bound: &Self) -> Self {
        let _ = (op, bound);
        value.clone()
    }
}

/// What is known about every tracked place at a program point.
pub type ScalarEnv<V> = InvertedMap<Place, V>;

/// Temporaries that currently still hold the value of the variable they were
/// loaded from.
///
/// This is what lets a branch condition constrain a *variable* rather than only
/// the temporary the condition mentions. `while (i < 10)` lowers to a load of
/// `i` into `%n0` followed by `prune %n0 < 10`; without the link, refining
/// `%n0` teaches the analysis nothing about `i`, the loop counter stays
/// `[0, +∞)`, and no bounds checker can be built on top.
///
/// An [`InvertedSet`] is the right shape: this is a *must* property (the link
/// has to hold on every incoming path), so join is intersection. A store to `p`
/// kills every link naming `p`, which is what keeps the refinement sound when a
/// variable is written between its load and the test.
pub type LoadLinks = InvertedSet<(Ident, Pvar)>;

/// The analysis state: an environment, or `Bottom` for an unreachable point.
///
/// The [`Lifted`] wrapper is what separates "we know nothing here" (an empty
/// environment) from "control never gets here" (bottom). Conflating them makes
/// every refuted branch look like a point where all variables are unknown, and
/// a checker then reports on paths that cannot run.
pub type ScalarState<V> = Lifted<Pair<ScalarEnv<V>, LoadLinks>>;

/// A forward analysis tracking one abstract value per scalar place.
///
/// `C` is the CFG view it runs over and `V` the abstract value; both are fixed
/// at construction so the transfer functions monomorphize.
pub struct ScalarAnalysis<C, V> {
    escaping: HashSet<Pvar>,
    /// Globals that never change ([`qed_ir::global_constants`]), read as their
    /// literal.
    constants: std::collections::HashMap<Pvar, i128>,
    /// Procedures that always return one integer ([`return_constant`]).
    returns: std::collections::HashMap<qed_ir::Procname, i128>,
    /// What the entry state binds before the first instruction runs.
    seed: Vec<(Pvar, V)>,
    marker: PhantomData<fn() -> (C, V)>,
}

impl<C: ProcCfg, V: ScalarValue> ScalarAnalysis<C, V> {
    pub fn new(proc: &Procdesc) -> Self {
        ScalarAnalysis {
            escaping: escaping_places(proc),
            constants: Default::default(),
            returns: Default::default(),
            seed: Vec::new(),
            marker: PhantomData,
        }
    }

    /// Read these globals as their literal. The table comes from
    /// [`qed_ir::global_constants`], which only admits a global nothing can
    /// write, so the value holds on every path.
    pub fn with_constants(mut self, constants: std::collections::HashMap<Pvar, i128>) -> Self {
        self.constants = constants;
        self
    }

    /// Read a call to one of these procedures as its constant result.
    pub fn with_return_constants(
        mut self,
        returns: std::collections::HashMap<qed_ir::Procname, i128>,
    ) -> Self {
        self.returns = returns;
        self
    }

    /// Start with `pvar` holding `value` instead of nothing known.
    ///
    /// How a checker asks "what happens in this procedure if the caller passes
    /// this?": seed a formal, run, and read what the invariants say. A variable
    /// whose address is taken is not tracked, and seeding it does nothing.
    pub fn with_seed(mut self, pvar: Pvar, value: V) -> Self {
        self.seed.push((pvar, value));
        self
    }

    /// Places the analysis refuses to track because their address is taken.
    pub fn escaping(&self) -> &HashSet<Pvar> {
        &self.escaping
    }

    pub fn is_tracked(&self, pvar: Pvar) -> bool {
        !self.escaping.contains(&pvar)
    }

    /// Look a place up; absent means unconstrained.
    pub fn lookup(&self, env: &ScalarEnv<V>, place: Place) -> V {
        env.get(&place).cloned().unwrap_or_else(V::top)
    }

    /// The abstract value of a pure expression.
    pub fn eval(&self, env: &ScalarEnv<V>, exp: &Exp) -> V {
        match exp {
            Exp::Var(id) => self.lookup(env, Place::Temp(*id)),
            Exp::Const(Const::Int(value)) => V::constant(*value),
            Exp::Const(Const::Null) => V::constant(0),
            Exp::UnOp(op, operand) => V::unop(*op, &self.eval(env, operand)),
            Exp::BinOp(op, lhs, rhs) => V::binop(*op, &self.eval(env, lhs), &self.eval(env, rhs)),
            // A cast to at least 64 bits preserves the value; a narrowing one
            // may wrap, and this domain models integers as unbounded, so it has
            // to give up rather than pretend.
            Exp::Cast(ty, operand) => match int_width(*ty) {
                Some(bits) if bits >= 64 => self.eval(env, operand),
                _ => V::top(),
            },
            _ => V::top(),
        }
    }

    /// Every variable a temporary is currently known to mirror.
    fn linked(&self, links: &LoadLinks, id: Ident) -> Vec<Pvar> {
        links
            .iter()
            .filter(|(temp, _)| *temp == id)
            .map(|(_, pvar)| *pvar)
            .collect()
    }

    /// Refine `env` by assuming `cond` holds, or `None` if that is impossible.
    fn assume(
        &self,
        env: ScalarEnv<V>,
        links: &LoadLinks,
        cond: &Exp,
        taken: bool,
    ) -> Option<ScalarEnv<V>> {
        let Exp::BinOp(op, lhs, rhs) = cond else {
            // `!e` holds exactly when `e` does not.
            if let Exp::UnOp(UnOp::LNot, inner) = cond {
                return self.assume(env, links, inner, !taken);
            }
            // A bare variable used as a condition is `v != 0`, and the branch
            // that did not take it is `v == 0`. Recording that is what lets a
            // later test of the same variable contradict this one.
            if self.place_of(cond).is_some() {
                let nonzero = Exp::BinOp(BinOp::Ne, Box::new(cond.clone()), Box::new(Exp::int(0)));
                return self.assume(env, links, &nonzero, taken);
            }
            // Anything else is used as a truth value, refutable only when its
            // abstract value settles the question.
            let value = self.eval(&env, cond);
            let refuted = if taken {
                !value.may_be_nonzero()
            } else {
                !value.may_be(0)
            };
            return if refuted { None } else { Some(env) };
        };

        let Some(op) = (if taken { Some(*op) } else { negate(*op) }) else {
            return Some(env); // not a comparison: nothing to refine
        };
        let lhs_value = self.eval(&env, lhs);
        let rhs_value = self.eval(&env, rhs);

        if let (Some(a), Some(b)) = (lhs_value.as_constant(), rhs_value.as_constant())
            && !evaluate(op, a, b)
        {
            return None;
        }

        let mut refined = env;
        if let Some(place) = self.place_of(lhs) {
            let narrowed = V::assume(op, &lhs_value, &rhs_value);
            if narrowed.is_bottom() {
                return None;
            }
            refined = self.refine(refined, links, place, narrowed);
        }
        if let Some(place) = self.place_of(rhs)
            && let Some(flipped) = flip(op)
        {
            let narrowed = V::assume(flipped, &rhs_value, &lhs_value);
            if narrowed.is_bottom() {
                return None;
            }
            refined = self.refine(refined, links, place, narrowed);
        }
        Some(refined)
    }

    /// Record `narrowed` for `place`, and for any variable `place` still
    /// mirrors.
    fn refine(
        &self,
        env: ScalarEnv<V>,
        links: &LoadLinks,
        place: Place,
        narrowed: V,
    ) -> ScalarEnv<V> {
        let mut out = env.insert(place, narrowed.clone());
        if let Place::Temp(id) = place {
            for pvar in self.linked(links, id) {
                out = out.insert(Place::Var(pvar), narrowed.clone());
            }
        }
        out
    }

    /// The place an expression names directly, if any.
    fn place_of(&self, exp: &Exp) -> Option<Place> {
        match exp {
            Exp::Var(id) => Some(Place::Temp(*id)),
            Exp::Lvar(pvar) if self.is_tracked(*pvar) => Some(Place::Var(*pvar)),
            _ => None,
        }
    }
}

impl<C: ProcCfg, V: ScalarValue> TransferFunctions for ScalarAnalysis<C, V> {
    type Domain = ScalarState<V>;
    type Cfg = C;

    fn initial(&self, _cfg: &C, _entry: NodeId) -> Self::Domain {
        // Nothing is known on entry: formals and globals are unconstrained.
        let env = self
            .seed
            .iter()
            .filter(|(pvar, _)| self.is_tracked(*pvar))
            .fold(ScalarEnv::top(), |env, (pvar, value)| {
                env.insert(Place::Var(*pvar), value.clone())
            });
        Lifted::Value(Pair::new(env, LoadLinks::top()))
    }

    fn exec_instr(
        &self,
        pre: Self::Domain,
        _cfg: &C,
        _node: NodeId,
        _index: usize,
        instr: &Instr,
    ) -> Self::Domain {
        let Lifted::Value(Pair {
            first: env,
            second: links,
        }) = pre
        else {
            return Lifted::Bottom;
        };

        let (env, links) = match instr {
            Instr::Load { id, exp, .. } => match exp {
                Exp::Lvar(pvar) if self.constants.contains_key(pvar) => {
                    (env.insert(Place::Temp(*id), V::constant(self.constants[pvar])), links)
                }
                Exp::Lvar(pvar) if self.is_tracked(*pvar) => {
                    let value = self.lookup(&env, Place::Var(*pvar));
                    (
                        env.insert(Place::Temp(*id), value),
                        links.insert((*id, *pvar)),
                    )
                }
                // Reading through any other address: unconstrained, and no
                // link to record.
                _ => (env.insert(Place::Temp(*id), V::top()), links),
            },
            Instr::Store { lhs, rhs, .. } => match lhs {
                Exp::Lvar(pvar) if self.is_tracked(*pvar) => {
                    let value = self.eval(&env, rhs);
                    (
                        env.insert(Place::Var(*pvar), value),
                        kill_links(&links, *pvar),
                    )
                }
                // A store through a computed address cannot reach a tracked
                // place — tracked means its address was never taken — so there
                // is nothing to invalidate. That is what the escape pre-pass
                // buys.
                _ => (env, links),
            },
            Instr::Prune {
                cond, true_branch, ..
            } => {
                return match self.assume(env, &links, cond, *true_branch) {
                    Some(refined) => Lifted::Value(Pair::new(refined, links)),
                    None => Lifted::Bottom,
                };
            }
            // Same reasoning as an unresolved store: a callee reaches only
            // places whose address escaped, and those are untracked.
            Instr::Call { ret, callee, .. } => match ret {
                Some(id) => {
                    let known = match callee {
                        Exp::Const(Const::Fun(name)) => self.returns.get(name),
                        _ => None,
                    };
                    let value = known.map_or_else(V::top, |c| V::constant(*c));
                    (env.insert(Place::Temp(*id), value), links)
                }
                None => (env, links),
            },
            Instr::Metadata { md, .. } => match md {
                // Fresh storage with nothing in it. Forgetting any stale
                // binding is what stops a reused name carrying a value across
                // scopes.
                Metadata::VariableLifetimeBegins { pvar, .. }
                | Metadata::VariableLifetimeEnds { pvar }
                | Metadata::Nullify { pvar } => {
                    (env.remove(&Place::Var(*pvar)), kill_links(&links, *pvar))
                }
                Metadata::ExitScope { pvars } => pvars.iter().fold(
                    (env, links),
                    |(env, links), pvar| {
                        (env.remove(&Place::Var(*pvar)), kill_links(&links, *pvar))
                    },
                ),
                _ => (env, links),
            },
        };
        Lifted::Value(Pair::new(env, links))
    }
}

/// Places whose address is taken, and which therefore cannot be tracked
/// without alias analysis.
///
/// An address is "taken" when `Lvar(p)` appears anywhere other than as the
/// immediate target of a `load` or `store`: passed to a call, stored into
/// memory, or used in arithmetic. Field and element bases count, since the
/// address of `p.f` is a way to reach `p`.
pub fn escaping_places(proc: &Procdesc) -> HashSet<Pvar> {
    let mut escaping = HashSet::new();
    let note = |exp: &Exp, escaping: &mut HashSet<Pvar>| {
        exp.visit(&mut |sub| {
            if let Exp::Lvar(pvar) = sub {
                escaping.insert(*pvar);
            }
        });
    };

    for node in proc.nodes() {
        for instr in &node.instrs {
            match instr {
                // A direct load or store does not take the address; anything
                // more elaborate does.
                Instr::Load {
                    exp: Exp::Lvar(_), ..
                } => {}
                Instr::Load { exp, .. } => note(exp, &mut escaping),
                Instr::Store { lhs, rhs, .. } => {
                    if !matches!(lhs, Exp::Lvar(_)) {
                        note(lhs, &mut escaping);
                    }
                    note(rhs, &mut escaping);
                }
                Instr::Prune { cond, .. } => note(cond, &mut escaping),
                Instr::Call { callee, args, .. } => {
                    note(callee, &mut escaping);
                    for (arg, _) in args {
                        note(arg, &mut escaping);
                    }
                }
                Instr::Metadata { .. } => {}
            }
        }
        node.terminator
            .visit_exps(&mut |exp| note(exp, &mut escaping));
    }
    escaping
}

/// Drop every link naming `pvar`. A temporary loaded from it no longer mirrors
/// it once it has been written.
fn kill_links(links: &LoadLinks, pvar: Pvar) -> LoadLinks {
    let doomed: Vec<(Ident, Pvar)> = links
        .iter()
        .filter(|(_, p)| *p == pvar)
        .copied()
        .collect();
    doomed.iter().fold(links.clone(), |acc, link| acc.remove(link))
}

pub(crate) fn int_width(ty: Ty) -> Option<u16> {
    match ty.kind() {
        TyKind::Int(int) => Some(int.bits),
        _ => None,
    }
}

/// The comparison that holds exactly when `op` does not.
pub(crate) fn negate(op: BinOp) -> Option<BinOp> {
    Some(match op {
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        BinOp::Lt => BinOp::Ge,
        BinOp::Le => BinOp::Gt,
        BinOp::Gt => BinOp::Le,
        BinOp::Ge => BinOp::Lt,
        _ => return None,
    })
}

/// `a op b` rewritten as `b op' a`.
pub(crate) fn flip(op: BinOp) -> Option<BinOp> {
    Some(match op {
        BinOp::Eq => BinOp::Eq,
        BinOp::Ne => BinOp::Ne,
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        _ => return None,
    })
}

/// Decide `a op b` on two literals. `true` for anything that is not a
/// comparison, since there is nothing to refute.
pub(crate) fn evaluate(op: BinOp, a: i128, b: i128) -> bool {
    match op {
        BinOp::Eq => a == b,
        BinOp::Ne => a != b,
        BinOp::Lt => a < b,
        BinOp::Le => a <= b,
        BinOp::Gt => a > b,
        BinOp::Ge => a >= b,
        _ => true,
    }
}

/// The one integer `proc` returns on every path, if there is one.
///
/// `int globalReturnsTrue() { return 1; }` and `return STATIC_CONST_TRUE;` are
/// the cases that matter: a caller branching on the result has one live arm.
/// Calls inside `proc` are unknown, so a procedure whose result depends on one
/// answers `None`; the answer is the same on every run of the same program,
/// which is all a caller may rely on.
pub fn return_constant<V: ScalarValue>(
    proc: &Procdesc,
    constants: &std::collections::HashMap<Pvar, i128>,
) -> Option<i128> {
    use crate::cfg::Forward;
    use qed_ir::Terminator;

    let analysis: ScalarAnalysis<Forward<'_>, V> =
        ScalarAnalysis::new(proc).with_constants(constants.clone());
    let cfg = Forward::new(proc);
    let invariants = crate::fixpoint::analyze(&analysis, &cfg);
    if !invariants.converged() {
        return None;
    }
    let mut result: Option<i128> = None;
    for node in proc.nodes() {
        let Terminator::Ret(Some(exp)) = &node.terminator else {
            continue;
        };
        let Some(Lifted::Value(Pair { first: env, .. })) = invariants.post(node.id) else {
            continue; // unreachable
        };
        let value = analysis.eval(env, exp).as_constant()?;
        match result {
            Some(seen) if seen != value => return None,
            _ => result = Some(value),
        }
    }
    result
}

/// [`return_constant`] over every defined procedure of `modules`, merged by
/// name: a name defined twice (a unit's own copy, a model) is a constant only if
/// every definition says the same thing.
pub fn return_constants<'a, V: ScalarValue>(
    modules: impl IntoIterator<Item = &'a qed_ir::Module>,
    constants: &std::collections::HashMap<Pvar, i128>,
) -> std::collections::HashMap<qed_ir::Procname, i128> {
    let mut found: std::collections::HashMap<qed_ir::Procname, Option<i128>> = Default::default();
    for proc in modules
        .into_iter()
        .flat_map(|module| &module.procedures)
        .filter(|proc| proc.attrs.is_defined)
    {
        let value = return_constant::<V>(proc, constants);
        found
            .entry(proc.name().clone())
            .and_modify(|seen| {
                if *seen != value {
                    *seen = None;
                }
            })
            .or_insert(value);
    }
    found
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
}
