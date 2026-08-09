//! Stamps build provenance into the binary.
//!
//! Every report, log line, and `--version` string has to say exactly which
//! build produced it. A semantic version alone is not enough: during
//! development the same `0.1.0` covers hundreds of commits, and a bug report
//! that cannot be tied to a commit cannot be reproduced.
//!
//! Git may be absent — a source tarball, a vendored build — so every lookup
//! degrades to `unknown` rather than failing the build.

use std::process::Command;

fn main() {
    // Rebuild when the checked-out commit changes. `.git/HEAD` covers commits
    // and branch switches; the ref file it points at covers new commits on the
    // current branch.
    if let Some(git_dir) = run(&["rev-parse", "--git-dir"]) {
        println!("cargo:rerun-if-changed={git_dir}/HEAD");
        if let Some(head_ref) = run(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={git_dir}/{head_ref}");
        }
    }

    let commit = run(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let short = run(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".into());

    // `--dirty` marks a working tree with uncommitted changes. A finding from a
    // dirty build is not reproducible from any commit, and should say so.
    let describe =
        run(&["describe", "--tags", "--always", "--dirty"]).unwrap_or_else(|| "unknown".into());
    let dirty = describe.ends_with("-dirty");

    let date = run(&["log", "-1", "--format=%cI"]).unwrap_or_else(|| "unknown".into());

    println!("cargo:rustc-env=QED_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=QED_GIT_COMMIT_SHORT={short}");
    println!("cargo:rustc-env=QED_GIT_DESCRIBE={describe}");
    println!("cargo:rustc-env=QED_GIT_DIRTY={dirty}");
    println!("cargo:rustc-env=QED_GIT_COMMIT_DATE={date}");
    println!("cargo:rustc-env=QED_BUILD_PROFILE={}", profile());
}

fn run(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn profile() -> String {
    std::env::var("PROFILE").unwrap_or_else(|_| "unknown".into())
}
