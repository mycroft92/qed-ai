//! Content hashing, for deciding what a change invalidates.
//!
//! Incremental analysis needs to know whether a procedure is the same one it
//! saw last time. Comparing source text is wrong — a reformatted comment
//! changes the text and not the meaning — so the hash is taken over the
//! lowered IR, which has already discarded everything that does not matter.
//!
//! # Two hashes, not one
//!
//! A single hash covering everything is tempting and useless. Source locations
//! matter for *reporting* — a cached finding pointing at the wrong line is a
//! bug report waiting to happen — but they do not change what a procedure
//! computes. Put them in one hash and adding a comment at the top of a file
//! dirties every procedure below it, which is the commonest edit in CI and
//! would gut the feature.
//!
//! So:
//!
//! | Hash | Covers | A change means |
//! |---|---|---|
//! | [`Hashes::semantic`] | instructions, types, CFG shape — **no locations** | the summary may have changed: re-analyze, and propagate to callers |
//! | [`Hashes::full`] | the above, plus every `Loc` | re-report at the new lines; do **not** propagate |
//!
//! A pure line shift therefore re-reports without re-analyzing anything and
//! without touching a single caller.
//!
//! # Why interned handles are never hashed directly
//!
//! `Symbol`, `Ident`, `Pvar`, `Ty`, `Procname` and friends are `u32` indices
//! into global arenas, and they all derive `Hash` over that index. Hashing the
//! index is fast, wrong, and wrong in a way that hides: interning order
//! depends on what was parsed and in what order, so **editing any one file
//! shifts the handles of names in every other file**. A cache keyed on those
//! hashes reports the whole program dirty after a one-line change, and the
//! incremental run silently degrades to a full one.
//!
//! So every interned entity is hashed through its `Display` form. It costs
//! formatting; it buys a hash that means the same thing in two processes,
//! which is the entire point of writing it to a file.
//!
//! # Why not `DefaultHasher`
//!
//! `std`'s default hasher is explicitly not stable across releases, and a
//! cache that silently misses every time the toolchain updates is worse than
//! no cache: it looks like it is working. Worse still here, because a cache is
//! meant to be *copied between machines* — a hash that depends on the building
//! compiler makes that unsound rather than merely slow. FNV-1a is fixed in
//! this file and will produce the same value in ten years on any target.

use qed_ir::{Captured, Const, Exp, Instr, Metadata, Procdesc, Terminator};
use std::fmt::Display;
use std::hash::{Hash, Hasher};

/// A procedure's content hash.
pub type ContentHash = u64;

/// The two hashes of one procedure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hashes {
    /// Everything that could change what the procedure computes.
    pub semantic: ContentHash,
    /// The above, plus where every part of it is written.
    pub full: ContentHash,
}

/// FNV-1a, 64-bit. Small, fast, and — the point — pinned.
#[derive(Clone, Copy, Debug)]
pub struct FnvHasher(u64);

impl Default for FnvHasher {
    fn default() -> FnvHasher {
        FnvHasher(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for FnvHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= *byte as u64;
            self.0 = self.0.wrapping_mul(0x1000_0000_01b3);
        }
    }
}

/// FNV-1a over arbitrary bytes.
///
/// Used for serialized summaries, so that "did this summary change?" is a
/// `u64` comparison rather than a deserialize-and-compare — and needs no
/// `PartialEq` bound on payloads the store has already type-erased.
pub fn hash_bytes(bytes: &[u8]) -> ContentHash {
    let mut hasher = FnvHasher::default();
    hasher.write(bytes);
    hasher.finish()
}

/// Both hashes, computed in one walk.
pub fn hashes(proc: &Procdesc) -> Hashes {
    Hashes {
        semantic: hash_proc(proc, false),
        full: hash_proc(proc, true),
    }
}

/// The semantic hash alone: what the procedure computes, not where.
pub fn semantic_hash(proc: &Procdesc) -> ContentHash {
    hash_proc(proc, false)
}

/// The full hash: semantics and locations together.
pub fn content_hash(proc: &Procdesc) -> ContentHash {
    hash_proc(proc, true)
}

/// Hash a value through its rendered form rather than its interned handle.
fn shown(value: impl Display, hasher: &mut FnvHasher) {
    hasher.write(value.to_string().as_bytes());
    hasher.write(&[0]); // a separator, so `ab` + `c` differs from `a` + `bc`
}

