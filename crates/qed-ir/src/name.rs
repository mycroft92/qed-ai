//! The IR's name spaces.
//!
//! [`Ident`] and [`Pvar`] are deliberately distinct, and conflating them is the
//! classic way to get an analyzer subtly wrong: an `Ident` is an SSA temporary
//! with no address, a `Pvar` is a program variable that has one. Only a `Pvar`
//! can be the target of `&`.

use crate::intern::Symbol;
use crate::typ::Ty;
use std::fmt;

/// An SSA temporary produced by the frontend. Assigned exactly once, never
/// addressable.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ident(Symbol);

impl Ident {
    pub fn new(name: impl Into<Symbol>) -> Ident {
        Ident(name.into())
    }

    pub fn symbol(self) -> Symbol {
        self.0
    }
}

impl fmt::Display for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%{}", self.0)
    }
}

impl fmt::Debug for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// What kind of storage a [`Pvar`] denotes. The kind is part of the variable's
/// identity: a global `x` and a local `x` are different variables.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum PvarKind {
    Local,
    Formal,
    Global,
    Captured,
}

/// A program variable — something with an address.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pvar {
    pub name: Symbol,
    pub kind: PvarKind,
}

impl Pvar {
    pub fn new(name: impl Into<Symbol>, kind: PvarKind) -> Pvar {
        Pvar {
            name: name.into(),
            kind,
        }
    }

    pub fn local(name: impl Into<Symbol>) -> Pvar {
        Pvar::new(name, PvarKind::Local)
    }

    pub fn formal(name: impl Into<Symbol>) -> Pvar {
        Pvar::new(name, PvarKind::Formal)
    }

    pub fn global(name: impl Into<Symbol>) -> Pvar {
        Pvar::new(name, PvarKind::Global)
    }

    pub fn captured(name: impl Into<Symbol>) -> Pvar {
        Pvar::new(name, PvarKind::Captured)
    }

    /// The variable holding a procedure's return value. `ret <exp>` is
    /// shorthand for storing into this variable and jumping to the exit node.
    pub fn return_var() -> Pvar {
        Pvar::new("ret", PvarKind::Local)
    }

    pub fn is_global(self) -> bool {
        self.kind == PvarKind::Global
    }
}

impl fmt::Display for Pvar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            PvarKind::Global => write!(f, "@{}", self.name),
            _ => write!(f, "&{}", self.name),
        }
    }
}

impl fmt::Debug for Pvar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// The name of an aggregate type.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeName(pub Symbol);

impl TypeName {
    pub fn new(name: impl Into<Symbol>) -> TypeName {
        TypeName(name.into())
    }

    pub fn as_ty(self) -> Ty {
        Ty::strukt(self.0)
    }
}

impl fmt::Display for TypeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Debug for TypeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// The name of a struct or class field.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fieldname(pub Symbol);

impl Fieldname {
    pub fn new(name: impl Into<Symbol>) -> Fieldname {
        Fieldname(name.into())
    }
}

impl fmt::Display for Fieldname {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Debug for Fieldname {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// The source language a procedure came from. Checkers consult this when a
/// rule is language-specific; the framework never branches on it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Default)]
pub enum Language {
    #[default]
    C,
    Cpp,
    ObjC,
    Java,
    Other,
}

impl Language {
    pub fn parse(text: &str) -> Option<Language> {
        Some(match text {
            "c" => Language::C,
            "cpp" => Language::Cpp,
            "objc" => Language::ObjC,
            "java" => Language::Java,
            "other" => Language::Other,
            _ => return None,
        })
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Language::C => "c",
            Language::Cpp => "cpp",
            Language::ObjC => "objc",
            Language::Java => "java",
            Language::Other => "other",
        })
    }
}

/// A procedure's name, carrying enough structure to resolve dispatch.
///
/// `mangled` disambiguates overloads: two C++ methods can share a class and a
/// name, so identity has to include the mangling the frontend produced.
///
/// `unit` disambiguates **internal linkage**. A `static` function belongs to
/// one translation unit, and two units may each define a different `helper` —
/// or, far more commonly, include one header and each get their own copy of
/// its `static inline`. Those are genuinely different procedures, and without
/// the unit in the name they collapse into one: the call graph picks whichever
/// module loaded last, and the summary cache files both under one key.
///
/// It is `None` for anything with external linkage, which is the same
/// procedure however many units declare it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Procname {
    pub class: Option<TypeName>,
    pub name: Symbol,
    pub mangled: Option<Symbol>,
    pub unit: Option<Symbol>,
}

impl Procname {
    pub fn simple(name: impl Into<Symbol>) -> Procname {
        Procname {
            class: None,
            name: name.into(),
            mangled: None,
            unit: None,
        }
    }

    pub fn method(class: TypeName, name: impl Into<Symbol>) -> Procname {
        Procname {
            class: Some(class),
            name: name.into(),
            mangled: None,
            unit: None,
        }
    }

    /// Confine this name to one translation unit. See the `unit` field.
    pub fn in_unit(mut self, unit: impl Into<Symbol>) -> Procname {
        self.unit = Some(unit.into());
        self
    }

    pub fn with_mangled(mut self, mangled: impl Into<Symbol>) -> Procname {
        self.mangled = Some(mangled.into());
        self
    }
}

impl fmt::Display for Procname {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(class) = self.class {
            write!(f, "{class}::")?;
        }
        write!(f, "{}", self.name)?;
        if let Some(mangled) = self.mangled {
            write!(f, "<{mangled}>")?;
        }
        // Must appear here. `qed-summaries` content-hashes the *rendered*
        // name (see its `bug_summaries/001`), so a component Display drops is
        // a component the cache conflates — which is exactly the bug the unit
        // exists to fix, reintroduced one layer down.
        if let Some(unit) = self.unit {
            write!(f, "@{unit}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Procname {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// An annotation attached to a procedure, field, or type.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Annotation {
    pub name: Symbol,
    pub args: Vec<Symbol>,
}

impl Annotation {
    pub fn new(name: impl Into<Symbol>) -> Annotation {
        Annotation {
            name: name.into(),
            args: Vec::new(),
        }
    }
}

impl fmt::Display for Annotation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, ".{}", self.name)?;
        if !self.args.is_empty() {
            f.write_str("(")?;
            for (i, arg) in self.args.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{arg}")?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}
