//! The `qed` binary.
//!
//! Today it does two things: report what build it is, and read textual IR,
//! check it, and optionally print it back in canonical form. The latter is
//! exactly what a frontend needs to test itself against, which is why it
//! exists before any analysis does.
//!
//! `qed analyze` is sketched in [`docs/CLI.md`](../../../docs/CLI.md) and not
//! implemented. The logging and version scaffolding here is deliberately built
//! first, so that `analyze` is debuggable on the day it lands rather than
//! instrumented afterwards.

mod analyze;
mod build;
mod spec;
mod diagnostic;
mod logging;
mod version;

use qed_ir::validate::{Severity, validate};
use std::process::ExitCode;
use tracing::{Level, debug, error, info, info_span, trace, warn};

const USAGE: &str = "\
usage: qed <command> [options]

commands:
  check [--print] [--errors-only] <file.qed>...
      parse each file, report well-formedness problems
        --print        write the canonical form of each file to stdout
        --errors-only  report only errors, not warnings

  build --spec <spec.json> [--jobs <n>] [--stop-on-error]
      lower every compile command in the spec to textual IR

      Phase one. Needs the toolchain, the headers and the exact build flags,
      so it runs where the build ran. It writes one `.qed` per unit and
      analyzes nothing. Phase two (`analyze --spec`) needs only those files,
      so it can run on another machine days later.

  analyze [options] <file.qed>... | --spec <spec.json>
      run checkers and report findings

      Phase two. Reads IR and nothing else — no compiler, no headers, no build
      tree. Loose files synthesize a one-artifact spec, so both forms are the
      same code path.

        --spec <path>        analyze a captured build instead of loose files
        --format text|json|sarif
                             output format          [default: text]
        --out <path>         write the report here instead of stdout
        --checkers <a,b>     run only these checkers
        --disable <a,b>      run everything except these
        --jobs <n>           worker threads      [default: available cores]
        --sequential         bypass the parallel scheduler entirely; for
                             debugging the scheduler, not for `--jobs 1`
        --cache <path>       analyze incrementally against this cache, and
                             update it
        --rebuild            ignore what the cache holds, then rewrite it
        --require-warm       fail rather than silently doing a full analysis
                             when the cache turns out to be empty
        --explain <id>       show why one finding was reported, by its id
        --findings-db <path> record this run's findings, with their history
        --models <dir>       load `.qed` models for procedures with no source
                             (see docs/MODELS.md)
        --whole-program     assume each artifact is the whole program, so a global
                             nothing in it writes is read as its initializer; every
                             finding then says so
        --no-default-models  do not load the C library models built into the
                             binary (models/libc.qed)
        --diagnostic <path>  write a support bundle: the findings, the exact IR
                             analyzed, and which build produced them. A `.gz`
                             path writes one compressed file to send; anything
                             else writes a directory to read.

      See also the global --trace <procedure>, which dumps the abstract state
      around every instruction of one procedure.

  checkers list
      list the checkers, their soundness, and what they report

  findings list|show|runs --db <path>
      read back what `analyze --findings-db` recorded: findings with their
      history, which run introduced each, and what has been fixed

  version [--short]
      print the version, commit, and build provenance

exit codes: 0 clean, 1 findings, 2 the tool could not finish
";

/// Exit codes, fixed by `docs/CLI.md`. Keeping 1 and 2 apart is what lets CI
/// tell "your code has a problem" from "the analyzer broke".
mod exit {
    use std::process::ExitCode;

    /// Ran to completion, nothing to report.
    pub const CLEAN: ExitCode = ExitCode::SUCCESS;
    /// Ran to completion, found something worth reporting.
    pub const FINDINGS: ExitCode = ExitCode::FAILURE;
    /// Did not run to completion. `ExitCode::from` is not `const`, so this one
    /// is a function while its neighbours are constants.
    pub fn tool_error() -> ExitCode {
        ExitCode::from(2)
    }
    /// A malformed command line. Same code as a tool error: in both cases the
    /// run did not happen, which is what a caller needs to distinguish from a
    /// clean result.
    pub fn usage() -> ExitCode {
        ExitCode::from(2)
    }
    pub fn clean() -> ExitCode {
        CLEAN
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

    // Log flags are global, so they come off the list before the subcommand
    // sees its own arguments.
    let options = match logging::Options::take_from(&mut args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("qed: {message}\n\n{USAGE}\n{}", logging::USAGE);
            return exit::tool_error();
        }
    };
    if let Err(message) = logging::init(&options) {
        eprintln!("qed: {message}");
        return exit::tool_error();
    }

