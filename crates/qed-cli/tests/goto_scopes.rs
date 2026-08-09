//! `goto` and the scopes it leaves, checked against real lowered C.
//!
//! These compile `clang-plugin/tests/goto.c` with the plugin and assert on the
//! IR, rather than being written in textual IR by hand. That is deliberate:
//! the property under test is a *frontend* property, and hand-written IR would
//! test the assertion rather than the lowering.
//!
//! Skips when the plugin is not built, like the other frontend tests.

mod common;

use std::path::PathBuf;

fn lowered() -> String {
    let fixture = common::repo_root().join("clang-plugin/tests/goto.c");
    common::emit(&fixture)
}

fn procedure(ir: &str, name: &str) -> String {
    let start = ir
        .find(&format!("define {name}("))
        .unwrap_or_else(|| panic!("no procedure `{name}` in the lowered IR"));
    let rest = &ir[start..];
    let end = rest.find("\n}").map(|at| at + 2).unwrap_or(rest.len());
    rest[..end].to_string()
}

#[test]
fn a_goto_out_of_a_block_ends_that_block_s_lifetimes() {
    if common::unavailable() {
        return;
    }
    let body = procedure(&lowered(), "cleanup_ladder");

    // Both `goto err_b` edges leave the inner block, so both must end `b`
    // before jumping. Before this was fixed, neither did.
    let jumps: Vec<&str> = body.lines().collect();
    let mut unwound = 0;
    for (at, line) in jumps.iter().enumerate() {
        if line.contains("jmp #label_err_b") {
            let previous = jumps[at.saturating_sub(1)];
            assert!(
                previous.contains("exit_scope &b"),
                "a goto leaving the block holding `b` must end it first,\n\
                 but the line before `{}` was `{}`",
                line.trim(),
                previous.trim()
            );
            unwound += 1;
        }
    }
    assert_eq!(unwound, 2, "both goto edges should have been checked");
}

#[test]
fn a_goto_at_the_same_depth_unwinds_nothing() {
    if common::unavailable() {
        return;
    }
    let body = procedure(&lowered(), "retry_loop");
    for (at, line) in body.lines().enumerate() {
        if line.contains("jmp #label_retry") {
            let previous = body.lines().nth(at.saturating_sub(1)).unwrap_or("");
            assert!(
                !previous.contains("exit_scope"),
                "the label is at the same depth, so nothing leaves scope: `{}`",
                previous.trim()
            );
        }
    }
}

#[test]
fn a_goto_out_of_two_blocks_unwinds_both_innermost_first() {
    if common::unavailable() {
        return;
    }
    let body = procedure(&lowered(), "two_levels");
    let jump = body
        .lines()
        .position(|line| line.contains("jmp #label_done"))
        .expect("the goto should be lowered");
    let lines: Vec<&str> = body.lines().collect();

    assert!(
        lines[jump - 1].contains("exit_scope &mid"),
        "the outer of the two should be closed last: `{}`",
        lines[jump - 1].trim()
    );
    assert!(
        lines[jump - 2].contains("exit_scope &inner"),
        "the inner should be closed first: `{}`",
        lines[jump - 2].trim()
    );
}

#[test]
fn every_procedure_in_the_fixture_has_balanced_scopes() {
    // The property the validator checks, applied to real lowered C. This is
    // the test that would have caught the original gap.
    if common::unavailable() {
        return;
    }
    let module = qed_textual::parse_module(&lowered()).expect("the plugin should emit valid IR");
    let unbalanced: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.message.contains("lifetime never ends"))
        .map(ToString::to_string)
        .collect();

    assert!(
        unbalanced.is_empty(),
        "the frontend left lifetimes open:\n  {}",
        unbalanced.join("\n  ")
    );
}

#[test]
fn an_irreducible_cfg_still_lowers_and_validates() {
    // `goto` into a loop body gives two entries to one cycle. Bourdoncle's
    // ordering handles arbitrary graphs, unlike structural analysis — this
    // pins that the frontend produces it and the validator accepts it.
    if common::unavailable() {
        return;
    }
    let ir = lowered();
    let body = procedure(&ir, "irreducible");
    let entries = body.matches("jmp #label_middle").count();
    assert!(
        entries >= 2,
        "the label should be reachable from inside and outside the loop:\n{body}"
    );

    let module = qed_textual::parse_module(&ir).unwrap();
    assert!(
        qed_ir::validate(&module)
            .iter()
            .all(|d| d.severity != qed_ir::Severity::Error),
        "an irreducible CFG is still well-formed IR"
    );
}

#[allow(dead_code)]
fn unused(_: PathBuf) {}
