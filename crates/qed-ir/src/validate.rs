//! IR well-formedness checking.
//!
//! This is not an analysis — it decides nothing about what a program *does*.
//! It checks the structural invariants every consumer of the IR is entitled to
//! assume, which is exactly what a frontend needs to test itself against.
//! Keeping it out of the parser is deliberate: a checker test must be able to
//! write deliberately broken IR.
//!
//! Diagnostics come back in a deterministic order (procedures, then nodes,
//! then instructions), so they can be compared against golden files.

use crate::cfg::{Node, NodeId, NodeKind, Procdesc, Terminator};
use crate::exp::{Const, Exp};
use crate::instr::{Instr, Metadata};
use crate::loc::Loc;
use crate::module::Module;
use crate::name::{Fieldname, Ident, Procname, Pvar, PvarKind, TypeName};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Severity {
    /// The IR violates an invariant consumers rely on. Analyzing it is
    /// meaningless.
    Error,
    /// Suspicious but analyzable.
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        })
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    pub loc: Loc,
    /// The procedure the problem is in, or `None` for a module-level problem.
    pub proc: Option<Procname>,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.severity)?;
        if !self.loc.is_unknown() {
            write!(f, "{}: ", self.loc)?;
        }
        if let Some(proc) = self.proc {
            write!(f, "{proc}: ")?;
        }
        f.write_str(&self.message)
    }
}

/// Check `module`, returning every problem found.
pub fn validate(module: &Module) -> Vec<Diagnostic> {
    let mut checker = Checker {
        module,
        diagnostics: Vec::new(),
    };
    checker.module_level();
    for proc in &module.procedures {
        checker.procedure(proc);
    }
    checker.diagnostics
}

/// `true` when nothing worse than a warning was found.
pub fn is_well_formed(module: &Module) -> bool {
    validate(module)
        .iter()
        .all(|d| d.severity != Severity::Error)
}

struct Checker<'a> {
    module: &'a Module,
    diagnostics: Vec<Diagnostic>,
}

