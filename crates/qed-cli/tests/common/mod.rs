//! Shared plumbing for the tests that drive the Clang plugin.

use qed_ir::Module;
use qed_ir::validate::{Severity, validate};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

pub fn plugin_path() -> Option<PathBuf> {
    let build = repo_root().join("clang-plugin/build");
    ["qed-emit-ir.so", "qed-emit-ir.dylib"]
        .iter()
        .map(|name| build.join(name))
        .find(|path| path.exists())
}

/// A Clang new enough to load the plugin. Homebrew's is preferred over the
/// system one, whose headers the plugin was not built against.
pub fn clang_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("QED_CLANG") {
        return Some(PathBuf::from(explicit));
    }
    [
        "/opt/homebrew/opt/llvm/bin/clang",
        "/usr/local/opt/llvm/bin/clang",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|path| path.exists())
}

pub fn blessing() -> bool {
    std::env::var("QED_BLESS").is_ok_and(|value| value == "1")
}

/// `true` when the plugin has not been built, in which case the caller should
/// skip rather than fail — `cargo test` has to work without Clang's headers.
pub fn unavailable() -> bool {
    if plugin_path().is_some() && clang_path().is_some() {
        return false;
    }
    eprintln!(
        "skipping: build the plugin first —\n  \
         cmake -S clang-plugin -B clang-plugin/build -DCMAKE_PREFIX_PATH=\"$(brew --prefix llvm)\"\n  \
         cmake --build clang-plugin/build"
    );
    true
}

/// Compile `fixture` with the plugin and return the textual IR it emitted.
pub fn emit(fixture: &Path) -> String {
    let plugin = plugin_path().expect("caller checked availability");
    let clang = clang_path().expect("caller checked availability");
    let name = fixture.file_name().unwrap().to_string_lossy().to_string();

    let mut command = Command::new(&clang);
    if fixture.extension().is_some_and(|ext| ext == "cpp") {
        command.args(["-x", "c++", "-std=c++17"]);
    }
    // The fixtures are deliberately buggy; Clang's own warnings are noise here.
    let output = command
        .arg("-w")
        .arg(format!("-fplugin={}", plugin.display()))
        .args(["-Xclang", "-plugin-arg-qed-emit-ir", "-Xclang", "out=-"])
        .arg("-fsyntax-only")
        .arg(fixture)
        .output()
        .unwrap_or_else(|e| panic!("{name}: cannot run {}: {e}", clang.display()));

    assert!(
        output.status.success(),
        "{name}: clang failed\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Emit, parse, and check well-formedness. Panics with the offending IR on any
/// failure, so a broken fixture is diagnosable from the test output alone.
pub fn lower(fixture: &Path) -> Module {
    let name = fixture.file_name().unwrap().to_string_lossy().to_string();
    let emitted = emit(fixture);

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
    module
}

/// Compare the module's canonical form against the fixture's `.qed` golden.
///
/// The golden holds the *canonical* form, not the plugin's raw output: the
/// plugin parenthesizes defensively on purpose, and reimplementing precedence
/// in C++ is exactly the cleverness that does not belong there.
pub fn check_golden(fixture: &Path, module: &Module) {
    let name = fixture.file_name().unwrap().to_string_lossy().to_string();

    // `.source` holds an absolute path, which differs between machines.
    let canonical: String = qed_textual::print_module(module)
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
    if canonical == golden {
        return;
    }
    if blessing() {
        std::fs::write(&golden_path, &canonical).unwrap();
        return;
    }
    panic!(
        "{name}: emitted IR differs from {}\n\
         re-run with QED_BLESS=1 and read the diff if the change is intended\n\
         ---- golden ----\n{golden}---- emitted ----\n{canonical}",
        golden_path.display()
    );
}
