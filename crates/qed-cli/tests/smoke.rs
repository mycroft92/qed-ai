//! The smoke suite: buggy C and C++ programs run through the Clang plugin.
//!
//! **These tests do not detect the bugs.** QED has no checkers yet. What they
//! assert is that the plugin lowers defective code faithfully — the IR parses,
//! it is well-formed, and it still contains the evidence a checker will need.
//! That makes the suite the corpus the first domains get written against, and
//! it catches the failure mode that would otherwise go unnoticed: a lowering
//! that quietly drops the very construct the bug lives in.
//!
//! Each fixture pairs `intra_*` and `inter_*` variants of the *same* defect,
//! one inside a single procedure and one split across a call boundary, plus
//! `safe_*` controls that must never be reported. The pair says exactly which
//! machinery a checker is exercising: the intra case needs a domain and a
//! fixpoint, the inter case additionally needs a callee summary.
//!
//! # Running one
//!
//! ```sh
//! cargo test --test smoke null_deref        # one fixture
//! cargo test --test smoke -- --nocapture    # all, with output
//! ```
//!
//! To read the IR for a fixture rather than test it:
//!
//! ```sh
//! ./clang-plugin/smoke.sh null_deref
//! ```
//!
//! `QED_BLESS=1` rewrites the `.qed` goldens.

mod common;

use qed_ir::{Module, Terminator};
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    common::repo_root().join("clang-plugin/tests/smoke").join(name)
}

/// Lower a fixture, check well-formedness, and compare against its golden.
fn check(name: &str) {
    if common::unavailable() {
        return;
    }
    let path = fixture(name);
    let module = common::lower(&path);
    common::check_golden(&path, &module);
}

/// The procedures a module defines, by name.
fn defined(module: &Module) -> Vec<String> {
    module.procedures.iter().map(|p| p.name().to_string()).collect()
}

/// Whether `proc` has an `unreachable` terminator reachable from its entry —
/// which is how the lowering marks a value-returning procedure that can fall
/// off the end.
fn falls_off_the_end(module: &Module, proc_name: &str) -> bool {
    let proc = module
        .procedures
        .iter()
        .find(|p| p.name().to_string() == proc_name)
        .unwrap_or_else(|| {
            panic!("no procedure `{proc_name}`; defined: {:?}", defined(module))
        });

    let mut reached = vec![false; proc.nodes().len()];
    let mut stack = vec![proc.start()];
    while let Some(id) = stack.pop() {
        if std::mem::replace(&mut reached[id.0 as usize], true) {
            continue;
        }
        stack.extend(proc.node(id).succs());
    }
    proc.nodes()
        .iter()
        .any(|n| reached[n.id.0 as usize] && matches!(n.terminator, Terminator::Unreachable))
}

// ---------------------------------------------------------------- fixtures

#[test]
fn null_deref() {
    check("null_deref.c");
}

#[test]
fn array_bounds() {
    check("array_bounds.c");
}

#[test]
fn missing_return() {
    check("missing_return.c");
}

#[test]
fn use_after_free() {
    check("use_after_free.c");
}

#[test]
fn memory_leak() {
    check("memory_leak.c");
}

#[test]
fn uninitialized() {
    check("uninitialized.c");
}

#[test]
fn divide_by_zero() {
    check("divide_by_zero.c");
}

#[test]
fn cxx_dispatch() {
    check("cxx_dispatch.cpp");
}

// ------------------------------------------------------- structural claims
//
// Properties a checker will rely on. Unlike the goldens, these survive
// unrelated changes to how the lowering names things.

#[test]
fn missing_return_is_marked_in_the_ir() {
    if common::unavailable() {
        return;
    }
    let module = common::lower(&fixture("missing_return.c"));

    // Every defective procedure can reach an `unreachable` terminator, so the
    // bug site is in the IR rather than something a checker has to infer.
    for name in [
        "intra_no_return",
        "falls_off_the_end",
        "intra_one_branch_returns",
        "returns_only_when_positive",
        "intra_return_in_loop_only",
        "find_three",
        "intra_switch_without_default",
    ] {
        assert!(
            falls_off_the_end(&module, name),
            "`{name}` falls off the end, but nothing in its IR says so"
        );
    }

    // And the correct ones do not, which is what makes the marker usable.
    for name in ["safe_all_paths_return", "safe_void_falls_through"] {
        assert!(
            !falls_off_the_end(&module, name),
            "`{name}` returns on every path, but its IR claims otherwise"
        );
    }
}

#[test]
fn every_fixture_pairs_intra_and_inter_variants() {
    if common::unavailable() {
        return;
    }
    for name in [
        "null_deref.c",
        "array_bounds.c",
        "missing_return.c",
        "use_after_free.c",
        "memory_leak.c",
        "uninitialized.c",
        "divide_by_zero.c",
        "cxx_dispatch.cpp",
    ] {
        let module = common::lower(&fixture(name));
        let names = defined(&module);
        let intra = names.iter().filter(|n| n.starts_with("intra_")).count();
        let inter = names.iter().filter(|n| n.starts_with("inter_")).count();
        let safe = names.iter().filter(|n| n.starts_with("safe_")).count();
        assert!(
            intra > 0 && inter > 0 && safe > 0,
            "{name}: expected intra_/inter_/safe_ variants, found \
             {intra} intra, {inter} inter, {safe} safe in {names:?}"
        );
    }
}

#[test]
fn interprocedural_variants_keep_their_call_edges() {
    if common::unavailable() {
        return;
    }
    // An `inter_` case is only interprocedural if the call survives lowering.
    // If a callee were inlined or dropped, the fixture would silently become
    // an intra case and stop testing what it claims to.
    let module = common::lower(&fixture("null_deref.c"));
    let callees = qed_ir::validate::undeclared_callees(&module);
    assert!(
        callees.is_empty(),
        "every callee should be defined in this fixture, missing: {callees:?}"
    );

    let inter = module
        .procedures
        .iter()
        .find(|p| p.name().to_string() == "inter_null_argument")
        .expect("fixture defines inter_null_argument");
    let has_call = inter
        .nodes()
        .iter()
        .flat_map(|n| &n.instrs)
        .any(|i| matches!(i, qed_ir::Instr::Call { .. }));
    assert!(has_call, "inter_null_argument lost its call edge");
}
