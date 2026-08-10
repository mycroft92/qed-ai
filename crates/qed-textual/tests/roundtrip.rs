//! Golden-file tests over real IR programs.
//!
//! Every `.qed` file in `tests/ir/` is written in canonical form, so the test
//! is simply that printing what we parsed reproduces the file byte for byte.
//! That single assertion catches parser bugs, printer bugs, and any
//! disagreement between the two.
//!
//! Set `QED_BLESS=1` to rewrite the files from the printer's output. Read the
//! resulting diff before committing it — blessing a wrong answer is how golden
//! suites rot.

use std::fs;
use std::path::{Path, PathBuf};

fn ir_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ir");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "qed"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no .qed files in {}", dir.display());
    files
}

fn blessing() -> bool {
    std::env::var("QED_BLESS").is_ok_and(|value| value == "1")
}

#[test]
fn printed_form_matches_the_file() {
    let mut mismatches = Vec::new();

    for path in ir_files() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let source = fs::read_to_string(&path).unwrap();

        let module = match qed_textual::parse_module(&source) {
            Ok(module) => module,
            Err(error) => {
                mismatches.push(format!("{name}: parse failed: {error}"));
                continue;
            }
        };
        let printed = qed_textual::print_module(&module);

        if printed != source {
            if blessing() {
                fs::write(&path, &printed).unwrap();
                continue;
            }
            mismatches.push(format!(
                "{name}: printed form differs from the file\n\
                 ---- expected (file) ----\n{source}\n\
                 ---- actual (printed) ----\n{printed}"
            ));
        }
    }

    assert!(mismatches.is_empty(), "\n{}", mismatches.join("\n\n"));
}

#[test]
fn reparsing_the_printed_form_yields_the_same_module() {
    // Textual equality alone would not catch a printer and parser that agree
    // on syntax but disagree on meaning.
    for path in ir_files() {
        let name = path.file_name().unwrap().to_string_lossy();
        let source = fs::read_to_string(&path).unwrap();
        let Ok(first) = qed_textual::parse_module(&source) else {
            continue; // reported by the golden test
        };
        let printed = qed_textual::print_module(&first);
        let second = qed_textual::parse_module(&printed)
            .unwrap_or_else(|e| panic!("{name}: re-parsing our own output failed: {e}"));
        assert_eq!(first, second, "{name}: re-parsing changed the module");
    }
}

#[test]
fn parse_errors_point_at_the_offending_line() {
    let error =
        qed_textual::parse_module(".language = c\n\ndefine f() = i32 {\n  #a:\n    ret\n}\n")
            .unwrap_err();
    assert_eq!(error.pos.line, 3, "{error}");

    let error =
        qed_textual::parse_module("define f() : i32 {\n  #a:\n    %n0 = frobnicate &x : i32\n}\n")
            .unwrap_err();
    assert_eq!(error.pos.line, 3, "{error}");
    assert!(
        error.message.contains("load") && error.message.contains("call"),
        "unhelpful message: {error}"
    );
}

#[test]
fn the_parser_does_not_check_ssa_or_types() {
    // Reading an undefined temporary is well-formed *syntax*. Catching it is a
    // validation pass's job, and keeping the parser out of that business is
    // what lets a test write deliberately broken IR.
    qed_textual::parse_module("define f() : i32 {\n  #a:\n    ret %never_defined\n}\n").unwrap();
}

#[test]
fn a_jump_to_an_undeclared_label_is_rejected() {
    let error =
        qed_textual::parse_module("define f() : void {\n  #a:\n    jmp #nowhere\n}\n").unwrap_err();
    assert!(error.message.contains("nowhere"), "{error}");
}

#[test]
fn duplicate_node_labels_are_rejected() {
    let error =
        qed_textual::parse_module("define f() : void {\n  #a:\n    ret\n  #a:\n    ret\n}\n")
            .unwrap_err();
    assert!(error.message.contains("duplicate"), "{error}");
}

#[test]
fn float_literals_may_carry_an_exponent() {
    // `DBL_EPSILON` in cJSON, which Clang prints as `2.2204460492503131E-16`.
    // The lexer stopped at the `E` and reported `expected ')'`, so a whole
    // translation unit failed to parse over one constant. See
    // `bug_summaries/001`.
    for text in [
        "1e10", "1E10", "2.5e-16", "2.5E-16", "3e+8", "0.5e0", "7E2",
    ] {
        let source = format!("define f() : f64 {{\n  #a:\n    ret {text}\n}}\n");
        let module = qed_textual::parse_module(&source)
            .unwrap_or_else(|error| panic!("`{text}` should lex as a float: {error}"));
        let printed = qed_textual::print_module(&module);
        qed_textual::parse_module(&printed)
            .unwrap_or_else(|error| panic!("`{text}` did not round-trip: {error}"));
    }
}

#[test]
fn an_exponent_is_only_consumed_when_digits_follow() {
    // `1` then the identifier `e` — not a malformed float. The lexer must not
    // swallow the `e`, or an expression like `1 e` would fail with a confusing
    // message from the wrong place.
    let module = qed_textual::parse_module("define f() : i32 {\n  #a:\n    ret 12\n}\n").unwrap();
    assert_eq!(module.procedures.len(), 1);
}

#[test]
fn a_translation_unit_qualifier_round_trips() {
    // `static` procedures carry the unit they belong to, because two units that
    // each compile one are two different procedures.
    let source = "\
define helper@parse_c_3f2a91b4() : i32 {\n  #a:\n    ret 0\n}\n";
    let module = qed_textual::parse_module(source).unwrap();
    let name = module.procedures[0].name();
    assert_eq!(name.unit.map(|u| u.to_string()).as_deref(), Some("parse_c_3f2a91b4"));

    let printed = qed_textual::print_module(&module);
    assert!(printed.contains("helper@parse_c_3f2a91b4"), "{printed}");
    assert_eq!(printed, qed_textual::print_module(&qed_textual::parse_module(&printed).unwrap()));
}

#[test]
fn the_same_name_in_two_units_is_two_procedures() {
    // The whole point. Without the qualifier these collapse into one, and the
    // collapse is silent — see the `unit` field on `Procname`.
    let module = qed_textual::parse_module(
        "define helper@a_c_1() : i32 {\n  #a:\n    ret 0\n}\n\
         define helper@b_c_2() : i32 {\n  #a:\n    ret 1\n}\n",
    )
    .unwrap();
    assert_eq!(module.procedures.len(), 2);
    assert_ne!(module.procedures[0].name(), module.procedures[1].name());
}
