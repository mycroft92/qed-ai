//! `qed analyze` — run checkers over IR and report what they find.
//!
//! The input is always a *spec*, even when the user named loose files: a
//! single-file invocation synthesizes one with one compile unit and one
//! artifact called `default`. That is the whole of single-file mode, and it is
//! what keeps `--spec` from being a second implementation. See
//! [`docs/CLI.md`](../../../docs/CLI.md) §1.

use crate::exit;
use crate::version::Build;
use qed_checkers::{REGISTRY, Registered};
use qed_ir::Module;
use qed_report::ToolInfo;
use qed_summaries::SummaryStore;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use tracing::{error, info, info_span, warn};

use crate::spec::Spec;

#[derive(Default)]
struct Options {
    format: Format,
    out: Option<PathBuf>,
    only: Option<Vec<String>>,
    disabled: Vec<String>,
    /// Analyze independent components one at a time. Findings are identical
    /// either way — only the execution order changes — but a deterministic
    /// order is occasionally what a debugging session needs.
    sequential: bool,
    jobs: Option<usize>,
    /// Where the summary cache lives. Given, the run is incremental against
    /// whatever it holds; absent, nothing is persisted.
    cache: Option<PathBuf>,
    /// Ignore what the cache holds and analyze everything, then rewrite it.
    /// The nightly full build.
    rebuild: bool,
    /// Write a support bundle here — see `diagnostic.rs`.
    diagnostic: Option<PathBuf>,
    /// Record this run's findings here, so their history survives it.
    findings_db: Option<PathBuf>,
    /// Directories of model units — `.qed` files describing procedures the
    /// analysis base does not define. See `docs/MODELS.md`.
    models: Vec<PathBuf>,
    /// Do not load the models built into the binary (`models/libc.qed`).
    no_default_models: bool,
    /// Assume each artifact is the whole program: a global nothing in it writes
    /// is read as its initializer. See `qed_ir::global_constants_in`.
    whole_program: bool,
    /// Show why one finding was reported, named by its stable id.
    explain: Option<String>,
    /// Fail rather than silently doing a full analysis when the cache turns
    /// out to be empty. Without this a cache miss inside a PR job becomes a
    /// forty-minute run, which is how people end up switching the check off.
    require_warm: bool,
}

