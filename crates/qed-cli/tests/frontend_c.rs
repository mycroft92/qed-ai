//! End-to-end tests for the Clang plugin over well-formed input.
//!
//! Each `.c` / `.cpp` fixture in `clang-plugin/tests/` is compiled with the
//! plugin, and the emitted IR is parsed, validated, and re-printed against a
//! `.qed` golden. Deliberately buggy programs live in `tests/smoke/` and are
//! driven by `smoke.rs` instead.
//!
//! The tests skip when the plugin has not been built, so `cargo test` works on
//! a machine without Clang development headers. Build it with:
//!
//! ```sh
//! cmake -S clang-plugin -B clang-plugin/build \
//!       -DCMAKE_PREFIX_PATH="$(brew --prefix llvm)"
//! cmake --build clang-plugin/build
//! ```
//!
//! Set `QED_BLESS=1` to rewrite the goldens, then read the diff.

mod common;

use std::path::PathBuf;

fn fixtures() -> Vec<PathBuf> {
    let dir = common::repo_root().join("clang-plugin/tests");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "c" || ext == "cpp"))
        .collect();
    found.sort();
    assert!(!found.is_empty(), "no fixtures in {}", dir.display());
    found
}

#[test]
fn fixtures_lower_to_the_expected_ir() {
    if common::unavailable() {
        return;
    }
    for fixture in fixtures() {
        let module = common::lower(&fixture);
        common::check_golden(&fixture, &module);
    }
}

#[test]
fn unsupported_constructs_become_bodiless_declarations() {
    if common::unavailable() {
        return;
    }
    let fixture = common::repo_root().join("clang-plugin/tests/unsupported.c");
    let module = common::lower(&fixture);

    let defined: Vec<String> = module
        .procedures
        .iter()
        .map(|p| p.name().to_string())
        .collect();
    let declared: Vec<String> = module
        .declarations
        .iter()
        .map(|d| d.name.to_string())
        .collect();

    // What we model gets a body; what we do not is declared, never faked.
    assert_eq!(defined, vec!["fine"], "declared: {declared:?}");
    for name in ["comma", "gnu_elvis", "variadic"] {
        assert!(
            declared.iter().any(|d| d == name),
            "`{name}` should be declared without a body; declared: {declared:?}"
        );
    }
    // `read_union` takes a union, which has no representable type — so it
    // cannot even be declared. Dropping it is right: a caller then shows up as
    // an undeclared callee rather than as a call to a mistyped signature.
    assert!(
        !declared.iter().any(|d| d == "read_union"),
        "declared: {declared:?}"
    );
}
