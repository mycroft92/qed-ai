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
    // A `static inline` helper from a project header is lowered — and its name
    // is qualified by the unit, because each including unit gets its *own*
    // copy. Three units include this header, so there are three `clamp`s.
    assert!(
        validate_ir.contains("define clamp@"),
        "a `static inline` helper from a project header should be lowered, \
         qualified by its unit:\n{validate_ir}"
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

// -- the CLI surface --------------------------------------------------------
//
// One way to say a thing, and a refusal when two options contradict. These are
// cheap to test and expensive to notice by hand once the surface has grown.

fn run(args: &[&str]) -> (String, Option<i32>) {
    let out = Command::new(qed()).args(args).output().expect("qed");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (text, out.status.code())
}

#[test]
fn selecting_and_disabling_the_same_checker_is_refused() {
    // This used to run zero checkers and print "No issues found." — a clean
    // bill of health from an analysis that never happened, which is the exact
    // failure the coverage reporting exists to prevent.
    let (text, code) = run(&[
        "analyze",
        "--checkers",
        "liveness",
        "--disable",
        "liveness",
        "nonexistent.qed",
    ]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("no checkers to run"), "{text}");
}

#[test]
fn sequential_and_jobs_are_not_the_same_knob() {
    // `--jobs` sizes the worker pool; `--sequential` bypasses the scheduler.
    // Asking for both is a contradiction, and silently letting one win hides
    // which one did.
    let (text, code) = run(&["analyze", "--jobs", "4", "--sequential", "nonexistent.qed"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("--sequential"), "{text}");
}

#[test]
fn cache_modifiers_need_a_cache() {
    // `--require-warm` always said so. `--rebuild` used to be a silent no-op,
    // which is worse than an error: someone asking for a rebuild and getting
    // an ordinary run has no way to tell.
    for flag in ["--rebuild", "--require-warm"] {
        let (text, code) = run(&["analyze", flag, "nonexistent.qed"]);
        assert_eq!(code, Some(2), "{flag}: {text}");
        assert!(text.contains("needs `--cache"), "{flag}: {text}");
    }
}

#[test]
fn a_spec_and_loose_files_are_not_combined() {
    // Two ways to name the same input, meaning different things. Refused
    // rather than merged, because merging would silently analyze a scope the
    // spec does not describe.
    let (text, code) = run(&["analyze", "--spec", "b.json", "loose.qed"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("not both"), "{text}");
}

#[test]
fn errors_only_has_exactly_one_spelling() {
    // `--quiet` was an undocumented second name for `--errors-only`.
    let (text, code) = run(&["check", "--quiet", "nonexistent.qed"]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("unknown option"), "{text}");
}

#[test]
fn every_run_says_what_it_did() {
    // A full build from a spec is a first-class mode, not a mistake: the
    // nightly, the first run on a machine, any run before a cache exists. So
    // this is symmetry rather than a warning — a cached run reports what it
    // reused, an uncached one reports that it did the lot.
    if common::unavailable() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("qed-spec-nocache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let spec = write_project(&dir);
    let spec_arg = spec.display().to_string();

    assert!(
        Command::new(qed())
            .args(["build", "--spec", &spec_arg])
            .output()
            .expect("qed build")
            .status
            .success()
    );

    let (uncached, code) = run(&["analyze", "--spec", &spec_arg]);
    assert_ne!(code, Some(2), "a full run is not an error:\n{uncached}");
    assert!(
        uncached.contains("in full"),
        "an uncached run should report what it analyzed:\n{uncached}"
    );

    let cache = dir.join("qed.cache");
    let (cached, _) = run(&[
        "analyze",
        "--spec",
        &spec_arg,
        "--cache",
        &cache.display().to_string(),
    ]);
    assert!(
        cached.contains("reused"),
        "a cached run should report what it reused:\n{cached}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_multi_artifact_build_warms_its_cache() {
    // Two artifacts sharing a library procedure. Before the cache learned
    // about artifacts, each run evicted the other's procedures and the pair
    // never reached full reuse — and worse, one artifact reused a summary
    // computed under the other's link context. See
    // crates/qed-summaries/bug_summaries/002.
    if common::unavailable() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("qed-spec-warm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let spec = write_project(&dir);
    let spec_arg = spec.display().to_string();
    let cache = dir.join("qed.cache").display().to_string();

    assert!(
        Command::new(qed())
            .args(["build", "--spec", &spec_arg])
            .output()
            .expect("qed build")
            .status
            .success()
    );

    let args = ["analyze", "--spec", &spec_arg, "--cache", &cache];
    let (first, _) = run(&args);
    assert!(first.contains("reused 0 from cache"), "cold run:\n{first}");

    // Nothing changed, so the second run should analyze nothing at all — in
    // *both* artifacts.
    let (second, _) = run(&args);
    let analyzed_none = second.matches("analyzed 0 procedure(s)").count();
    assert_eq!(
        analyzed_none, 2,
        "both artifacts should be fully warm on the second run:\n{second}"
    );

    // And it must stay warm: the failure mode was a stable oscillation, not a
    // one-off.
    let (third, _) = run(&args);
    assert_eq!(
        third.matches("analyzed 0 procedure(s)").count(),
        2,
        "the cache should stay warm:\n{third}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn internal_linkage_is_qualified_by_translation_unit() {
    // Three units include one header, so each compiles its own `clamp`. Before
    // the unit qualifier they all claimed the name `clamp`: the call graph took
    // whichever module loaded last and the summary cache filed all three under
    // one key, silently. Nothing warned.
    //
    // External linkage must *not* be qualified, or a cross-unit call stops
    // resolving — which is the failure this fix could easily have caused.
    if common::unavailable() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("qed-spec-tu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let spec = write_project(&dir);
    let spec_arg = spec.display().to_string();

    assert!(
        Command::new(qed())
            .args(["build", "--spec", &spec_arg])
            .output()
            .expect("qed build")
            .status
            .success()
    );

    let mut names = Vec::new();
    for unit in ["validate", "main", "tool"] {
        let ir = std::fs::read_to_string(dir.join(format!("build/{unit}.qed"))).unwrap();
        let clamp = ir
            .lines()
            .find(|l| l.starts_with("define clamp"))
            .unwrap_or_else(|| panic!("{unit}.qed has no clamp:\n{ir}"))
            .to_string();
        names.push(clamp);

        // The call site inside a unit names that unit's own copy.
        if unit == "validate" {
            assert!(
                ir.contains("call clamp@validate_c_"),
                "a call to a static helper should name the local copy:\n{ir}"
            );
        }
        // External linkage stays bare, so cross-unit calls still resolve.
        if unit == "main" {
            assert!(
                ir.contains("call validate("),
                "an external-linkage call must not be qualified:\n{ir}"
            );
        }
    }

    names.sort();
    names.dedup();
    assert_eq!(
        names.len(),
        3,
        "each unit's `clamp` should be a distinct procedure: {names:#?}"
    );
}

// -- issue types a checker declares unready ---------------------------------

/// Write a procedure that divides by an unconstrained value that is not a
/// parameter (a parameter would be a requirement on callers), which is
/// `maybe-divide-by-zero` and nothing else.
fn maybe_divisor(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("maybe.qed");
    std::fs::write(
        &path,
        ".language = c\n\
         define f() : i32 !1:1 {\n\
         \x20 #entry [start]:\n\
         \x20   %n0 = call rand() : i32 !2:7\n\
         \x20   ret 100 / %n0\n\
         }\n",
    )
    .unwrap();
    path
}

#[test]
fn an_off_by_default_issue_type_is_hidden_but_counted() {
    // `default_on: false` was read only by `checkers list` for a while, so a
    // bucket its own checker called unready reported on every run. The claim
    // is enforced now — and enforced *loudly*, because a filter nobody is told
    // about is how a report becomes a thing people stop trusting.
    let dir = std::env::temp_dir().join("qed-default-on");
    let path = maybe_divisor(&dir);

    let (text, _) = run(&["analyze", path.to_str().unwrap()]);
    assert!(
        !text.contains("2:7: P1"),
        "the off-by-default finding should not be in the report:\n{text}"
    );
    assert!(
        text.contains("maybe-divide-by-zero") && text.contains("hidden"),
        "hiding it must say so, and name it:\n{text}"
    );
    assert!(
        text.contains("--checkers divide-by-zero"),
        "and say how to see it:\n{text}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn naming_the_checker_asks_for_everything_it_reports() {
    // Otherwise `default_on: false` would mean "unreachable" rather than "not
    // by default", and there would be no way to run the bucket at all.
    let dir = std::env::temp_dir().join("qed-default-on-explicit");
    let path = maybe_divisor(&dir);

    let (text, _) = run(&[
        "analyze",
        "--checkers",
        "divide-by-zero",
        path.to_str().unwrap(),
    ]);
    assert!(
        text.contains("maybe-divide-by-zero") && text.contains("the divisor here can be zero"),
        "asking for the checker should report its off-by-default type:\n{text}"
    );
    assert!(
        !text.contains("hidden"),
        "and nothing should have been hidden:\n{text}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
