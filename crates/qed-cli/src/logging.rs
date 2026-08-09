//! Log setup for the `qed` binary.
//!
//! # Levels, and what belongs at each
//!
//! The levels are not interchangeable. A checker author debugging a wrong
//! answer wants `trace`; a CI job wants `warn`. Putting an event at the wrong
//! level makes one of those two useless, so the meanings are fixed here:
//!
//! | Level | Meaning | Volume |
//! |---|---|---|
//! | `error` | The tool could not do what was asked | one per failure |
//! | `warn`  | Analyzable, but something was lost — dropped construct, non-convergence, stale input | rare |
//! | `info`  | Phase boundaries: file parsed, procedure analyzed, findings emitted | per file, per procedure |
//! | `debug` | Structure: WTO shape, iteration counts, widening and narrowing events | per node |
//! | `trace` | Abstract state before and after every instruction | per instruction |
//!
//! `trace` is the level CLAUDE.md calls "the difference between a debuggable
//! analyzer and an oracle nobody can fix". It is expensive by construction —
//! it formats a domain value per instruction — but `tracing` evaluates a
//! field only when its level is enabled, so the cost is a branch when off.
//!
//! # Streams
//!
//! Logs go to stderr, always; machine output goes to stdout. That invariant is
//! what makes `qed analyze --format sarif > out.sarif` correct with no further
//! thought, and it is why `--log-file` exists for the case where stderr is
//! also being captured.

use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Mutex;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::writer::BoxMakeWriter;

/// The environment variable read when no level flag is given. Takes the full
/// `tracing` filter syntax, so per-crate levels work:
/// `QED_LOG=warn,qed_absint::fixpoint=trace`.
pub const ENV_VAR: &str = "QED_LOG";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum Level {
    Error,
    #[default]
    Warn,
    Info,
    Debug,
    Trace,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        }
    }

    /// One `-v` moves one level down this list; extra `-v`s saturate.
    pub fn increase(self, steps: u8) -> Level {
        let levels = [
            Level::Error,
            Level::Warn,
            Level::Info,
            Level::Debug,
            Level::Trace,
        ];
        let at = levels.iter().position(|l| *l == self).unwrap_or(1);
        levels[(at + steps as usize).min(levels.len() - 1)]
    }
}

impl FromStr for Level {
    type Err = String;

    fn from_str(text: &str) -> Result<Level, String> {
        Ok(match text {
            "error" => Level::Error,
            "warn" | "warning" => Level::Warn,
            "info" => Level::Info,
            "debug" => Level::Debug,
            "trace" => Level::Trace,
            other => return Err(format!("unknown log level `{other}`")),
        })
    }
}

/// How log records are rendered.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Format {
    /// Human-readable, one line per event, span context inline.
    #[default]
    Text,
    /// Human-readable, denser: no target, abbreviated spans.
    Compact,
    /// One JSON object per line, for log aggregation and for tests that assert
    /// on structure rather than on wording.
    Json,
}

impl FromStr for Format {
    type Err = String;

    fn from_str(text: &str) -> Result<Format, String> {
        Ok(match text {
            "text" => Format::Text,
            "compact" => Format::Compact,
            "json" => Format::Json,
            other => return Err(format!("unknown log format `{other}`")),
        })
    }
}

/// Everything the log flags can set.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Options {
    /// `None` means "fall back to `QED_LOG`, then to the default".
    pub level: Option<Level>,
    pub verbose: u8,
    pub format: Format,
    pub file: Option<PathBuf>,
    pub color: Option<bool>,
    /// Emit the version banner once the subscriber is up.
    pub banner: bool,
    /// Dump the abstract state around every instruction of one procedure.
    ///
    /// Scoped to a single procedure on purpose: at `trace` the fixpoint engine
    /// emits a line per instruction per iteration, and over a whole module that
    /// is tens of thousands of lines with the interesting twenty somewhere in
    /// the middle.
    pub trace_procedure: Option<String>,
}

impl Options {
    /// Parse the log flags out of `args`, leaving everything else in place.
    ///
    /// Log flags are global rather than per-subcommand, so they are stripped
    /// before the subcommand sees its own arguments.
    pub fn take_from(args: &mut Vec<String>) -> Result<Options, String> {
        let mut options = Options::default();
        let mut rest = Vec::with_capacity(args.len());
        let mut at = 0;

        while at < args.len() {
            let arg = args[at].as_str();
            let value = |name: &str| -> Result<String, String> {
                args.get(at + 1)
                    .cloned()
                    .ok_or_else(|| format!("`{name}` needs a value"))
            };

            match arg {
                "-v" | "--verbose" => options.verbose += 1,
                "-vv" => options.verbose += 2,
                "-vvv" => options.verbose += 3,
                "--log-level" => {
                    options.level = Some(value("--log-level")?.parse()?);
                    at += 1;
                }
                "--log-format" => {
                    options.format = value("--log-format")?.parse()?;
                    at += 1;
                }
                "--log-file" => {
                    options.file = Some(PathBuf::from(value("--log-file")?));
                    at += 1;
                }
                "--trace" => {
                    options.trace_procedure = Some(value("--trace")?);
                    at += 1;
                }
                "--color" => options.color = Some(true),
                "--no-color" => options.color = Some(false),
                "--banner" => options.banner = true,
                other => {
                    if let Some(level) = other.strip_prefix("--log-level=") {
                        options.level = Some(level.parse()?);
                    } else if let Some(format) = other.strip_prefix("--log-format=") {
                        options.format = format.parse()?;
                    } else if let Some(path) = other.strip_prefix("--log-file=") {
                        options.file = Some(PathBuf::from(path));
                    } else if let Some(name) = other.strip_prefix("--trace=") {
                        options.trace_procedure = Some(name.to_string());
                    } else {
                        rest.push(args[at].clone());
                    }
                }
            }
            at += 1;
        }

        *args = rest;
        Ok(options)
    }

