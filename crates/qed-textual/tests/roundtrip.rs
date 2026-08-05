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
