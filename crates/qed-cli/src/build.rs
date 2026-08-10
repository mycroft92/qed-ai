//! `qed build` — phase one: compile commands in, textual IR out.
//!
//! This runs the Clang plugin once per translation unit and writes one `.qed`
//! per unit. It performs **no analysis**. That is the whole design:
//!
//! - phase one needs the toolchain, the headers and the exact build flags,
//!   which exist only on the machine that did the build;
//! - phase two needs the `.qed` files and nothing else.
//!
//! So the two can happen on different machines, days apart. A CI job that only
//! ever sees IR cannot be broken by a missing header or a compiler upgrade.
//!
//! Units are independent by construction — a translation unit is a translation
//! unit — so they run in parallel with no coordination beyond collecting the
//! results.

use rayon::prelude::*;
use std::path::PathBuf;
use std::process::ExitCode;
use tracing::{debug, error, info, warn};

use crate::spec::Spec;

pub fn run(args: &[String], _logging: &crate::logging::Options) -> ExitCode {
    let mut spec_path: Option<PathBuf> = None;
    let mut jobs: Option<usize> = None;
    let mut keep_going = true;

    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--spec" => match rest.next() {
                Some(path) => spec_path = Some(PathBuf::from(path)),
                None => {
                    eprintln!("qed build: `--spec` needs a path");
                    return crate::exit::usage();
                }
            },
            "--jobs" => match rest.next().and_then(|n| n.parse().ok()) {
                Some(n) => jobs = Some(n),
                None => {
                    eprintln!("qed build: `--jobs` needs a number");
                    return crate::exit::usage();
                }
            },
            // A build with one broken file should still produce IR for the
            // other nine hundred. `--stop-on-error` is for someone debugging
            // the capture itself.
            "--stop-on-error" => keep_going = false,
            other => {
                eprintln!("qed build: unexpected argument `{other}`");
                return crate::exit::usage();
            }
        }
    }

    let Some(spec_path) = spec_path else {
        eprintln!("qed build: `--spec <path>` is required");
        return crate::exit::usage();
    };

    let spec = match Spec::load(&spec_path) {
        Ok(spec) => spec,
        Err(error) => {
            eprintln!("qed: {error}");
            return crate::exit::tool_error();
        }
    };

    let toolchain = match qed_frontend_c::Toolchain::discover() {
        Ok(toolchain) => toolchain,
        Err(error) => {
            eprintln!("qed: {error}");
            return crate::exit::tool_error();
        }
    };

    if let Some(n) = jobs {
        let _ = rayon::ThreadPoolBuilder::new().num_threads(n).build_global();
    }
    info!(units = spec.units.len(), "lowering");

    let outcomes: Vec<Outcome> = spec
        .units
        .par_iter()
        .map(|unit| {
            let ir_path = spec.ir_path(unit);
            let compile = spec.compile(unit);
            match qed_frontend_c::lower_to(&toolchain, &compile, &ir_path) {
                Ok(lowered) => {
                    debug!(unit = %unit.id, defined = lowered.defined(), "lowered");
                    Outcome {
                        unit: unit.id.clone(),
                        source: unit.source.display().to_string(),
                        defined: lowered.defined(),
                        refused: lowered.refused,
                        failure: None,
                    }
                }
                Err(error) => Outcome {
                    unit: unit.id.clone(),
                    source: unit.source.display().to_string(),
                    defined: 0,
                    refused: Vec::new(),
                    failure: Some(error.to_string()),
                },
            }
        })
        .collect();

    report(&outcomes, &spec);

    let failed = outcomes.iter().filter(|o| o.failure.is_some()).count();
    if failed > 0 && !keep_going {
        return crate::exit::tool_error();
    }
    // A unit that would not compile is a capture problem, not a finding, so it
    // is a tool error rather than a "found issues" exit — CI should treat it
    // differently from a real defect.
    if failed == outcomes.len() && !outcomes.is_empty() {
        return crate::exit::tool_error();
    }
    crate::exit::clean()
}

struct Outcome {
    unit: String,
    source: String,
    defined: usize,
    refused: Vec<(String, String)>,
    failure: Option<String>,
}

/// What phase one produced, and — more usefully — what it did not.
///
/// The refusal histogram is here rather than only in `benchmarks/` because it
/// is the same question a user has about their own code: *how much of this can
/// the analyzer actually see?* A procedure with no body is invisible to every
/// checker, and the analysis will exit 0 over it without comment. Saying so
/// here is the only place it can be said before the answer is already wrong.
fn report(outcomes: &[Outcome], spec: &Spec) {
    let defined: usize = outcomes.iter().map(|o| o.defined).sum();
    let refused: usize = outcomes.iter().map(|o| o.refused.len()).sum();
    let failed: Vec<&Outcome> = outcomes.iter().filter(|o| o.failure.is_some()).collect();

    for outcome in &failed {
        error!(unit = %outcome.unit, "did not compile");
        eprintln!(
            "qed: {}: {}",
            outcome.source,
            outcome.failure.as_deref().unwrap_or("")
        );
    }

    let attempted = defined + refused;
    let pct = if attempted == 0 {
        100.0
    } else {
        100.0 * defined as f64 / attempted as f64
    };
    println!(
        "lowered {} of {} units: {defined} of {attempted} procedures ({pct:.1}%)",
        outcomes.len() - failed.len(),
        outcomes.len(),
    );

    if refused > 0 {
        let mut by_reason: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for outcome in outcomes {
            for (_, reason) in &outcome.refused {
                *by_reason.entry(reason.as_str()).or_default() += 1;
            }
        }
        let mut reasons: Vec<(&&str, &usize)> = by_reason.iter().collect();
        // Most expensive first: the construct costing the most procedures is
        // the one worth teaching the frontend next.
        reasons.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        println!("\nprocedures with no body, by cause:");
        for (reason, count) in reasons.iter().take(10) {
            println!("  {count:>5}  {reason}");
        }
        println!(
            "\nthese are invisible to every checker. A procedure with no body is not\n\
             analyzed and produces no findings — see docs/MODELS.md to describe one."
        );
    }

    let orphans = spec.orphans();
    if !orphans.is_empty() {
        warn!(count = orphans.len(), "units belong to no artifact");
        println!(
            "\n{} unit(s) belong to no artifact and will not be analyzed.\n\
             This usually means the capture saw the compiles and missed the link.",
            orphans.len()
        );
    }
}