    /// The filter directive this configuration implies.
    ///
    /// An explicit `--log-level` wins over `QED_LOG`, `QED_LOG` wins over the
    /// default, and `-v` raises whichever of those applied. That ordering
    /// matches `docs/CLI.md`: defaults, then environment, then command line.
    fn filter(&self) -> EnvFilter {
        // `--trace <proc>` turns the fixpoint engine all the way up, but only
        // inside the span for that procedure. `EnvFilter` can match on a span's
        // fields, and the engine opens `fixpoint{procedure = ...}` around every
        // analysis, so the whole thing is one directive rather than a filter
        // the CLI has to apply itself.
        if let Some(procedure) = &self.trace_procedure {
            let base = self
                .level
                .unwrap_or_default()
                .increase(self.verbose)
                .as_str();
            return EnvFilter::new(format!(
                "{base},qed_absint::fixpoint[fixpoint{{procedure={procedure}}}]=trace"
            ));
        }
        if let Some(level) = self.level {
            return EnvFilter::new(level.increase(self.verbose).as_str());
        }
        match std::env::var(ENV_VAR) {
            Ok(directive) if !directive.trim().is_empty() => {
                // A bare level in the environment still responds to `-v`;
                // anything more structured is passed through untouched.
                match directive.trim().parse::<Level>() {
                    Ok(level) => EnvFilter::new(level.increase(self.verbose).as_str()),
                    Err(_) => EnvFilter::new(directive),
                }
            }
            _ => EnvFilter::new(Level::default().increase(self.verbose).as_str()),
        }
    }
}

/// Install the subscriber. Call once, before anything worth logging happens.
///
/// Returns an error rather than panicking: a bad `--log-file` is a user error
/// and deserves exit code 2, not a backtrace.
pub fn init(options: &Options) -> Result<(), String> {
    let filter = options.filter();
    let color = options
        .color
        .unwrap_or_else(|| options.file.is_none() && std::env::var_os("NO_COLOR").is_none());

    // A file sink is never coloured, whatever was asked for — ANSI escapes in
    // a log file are noise the next reader has to strip.
    let (writer, color) = match &options.file {
        Some(path) => {
            let file = File::create(path)
                .map_err(|error| format!("cannot write log file `{}`: {error}", path.display()))?;
            (BoxMakeWriter::new(Mutex::new(file)), false)
        }
        None => (BoxMakeWriter::new(io::stderr), color),
    };

    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(color)
        .with_target(true);

    match options.format {
        Format::Text => builder.init(),
        Format::Compact => builder.compact().with_target(false).init(),
        Format::Json => builder.json().with_current_span(true).init(),
    }

    // Always at info: a log stream that does not say which build produced it
    // is unusable in a bug report, and this is the one line that guarantees it
    // is there whenever logging is on at all.
    if options.banner {
        tracing::info!(
            version = crate::version::VERSION,
            commit = crate::version::Build::current().commit,
            dirty = crate::version::Build::current().dirty,
            profile = crate::version::Build::current().profile,
            "{}",
            crate::version::banner()
        );
    }
    Ok(())
}



/// The `--help` fragment describing these flags, so that usage text and
/// behaviour cannot drift apart.
pub const USAGE: &str = "\
global logging options:
  -v, --verbose            raise verbosity one level (repeatable)
      --trace <procedure>  dump the abstract state around every instruction of
                           one procedure (implies --sequential)
      --log-level <level>  error | warn | info | debug | trace  [default: warn]
      --log-format <fmt>   text | compact | json                [default: text]
      --log-file <path>    write logs here instead of stderr
      --color, --no-color  force ANSI colour on or off
      --banner             log the version and commit before doing anything

  QED_LOG accepts the full tracing filter syntax, e.g.
    QED_LOG=warn,qed_absint::fixpoint=trace
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbosity_saturates_at_trace() {
        assert_eq!(Level::Warn.increase(0), Level::Warn);
        assert_eq!(Level::Warn.increase(1), Level::Info);
        assert_eq!(Level::Warn.increase(3), Level::Trace);
        assert_eq!(Level::Warn.increase(99), Level::Trace);
    }

    #[test]
    fn log_flags_are_stripped_from_the_argument_list() {
        let mut args: Vec<String> = ["check", "-v", "--log-level", "debug", "a.qed", "--print"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let options = Options::take_from(&mut args).unwrap();

        assert_eq!(args, ["check", "a.qed", "--print"]);
        assert_eq!(options.level, Some(Level::Debug));
        assert_eq!(options.verbose, 1);
    }

    #[test]
    fn inline_values_parse_too() {
        let mut args: Vec<String> = ["--log-format=json", "check"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let options = Options::take_from(&mut args).unwrap();

        assert_eq!(args, ["check"]);
        assert_eq!(options.format, Format::Json);
    }

    #[test]
    fn a_bad_level_is_an_error_not_a_panic() {
        let mut args: Vec<String> = ["--log-level", "loud"].iter().map(|s| s.to_string()).collect();
        assert!(Options::take_from(&mut args).is_err());
    }
}
