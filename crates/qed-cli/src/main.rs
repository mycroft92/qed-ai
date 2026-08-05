//! The `qed` binary.
//!
//! Today it does one thing: read textual IR, check it, and optionally print it
//! back in canonical form. That is exactly what a frontend needs to test itself
//! against, which is why it exists before any analysis does.

use qed_ir::validate::{Severity, validate};
use std::process::ExitCode;

const USAGE: &str = "\
usage: qed check [--print] [--quiet] <file.qed>...

  check    parse each file, report well-formedness problems
    --print   write the canonical form of each file to stdout
    --quiet   report only errors, not warnings
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("-h") | Some("--help") | None => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("qed: unknown command `{other}`\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn check(args: &[String]) -> ExitCode {
    let mut print = false;
    let mut quiet = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--print" => print = true,
            "--quiet" => quiet = true,
            other if other.starts_with('-') => {
                eprintln!("qed: unknown option `{other}`\n\n{USAGE}");
                return ExitCode::FAILURE;
            }
            other => paths.push(other),
        }
    }
    if paths.is_empty() {
        eprintln!("qed: nothing to check\n\n{USAGE}");
        return ExitCode::FAILURE;
    }

    let mut failed = false;
    for path in paths {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("qed: {path}: {error}");
                failed = true;
                continue;
            }
        };
        let module = match qed_textual::parse_module(&source) {
            Ok(module) => module,
            Err(error) => {
                eprintln!("{path}:{error}");
                failed = true;
                continue;
            }
        };

        for diagnostic in validate(&module) {
            if quiet && diagnostic.severity != Severity::Error {
                continue;
            }
            eprintln!("{path}: {diagnostic}");
            failed |= diagnostic.severity == Severity::Error;
        }

        let missing = qed_ir::validate::undeclared_callees(&module);
        if !missing.is_empty() && !quiet {
            let names: Vec<String> = missing.iter().map(ToString::to_string).collect();
            eprintln!("{path}: note: calls not declared here: {}", names.join(", "));
        }

        if print {
            print!("{}", qed_textual::print_module(&module));
        }
    }

    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
