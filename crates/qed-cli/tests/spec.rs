//! The two-phase flow: `qed build --spec` then `qed analyze --spec`.
//!
//! The property under test is the one the split exists for: **phase two needs
//! no toolchain**. Phase one is run with the compiler present, and phase two
//! is then run against nothing but the `.qed` files it wrote — which is what
//! lets a build machine and a CI machine be different machines.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn qed() -> PathBuf {
    // The test binary lives in `target/<profile>/deps/`; the CLI is two up.
    let mut path = std::env::current_exe().unwrap();
    path.pop();
    path.pop();
    path.join("qed")
}

/// A tiny project with a shared header and two executables that both use it.
fn write_project(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    let include = dir.join("include");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&include).unwrap();

    std::fs::write(
        include.join("util.h"),
        "#ifndef UTIL_H\n#define UTIL_H\n\
         struct Config { int retries; int verbose; };\n\
         static inline int clamp(int v, int lo, int hi) { return v < lo ? lo : (v > hi ? hi : v); }\n\
         int validate(const struct Config *c);\n#endif\n",
    )
    .unwrap();
    std::fs::write(
        src.join("validate.c"),
        "#include \"util.h\"\n\
         int validate(const struct Config *c) {\n\
         \x20 if (c->retries < 0) return 0;\n\
         \x20 return clamp(c->retries, 1, 10);\n}\n",
    )
    .unwrap();
    std::fs::write(
        src.join("main.c"),
        "#include \"util.h\"\n\
         int main(void) {\n\
         \x20 struct Config c = {.retries = 3, .verbose = 1};\n\
         \x20 int dead = 42;\n\
         \x20 return validate(&c);\n}\n",
    )
    .unwrap();
    std::fs::write(
        src.join("tool.c"),
        "#include \"util.h\"\n\
         int tool_entry(void) {\n\
         \x20 struct Config c = {0};\n\
         \x20 return validate(&c);\n}\n",
    )
    .unwrap();

    let root = dir.display().to_string();
    let spec = format!(
        r#"{{
  "version": 1,
  "units": [
    {{"id":"u_validate","workdir":"{root}","source":"src/validate.c","language":"c",
     "argv":["clang","-c","-Iinclude","-DNDEBUG","src/validate.c","-o","build/validate.o"],
     "object":"build/validate.o","ir":"build/validate.qed"}},
    {{"id":"u_main","workdir":"{root}","source":"src/main.c","language":"c",
     "argv":["clang","-c","-Iinclude","-DNDEBUG","src/main.c","-o","build/main.o"],
     "object":"build/main.o","ir":"build/main.qed"}},
    {{"id":"u_tool","workdir":"{root}","source":"src/tool.c","language":"c",
     "argv":["clang","-c","-Iinclude","-DNDEBUG","src/tool.c","-o","build/tool.o"],
     "object":"build/tool.o","ir":"build/tool.qed"}}
  ],
  "artifacts": [
    {{"id":"app","kind":"executable","members":["u_validate","u_main"]}},
    {{"id":"tool","kind":"executable","members":["u_validate","u_tool"]}}
  ]
}}"#
    );
    let spec_path = dir.join("build.json");
    std::fs::write(&spec_path, spec).unwrap();
    spec_path
}

#[test]
fn a_captured_build_lowers_then_analyzes() {
    if common::unavailable() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("qed-spec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let spec = write_project(&dir);

    // -- phase one: needs the toolchain -------------------------------------
    let build = Command::new(qed())
        .args(["build", "--spec"])
        .arg(&spec)
        .output()
        .expect("qed build");
    assert!(
        build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );

    for unit in ["validate", "main", "tool"] {
        let ir = dir.join(format!("build/{unit}.qed"));
        assert!(ir.is_file(), "{unit}.qed was not written");
    }

    // The unit's own flags were used: `-Iinclude` is what makes the header
    // resolvable, and `clamp` lives in that header. Without the flags this
    // would not have compiled at all.
    let validate_ir = std::fs::read_to_string(dir.join("build/validate.qed")).unwrap();
    assert!(
        validate_ir.contains("define clamp("),
        "a `static inline` helper from a project header should be lowered:\n{validate_ir}"
    );
    assert!(
        validate_ir.contains("type Config"),
        "a struct from a project header belongs in the Tenv:\n{validate_ir}"
    );
    // The header's prototype must not become a bodiless `declare` beside the
    // `define` — that would read as "this module does not know what this does"
    // about a procedure it fully lowered.
    assert!(
        !validate_ir.contains("declare validate("),
        "a prototype should not shadow its own definition:\n{validate_ir}"
    );

    // -- phase two: needs only the IR ---------------------------------------
    let analyze = Command::new(qed())
        .args(["analyze", "--spec"])
        .arg(&spec)
        .arg("--format")
        .arg("json")
        .output()
        .expect("qed analyze");
    let report = String::from_utf8_lossy(&analyze.stdout);

    assert!(
        report.contains("dead-store"),
        "the dead store in main.c should be found:\n{report}"
    );
    // Findings say which artifact they were found in. `main` is only in `app`.
    assert!(
        report.contains("\"app\""),
        "findings should carry their artifact:\n{report}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase_two_does_not_need_the_compiler() {
    if common::unavailable() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("qed-spec-nocc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let spec = write_project(&dir);

    assert!(
        Command::new(qed())
            .args(["build", "--spec"])
            .arg(&spec)
            .output()
            .expect("qed build")
            .status
            .success()
    );

    // Take the toolchain away. This is the whole point of the split: a full
    // build happens on one machine and the analysis on another, days later,
    // where no compiler and no headers exist.
    std::fs::remove_dir_all(dir.join("src")).unwrap();
    std::fs::remove_dir_all(dir.join("include")).unwrap();

    let analyze = Command::new(qed())
        .args(["analyze", "--spec"])
        .arg(&spec)
        .env("QED_CLANG", "/nonexistent/clang")
        .env("QED_PLUGIN", "/nonexistent/plugin.so")
        .output()
        .expect("qed analyze");

    // Exit 1 means "findings", not "the tool broke" — the distinction the
    // exit codes exist for.
    assert_ne!(
        analyze.status.code(),
        Some(2),
        "analysis should not need a toolchain:\n{}",
        String::from_utf8_lossy(&analyze.stderr)
    );
    assert!(
        String::from_utf8_lossy(&analyze.stdout).contains("dead-store"),
        "the finding should survive the source being gone"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
