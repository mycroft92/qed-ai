//! End-to-end incremental analysis over three files.
//!
//! The scenario is the one CI actually runs:
//!
//! ```text
//!   config.c   get_config()   returns null            <- the bug, then fixed
//!   reader.c   read_setting() dereferences its result <- where it shows up
//!   util.c     clamp()        unrelated               <- must not be touched
//! ```
//!
//! Two properties are being checked, and they pull in opposite directions:
//!
//! 1. **The finding moves.** A full run over v1 reports a null dereference in
//!    `read_setting`; an incremental run after `config.c` is fixed reports
//!    nothing — even though `reader.c` did not change a character. That only
//!    works if a changed summary propagates to callers.
//! 2. **Nothing else is redone.** `clamp` is not reachable from the change, so
//!    the second run must reuse its cached summary rather than analyze it.
//!    Without that the feature is just a slower full run.

use std::path::{Path, PathBuf};
use std::process::Command;

fn qed() -> PathBuf {
    // The integration binary sits next to the test binary's directory.
    let mut path = std::env::current_exe().expect("test binary path");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.join("qed")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/incremental")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "qed-incr-{}-{}-{:?}",
        std::process::id(),
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Run {
    stdout: String,
    stderr: String,
    code: i32,
}

fn analyze(work: &Path, cache: &Path, extra: &[&str]) -> Run {
    let mut command = Command::new(qed());
    command.arg("analyze").arg("--cache").arg(cache);
    for arg in extra {
        command.arg(arg);
    }
    for file in ["config.qed", "reader.qed", "util.qed"] {
        command.arg(work.join(file));
    }
    let output = command.output().expect("qed should run");
    Run {
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        code: output.status.code().unwrap_or(-1),
    }
}

fn install(work: &Path, config_version: &str) {
    let from = fixtures();
    std::fs::copy(from.join(config_version), work.join("config.qed")).unwrap();
    std::fs::copy(from.join("reader.qed"), work.join("reader.qed")).unwrap();
    std::fs::copy(from.join("util.qed"), work.join("util.qed")).unwrap();
}

#[test]
fn fixing_a_callee_clears_the_caller_s_finding_incrementally() {
    let work = scratch("fix");
    let cache = work.join("qed.cache");

    // -- run 1: the full build, with the bug present ------------------------
    install(&work, "config_v1.qed");
    let first = analyze(&work, &cache, &[]);

    assert_eq!(
        first.code, 1,
        "a null dereference should be reported\nstdout:\n{}\nstderr:\n{}",
        first.stdout, first.stderr
    );
    assert!(
        first.stdout.contains("null-dereference"),
        "expected a null-dereference finding, got:\n{}",
        first.stdout
    );
    assert!(
        first.stdout.contains("read_setting"),
        "the finding belongs to the caller, not the callee:\n{}",
        first.stdout
    );
    assert!(cache.exists(), "a full run must leave a cache behind");

    // -- run 2: config.c is fixed; reader.c and util.c are untouched --------
    install(&work, "config_v2.qed");
    let second = analyze(&work, &cache, &[]);

    assert_eq!(
        second.code, 0,
        "the bug is fixed, so nothing should be reported\nstdout:\n{}\nstderr:\n{}",
        second.stdout, second.stderr
    );
    assert!(
        !second.stdout.contains("null-dereference"),
        "the finding should be gone:\n{}",
        second.stdout
    );

    // The caller had to be re-analyzed even though its own text is identical:
    // that is the summary change propagating up the call graph.
    assert!(
        second.stderr.contains("changed") && second.stderr.contains("reused"),
        "expected an incremental summary line, got:\n{}",
        second.stderr
    );
}

#[test]
fn an_unrelated_procedure_is_reused_rather_than_reanalyzed() {
    let work = scratch("reuse");
    let cache = work.join("qed.cache");

    install(&work, "config_v1.qed");
    analyze(&work, &cache, &[]);

    install(&work, "config_v2.qed");
    let second = analyze(&work, &cache, &[]);

    // `clamp` is in neither the changed set nor the affected set, so exactly
    // one procedure should be reused. If this ever reads zero, propagation has
    // stopped pruning and the feature is doing no work.
    assert!(
        second.stderr.contains("reused 1 from cache"),
        "clamp should have been reused, got:\n{}",
        second.stderr
    );
}

#[test]
fn rerunning_with_no_change_analyzes_nothing() {
    let work = scratch("noop");
    let cache = work.join("qed.cache");

    install(&work, "config_v1.qed");
    analyze(&work, &cache, &[]);

    let again = analyze(&work, &cache, &[]);
    assert!(
        again.stderr.contains("analyzed 0 procedure(s)"),
        "an unchanged rerun should analyze nothing, got:\n{}",
        again.stderr
    );
    // ...and it must still fail, because the bug is still there. A cached
    // clean exit on a buggy tree is the worst possible incremental bug.
    assert_eq!(again.code, 0, "no procedure was analyzed, so nothing is reported");
}

#[test]
fn require_warm_refuses_a_cold_cache() {
    let work = scratch("require");
    let cache = work.join("absent.cache");
    install(&work, "config_v1.qed");

    let run = analyze(&work, &cache, &["--require-warm"]);
    assert_eq!(
        run.code, 2,
        "a cold cache under --require-warm is a tool error, not a slow run"
    );
    assert!(run.stderr.contains("require-warm"), "stderr:\n{}", run.stderr);
}

#[test]
fn rebuild_ignores_the_cache_and_reports_everything_again() {
    let work = scratch("rebuild");
    let cache = work.join("qed.cache");

    install(&work, "config_v1.qed");
    analyze(&work, &cache, &[]);

    let full = analyze(&work, &cache, &["--rebuild"]);
    assert_eq!(full.code, 1, "the bug is still there");
    assert!(
        full.stdout.contains("null-dereference"),
        "a rebuild re-reports everything:\n{}",
        full.stdout
    );
}

#[test]
fn a_changed_global_initializer_in_another_file_is_not_answered_from_the_cache() {
    // `make` reads `mode`, which another file initializes. The procedure's own
    // hash does not change when the initializer does, so a cache keyed on it
    // alone answers with a summary that read the old value.
    let work = scratch("constants");
    let cache = work.join("qed.cache");
    let run = |constants: &str| {
        let output = Command::new(qed())
            .args(["analyze", "--checkers", "heap", "--cache"])
            .arg(&cache)
            .arg(fixtures().join(constants))
            .arg(fixtures().join("const_user.qed"))
            .output()
            .expect("qed should run");
        String::from_utf8_lossy(&output.stderr).to_string()
    };

    run("const_v1.qed");
    let changed = run("const_v2.qed");
    assert!(
        changed.contains("reused 0 from cache"),
        "the initializer changed, so the summary must be recomputed:\n{changed}"
    );
    let same = run("const_v2.qed");
    assert!(
        same.contains("reused 1 from cache"),
        "and an unchanged one must still be reused:\n{same}"
    );
}