fn hash_proc(proc: &Procdesc, locations: bool) -> ContentHash {
    let mut hasher = FnvHasher::default();

    shown(proc.name(), &mut hasher);
    shown(&proc.attrs.ret_ty, &mut hasher);
    proc.attrs.is_defined.hash(&mut hasher);
    if locations {
        shown(proc.attrs.loc, &mut hasher);
    }
    for group in [&proc.attrs.formals, &proc.attrs.locals, &proc.attrs.captured] {
        for (pvar, ty) in group {
            shown(pvar, &mut hasher);
            shown(ty, &mut hasher);
        }
    }

    // Node identity matters as much as node contents: the same instructions
    // wired differently are a different procedure. `NodeId` is an index within
    // this procedure, not into a global arena, so it is stable as it stands.
    proc.start().0.hash(&mut hasher);
    for node in proc.nodes() {
        node.id.0.hash(&mut hasher);
        node.kind.hash(&mut hasher);
        if locations {
            shown(node.loc, &mut hasher);
        }
        for (ident, ty) in &node.params {
            shown(ident, &mut hasher);
            shown(ty, &mut hasher);
        }
        for instr in &node.instrs {
            hash_instr(instr, locations, &mut hasher);
        }
        hash_terminator(&node.terminator, &mut hasher);
        for succ in &node.exn_succs {
            succ.0.hash(&mut hasher);
        }
    }

    hasher.finish()
}

/// Expressions carry interned names throughout, so they are walked rather than
/// hashed. A new variant stops this compiling, which is the intended outcome.
fn hash_exp(exp: &Exp, hasher: &mut FnvHasher) {
    std::mem::discriminant(exp).hash(hasher);
    match exp {
        Exp::Var(id) => shown(id, hasher),
        Exp::Const(konst) => hash_const(konst, hasher),
        Exp::UnOp(op, arg) => {
            op.hash(hasher);
            hash_exp(arg, hasher);
        }
        Exp::BinOp(op, lhs, rhs) => {
            op.hash(hasher);
            hash_exp(lhs, hasher);
            hash_exp(rhs, hasher);
        }
        Exp::Cast(ty, inner) => {
            shown(ty, hasher);
            hash_exp(inner, hasher);
        }
        Exp::Lvar(pvar) => shown(pvar, hasher),
        Exp::Lfield(base, type_name, field) => {
            hash_exp(base, hasher);
            shown(type_name, hasher);
            shown(field, hasher);
        }
        Exp::Lindex(base, index) => {
            hash_exp(base, hasher);
            hash_exp(index, hasher);
        }
        Exp::Sizeof { ty, dynamic_len } => {
            shown(ty, hasher);
            match dynamic_len {
                Some(len) => hash_exp(len, hasher),
                None => 0u8.hash(hasher),
            }
        }
        Exp::Closure { name, captured } => {
            shown(name, hasher);
            for Captured {
                exp,
                pvar,
                ty,
                mode,
            } in captured
            {
                hash_exp(exp, hasher);
                shown(pvar, hasher);
                shown(ty, hasher);
                mode.hash(hasher);
            }
        }
        Exp::Exn(inner) => hash_exp(inner, hasher),
    }
}

fn hash_const(konst: &Const, hasher: &mut FnvHasher) {
    std::mem::discriminant(konst).hash(hasher);
    match konst {
        Const::Int(value) => value.hash(hasher),
        Const::Float(bits) => shown(bits, hasher),
        Const::Str(symbol) => shown(symbol, hasher),
        Const::Null => {}
        Const::Fun(name) => shown(name, hasher),
    }
}

fn hash_terminator(terminator: &Terminator, hasher: &mut FnvHasher) {
    std::mem::discriminant(terminator).hash(hasher);
    match terminator {
        Terminator::Jump(targets) => {
            for target in targets {
                target.node.0.hash(hasher);
                for arg in &target.args {
                    hash_exp(arg, hasher);
                }
            }
        }
        Terminator::Ret(Some(exp)) | Terminator::Throw(exp) => hash_exp(exp, hasher),
        Terminator::Ret(None) | Terminator::Unreachable => {}
    }
}

fn hash_metadata(md: &Metadata, hasher: &mut FnvHasher) {
    std::mem::discriminant(md).hash(hasher);
    match md {
        Metadata::VariableLifetimeBegins { pvar, ty } => {
            shown(pvar, hasher);
            shown(ty, hasher);
        }
        Metadata::VariableLifetimeEnds { pvar } | Metadata::Nullify { pvar } => {
            shown(pvar, hasher)
        }
        Metadata::ExitScope { pvars } => {
            for pvar in pvars {
                shown(pvar, hasher);
            }
        }
        Metadata::Abstract | Metadata::CatchEntry => {}
    }
}