impl Checker<'_> {
    fn report(
        &mut self,
        severity: Severity,
        loc: Loc,
        proc: Option<Procname>,
        message: impl Into<String>,
    ) {
        self.diagnostics.push(Diagnostic {
            severity,
            loc,
            proc,
            message: message.into(),
        });
    }

    // ---- module level ------------------------------------------------------

    fn module_level(&mut self) {
        let mut seen = HashSet::new();
        for proc in &self.module.procedures {
            if !seen.insert(proc.name()) {
                let name = proc.name();
                self.report(
                    Severity::Error,
                    proc.attrs.loc,
                    Some(name),
                    format!("`{name}` is defined more than once"),
                );
            }
        }

        let declared: HashSet<TypeName> = self.module.tenv.structs().map(|s| s.name).collect();
        let undeclared: Vec<(TypeName, TypeName)> = self
            .module
            .tenv
            .structs()
            .flat_map(|decl| {
                decl.supers
                    .iter()
                    .filter(|s| !declared.contains(s))
                    .map(move |s| (decl.name, *s))
            })
            .collect();
        for (decl, super_name) in undeclared {
            self.report(
                Severity::Error,
                Loc::UNKNOWN,
                None,
                format!("type `{decl}` inherits from `{super_name}`, which is not declared"),
            );
        }

        let mut seen_globals = HashSet::new();
        for global in &self.module.globals {
            if !seen_globals.insert(global.pvar) {
                self.report(
                    Severity::Error,
                    global.loc,
                    None,
                    format!("global `{}` is declared more than once", global.pvar),
                );
            }
        }
    }

    // ---- procedure level ---------------------------------------------------

    fn procedure(&mut self, proc: &Procdesc) {
        let name = Some(proc.name());
        self.check_signature(proc, name);
        self.check_definitions(proc, name);
        self.check_jumps(proc, name);
        self.check_variables(proc, name);
        self.check_field_accesses(proc, name);
        self.check_reachability(proc, name);
        self.check_scope_balance(proc, name);
    }

    /// Every lifetime that begins must end on every path to an exit.
    ///
    /// This is a well-formedness property of the IR, not an analysis: a
    /// `var_begin` with no matching end on some path means the IR claims a
    /// local outlives its block, and every consumer downstream inherits that
    /// claim. Whole checker families — anything reasoning about the lifetime of
    /// a stack address — are wrong in exactly the places this is wrong.
    ///
    /// It exists because a frontend gap here is otherwise **invisible**. Golden
    /// tests compare emitted IR against checked-in IR, so an absent construct
    /// is recorded as an absence and never questioned; the Clang plugin failed
    /// to unwind scopes on `goto` for as long as it emitted scope metadata at
    /// all, and nothing noticed until someone wrote a `goto` by hand.
    /// `qed-ir::validate` is a frontend's self-check, and this is the kind of
    /// thing it is for.
    ///
    /// A *may*-analysis, deliberately: one path leaving a lifetime open is a
    /// defect even if every other path closes it. Reported as a warning rather
    /// than an error, because such IR is still analyzable — just less precisely
    /// than it claims to be.
    fn check_scope_balance(&mut self, proc: &Procdesc, name: Option<Procname>) {
        use std::collections::{HashMap, HashSet};

        // Forward propagation of "lifetimes open here", joined by union. Small
        // enough to hand-roll: pulling `qed-absint` in would invert the crate
        // layering for one check.
        let mut open: HashMap<NodeId, HashSet<Pvar>> = HashMap::new();
        let mut worklist = vec![proc.start()];
        open.insert(proc.start(), HashSet::new());

        while let Some(id) = worklist.pop() {
            let mut state = open.get(&id).cloned().unwrap_or_default();
            let node = proc.node(id);

            for instr in &node.instrs {
                let Instr::Metadata { md, .. } = instr else {
                    continue;
                };
                match md {
                    Metadata::VariableLifetimeBegins { pvar, .. } => {
                        state.insert(*pvar);
                    }
                    Metadata::VariableLifetimeEnds { pvar } | Metadata::Nullify { pvar } => {
                        state.remove(pvar);
                    }
                    Metadata::ExitScope { pvars } => {
                        for pvar in pvars {
                            state.remove(pvar);
                        }
                    }
                    Metadata::Abstract | Metadata::CatchEntry => {}
                }
            }

            for successor in node.succs().into_iter().chain(node.exn_succs.iter().copied()) {
                let entry = open.entry(successor).or_default();
                let before = entry.len();
                entry.extend(state.iter().copied());
                if entry.len() != before || !worklist.contains(&successor) {
                    if entry.len() != before {
                        worklist.push(successor);
                    }
                }
            }

            // An exit with anything still open is the defect.
            if matches!(node.terminator, Terminator::Ret(_) | Terminator::Throw(_))
                && !state.is_empty()
            {
                let mut leaked: Vec<String> =
                    state.iter().map(|pvar| pvar.to_string()).collect();
                leaked.sort();
                self.report(
                    Severity::Warning,
                    node.loc,
                    name,
                    format!(
                        "lifetime never ends on this path: {} \
                         (a frontend that emits `var_begin` must emit a matching \
                         `exit_scope` on every path out)",
                        leaked.join(", ")
                    ),
                );
            }
        }
    }

    fn check_signature(&mut self, proc: &Procdesc, name: Option<Procname>) {
        if !proc.attrs.is_defined {
            self.report(
                Severity::Error,
                proc.attrs.loc,
                name,
                "has a body but is marked undefined",
            );
        }

        let entry = proc.node(proc.start());
        if !entry.params.is_empty() {
            self.report(
                Severity::Error,
                entry.loc,
                name,
                format!(
                    "entry node `#{}` takes parameters, but nothing can supply them",
                    entry.label
                ),
            );
        }
        for node in proc.nodes() {
            if node.kind == NodeKind::Start && node.id != proc.start() {
                self.report(
                    Severity::Error,
                    node.loc,
                    name,
                    format!("`#{}` is marked [start] but is not the entry node", node.label),
                );
            }
        }

        let ret_ty = proc.attrs.ret_ty;
        for node in proc.nodes() {
            match &node.terminator {
                Terminator::Ret(Some(_)) if ret_ty.is_void() => self.report(
                    Severity::Error,
                    node.loc,
                    name,
                    format!("`#{}` returns a value from a `void` procedure", node.label),
                ),
                Terminator::Ret(None) if !ret_ty.is_void() => self.report(
                    Severity::Error,
                    node.loc,
                    name,
                    format!(
                        "`#{}` returns no value, but the procedure returns `{ret_ty}`",
                        node.label
                    ),
                ),
                _ => {}
            }
        }
    }

    /// Every temporary is assigned exactly once, and never read before it is
    /// assigned within its own node.
    fn check_definitions(&mut self, proc: &Procdesc, name: Option<Procname>) {
        let mut defined: HashMap<Ident, Loc> = HashMap::new();

        for node in proc.nodes() {
            for (id, _) in &node.params {
                if defined.insert(*id, node.loc).is_some() {
                    self.report(
                        Severity::Error,
                        node.loc,
                        name,
                        format!("`{id}` is assigned more than once"),
                    );
                }
            }
            for instr in &node.instrs {
                if let Some(id) = instr.defines()
                    && defined.insert(id, instr.loc()).is_some()
                {
                    self.report(
                        Severity::Error,
                        instr.loc(),
                        name,
                        format!("`{id}` is assigned more than once"),
                    );
                }
            }
        }

        // Uses before definitions *within a node* are always wrong, and are
        // cheap to catch. Cross-node dominance is a stronger check that needs
        // a dominator tree; this catches the mistakes frontends actually make.
        for node in proc.nodes() {
            let mut live: HashSet<Ident> = node.params.iter().map(|(id, _)| *id).collect();
            for instr in &node.instrs {
                let mut used = Vec::new();
                instr.visit_exps(&mut |exp| used.extend(exp.idents()));
                for id in used {
                    if !defined.contains_key(&id) {
                        self.report(
                            Severity::Error,
                            instr.loc(),
                            name,
                            format!("`{id}` is read but never assigned"),
                        );
                    } else if node.defines_locally(&id) && !live.contains(&id) {
                        self.report(
                            Severity::Error,
                            instr.loc(),
                            name,
                            format!("`{id}` is read before it is assigned in `#{}`", node.label),
                        );
                    }
                }
                if let Some(id) = instr.defines() {
                    live.insert(id);
                }
            }
            for exp in terminator_exps(&node.terminator) {
                for id in exp.idents() {
                    if !defined.contains_key(&id) {
                        self.report(
                            Severity::Error,
                            node.loc,
                            name,
                            format!("`{id}` is read but never assigned"),
                        );
                    }
                }
            }
        }
    }

    fn check_jumps(&mut self, proc: &Procdesc, name: Option<Procname>) {
        for node in proc.nodes() {
            let Terminator::Jump(targets) = &node.terminator else {
                continue;
            };
            for target in targets {
                let expected = proc.node(target.node).params.len();
                if target.args.len() != expected {
                    let target_label = proc.node(target.node).label;
                    self.report(
                        Severity::Error,
                        node.loc,
                        name,
                        format!(
                            "`#{}` jumps to `#{target_label}` with {} argument(s), but it takes {expected}",
                            node.label,
                            target.args.len()
                        ),
                    );
                }
            }
        }
    }

    fn check_variables(&mut self, proc: &Procdesc, name: Option<Procname>) {
        let mut declared: HashMap<crate::Symbol, PvarKind> = HashMap::new();
        for (pvar, _) in proc
            .attrs
            .formals
            .iter()
            .chain(&proc.attrs.locals)
            .chain(&proc.attrs.captured)
        {
            declared.insert(pvar.name, pvar.kind);
        }
        let known_global = |pvar: &Pvar, module: &Module| module.global(*pvar).is_some();

        let mut reported: BTreeSet<crate::Symbol> = BTreeSet::new();
        let mut check = |checker: &mut Self, pvar: Pvar, loc: Loc| {
            if pvar.kind == PvarKind::Global {
                if !known_global(&pvar, checker.module) && reported.insert(pvar.name) {
                    checker.report(
                        Severity::Warning,
                        loc,
                        name,
                        format!("global `{pvar}` is used but not declared in this module"),
                    );
                }
                return;
            }
            if !declared.contains_key(&pvar.name) && reported.insert(pvar.name) {
                checker.report(
                    Severity::Error,
                    loc,
                    name,
                    format!("`{pvar}` is used but not declared as a local, formal, or capture"),
                );
            }
        };

        for node in proc.nodes() {
            for instr in &node.instrs {
                let loc = instr.loc();
                let mut pvars = Vec::new();
                instr.visit_exps(&mut |exp| pvars.extend(exp.pvars()));
                pvars.extend(metadata_pvars(instr));
                for pvar in pvars {
                    check(self, pvar, loc);
                }
            }
            for exp in terminator_exps(&node.terminator) {
                for pvar in exp.pvars() {
                    check(self, pvar, node.loc);
                }
            }
        }
    }

    fn check_field_accesses(&mut self, proc: &Procdesc, name: Option<Procname>) {
        let visit = |checker: &mut Self, exp: &Exp, loc: Loc| {
            let mut problems = Vec::new();
            exp.visit(&mut |sub| {
                if let Exp::Lfield(_, ty_name, field) = sub {
                    problems.push((*ty_name, *field));
                }
            });
            for (ty_name, field) in problems {
                checker.check_field(ty_name, field, loc, name);
            }
        };

        for node in proc.nodes() {
            for instr in &node.instrs {
                let loc = instr.loc();
                let mut exps = Vec::new();
                instr.visit_exps(&mut |exp| exps.push(exp.clone()));
                for exp in exps {
                    visit(self, &exp, loc);
                }
            }
            for exp in terminator_exps(&node.terminator) {
                visit(self, &exp, node.loc);
            }
        }
    }

    fn check_field(
        &mut self,
        ty_name: TypeName,
        field: Fieldname,
        loc: Loc,
        name: Option<Procname>,
    ) {
        if self.module.tenv.lookup(ty_name).is_none() {
            self.report(
                Severity::Warning,
                loc,
                name,
                format!("type `{ty_name}` is not declared in this module"),
            );
            return;
        }
        if self.module.tenv.field_ty(ty_name, field).is_none() {
            self.report(
                Severity::Error,
                loc,
                name,
                format!("type `{ty_name}` has no field `{field}`"),
            );
        }
    }

    fn check_reachability(&mut self, proc: &Procdesc, name: Option<Procname>) {
        let mut reached = vec![false; proc.nodes().len()];
        let mut stack = vec![proc.start()];
        while let Some(id) = stack.pop() {
            if std::mem::replace(&mut reached[id.0 as usize], true) {
                continue;
            }
            let node = proc.node(id);
            stack.extend(node.succs());
            stack.extend(node.exn_succs.iter().copied());
        }
        for node in proc.nodes() {
            if !reached[node.id.0 as usize] {
                self.report(
                    Severity::Warning,
                    node.loc,
                    name,
                    format!("`#{}` is unreachable", node.label),
                );
            }
        }
    }
}

