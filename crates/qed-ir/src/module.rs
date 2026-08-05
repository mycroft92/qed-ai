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
