//! Golden-file tests for IR well-formedness.
//!
//! Each `.qed` file in `tests/invalid/` is deliberately broken; its `.expected`
//! neighbour lists the diagnostics it should produce, one per line, in order.
//! Writing the broken programs as real IR keeps the checks honest — a rule
//! that only fires on a hand-built `Module` is a rule no frontend can trip.
//!
//! Set `QED_BLESS=1` to rewrite the `.expected` files, then read the diff.

use qed_ir::validate::{Severity, validate};
use std::fs;
use std::path::{Path, PathBuf};

fn cases(dir: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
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
fn broken_programs_produce_the_expected_diagnostics() {
    let mut mismatches = Vec::new();

    for path in cases("tests/invalid") {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let source = fs::read_to_string(&path).unwrap();
        let module = qed_textual::parse_module(&source)
            .unwrap_or_else(|e| panic!("{name}: fixture should parse, but: {e}"));

        let actual: String = validate(&module)
            .iter()
            .map(|d| format!("{d}\n"))
            .collect();
        assert!(
            !actual.is_empty(),
            "{name}: fixture is supposed to be broken but validated cleanly"
        );

        let expected_path = path.with_extension("expected");
        let expected = fs::read_to_string(&expected_path).unwrap_or_default();
        if actual != expected {
            if blessing() {
                fs::write(&expected_path, &actual).unwrap();
                continue;
            }
            mismatches.push(format!(
                "{name}\n---- expected ----\n{expected}---- actual ----\n{actual}"
            ));
        }
    }

    assert!(mismatches.is_empty(), "\n{}", mismatches.join("\n"));
}

#[test]
fn the_valid_programs_are_well_formed() {
    // The round-trip fixtures double as a corpus: if a rule here fires on one
    // of them, either the rule or the fixture is wrong, and both are worth
    // knowing about.
    for path in cases("tests/ir") {
        let name = path.file_name().unwrap().to_string_lossy();
        let source = fs::read_to_string(&path).unwrap();
        let module = qed_textual::parse_module(&source).unwrap();
        let problems: Vec<String> = validate(&module)
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.to_string())
            .collect();
        assert!(problems.is_empty(), "{name}:\n  {}", problems.join("\n  "));
    }
}

#[test]
fn undeclared_callees_are_reported_separately() {
    // Calling something this module does not define is normal — it is a
    // scheduling input, not an error.
    let module = qed_textual::parse_module(
        "define f() : void {\n  #e:\n    call elsewhere() : void\n    ret\n}\n",
    )
    .unwrap();
    let missing = qed_ir::validate::undeclared_callees(&module);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].to_string(), "elsewhere");
    assert!(qed_ir::validate::is_well_formed(&module));
}