    debug!(
        argv = ?std::env::args().collect::<Vec<_>>(),
        cwd = ?std::env::current_dir().ok(),
        "invoked"
    );

    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("build") => build::run(&args[1..], &options),
        Some("analyze") => analyze::run(&args[1..], &options),
        Some("checkers") => checkers(&args[1..]),
        Some("findings") => findings(&args[1..]),
        Some("version") => {
            let build = version::Build::current();
            if args[1..].iter().any(|a| a == "--short") {
                println!("{}", build.short());
            } else {
                println!("{build}");
            }
            exit::CLEAN
        }
        Some("-V") | Some("--version") => {
            println!("{}", version::Build::current().short());
            exit::CLEAN
        }
        Some("-h") | Some("--help") | None => {
            print!("{USAGE}\n{}", logging::USAGE);
            exit::CLEAN
        }
        Some(other) => {
            error!(command = other, "unknown command");
            eprintln!("qed: unknown command `{other}`\n\n{USAGE}");
            exit::tool_error()
        }
    }
}

/// `qed checkers list` / `describe`.
///
/// Rule 7 says soundness is a declared per-checker property. This is where a
/// user reads it without running anything.
fn checkers(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            for checker in qed_checkers::REGISTRY {
                println!(
                    "{:<16} {:<10} {}",
                    checker.name,
                    checker.soundness.to_string(),
                    checker.summary
                );
            }
            exit::CLEAN
        }
        Some("describe") => {
            let Some(name) = args.get(1) else {
                eprintln!("qed: `checkers describe` needs a checker name");
                return exit::tool_error();
            };
            let Some(checker) = qed_checkers::find(name) else {
                error!(checker = %name, "unknown checker");
                eprintln!("qed: unknown checker `{name}`");
                return exit::tool_error();
            };
            println!("{}  —  {}", checker.name, checker.summary);
            println!("  soundness: {}", checker.soundness);
            if !checker.refines.is_empty() {
                println!("  refines: {}", checker.refines.join(", "));
            }
            println!("  reports:");
            for issue_type in checker.issue_types {
                println!(
                    "    {:<16} {:<8} {:<16} {}{}",
                    issue_type.id,
                    issue_type.severity,
                    issue_type.category,
                    issue_type.summary,
                    if issue_type.default_on {
                        ""
                    } else {
                        " (off by default)"
                    }
                );
            }
            exit::CLEAN
        }
        Some(other) => {
            eprintln!("qed: unknown subcommand `checkers {other}`\n\n{USAGE}");
            exit::tool_error()
        }
    }
}

fn check(args: &[String]) -> ExitCode {
    let mut print = false;
    let mut errors_only = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--print" => print = true,
            // `--quiet` was this flag's name before `-v` existed. It reads as
            // log control now, and this is output control, so it was renamed.
            "--errors-only" => errors_only = true,
            other if other.starts_with('-') => {
                error!(option = other, "unknown option");
                eprintln!("qed: unknown option `{other}`\n\n{USAGE}");
                return exit::tool_error();
            }
            other => paths.push(other),
        }
    }
    if paths.is_empty() {
        error!("no input files");
        eprintln!("qed: nothing to check\n\n{USAGE}");
        return exit::tool_error();
    }

    let span = info_span!("check", files = paths.len(), print, errors_only);
    let _entered = span.enter();
    info!(files = paths.len(), "checking");

    let mut tool_error = false;
    let mut findings = 0usize;

    for path in paths {
        let span = info_span!("file", path);
        let _entered = span.enter();

        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) => {
                error!(%error, "cannot read");
                eprintln!("qed: {path}: {error}");
                tool_error = true;
                continue;
            }
        };
        debug!(bytes = source.len(), lines = source.lines().count(), "read");

        let module = match qed_textual::parse_module(&source) {
            Ok(module) => module,
            Err(error) => {
                error!(%error, "parse failed");
                eprintln!("{path}:{error}");
                tool_error = true;
                continue;
            }
        };
        info!(
            language = %module.language,
            procedures = module.procedures.len(),
            declarations = module.declarations.len(),
            globals = module.globals.len(),
            types = module.tenv.structs().count(),
            "parsed"
        );
        if tracing::enabled!(Level::TRACE) {
            for proc in &module.procedures {
                trace!(
                    procedure = %proc.name(),
                    nodes = proc.nodes().len(),
                    instructions = proc.nodes().iter().map(|n| n.instrs.len()).sum::<usize>(),
                    "procedure"
                );
            }
        }

        let diagnostics = validate(&module);
        let errors = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count();
        let warnings = diagnostics.len() - errors;
        debug!(errors, warnings, "validated");

        for diagnostic in &diagnostics {
            match diagnostic.severity {
                Severity::Error => error!(
                    procedure = diagnostic.proc.map(|p| p.to_string()),
                    loc = %diagnostic.loc,
                    "{}", diagnostic.message
                ),
                Severity::Warning => warn!(
                    procedure = diagnostic.proc.map(|p| p.to_string()),
                    loc = %diagnostic.loc,
                    "{}", diagnostic.message
                ),
            }
            if errors_only && diagnostic.severity != Severity::Error {
                continue;
            }
            eprintln!("{path}: {diagnostic}");
        }
        // Only errors move the exit code. A warning is "suspicious but
        // analyzable", and a tool that fails CI on those gets switched off.
        findings += errors;

        let missing = qed_ir::validate::undeclared_callees(&module);
        if !missing.is_empty() {
            let names: Vec<String> = missing.iter().map(ToString::to_string).collect();
            // Not a finding: a callee declared in another translation unit is
            // normal. It becomes interesting once a spec says which artifact
            // this unit belongs to, and nothing resolves it there.
            info!(count = missing.len(), callees = ?names, "callees not declared here");
            if !errors_only {
                eprintln!("{path}: note: calls not declared here: {}", names.join(", "));
            }
        }

        if print {
            debug!("printing canonical form");
            print!("{}", qed_textual::print_module(&module));
        }
    }

    if tool_error {
        info!("finished with a tool error");
        return exit::tool_error();
    }
    info!(findings, "finished");
    if findings > 0 {
        exit::FINDINGS
    } else {
        exit::CLEAN
    }
}

