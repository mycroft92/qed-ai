//! Types and the type arena.
//!
//! [`Ty`] is a `u32` handle; [`TyKind`] is the structure it denotes. Types are
//! interned, so structural equality is pointer-cheap and `Ty` is `Copy`.

use crate::intern::Symbol;
use indexmap::IndexSet;
use std::fmt;
use std::sync::{LazyLock, RwLock};

/// Width of an integer type, in bits. Width 1 is the boolean type.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct IntTy {
    pub signed: bool,
    pub bits: u16,
}

impl IntTy {
    pub const fn new(signed: bool, bits: u16) -> IntTy {
        IntTy { signed, bits }
    }
}

impl fmt::Display for IntTy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.bits == 1 {
            f.write_str("bool")
        } else if self.signed {
            write!(f, "i{}", self.bits)
        } else {
            write!(f, "u{}", self.bits)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum FloatTy {
    F32,
    F64,
}

impl fmt::Display for FloatTy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FloatTy::F32 => "f32",
            FloatTy::F64 => "f64",
        })
    }
}

/// The structure of a type.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum TyKind {
    Void,
    Int(IntTy),
    Float(FloatTy),
    Ptr(Ty),
    /// `len == None` is an array of statically unknown length.
    Array { elem: Ty, len: Option<u64> },
    /// A named aggregate. Its fields live in the [`Tenv`](crate::tenv::Tenv),
    /// not here, so a type can be referenced before it is declared.
    Struct(Symbol),
    Fun { params: Vec<Ty>, ret: Ty },
}

static TYPES: LazyLock<RwLock<IndexSet<&'static TyKind>>> =
    LazyLock::new(|| RwLock::new(IndexSet::new()));

/// An interned type.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ty(u32);

impl Ty {
    /// Intern `kind`, returning the type that denotes it.
    pub fn new(kind: TyKind) -> Ty {
        if let Some(index) = TYPES.read().unwrap().get_index_of(&kind) {
            return Ty(index as u32);
        }
        let mut table = TYPES.write().unwrap();
        if let Some(index) = table.get_index_of(&kind) {
            return Ty(index as u32);
        }
        let leaked: &'static TyKind = Box::leak(Box::new(kind));
        Ty(table.insert_full(leaked).0 as u32)
    }

    pub fn kind(self) -> &'static TyKind {
        TYPES.read().unwrap()[self.0 as usize]
    }

    pub fn void() -> Ty {
        Ty::new(TyKind::Void)
    }

    pub fn bool() -> Ty {
        Ty::int(true, 1)
    }

    pub fn int(signed: bool, bits: u16) -> Ty {
        Ty::new(TyKind::Int(IntTy::new(signed, bits)))
    }

    pub fn i32() -> Ty {
        Ty::int(true, 32)
    }

    pub fn i64() -> Ty {
        Ty::int(true, 64)
    }

    pub fn float(width: FloatTy) -> Ty {
        Ty::new(TyKind::Float(width))
    }

    pub fn ptr(self) -> Ty {
        Ty::new(TyKind::Ptr(self))
    }

    pub fn array(elem: Ty, len: Option<u64>) -> Ty {
        Ty::new(TyKind::Array { elem, len })
    }

    pub fn strukt(name: Symbol) -> Ty {
        Ty::new(TyKind::Struct(name))
    }

    pub fn fun(params: Vec<Ty>, ret: Ty) -> Ty {
        Ty::new(TyKind::Fun { params, ret })
    }

    /// The pointee of a pointer type, or `None` for every other type.
    pub fn pointee(self) -> Option<Ty> {
        match self.kind() {
            TyKind::Ptr(inner) => Some(*inner),
            _ => None,
        }
    }

    pub fn is_void(self) -> bool {
        matches!(self.kind(), TyKind::Void)
    }

    pub fn is_ptr(self) -> bool {
        matches!(self.kind(), TyKind::Ptr(_))
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind() {
            TyKind::Void => f.write_str("void"),
            TyKind::Int(int) => write!(f, "{int}"),
            TyKind::Float(float) => write!(f, "{float}"),
            TyKind::Ptr(inner) => write!(f, "*{inner}"),
            TyKind::Array { elem, len: None } => write!(f, "[]{elem}"),
            TyKind::Array {
                elem,
                len: Some(len),
            } => write!(f, "[{len}]{elem}"),
            TyKind::Struct(name) => write!(f, "{name}"),
            TyKind::Fun { params, ret } => {
                f.write_str("fn(")?;
                for (i, param) in params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{param}")?;
                }
                write!(f, ") -> {ret}")
            }
        }
    }
}

impl fmt::Debug for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

#[cfg(test)]
mod tests {
    use super::{Ty, TyKind};

    #[test]
    fn structurally_equal_types_intern_to_one_handle() {
        assert_eq!(Ty::i32().ptr(), Ty::i32().ptr());
        assert_ne!(Ty::i32().ptr(), Ty::i64().ptr());
    }

    #[test]
    fn displays_nested_structure() {
        let ty = Ty::array(Ty::i32().ptr(), Some(4));
        assert_eq!(ty.to_string(), "[4]*i32");
        assert!(matches!(ty.kind(), TyKind::Array { len: Some(4), .. }));
    }
}
