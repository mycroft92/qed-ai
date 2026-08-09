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

// -- scope balance -----------------------------------------------------------
//
// A `var_begin` with no matching end on some path means the IR claims a local
// outlives its block. Everything reasoning about the lifetime of a stack
// address inherits that claim, so the frontend gets checked rather than
// trusted — a golden test cannot catch this, because an absent construct is
// recorded as an absence and never questioned.

#[test]
fn a_lifetime_left_open_on_one_path_is_reported() {
    let module = qed_textual::parse_module(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    ret 1

  #else [prune]:
    prune [if] not %n0 !3:7
    exit_scope &x !6:3
    ret 2
}
"#,
    )
    .unwrap();

    let found: Vec<String> = qed_ir::validate(&module)
        .iter()
        .filter(|d| d.message.contains("lifetime never ends"))
        .map(ToString::to_string)
        .collect();

    assert_eq!(found.len(), 1, "one unbalanced path: {found:?}");
    assert!(found[0].contains("&x"), "{found:?}");
}

#[test]
fn a_lifetime_ended_on_every_path_is_fine() {
    let module = qed_textual::parse_module(
        r#"
.language = c
define f(&c : i32) : i32 !1:1 {
  local &x : i32;

  #entry [start]:
    var_begin &x : i32 !2:7
    %n0 = load &c : i32 !3:7
    jmp #then, #else

  #then [prune]:
    prune [if] %n0 !3:7
    exit_scope &x !4:5
    ret 1

  #else [prune]:
    prune [if] not %n0 !3:7
    exit_scope &x !6:3
    ret 2
}
"#,
    )
    .unwrap();

    assert!(
        !qed_ir::validate(&module)
            .iter()
            .any(|d| d.message.contains("lifetime never ends"))
    );
}

#[test]
fn a_lifetime_left_open_around_a_loop_is_reported() {
    // The back edge means the entry state is joined more than once; the check
    // has to reach a fixpoint rather than visiting each node once.
    let module = qed_textual::parse_module(
        r#"
.language = c
define f(&n : i32) : i32 !1:1 {
  local &acc : i32;

  #entry [start]:
    var_begin &acc : i32 !2:7
    store &acc <- 0 : i32 !2:13
    jmp #head

  #head [join]:
    %n0 = load &n : i32 !3:10
    jmp #body, #exit

  #body [prune]:
    prune [while] %n0 !3:10
    jmp #head

  #exit [prune]:
    prune [while] not %n0 !3:10
    ret 0
}
"#,
    )
    .unwrap();

    assert!(
        qed_ir::validate(&module)
            .iter()
            .any(|d| d.message.contains("lifetime never ends")),
        "acc is never closed on the way out of the loop"
    );
}

#[test]
fn a_procedure_with_no_scope_metadata_is_not_reported() {
    // Hand-written IR routinely omits scope metadata entirely, and checker
    // tests are full of it. Absence of `var_begin` is not an imbalance.
    let module = qed_textual::parse_module(
        r#"
.language = c
define f(&a : i32) : i32 !1:1 {
  #entry [start]:
    %n0 = load &a : i32 !2:10
    ret %n0
}
"#,
    )
    .unwrap();

    assert!(
        !qed_ir::validate(&module)
            .iter()
            .any(|d| d.message.contains("lifetime never ends"))
    );
}