impl Node {
    /// Whether this node assigns `id` itself, as a parameter or an
    /// instruction result.
    fn defines_locally(&self, id: &Ident) -> bool {
        self.params.iter().any(|(param, _)| param == id)
            || self.instrs.iter().any(|instr| instr.defines() == Some(*id))
    }
}

fn terminator_exps(terminator: &Terminator) -> Vec<Exp> {
    match terminator {
        Terminator::Jump(targets) => targets
            .iter()
            .flat_map(|target| target.args.iter().cloned())
            .collect(),
        Terminator::Ret(Some(exp)) | Terminator::Throw(exp) => vec![exp.clone()],
        Terminator::Ret(None) | Terminator::Unreachable => Vec::new(),
    }
}

/// Program variables an instruction names outside of its expressions —
/// metadata operands are `Pvar`s directly, not `Exp`s.
fn metadata_pvars(instr: &Instr) -> Vec<Pvar> {
    let Instr::Metadata { md, .. } = instr else {
        return Vec::new();
    };
    match md {
        Metadata::VariableLifetimeBegins { pvar, .. }
        | Metadata::VariableLifetimeEnds { pvar }
        | Metadata::Nullify { pvar } => vec![*pvar],
        Metadata::ExitScope { pvars } => pvars.clone(),
        Metadata::Abstract | Metadata::CatchEntry => Vec::new(),
    }
}

/// Procedures named by a call but neither defined nor declared in this module.
pub fn undeclared_callees(module: &Module) -> Vec<Procname> {
    let known: HashSet<Procname> = module
        .procedures
        .iter()
        .map(|p| p.name())
        .chain(module.declarations.iter().map(|d| d.name))
        .collect();

    let mut missing = BTreeSet::new();
    for proc in &module.procedures {
        for node in proc.nodes() {
            for instr in &node.instrs {
                if let Instr::Call {
                    callee: Exp::Const(Const::Fun(name)),
                    ..
                } = instr
                    && !known.contains(name)
                {
                    missing.insert(*name);
                }
            }
        }
    }
    missing.into_iter().collect()
}