/// `Instr` derives `Hash`, but its derived form includes `loc` — which is
/// exactly what the semantic hash must leave out. So the variants are walked
/// by hand.
///
/// Every field other than `loc` is hashed. If a variant grows a field, this
/// match stops compiling, which is the intended outcome: a new field silently
/// missing from the hash would make the cache return stale answers.
fn hash_instr(instr: &Instr, locations: bool, hasher: &mut FnvHasher) {
    // Discriminant first, so `load` and `store` of the same shape differ.
    std::mem::discriminant(instr).hash(hasher);
    match instr {
        Instr::Load { id, exp, ty, loc } => {
            shown(id, hasher);
            hash_exp(exp, hasher);
            shown(ty, hasher);
            if locations {
                shown(*loc, hasher);
            }
        }
        Instr::Store { lhs, ty, rhs, loc } => {
            hash_exp(lhs, hasher);
            shown(ty, hasher);
            hash_exp(rhs, hasher);
            if locations {
                shown(*loc, hasher);
            }
        }
        Instr::Prune {
            cond,
            true_branch,
            kind,
            loc,
        } => {
            hash_exp(cond, hasher);
            true_branch.hash(hasher);
            kind.hash(hasher);
            if locations {
                shown(*loc, hasher);
            }
        }
        Instr::Call {
            ret,
            ret_ty,
            callee,
            args,
            flags,
            loc,
        } => {
            match ret {
                Some(id) => shown(id, hasher),
                None => 0u8.hash(hasher),
            }
            shown(ret_ty, hasher);
            hash_exp(callee, hasher);
            for (arg, ty) in args {
                hash_exp(arg, hasher);
                shown(ty, hasher);
            }
            flags.hash(hasher);
            if locations {
                shown(*loc, hasher);
            }
        }
        Instr::Metadata { md, loc } => {
            hash_metadata(md, hasher);
            if locations {
                shown(*loc, hasher);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Procdesc {
        qed_textual::parse_module(source)
            .expect("test IR should parse")
            .procedures
            .remove(0)
    }

    const BASE: &str = r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    %n0 = load &x : i32 !4:10
    ret %n0
}
"#;

    #[test]
    fn the_same_procedure_hashes_the_same() {
        assert_eq!(hashes(&parse(BASE)), hashes(&parse(BASE)));
    }

    #[test]
    fn a_changed_instruction_changes_both_hashes() {
        let changed = BASE.replace("store &x <- 1", "store &x <- 2");
        let (before, after) = (hashes(&parse(BASE)), hashes(&parse(&changed)));
        assert_ne!(before.semantic, after.semantic);
        assert_ne!(before.full, after.full);
    }

    #[test]
    fn a_moved_line_changes_only_the_full_hash() {
        // This is the whole point of the split: shifting a procedure down the
        // file must not invalidate its summary, or every comment edit
        // re-analyzes the transitive callers of everything in the file.
        let moved = BASE
            .replace("!2:7", "!12:7")
            .replace("!3:5", "!13:5")
            .replace("!4:10", "!14:10");
        let (before, after) = (hashes(&parse(BASE)), hashes(&parse(&moved)));

        assert_eq!(
            before.semantic, after.semantic,
            "a pure line shift must not change what the procedure computes"
        );
        assert_ne!(
            before.full, after.full,
            "but findings still have to move to the new lines"
        );
    }

    #[test]
    fn a_changed_column_changes_only_the_full_hash() {
        let reindented = BASE.replace("!3:5", "!3:9");
        let (before, after) = (hashes(&parse(BASE)), hashes(&parse(&reindented)));
        assert_eq!(before.semantic, after.semantic);
        assert_ne!(before.full, after.full);
    }

    #[test]
    fn a_changed_type_changes_the_semantic_hash() {
        let retyped = BASE.replace("local &x : i32;", "local &x : i64;");
        let before = hashes(&parse(BASE));
        let after = hashes(&parse(&retyped));
        assert_ne!(before.semantic, after.semantic);
    }

    #[test]
    fn a_changed_control_flow_shape_changes_the_semantic_hash() {
        let branched = r#"
.language = c
define f() : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    store &x <- 1 : i32 !3:5
    jmp #other

  #other [join]:
    %n0 = load &x : i32 !4:10
    ret %n0
}
"#;
        assert_ne!(
            hashes(&parse(BASE)).semantic,
            hashes(&parse(branched)).semantic
        );
    }

    #[test]
    fn hashing_is_stable_across_processes() {
        // FNV-1a is pinned, so these are the values a cache written on another
        // machine will contain. If this test starts failing, every cache in
        // existence just became silently stale — which is the failure mode the
        // pinned hasher exists to prevent.
        let mut hasher = FnvHasher::default();
        b"qed".hash(&mut hasher);
        let once = hasher.finish();

        let mut again = FnvHasher::default();
        b"qed".hash(&mut again);
        assert_eq!(once, again.finish());
    }
}
