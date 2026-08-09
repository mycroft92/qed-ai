//! Models: precedence, load-time invariants, and what a finding says about
//! having used one. The design is `docs/MODELS.md`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn qed() -> PathBuf {
    let mut path = std::env::current_exe().expect("test binary path");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.join("qed")
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/models")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "qed-models-{}-{}-{:?}",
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

/// A caller that dereferences whatever `get_config` returns.
const CALLER: &str = r#"
.language = c
.source = "reader.c"

declare get_config() : *i32 !1:1

define read_setting() : i32 !5:5 {
  local &p : *i32;

  #entry [start]:
    var_begin &p : *i32 !6:8
    %n0 = call get_config() : *i32 !6:14
    store &p <- %n0 : *i32 !6:8
    %n1 = load &p : *i32 !7:11
    %n2 = load %n1 : i32 !7:10
    exit_scope &p !7:3
    ret %n2
}
"#;

struct Run {
    stdout: String,
    stderr: String,
    code: i32,
}

fn analyze(args: &[&str]) -> Run {
    let output = Command::new(qed())
        .arg("analyze")
        .args(args)
        .output()
        .expect("qed should run");
    Run {
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        code: output.status.code().unwrap_or(-1),
    }
}

#[test]
fn a_model_supplies_a_body_the_program_does_not_have() {
    let work = scratch("supplies");
    let caller = work.join("reader.qed");
    std::fs::write(&caller, CALLER).unwrap();

    let without = analyze(&["--checkers", "null-deref", caller.to_str().unwrap()]);
    assert_eq!(
        without.code, 0,
        "with no model, `get_config` is unknown and nothing is reported:\n{}",
        without.stdout
    );

    let with = analyze(&[
        "--checkers",
        "null-deref",
        "--models",
        fixtures().to_str().unwrap(),
        caller.to_str().unwrap(),
    ]);
    assert_eq!(with.code, 1, "the model makes the bug visible:\n{}", with.stdout);
    assert!(with.stdout.contains("null-dereference"), "{}", with.stdout);
}

#[test]
fn a_finding_records_that_it_rests_on_a_model() {
    // The whole point of recording it: a wrong verdict traceable to a bad
    // model should say so rather than being mystifying.
    let work = scratch("records");
    let caller = work.join("reader.qed");
    std::fs::write(&caller, CALLER).unwrap();

    let run = analyze(&[
        "--checkers",
        "null-deref",
        "--models",
        fixtures().to_str().unwrap(),
        caller.to_str().unwrap(),
    ]);
    assert!(
        run.stdout.contains("`get_config` was described by a model"),
        "the finding should name the model it rests on:\n{}",
        run.stdout
    );
}

#[test]
fn a_real_definition_shadows_a_model() {
    // Precedence: the program's own body always wins. See docs/MODELS.md §4.
    let work = scratch("shadow");
    let caller = work.join("reader.qed");
    std::fs::write(&caller, CALLER).unwrap();

    let real = work.join("real.qed");
    std::fs::write(
        &real,
        r#"
.language = c
.source = "alloc.c"

global @fallback : i32

define get_config() : *i32 !1:1 {
  #entry [start]:
    ret @fallback
}
"#,
    )
    .unwrap();

    let run = analyze(&[
        "--checkers",
        "null-deref",
        "--models",
        fixtures().to_str().unwrap(),
        caller.to_str().unwrap(),
        real.to_str().unwrap(),
    ]);
    assert_eq!(
        run.code, 0,
        "the real definition returns non-null, so nothing is reported:\n{}",
        run.stdout
    );
}

#[test]
fn findings_inside_a_model_are_suppressed() {
    // `stub.qed` contains a genuine dead store. Nobody wants that reported.
    let work = scratch("suppress");
    let caller = work.join("reader.qed");
    std::fs::write(&caller, CALLER).unwrap();

    let run = analyze(&[
        "--checkers",
        "liveness",
        "--models",
        fixtures().to_str().unwrap(),
        caller.to_str().unwrap(),
    ]);
    assert_eq!(
        run.code, 0,
        "a dead store inside a model is not a finding:\n{}",
        run.stdout
    );

    // ...but it really is one, analyzed directly. So the suppression is doing
    // the work rather than the model happening to be clean.
    let direct = analyze(&[
        "--checkers",
        "liveness",
        fixtures().join("stub.qed").to_str().unwrap(),
    ]);
    assert_eq!(direct.code, 1, "stub.qed does contain a dead store");
}

#[test]
fn two_models_for_one_procedure_is_a_load_error() {
    // Never last-wins: that is how you end up debugging why `malloc` behaves
    // differently depending on directory iteration order.
    let work = scratch("duplicate");
    let models = work.join("models");
    std::fs::create_dir_all(&models).unwrap();
    let body = std::fs::read_to_string(fixtures().join("config.qed")).unwrap();
    std::fs::write(models.join("a.qed"), &body).unwrap();
    std::fs::write(models.join("b.qed"), &body).unwrap();

    let caller = work.join("reader.qed");
    std::fs::write(&caller, CALLER).unwrap();

    let run = analyze(&[
        "--models",
        models.to_str().unwrap(),
        caller.to_str().unwrap(),
    ]);
    assert_eq!(run.code, 2, "a duplicate model is a tool error");
    assert!(
        run.stderr.contains("two models define `get_config`"),
        "{}",
        run.stderr
    );
}

#[test]
fn an_ill_formed_model_is_refused() {
    // A malformed model would poison every caller, so it is checked as
    // strictly as any other input.
    let work = scratch("illformed");
    let models = work.join("models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(
        models.join("bad.qed"),
        r#"
.language = c
define broken() : i32 !1:1 {
  #entry [start]:
    jmp #nowhere
}
"#,
    )
    .unwrap();

    let caller = work.join("reader.qed");
    std::fs::write(&caller, CALLER).unwrap();

    let run = analyze(&[
        "--models",
        models.to_str().unwrap(),
        caller.to_str().unwrap(),
    ]);
    assert_eq!(run.code, 2, "stderr:\n{}", run.stderr);
}