/// Translate the CLI's options into the driver's.
fn driver_config(options: &Options) -> qed_driver::Config {
    qed_driver::Config {
        parallel: !options.sequential,
        ..qed_driver::Config::default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Format {
    #[default]
    Text,
    Json,
    /// SARIF 2.1.0 — what CI annotations and IDE problem panes read.
    Sarif,
}

pub fn run(args: &[String], logging: &crate::logging::Options) -> ExitCode {
    let mut options = Options::default();
    let mut paths: Vec<&str> = Vec::new();
    let mut spec_path: Option<PathBuf> = None;
    let mut at = 0;

    while at < args.len() {
        let arg = args[at].as_str();
        let value = |name: &str| -> Option<String> {
            let next = args.get(at + 1).cloned();
            if next.is_none() {
                error!(option = name, "missing value");
                eprintln!("qed: `{name}` needs a value");
            }
            next
        };
        match arg {
            "--format" => {
                let Some(text) = value("--format") else {
                    return exit::tool_error();
                };
                options.format = match text.as_str() {
                    "text" => Format::Text,
                    "json" => Format::Json,
                    "sarif" => Format::Sarif,
                    other => {
                        error!(format = other, "unknown output format");
                        eprintln!("qed: unknown format `{other}` (text, json, sarif)");
                        return exit::tool_error();
                    }
                };
                at += 1;
            }
            "--out" => {
                let Some(path) = value("--out") else {
                    return exit::tool_error();
                };
                options.out = Some(PathBuf::from(path));
                at += 1;
            }
            "--checkers" => {
                let Some(list) = value("--checkers") else {
                    return exit::tool_error();
                };
                options.only = Some(list.split(',').map(|s| s.trim().to_string()).collect());
                at += 1;
            }
            "--disable" => {
                let Some(list) = value("--disable") else {
                    return exit::tool_error();
                };
                options.disabled = list.split(',').map(|s| s.trim().to_string()).collect();
                at += 1;
            }
            "--sequential" => options.sequential = true,
            "--no-default-models" => options.no_default_models = true,
            "--whole-program" => options.whole_program = true,
            "--models" => {
                let Some(path) = value("--models") else {
                    return exit::tool_error();
                };
                options.models.push(PathBuf::from(path));
                at += 1;
            }
            "--findings-db" => {
                let Some(path) = value("--findings-db") else {
                    return exit::tool_error();
                };
                options.findings_db = Some(PathBuf::from(path));
                at += 1;
            }
            "--diagnostic" => {
                let Some(path) = value("--diagnostic") else {
                    return exit::tool_error();
                };
                options.diagnostic = Some(PathBuf::from(path));
                at += 1;
            }
            "--explain" => {
                let Some(id) = value("--explain") else {
                    return exit::tool_error();
                };
                options.explain = Some(id);
                at += 1;
            }
            "--rebuild" => options.rebuild = true,
            "--require-warm" => options.require_warm = true,
            "--cache" => {
                let Some(path) = value("--cache") else {
                    return exit::tool_error();
                };
                options.cache = Some(PathBuf::from(path));
                at += 1;
            }
            "--jobs" => {
                let Some(text) = value("--jobs") else {
                    return exit::tool_error();
                };
                match text.parse::<usize>() {
                    Ok(jobs) if jobs > 0 => options.jobs = Some(jobs),
                    _ => {
                        error!(jobs = %text, "invalid job count");
                        eprintln!("qed: `--jobs` needs a positive number");
                        return exit::tool_error();
                    }
                }
                at += 1;
            }
            "--spec" => {
                match args.get(at + 1) {
                    Some(path) => spec_path = Some(PathBuf::from(path)),
                    None => {
                        eprintln!("qed: `--spec` needs a path");
                        return exit::tool_error();
                    }
                }
                at += 1;
            }
            other if other.starts_with('-') => {
                error!(option = other, "unknown option");
                eprintln!("qed: unknown option `{other}`");
                return exit::tool_error();
            }
            other => paths.push(other),
        }
        at += 1;
    }

    if paths.is_empty() && spec_path.is_none() {
        error!("no input files");
        eprintln!("qed: nothing to analyze");
        return exit::tool_error();
    }

    // Tracing one procedure is unreadable when several are in flight: the
    // engine's lines interleave and nothing marks where one analysis ends.
    if logging.trace_procedure.is_some() && !options.sequential {
        options.sequential = true;
        info!("--trace implies --sequential");
    }

    let Some(checkers) = select(&options) else {
        return exit::tool_error();
    };

    // Set once, globally, before any parallel work starts. A failure here just
    // means rayon was already configured, which is not worth failing over.
    if let Some(jobs) = options.jobs
        && let Err(error) = rayon::ThreadPoolBuilder::new()
            .num_threads(jobs)
            .build_global()
    {
        warn!(%error, "could not set the thread count; using the default");
    }

    // Loose files and a captured build are the *same* thing to everything
    // downstream: loose files synthesize a one-artifact spec. A second code
    // path would drift, and the drift would surface as findings that appear in
    // one mode and not the other.
    if options.sequential && options.jobs.is_some_and(|n| n > 1) {
        // Not the same knob: `--jobs` sizes the worker pool, `--sequential`
        // bypasses the scheduler. Asking for both is a contradiction, and
        // silently letting one win hides which.
        error!("--sequential contradicts --jobs");
        eprintln!(
            "qed: `--sequential` bypasses the parallel scheduler, so `--jobs <n>` has\n     nothing to size. Pass one or the other."
        );
        return exit::tool_error();
    }

    let spec = match &spec_path {
        Some(path) => {
            if !paths.is_empty() {
                eprintln!("qed: pass either `--spec` or a list of files, not both");
                return exit::tool_error();
            }
            match Spec::load(path) {
                Ok(spec) => spec,
                Err(error) => {
                    error!(%error, "cannot load the spec");
                    eprintln!("qed: {error}");
                    return exit::tool_error();
                }
            }
        }
        None => Spec::synthesize(&paths),
    };

    let orphans = spec.orphans();
    if !orphans.is_empty() {
        // Almost always a capture that saw the compiles and missed the link.
        // Silently analyzing less than the user thinks is the failure to avoid.
        warn!(count = orphans.len(), "units belong to no artifact");
        eprintln!(
            "qed: {} unit(s) belong to no artifact and were not analyzed",
            orphans.len()
        );
    }

    // The artifact is the unit of analysis, not the file. A translation unit
    // on its own cannot answer an interprocedural question — `parse.c` calling
    // `validate()` from `check.c` sees only a declaration — so the pool that
    // gets a call graph is the set of units that were linked together.
    //
    // Each artifact is analyzed in its own context, with its own summary
    // store: a procedure may be resolved in one artifact and unknown in
    // another, and that difference is real rather than an inconsistency.
    let groups = spec.by_artifact();

    let span = info_span!("analyze", units = spec.units.len(), checkers = checkers.len());
    let _entered = span.enter();
    info!(
        units = spec.units.len(),
        checkers = ?checkers.iter().map(|c| c.name).collect::<Vec<_>>(),
        "starting"
    );

    let mut tool_error = false;

    // Model units, loaded before analysis. A load error here is fatal: a model
    // silently missing would change every finding that depended on it.
    let mut model_modules = Vec::new();
    let mut seen_models: HashMap<String, PathBuf> = HashMap::new();
    for dir in &options.models {
        match load_models(dir, &mut seen_models) {
            Ok(loaded) => model_modules.extend(loaded),
            Err(message) => {
                error!(%message, "cannot load models");
                eprintln!("qed: {message}");
                return exit::tool_error();
            }
        }
    }
    if !options.no_default_models {
        match builtin_models(&seen_models) {
            Ok(module) => {
                for proc in module.procedures.iter().filter(|p| p.attrs.is_defined) {
                    seen_models.insert(proc.name().to_string(), PathBuf::from("<built-in libc>"));
                }
                model_modules.push(module);
            }
            Err(message) => {
                error!(%message, "cannot load the built-in models");
                eprintln!("qed: {message}");
                return exit::tool_error();
            }
        }
    }
    if !model_modules.is_empty() {
        info!(
            files = model_modules.len(),
            procedures = seen_models.len(),
            "models loaded"
        );
    }

    // Which file each procedure came from, so findings can be anchored back to
    // source once the driver has finished mixing modules together.
    let mut source_of: HashMap<String, qed_ir::Symbol> = HashMap::new();
    let mut log = qed_report::IssueLog::new();
    let mut modules: Vec<Module> = Vec::new();
    let mut incremental = false;
    let mut converged = true;
    let mut analyzed_total = 0usize;

    for (artifact, units) in &groups {
        let span = info_span!("artifact", id = %artifact.id, units = units.len());
        let _entered = span.enter();

        // Every unit of this artifact is loaded before any of it is analyzed:
        // the call graph spans them, and scheduling callees-first cannot be
        // done one file at a time.
        let mut group_modules: Vec<Module> = Vec::new();
        for unit in units {
            let path = spec.ir_path(unit);
            let span = info_span!("unit", id = %unit.id, path = %path.display());
            let _entered = span.enter();
            match load(&path) {
                Some(module) => group_modules.push(module),
                None => tool_error = true,
            }
        }
        for module in &group_modules {
            if let Some(file) = module.source_file {
                for proc in &module.procedures {
                    source_of.insert(proc.name().to_string(), file);
                }
            }
        }

    let borrowed: Vec<&Module> = group_modules.iter().collect();
    let borrowed_models: Vec<&Module> = model_modules.iter().collect();
    // A fresh store per artifact. Summaries must not leak between artifacts:
    // a procedure resolved in one may be genuinely unknown in another, and
    // carrying the summary across would claim knowledge the link does not
    // support.
    let summaries = SummaryStore::new();
    summaries.set_global_constants(qed_ir::global_constants_in(
        borrowed.iter().copied().chain(borrowed_models.iter().copied()),
        options.whole_program,
    ));
    summaries.set_return_constants(qed_absint::domains::scalar::return_constants::<
        qed_absint::domains::interval_set::Intervals,
    >(
        borrowed.iter().copied().chain(borrowed_models.iter().copied()),
        &summaries.global_constants(),
    ));
    let run_checkers = |ctx: &qed_driver::AnalysisCtx<'_>, log: &mut qed_report::IssueLog| {
        qed_checkers::run_stages(&checkers, ctx.proc, ctx.summaries, log);
    };

    // Scoped to this artifact. Two artifacts share one file but never each
    // other's entries, which is what keeps them independent — and what will
    // let them run concurrently.
    //
    // The scope also names what the artifact's global constants were. A summary
    // read a global as its initializer, which does not show up in the
    // procedure's own hash: change the initializer in another file and the
    // procedure is unchanged while its summary is wrong.
    // A different digest is a different scope, so a stale summary is never
    // offered; the old entries are simply never asked for.
    let scope = format!("{}#{}", artifact.id, constants_digest(&summaries));
    let outcome = match open_cache(&options).map(|c| c.map(|c| c.for_artifact(&scope))) {
        Err(code) => return code,
        // Incremental: analyze what changed and whatever its summaries reach.
        Ok(Some(cache)) if !options.rebuild => {
            incremental = true;
            let result = qed_driver::incremental::run(
                &borrowed,
                &summaries,
                &cache,
                persistence(&checkers),
                driver_config(&options),
                run_checkers,
            );
            info!(
                changed = result.changed,
                affected = result.affected,
                reused = result.reused,
                evicted = result.evicted,
                "incremental"
            );
            eprintln!(
                "qed: analyzed {} procedure(s) ({} changed, {} affected), reused {} from cache",
                result.analyzed(),
                result.changed,
                result.affected,
                result.reused
            );
            result.outcome
        }
        // Full run. With a cache, everything is written back so the next
        // incremental run has something to work from.
        Ok(cache) => {
            let outcome = qed_driver::run_with_models(
                &borrowed,
                &borrowed_models,
                &summaries,
                driver_config(&options),
                run_checkers,
            );
            if let Some(cache) = &cache {
                seed_cache(cache, &borrowed, &summaries, &checkers);
            }
            outcome
        }
    };

    if !outcome.converged() {
        converged = false;
        warn!(
            components = outcome.non_convergent.len(),
            "some summaries did not stabilize; findings resting on them are guesses"
        );
    }
    analyzed_total += outcome.procedures_analyzed;
    info!(
        analyzed = outcome.procedures_analyzed,
        waves = outcome.waves,
        max_parallelism = outcome.max_parallelism,
        "scheduling finished"
    );

    let mut group_log = outcome.log;

    // Findings *inside* a model are noise — nobody wants a dead-store report in
    // a stub. Findings that merely *rest on* one keep it, recorded as an
    // approximation so a wrong verdict traceable to a bad model says so.
    if !model_modules.is_empty() {
        let modelled: std::collections::HashSet<String> = model_modules
            .iter()
            .flat_map(|module| module.procedures.iter())
            .filter(|proc| proc.attrs.is_defined)
            .map(|proc| proc.name().to_string())
            .collect();
        let calls_models = modelled_callees_by_procedure(&borrowed, &modelled);
        group_log.retain(|issue| !modelled.contains(&issue.procedure.to_string()));
        group_log.annotate(|issue| {
            calls_models
                .get(&issue.procedure.to_string())
                .map(|names| {
                    names
                        .iter()
                        .map(|function| qed_report::Approximation::ModelUsed {
                            function: function.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
    }

        // Findings carry the artifact they were found in, so a report over a
        // multi-artifact build says *where* as well as what.
        if options.whole_program {
            group_log.annotate(|_| vec![qed_report::Approximation::AssumedWholeProgram]);
        }
        group_log.tag_artifact(&artifact.id);
        log.merge(group_log);
        modules.extend(group_modules);
    }

    if tool_error && modules.is_empty() {
        return exit::tool_error();
    }

    // Every run says what it did. With a cache that is "analyzed 2, reused
    // 847"; without one it is this. A full build from a spec is a first-class
    // mode — the nightly, the first run on a machine, any run before a cache
    // exists — so this is a description, not a warning.
    //
    // Said only for `--spec`: single-file mode is interactive and the count
    // would be noise.
    if options.cache.is_none() && spec_path.is_some() {
        info!(analyzed = analyzed_total, "full analysis");
        eprintln!("qed: analyzed {analyzed_total} procedure(s) in full (no cache)");
    }

    // Issue types their own checker says are not ready to run unasked. Applied
    // only when the run did not name its checkers: asking for a checker by name
    // is asking for everything it reports, and a bucket that could not be seen
    // any other way would be dead configuration rather than a default.
    if options.only.is_none() {
        for (issue_type, count) in log.hide_off_by_default() {
            let owner = REGISTRY
                .iter()
                .find(|checker| checker.issue_types.iter().any(|ty| ty.id == issue_type))
                .map(|checker| checker.name);
            info!(issue_type, count, "hidden: off by default");
            match owner {
                Some(owner) => eprintln!(
                    "qed: {count} `{issue_type}` finding(s) hidden — off by default.\n     \
                     Run with `--checkers {owner}` to see them."
                ),
                None => eprintln!("qed: {count} `{issue_type}` finding(s) hidden — off by default."),
            }
        }
    }

    log.anchor_by(|issue| source_of.get(&issue.procedure.to_string()).copied());

    // What the run could *not* look at. Reported for the same reason
    // `ModelUsed` is: a result set means nothing without knowing what it was
    // drawn from, and "No issues found" over a procedure the frontend refused
    // is indistinguishable from a clean answer. See `qed_report::Coverage`.
    let all: Vec<&Module> = modules.iter().collect();
    log.set_coverage(coverage_of(&all, &model_modules));
    if !converged {
        warn!("some summaries did not stabilize");
    }

    let tool = ToolInfo {
        name: "qed",
        version: crate::version::VERSION,
        commit: Build::current().commit,
        dirty: Build::current().dirty,
    };
    // Findings are rendered against the original source, so a reader can
    // verify and fix one without knowing that an IR exists.
    let mut sources = qed_report::SourceMap::new();
    let rendered = match options.format {
        Format::Text => qed_report::text_with_source(&log, &tool, &mut sources),
        Format::Json => qed_report::json_with_source(&log, &tool, &mut sources),
        Format::Sarif => qed_report::sarif_with_source(&log, &tool, &mut sources),
    };

    // `--explain` answers one question, so it replaces the report rather than
    // adding to it: someone asking why finding X was raised does not want the
    // other four hundred.
    if let Some(wanted) = &options.explain {
        return explain(&log, &tool, wanted, &mut sources);
    }

    match &options.out {
        Some(path) => {
            if let Err(error) = std::fs::write(path, &rendered) {
                error!(%error, path = %path.display(), "cannot write report");
                eprintln!("qed: cannot write `{}`: {error}", path.display());
                return exit::tool_error();
            }
            info!(path = %path.display(), "report written");
        }
        None => print!("{rendered}"),
    }

    // Recorded before the bundle, so a bundle written in the same invocation
    // reflects a run the database already knows about.
    if let Some(path) = &options.findings_db {
        record_findings(path, &log, &tool, &checkers, incremental);
    }

    if let Some(path) = &options.diagnostic {
        let bundle = crate::diagnostic::Bundle {
            tool: &tool,
            units: spec
                .units
                .iter()
                .map(|unit| {
                    let path = spec.ir_path(unit);
                    crate::diagnostic::Unit {
                        path: path.display().to_string(),
                        ir: std::fs::read_to_string(&path).unwrap_or_default(),
                    }
                })
                .collect(),
            report_text: qed_report::text_with_source(&log, &tool, &mut sources),
            report_json: qed_report::json_with_source(&log, &tool, &mut sources),
            checkers: checkers.iter().map(|c| c.name).collect(),
            findings: log.len(),
        };
        match bundle.write(path) {
            Ok(written) => eprintln!("qed: diagnostic bundle written to {}", written.display()),
            Err(error) => {
                error!(%error, "cannot write the diagnostic bundle");
                eprintln!("qed: {error}");
                return exit::tool_error();
            }
        }
    }

    info!(
        findings = log.len(),
        deduplicated = log.deduplicated(),
        "finished"
    );

    if tool_error {
        exit::tool_error()
    } else if log.is_empty() {
        exit::CLEAN
    } else {
        exit::FINDINGS
    }
}

/// Which checkers to run, honouring `--checkers` and `--disable`.
fn select(options: &Options) -> Option<Vec<&'static Registered>> {
    let mut chosen: Vec<&'static Registered> = match &options.only {
        Some(names) => {
            let mut out = Vec::new();
            for name in names {
                match qed_checkers::find(name) {
                    Some(checker) => out.push(checker),
                    None => {
                        error!(checker = %name, "unknown checker");
                        eprintln!(
                            "qed: unknown checker `{name}` (known: {})",
                            REGISTRY
                                .iter()
                                .map(|c| c.name)
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                        return None;
                    }
                }
            }
            out
        }
        None => qed_checkers::defaults(),
    };
    chosen.retain(|checker| !options.disabled.iter().any(|name| name == checker.name));
    // Running nothing and printing "No issues found." is a clean bill of
    // health from an analysis that never happened — the same failure mode as a
    // procedure the frontend refused, and the one this tool goes out of its
    // way not to have. `--checkers x --disable x` is a mistake, not a request.
    if chosen.is_empty() {
        error!("no checkers left to run");
        eprintln!(
            "qed: `--checkers`/`--disable` leave no checkers to run, so there would be\n     nothing to report. Drop one of them, or use `qed checkers list`."
        );
        return None;
    }
    // A refiner runs after what it refines, and not at all without it.
    match qed_checkers::stage_order(chosen) {
        Ok(ordered) => Some(ordered),
        Err(reason) => {
            error!(%reason, "checkers cannot be staged");
            eprintln!("qed: {reason}");
            None
        }
    }
}

fn load(path: &std::path::Path) -> Option<Module> {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            error!(%error, "cannot read");
            eprintln!("qed: {}: {error}", path.display());
            return None;
        }
    };
    let module = match qed_textual::parse_module(&source) {
        Ok(module) => module,
        Err(error) => {
            error!(%error, "parse failed");
            eprintln!("{}:{error}", path.display());
            return None;
        }
    };

    // Analyzing ill-formed IR is meaningless, so it is refused rather than
    // attempted. Warnings are analyzable by definition and pass through.
    let errors: Vec<qed_ir::Diagnostic> = qed_ir::validate(&module)
        .into_iter()
        .filter(|d| d.severity == qed_ir::Severity::Error)
        .collect();
    if !errors.is_empty() {
        for diagnostic in &errors {
            error!("{diagnostic}");
            eprintln!("{}: {diagnostic}", path.display());
        }
        return None;
    }

    info!(
        procedures = module.procedures.len(),
        language = %module.language,
        "loaded"
    );
    Some(module)
}

/// Open the cache named by `--cache`, if any.
///
/// A cache that cannot be opened is a tool error rather than a silent fall
/// back to a full run: on CI the difference between "fast" and "forty minutes"
/// should never be invisible.
fn open_cache(options: &Options) -> Result<Option<qed_summaries::Cache>, ExitCode> {
    let Some(path) = &options.cache else {
        // Both of these modify a cache, so neither means anything without one.
        // `--require-warm` already said so; `--rebuild` used to be a silent
        // no-op, which is worse than an error — someone asking for a rebuild
        // and getting an ordinary run has no way to tell.
        for (flag, set) in [
            ("--require-warm", options.require_warm),
            ("--rebuild", options.rebuild),
        ] {
            if set {
                error!(flag, "needs --cache");
                eprintln!("qed: `{flag}` needs `--cache <path>`");
                return Err(exit::tool_error());
            }
        }
        return Ok(None);
    };

    let build = Build::current();
    let root = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    // A flag that changes what a procedure's summary says is part of the
    // cache's identity: a cache written without it must not answer with it.
    let analyzer = if options.whole_program {
        format!("{}+whole-program", build.commit)
    } else {
        build.commit.to_string()
    };
    match qed_summaries::Cache::open(path, analyzer, root) {
        Ok(cache) => {
            if options.require_warm && cache.is_empty() {
                error!(path = %path.display(), "cache is empty");
                eprintln!(
                    "qed: `--require-warm` was given but `{}` holds nothing{}",
                    path.display(),
                    match cache.discarded() {
                        Some(reason) => format!(" ({reason})"),
                        None => String::new(),
                    }
                );
                return Err(exit::tool_error());
            }
            Ok(Some(cache))
        }
        Err(error) => {
            error!(%error, path = %path.display(), "cannot open cache");
            eprintln!("qed: cannot open cache `{}`: {error}", path.display());
            Err(exit::tool_error())
        }
    }
}

/// The registry's typed cache hooks, handed to the driver so it can persist
/// summaries without knowing a single summary type.
fn persistence(checkers: &[&'static Registered]) -> qed_driver::Persistence {
    // The driver takes plain function pointers, so the set of checkers has to
    // be reachable without a closure environment. Every checker in the
    // registry participates; `--checkers` narrows what *runs*, not what a
    // cached summary is keyed under, because a summary written by a checker
    // that did not run this time is still that checker's.
    fn warm_all(
        cache: &qed_summaries::Cache,
        store: &SummaryStore,
        proc: &qed_summaries::ProcId,
        hashes: qed_summaries::Hashes,
    ) -> bool {
        let mut any = false;
        for checker in qed_checkers::REGISTRY {
            any |= (checker.warm)(cache, store, proc, hashes);
        }
        any
    }
    fn flush_all(
        cache: &qed_summaries::Cache,
        store: &SummaryStore,
        proc: &qed_summaries::ProcId,
    ) -> bool {
        let mut changed = false;
        for checker in qed_checkers::REGISTRY {
            changed |= (checker.flush)(cache, store, proc);
        }
        changed
    }
    let _ = checkers;
    qed_driver::Persistence {
        warm: warm_all,
        flush: flush_all,
    }
}

/// After a full run, record every procedure's hashes and summaries so the next
/// incremental run has a baseline.
fn seed_cache(
    cache: &qed_summaries::Cache,
    modules: &[&Module],
    summaries: &SummaryStore,
    checkers: &[&'static Registered],
) {
    let _ = checkers;
    let mut written = 0usize;
    for module in modules {
        for proc in &module.procedures {
            if !proc.attrs.is_defined {
                continue;
            }
            let id = qed_summaries::ProcId::of(proc.name());
            for checker in qed_checkers::REGISTRY {
                let _ = (checker.flush)(cache, summaries, &id);
            }
            if let Err(error) = cache.record_hashes(&id, qed_summaries::hashes(proc)) {
                warn!(%error, procedure = %proc.name(), "could not record hashes");
            }
            written += 1;
        }
    }
    info!(procedures = written, "cache written");
}

/// Answer "why was this reported?" for one finding, named by its stable id.
///
/// The id rather than a file and line, because a line moves and an id does
/// not — a support thread that starts "the warning at foo.c:42" is already
/// ambiguous by the time anyone edits foo.c.
fn explain(
    log: &qed_report::IssueLog,
    tool: &ToolInfo,
    wanted: &str,
    sources: &mut qed_report::SourceMap,
) -> ExitCode {
    let issues = log.issues();
    let Some(issue) = issues.iter().find(|issue| issue.id() == wanted) else {
        error!(id = wanted, "no such finding");
        eprintln!("qed: no finding with id `{wanted}` in this run.");
        if issues.is_empty() {
            eprintln!("     This run reported nothing at all.");
        } else {
            eprintln!("     Ids in this run:");
            for issue in issues.iter().take(20) {
                eprintln!("       {}  {}", issue.id(), issue.message);
            }
            if issues.len() > 20 {
                eprintln!("       ... and {} more", issues.len() - 20);
            }
        }
        eprintln!(
            "\n     An id is stable across runs and machines, but only for the same\n     \
             finding — if the code changed, it may genuinely be gone."
        );
        return exit::tool_error();
    };

    println!("finding {}", issue.id());
    println!("  checker    {} [{}]", issue.checker, issue.issue_type.id);
    println!("  severity   {}", issue.issue_type.severity);
    println!("  soundness  {}", issue.soundness);
    println!("  procedure  {}", issue.procedure);
    println!("  at         {}", issue.loc);
    println!("  artifacts  {}", issue.artifacts.join(", "));
    println!("\n  {}", issue.message);

    if let Some(snippet) = sources.snippet(&issue.loc, &issue.message, 2) {
        println!();
        for line in snippet.lines() {
            println!("  {line}");
        }
    }

    if !issue.trace.is_empty() {
        println!("\nhow it got there");
        for (step, entry) in issue.trace.iter().enumerate() {
            println!("  {}. {}: {}", step + 1, entry.loc, entry.message);
            if let Some(line) = sources.line(&entry.loc) {
                println!("       {}", line.trim());
            }
        }
    }

    // The part a wrong verdict is actually diagnosed from.
    println!("\nwhat the analysis had to assume");
    if issue.approximations.is_empty() {
        println!("  nothing — the checker claims this rests on no approximation it");
        println!("  knowingly made. If the verdict is still wrong, the bug is in the");
        println!("  checker or the lowering rather than in a lost precision.");
    } else {
        for approximation in &issue.approximations {
            println!("  - {approximation}");
        }
        println!("\n  A wrong verdict is usually one of these having been too coarse.");
    }

    println!(
        "\nreported by {} {} ({}{})",
        tool.name,
        tool.version,
        &tool.commit[..tool.commit.len().min(12)],
        if tool.dirty { ", dirty tree" } else { "" }
    );
    println!("\nto see the analysis step by step:");
    println!("  qed --trace {} analyze --checkers {} <the same inputs>", issue.procedure, issue.checker);

    exit::CLEAN
}

/// Record this run in the findings database.
///
/// A failure here is reported and then ignored. The database is a record kept
/// alongside the analysis, not a part of it, and a run that found real bugs
/// should not exit non-zero because a disk was full.
fn record_findings(
    path: &std::path::Path,
    log: &qed_report::IssueLog,
    tool: &ToolInfo,
    checkers: &[&'static Registered],
    incremental: bool,
) {
    let db = match qed_findings::FindingsDb::open(path) {
        Ok(db) => db,
        Err(error) => {
            error!(%error, path = %path.display(), "cannot open the findings database");
            eprintln!("qed: {error}");
            return;
        }
    };

    let issues = log.issues();
    let run = qed_findings::Run {
        id: 0, // assigned on write
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        tool_version: tool.version.to_string(),
        tool_commit: tool.commit.to_string(),
        tool_dirty: tool.dirty,
        argv: std::env::args().collect(),
        cwd: std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        checkers: checkers.iter().map(|c| c.name.to_string()).collect(),
        findings: issues.len(),
        incremental,
    };

    // The source is stored so a report can highlight code that has since
    // changed. It stays local: the diagnostic bundle deliberately carries IR
    // instead, because that is the artifact that leaves the machine.
    let sources = qed_findings::collect_sources(&issues);

    match db.record(run, &issues, &sources) {
        Ok(id) => {
            let new = issues
                .iter()
                .filter(|issue| {
                    db.finding(&issue.id())
                        .is_some_and(|s| s.status == qed_findings::Status::New)
                })
                .count();
            info!(run = id, findings = issues.len(), new, "recorded");
            eprintln!(
                "qed: run {id} recorded in {} ({} finding(s), {new} new)",
                path.display(),
                issues.len()
            );
        }
        Err(error) => {
            error!(%error, "cannot record the run");
            eprintln!("qed: {error}");
        }
    }
}

/// The C library models shipped in the binary.
///
/// Lowest precedence: a model the user supplies for the same procedure replaces
/// the built-in one rather than clashing with it, since "two models define
/// `malloc`" is an error a person who never asked for the built-in one should
/// not have to resolve. The built-in source is `models/libc.qed`, and the file
/// is the documentation.
const BUILTIN_LIBC: &str = include_str!("../../../models/libc.qed");

fn builtin_models(user: &HashMap<String, PathBuf>) -> Result<Module, String> {
    let mut module = qed_textual::parse_module(BUILTIN_LIBC)
        .map_err(|error| format!("the built-in libc model does not parse: {error}"))?;
    module
        .procedures
        .retain(|proc| !user.contains_key(&proc.name().to_string()));
    Ok(module)
}

/// Read every `.qed` file under `dir` as a model unit.
///
/// Two model bodies for one procedure is a **load error**, never last-wins:
/// silent last-wins is how you end up debugging why `malloc` behaves
/// differently depending on directory iteration order. See `docs/MODELS.md` §4.
fn load_models(
    dir: &std::path::Path,
    seen: &mut HashMap<String, PathBuf>,
) -> Result<Vec<Module>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("cannot read model directory `{}`: {error}", dir.display()))?;

    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "qed"))
        .collect();
    paths.sort(); // deterministic, so a duplicate is reported against a stable file

    let mut out = Vec::new();
    for path in paths {
        let source = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
        let module = qed_textual::parse_module(&source)
            .map_err(|error| format!("{}:{error}", path.display()))?;

        // A malformed model would poison every caller, so it is checked as
        // strictly as any other input.
        let errors: Vec<String> = qed_ir::validate(&module)
            .into_iter()
            .filter(|d| d.severity == qed_ir::Severity::Error)
            .map(|d| d.to_string())
            .collect();
        if !errors.is_empty() {
            return Err(format!(
                "the model `{}` is ill-formed:\n  {}",
                path.display(),
                errors.join("\n  ")
            ));
        }

        for proc in module.procedures.iter().filter(|p| p.attrs.is_defined) {
            let name = proc.name().to_string();
            if let Some(first) = seen.get(&name) {
                return Err(format!(
                    "two models define `{name}`: `{}` and `{}`.\n     \
                     One model per procedure — see docs/MODELS.md §4.",
                    first.display(),
                    path.display()
                ));
            }
            seen.insert(name, path.clone());
        }
        out.push(module);
    }
    Ok(out)
}

/// For each procedure in the program, which of its statically known callees are
/// described by a model.
fn modelled_callees_by_procedure(
    modules: &[&Module],
    modelled: &std::collections::HashSet<String>,
) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for module in modules {
        for proc in &module.procedures {
            let mut names: Vec<String> = Vec::new();
            for node in proc.nodes() {
                for instr in &node.instrs {
                    if let qed_ir::Instr::Call {
                        callee: qed_ir::Exp::Const(qed_ir::Const::Fun(name)),
                        ..
                    } = instr
                    {
                        let name = name.to_string();
                        if modelled.contains(&name) && !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
            }
            if !names.is_empty() {
                names.sort();
                out.insert(proc.name().to_string(), names);
            }
        }
    }
    out
}

/// Count what was and was not analyzed.
///
/// The interesting figure is not how many declarations a module has — every C
/// program declares `malloc` — but how many of them are **called from code
/// that was analyzed**. A declaration nobody calls costs nothing; a called one
/// is a hole in the middle of a result, because the analysis has to assume the
/// call could do anything.
fn coverage_of(modules: &[&Module], models: &[Module]) -> qed_report::Coverage {
    use std::collections::HashSet;

    let defined: HashSet<String> = modules
        .iter()
        .flat_map(|module| module.procedures.iter())
        .filter(|proc| proc.attrs.is_defined)
        .map(|proc| proc.name().to_string())
        .collect();

    let modelled: HashSet<String> = models
        .iter()
        .flat_map(|module| module.procedures.iter())
        .filter(|proc| proc.attrs.is_defined)
        .map(|proc| proc.name().to_string())
        .collect();

    // A procedure may be declared in one unit and defined in another, which is
    // the normal shape of a multi-file program — so "no body" means no body
    // *anywhere*, not "declared here".
    let mut without_body: HashSet<String> = HashSet::new();
    for module in modules {
        for decl in &module.declarations {
            let name = decl.name.to_string();
            if !defined.contains(&name) && !modelled.contains(&name) {
                without_body.insert(name);
            }
        }
    }

    let mut called: Vec<String> = HashSet::<String>::from_iter(
        modules
            .iter()
            .flat_map(|module| module.procedures.iter())
            .filter(|proc| proc.attrs.is_defined)
            .flat_map(|proc| proc.nodes().iter())
            .flat_map(|node| node.instrs.iter())
            .filter_map(|instr| match instr {
                qed_ir::Instr::Call {
                    callee: qed_ir::Exp::Const(qed_ir::Const::Fun(name)),
                    ..
                } => Some(name.to_string()),
                _ => None,
            })
            .filter(|name| without_body.contains(name)),
    )
    .into_iter()
    .collect();
    // Stable output: a report that reorders between runs is not diffable.
    called.sort();

    let modelled_and_used = modules
        .iter()
        .flat_map(|module| module.procedures.iter())
        .flat_map(|proc| proc.nodes().iter())
        .flat_map(|node| node.instrs.iter())
        .filter_map(|instr| match instr {
            qed_ir::Instr::Call {
                callee: qed_ir::Exp::Const(qed_ir::Const::Fun(name)),
                ..
            } => Some(name.to_string()),
            _ => None,
        })
        .filter(|name| modelled.contains(name))
        .collect::<HashSet<_>>()
        .len();

    qed_report::Coverage {
        analyzed: defined.len(),
        without_body: without_body.len(),
        called_without_body: called,
        modelled: modelled_and_used,
    }
}

/// A hash of the global constants an artifact's summaries were allowed to
/// assume: which globals never change, and what they hold.
///
/// Sorted by name, so the digest does not depend on a map's iteration order.
///
/// Only globals, deliberately. The other constants table, procedures that
/// always return one integer, is read by `uninitialized`, which leaves no
/// summary, so nothing cached depends on it. Folding it in would also throw the
/// whole cache away whenever a function stopped returning a constant, which an
/// ordinary edit does. A checker that caches a summary computed from return
/// constants must add them here.
fn constants_digest(summaries: &SummaryStore) -> String {
    let mut lines: Vec<String> = summaries
        .global_constants()
        .iter()
        .map(|(pvar, value)| format!("g {pvar} {value}"))
        .collect();
    lines.sort();
    let hash = qed_summaries::hash_bytes(lines.join("\n").as_bytes());
    format!("{hash}")
}
