//! A translation unit: everything one frontend invocation produced.

use crate::cfg::{ProcAttributes, Procdesc};
use crate::intern::Symbol;
use crate::loc::Loc;
use crate::name::{Language, Procname, Pvar};
use crate::tenv::Tenv;
use crate::typ::Ty;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Global {
    pub pvar: Pvar,
    pub ty: Ty,
    pub loc: Loc,
    /// What the source initializes it to, when that is an integer constant:
    /// `int x = 5;`, `static const int off = 0;`, an enumerator, a character.
    /// `None` for no initializer, one that is not a constant, and one that is
    /// not an integer. A fact about the declaration, not about the variable's
    /// value later: unless `readonly`, anything may have been stored since.
    pub init: Option<i128>,
    /// Declared `const`. Writing a `const` object is undefined, so a readonly
    /// global with an `init` has that value everywhere in the program.
    pub readonly: bool,
    /// Internal linkage: `static` at file scope, or a `static` local. No other
    /// translation unit can name it, so everything that writes it is in this
    /// module.
    pub internal: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Module {
    pub language: Language,
    pub source_file: Option<Symbol>,
    pub tenv: Tenv,
    pub globals: Vec<Global>,
    /// Procedures declared but not defined here — external, or defined in
    /// another translation unit.
    pub declarations: Vec<ProcAttributes>,
    pub procedures: Vec<Procdesc>,
}

impl Module {
    pub fn new(language: Language) -> Module {
        Module {
            language,
            source_file: None,
            tenv: Tenv::new(),
            globals: Vec::new(),
            declarations: Vec::new(),
            procedures: Vec::new(),
        }
    }

    pub fn procedure(&self, name: Procname) -> Option<&Procdesc> {
        self.procedures.iter().find(|p| p.name() == name)
    }

    pub fn global(&self, pvar: Pvar) -> Option<&Global> {
        self.globals.iter().find(|g| g.pvar == pvar)
    }
}

impl Default for Module {
    fn default() -> Module {
        Module::new(Language::default())
    }
}

/// The globals whose value is fixed for the whole program, with that value.
///
/// Two kinds qualify:
///
/// - `const` with an integer initializer. Writing a `const` object is
///   undefined, so nothing needs checking. Across `modules`, because
///   `extern const int x;` in one unit and `const int x = 1;` in another are
///   one object.
/// - **Internal linkage, an integer initializer, and no write in its own
///   module** — Juliet's `static int staticTrue = 1;`, "not defined as const,
///   but never assigned any other value". Nothing outside the module can reach
///   it, so the module is the whole evidence. A store counts, and so does any
///   use of its address other than a plain load: a call that receives `&x` can
///   write it.
///
/// A name given two different values is left out. So is an internal name that
/// some declaration does not pin down — a unit's own `static int limit` and
/// another's `extern int limit` are different objects, and one entry cannot be
/// both. But many units each defining `static const int K = 1` are one answer:
/// whichever copy a procedure reads, the value is the same, so it stays.
pub fn global_constants<'a>(
    modules: impl IntoIterator<Item = &'a Module>,
) -> std::collections::HashMap<Pvar, i128> {
    global_constants_in(modules, false)
}

/// [`global_constants`], optionally assuming `modules` are the **whole
/// program**: nothing outside them writes a global.
///
/// That is the one extra rule. A non-`static`, non-`const` global with an
/// initializer that no module writes or lets escape is then fixed too — Juliet's
/// `int globalTrue = 1;`. It is an assumption about the build rather than a fact
/// about the code, which is why it is a flag the caller sets and not the
/// default: a library's public `int verbose = 0;` is written by its clients, and
/// treating it as zero would make every `if (verbose)` arm dead. A caller that
/// sets it should say so in what it reports.
pub fn global_constants_in<'a>(
    modules: impl IntoIterator<Item = &'a Module>,
    whole_program: bool,
) -> std::collections::HashMap<Pvar, i128> {
    use std::collections::{HashMap, HashSet};
    let modules: Vec<&Module> = modules.into_iter().collect();
    let mut found: HashMap<Pvar, Option<i128>> = HashMap::new();
    // Names with a declaration that is not itself a fixed, initialized one.
    let mut loose: std::collections::HashSet<Pvar> = Default::default();
    let per_module: Vec<HashSet<Pvar>> = modules.iter().map(|m| written_globals(m)).collect();
    let anywhere: HashSet<Pvar> = per_module.iter().flatten().copied().collect();
    for (module, written) in modules.iter().zip(&per_module) {
        for global in &module.globals {
            let fixed = global.readonly
                || (global.internal && !written.contains(&global.pvar))
                || (whole_program && !global.internal && !anywhere.contains(&global.pvar));
            let Some(value) = global.init.filter(|_| fixed) else {
                loose.insert(global.pvar);
                // An initialized global that can change: the name is not a
                // constant anywhere, whatever another module says of its own.
                if global.init.is_some() {
                    found.insert(global.pvar, None);
                }
                continue;
            };
            found
                .entry(global.pvar)
                .and_modify(|seen| {
                    if *seen != Some(value) {
                        *seen = None;
                    }
                })
                .or_insert(Some(value));
        }
    }
    let shared_internal = |pvar: &Pvar| {
        loose.contains(pvar)
            && modules
                .iter()
                .any(|m| m.globals.iter().any(|g| g.pvar == *pvar && g.internal))
    };
    found
        .into_iter()
        .filter(|(pvar, _)| !shared_internal(pvar))
        .filter_map(|(pvar, value)| Some((pvar, value?)))
        .collect()
}

/// The globals a module's procedures may write: stored to, or with their
/// address used for anything but a plain load.
fn written_globals(module: &Module) -> std::collections::HashSet<Pvar> {
    use crate::{Exp, Instr, PvarKind};
    let mut uses: std::collections::HashMap<Pvar, (usize, usize)> = std::collections::HashMap::new();
    for proc in &module.procedures {
        for node in proc.nodes() {
            for instr in &node.instrs {
                if let Instr::Load { exp: Exp::Lvar(pvar), .. } = instr
                    && pvar.kind == PvarKind::Global
                {
                    uses.entry(*pvar).or_default().1 += 1;
                }
                instr.visit_subexps(&mut |exp| {
                    if let Exp::Lvar(pvar) = exp
                        && pvar.kind == PvarKind::Global
                    {
                        uses.entry(*pvar).or_default().0 += 1;
                    }
                });
            }
            node.terminator.visit_subexps(&mut |exp| {
                if let Exp::Lvar(pvar) = exp
                    && pvar.kind == PvarKind::Global
                {
                    uses.entry(*pvar).or_default().0 += 1;
                }
            });
        }
    }
    // Every mention beyond the plain loads is a write or an escape.
    uses.into_iter()
        .filter(|(_, (mentions, loads))| mentions > loads)
        .map(|(pvar, _)| pvar)
        .collect()
}
