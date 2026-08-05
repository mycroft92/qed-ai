//! End-to-end tests for the Clang plugin.
//!
//! Each `.c` fixture in `clang-plugin/tests/` is compiled with the plugin, and
//! the emitted IR is parsed, validated, and re-printed. The `.qed` golden holds
//! the **canonical** form, not the plugin's raw output — the plugin emits
//! defensively parenthesized expressions on purpose, and reimplementing
//! precedence in C++ is exactly the cleverness that does not belong there.
//!
//! The test skips when the plugin has not been built, so `cargo test` works on
//! a machine without Clang development headers. Build it with:
//!
//! ```sh
//! cmake -S clang-plugin -B clang-plugin/build \
//!       -DCMAKE_PREFIX_PATH="$(brew --prefix llvm)"
//! cmake --build clang-plugin/build
//! ```
//!
//! Set `QED_BLESS=1` to rewrite the goldens, then read the diff.

use qed_ir::validate::{Severity, validate};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn plugin_path() -> Option<PathBuf> {
    let build = repo_root().join("clang-plugin/build");
    ["qed-emit-ir.so", "qed-emit-ir.dylib"]
        .iter()
        .map(|name| build.join(name))
        .find(|path| path.exists())
}

/// A Clang new enough to load the plugin. Homebrew's is preferred over the
/// system one, whose headers the plugin was not built against.
fn clang_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("QED_CLANG") {
        return Some(PathBuf::from(explicit));
    }
    ["/opt/homebrew/opt/llvm/bin/clang", "/usr/local/opt/llvm/bin/clang"]
        .iter()
        .map(PathBuf::from)
        .find(|path| path.exists())
}

fn blessing() -> bool {
    std::env::var("QED_BLESS").is_ok_and(|value| value == "1")
}

#[test]
fn c_fixtures_lower_to_the_expected_ir() {
    let (Some(plugin), Some(clang)) = (plugin_path(), clang_path()) else {
        eprintln!("skipping: build the plugin first (see this file's header)");
        return;
    };

    let dir = repo_root().join("clang-plugin/tests");
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "c" || ext == "cpp"))
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty(), "no fixtures in {}", dir.display());

    let mut mismatches = Vec::new();

    for fixture in fixtures {
        let name = fixture.file_name().unwrap().to_string_lossy().to_string();
        let mut command = Command::new(&clang);
        if fixture.extension().is_some_and(|ext| ext == "cpp") {
            command.args(["-x", "c++", "-std=c++17"]);
        }
        let output = command
            .arg(format!("-fplugin={}", plugin.display()))
            .args(["-Xclang", "-plugin-arg-qed-emit-ir", "-Xclang", "out=-"])
            .arg("-fsyntax-only")
            .arg(&fixture)
            .output()
            .unwrap_or_else(|e| panic!("{name}: cannot run {}: {e}", clang.display()));

        assert!(
            output.status.success(),
            "{name}: clang failed\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let emitted = String::from_utf8(output.stdout).unwrap();

        let module = qed_textual::parse_module(&emitted).unwrap_or_else(|e| {
            panic!("{name}: the plugin emitted unparseable IR: {e}\n---\n{emitted}")
        });

        let errors: Vec<String> = validate(&module)
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(ToString::to_string)
            .collect();
        assert!(
            errors.is_empty(),
            "{name}: the plugin emitted ill-formed IR:\n  {}",
            errors.join("\n  ")
        );

        // The `.source` directive holds an absolute path, which differs
        // between machines. Everything else is stable.
        let canonical: String = qed_textual::print_module(&module)
            .lines()
            .map(|line| {
                if line.starts_with(".source = ") {
                    format!(".source = \"{name}\"\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect();

        let golden_path = fixture.with_extension("qed");
        let golden = std::fs::read_to_string(&golden_path).unwrap_or_default();
        if canonical != golden {
            if blessing() {
                std::fs::write(&golden_path, &canonical).unwrap();
                continue;
            }
            mismatches.push(format!(
                "{name}\n---- golden ----\n{golden}---- emitted ----\n{canonical}"
            ));
        }
    }

    assert!(mismatches.is_empty(), "\n{}", mismatches.join("\n"));
}

#[test]
fn unsupported_constructs_become_bodiless_declarations() {
    let (Some(plugin), Some(clang)) = (plugin_path(), clang_path()) else {
        eprintln!("skipping: build the plugin first (see this file's header)");
        return;
    };

    let fixture = repo_root().join("clang-plugin/tests/unsupported.c");
    let output = Command::new(&clang)
        .arg(format!("-fplugin={}", plugin.display()))
        .args(["-Xclang", "-plugin-arg-qed-emit-ir", "-Xclang", "out=-"])
        .arg("-fsyntax-only")
        .arg(&fixture)
        .output()
        .unwrap();
    let module = qed_textual::parse_module(&String::from_utf8(output.stdout).unwrap()).unwrap();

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
