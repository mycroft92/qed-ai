//! The type environment: declarations of named aggregates.
//!
//! Struct fields live here rather than inside [`TyKind::Struct`](crate::typ::TyKind::Struct)
//! so that a type can be referenced before it is declared, and so that two
//! translation units agree on a type by name.

use crate::name::{Annotation, Fieldname, Procname, TypeName};
use crate::typ::Ty;
use indexmap::IndexMap;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FieldDecl {
    pub name: Fieldname,
    pub ty: Ty,
    pub annotations: Vec<Annotation>,
}

impl FieldDecl {
    pub fn new(name: Fieldname, ty: Ty) -> FieldDecl {
        FieldDecl {
            name,
            ty,
            annotations: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StructDecl {
    pub name: TypeName,
    /// In declaration order, which is also layout order.
    pub fields: Vec<FieldDecl>,
    pub supers: Vec<TypeName>,
    pub methods: Vec<Procname>,
    pub annotations: Vec<Annotation>,
}

impl StructDecl {
    pub fn new(name: TypeName) -> StructDecl {
        StructDecl {
            name,
            fields: Vec::new(),
            supers: Vec::new(),
            methods: Vec::new(),
            annotations: Vec::new(),
        }
    }

    pub fn field(&self, name: Fieldname) -> Option<&FieldDecl> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// All aggregate declarations known to an analysis.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Tenv {
    structs: IndexMap<TypeName, StructDecl>,
}

impl Tenv {
    pub fn new() -> Tenv {
        Tenv::default()
    }

    pub fn declare(&mut self, decl: StructDecl) {
        self.structs.insert(decl.name, decl);
    }

    pub fn lookup(&self, name: TypeName) -> Option<&StructDecl> {
        self.structs.get(&name)
    }

    pub fn structs(&self) -> impl Iterator<Item = &StructDecl> {
        self.structs.values()
    }

    pub fn is_empty(&self) -> bool {
        self.structs.is_empty()
    }

    /// Resolve `name.field` to its declared type, following supertypes.
    pub fn field_ty(&self, name: TypeName, field: Fieldname) -> Option<Ty> {
        let decl = self.lookup(name)?;
        if let Some(found) = decl.field(field) {
            return Some(found.ty);
        }
        decl.supers
            .iter()
            .find_map(|&super_name| self.field_ty(super_name, field))
    }

    /// `name` and every type it transitively inherits from, `name` first.
    pub fn supers_closure(&self, name: TypeName) -> Vec<TypeName> {
        let mut order = Vec::new();
        let mut stack = vec![name];
        while let Some(current) = stack.pop() {
            if order.contains(&current) {
                continue;
            }
            order.push(current);
            if let Some(decl) = self.lookup(current) {
                stack.extend(decl.supers.iter().rev().copied());
            }
        }
        order
    }
}