/// `qed findings` — read back what `analyze --findings-db` recorded.
///
/// Deliberately thin. The database's contract is its schema, documented in
/// `docs/FINDINGS_DB.md`, and the report UI is meant to read it directly
/// rather than shell out to this. What is here is enough to answer "what
/// changed?" from a terminal and to confirm the store is working.
fn findings(args: &[String]) -> ExitCode {
    let mut db_path: Option<String> = None;
    let mut rest: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < args.len() {
        match args[at].as_str() {
            "--db" => {
                let Some(path) = args.get(at + 1) else {
                    eprintln!("qed: `--db` needs a path");
                    return exit::tool_error();
                };
                db_path = Some(path.clone());
                at += 2;
            }
            other => {
                rest.push(other);
                at += 1;
            }
        }
    }

    let Some(path) = db_path else {
        eprintln!("qed: `findings` needs `--db <path>`\n\n{USAGE}");
        return exit::tool_error();
    };
    let db = match qed_findings::FindingsDb::open(&path) {
        Ok(db) => db,
        Err(error) => {
            eprintln!("qed: {error}");
            return exit::tool_error();
        }
    };

    match rest.first().copied() {
        Some("runs") => {
            let Ok(runs) = db.runs() else {
                eprintln!("qed: cannot read runs");
                return exit::tool_error();
            };
            for run in runs {
                println!(
                    "{:>4}  {:>6} finding(s)  {:<12} {}{}",
                    run.id,
                    run.findings,
                    run.tool_commit.chars().take(12).collect::<String>(),
                    if run.incremental { "incremental" } else { "full" },
                    if run.tool_dirty { "  (dirty tree)" } else { "" }
                );
            }
            exit::CLEAN
        }
        Some("show") => {
            let Some(id) = rest.get(1) else {
                eprintln!("qed: `findings show` needs a finding id");
                return exit::tool_error();
            };
            let Some(stored) = db.finding(id) else {
                eprintln!("qed: no finding `{id}` in {path}");
                return exit::tool_error();
            };
            println!("{}", serde_json::to_string_pretty(&stored).unwrap_or_default());
            exit::CLEAN
        }
        Some("list") | None => {
            let Ok(all) = db.findings() else {
                eprintln!("qed: cannot read findings");
                return exit::tool_error();
            };
            if all.is_empty() {
                println!("No findings recorded in {path}.");
                return exit::CLEAN;
            }
            for stored in &all {
                let status = format!("{:?}", stored.status).to_lowercase();
                let message = stored
                    .issue
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("");
                println!(
                    "{}  {:<9} seen {:>3}x  runs {}-{}  {}",
                    stored.id,
                    status,
                    stored.occurrences,
                    stored.first_seen,
                    stored.last_seen,
                    message
                );
            }
            println!(
                "\n{} finding(s); {} still open, {} fixed",
                all.len(),
                all.iter()
                    .filter(|s| !matches!(s.status, qed_findings::Status::Fixed))
                    .count(),
                all.iter()
                    .filter(|s| matches!(s.status, qed_findings::Status::Fixed))
                    .count()
            );
            exit::CLEAN
        }
        Some(other) => {
            eprintln!("qed: unknown subcommand `findings {other}` (runs, list, show)");
            exit::tool_error()
        }
    }
}
