//! Driving the Clang plugin.
//!
//! One compile command in, textual IR out. This crate owns the subprocess and
//! nothing else: it does not parse the IR, does not decide what to analyze,
//! and does not know a spec exists.
//!
//! # Why a subprocess and not a library
//!
//! The plugin is a Clang plugin, so it has to run inside a Clang that has
//! already parsed the translation unit. There is no way to get a real
//! `clang::ASTContext` other than by being loaded into one. Driving it as a
//! subprocess also means a translation unit that makes Clang crash costs one
//! unit, not the whole run.
//!
//! # What "the compile command" means
//!
//! A translation unit is not a file — it is a file *plus* the flags it was
//! compiled with. `-I`, `-D`, `-std` and the target triple all change which
//! declarations exist and what they mean. Lowering `parse.c` without the
//! `-DFEATURE_X` the build used produces IR for a program nobody compiled.
//!
//! So the unit of work here is the argv the build actually ran, with the
//! output-producing flags replaced by ours. Everything else is passed through
//! untouched, including flags this crate has never heard of.

use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::{debug, debug_span};

mod toolchain;
pub use toolchain::Toolchain;

/// One translation unit to lower.
#[derive(Clone, Debug)]
pub struct Compile {
    /// The directory the compiler ran in. Relative include paths mean nothing
    /// without it, which is why the spec records it per unit rather than once.
    pub workdir: PathBuf,
    /// The source file, as the build named it.
    pub source: PathBuf,
    /// The compiler's own argv, verbatim. A list and never a joined string —
    /// shell quoting does not round-trip, and a path with a space in it is not
    /// an edge case on macOS.
    pub argv: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no Clang with plugin support was found: {0}")]
    NoToolchain(String),
    #[error("could not run `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("clang failed on `{unit}` (exit {code}):\n{stderr}")]
    Clang {
        unit: String,
        code: String,
        stderr: String,
    },
    #[error("could not write `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// What lowering one unit produced.
///
/// A unit can fail to *compile* and still be worth reporting on, and it can
/// compile while individual procedures are refused. Both are recorded rather
/// than collapsed into a boolean, because the second is the number that says
/// how much of the program the analysis will actually see — see
/// `benchmarks/README.md`.
#[derive(Clone, Debug)]
pub struct Lowered {
    pub ir: String,
    /// Procedures the frontend refused, as `(name, reason)`. Read off the
    /// plugin's own comments rather than its stderr, so it survives being
    /// written to a file and read back.
    pub refused: Vec<(String, String)>,
    /// Anything Clang or the plugin said. Kept even on success: a warning
    /// about an unknown flag explains a lowering that looks wrong later.
    pub stderr: String,
}

impl Lowered {
    /// Procedures that came out with a body.
    pub fn defined(&self) -> usize {
        self.ir.lines().filter(|l| l.starts_with("define ")).count()
    }
}

/// Lower one translation unit.
///
/// The unit's own argv is reused with the flags that would produce an object
/// file stripped out, because we want the AST and nothing else — the plugin
/// runs off it, and `-fsyntax-only` is both faster and immune to a missing
/// linker or a read-only build directory.
pub fn lower(toolchain: &Toolchain, unit: &Compile) -> Result<Lowered, Error> {
    let span = debug_span!("lower", source = %unit.source.display());
    let _entered = span.enter();

    let mut command = Command::new(&toolchain.clang);
    command.current_dir(&unit.workdir);
    for arg in passthrough(&unit.argv) {
        command.arg(arg);
    }
    command
        .arg(format!("-fplugin={}", toolchain.plugin.display()))
        .args(["-Xclang", "-plugin-arg-qed-emit-ir", "-Xclang", "out=-"])
        // The plugin reads the AST; no code generation is wanted, and asking
        // for it would fail on a build tree that no longer exists.
        .arg("-fsyntax-only")
        // Clang's own diagnostics are the build's business, not ours. A
        // warning here would be a second copy of something the build already
        // printed, and an error the build tolerated must not stop us.
        .arg("-w")
        .arg(&unit.source);

    debug!(?command, "running");
    let output = command.output().map_err(|source| Error::Spawn {
        program: toolchain.clang.display().to_string(),
        source,
    })?;

    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(Error::Clang {
            unit: unit.source.display().to_string(),
            code: output
                .status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string()),
            stderr,
        });
    }

    let ir = String::from_utf8_lossy(&output.stdout).into_owned();
    let refused = refusals(&ir);
    debug!(
        defined = ir.lines().filter(|l| l.starts_with("define ")).count(),
        refused = refused.len(),
        "lowered"
    );
    Ok(Lowered { ir, refused, stderr })
}

/// Lower a unit and write the IR where the spec says it goes.
pub fn lower_to(toolchain: &Toolchain, unit: &Compile, ir_path: &Path) -> Result<Lowered, Error> {
    let lowered = lower(toolchain, unit)?;
    if let Some(parent) = ir_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| Error::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(ir_path, &lowered.ir).map_err(|source| Error::Write {
        path: ir_path.to_path_buf(),
        source,
    })?;
    Ok(lowered)
}

/// The flags worth keeping from a build's compile command.
///
/// The principle is **drop what we replace, keep everything else**. A frontend
/// that allow-lists flags it understands will get a translation unit wrong the
/// first time a project uses a flag nobody here thought of, and will do it
/// silently — the compile still succeeds, it just describes a different
/// program. So this removes only:
///
/// - the compiler name itself (argv[0]);
/// - what asks for output we are replacing (`-c`, `-o <path>`, `-S`, `-E`);
/// - dependency-file generation, which writes files the build expects and we
///   would corrupt (`-M*`);
/// - the source file, which is appended last so it is unambiguous.
///
/// `-I`, `-D`, `-std`, `-target`, `--sysroot`, `-f*` and everything unknown
/// are passed straight through, because they are what makes this translation
/// unit the one the build compiled.
fn passthrough(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut args = argv.iter().skip(1).peekable();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "-S" | "-E" => continue,
            // A separated value: skip both halves.
            "-o" | "-MF" | "-MT" | "-MQ" => {
                args.next();
                continue;
            }
            _ => {}
        }
        if arg.starts_with("-M") || arg.starts_with("-o") && arg.len() > 2 {
            continue;
        }
        // The source file is appended by the caller. Recognising it by suffix
        // is crude, but a compile command names exactly one, and leaving a
        // duplicate would lower it twice.
        if is_source(arg) {
            continue;
        }
        out.push(arg.clone());
    }
    out
}

fn is_source(arg: &str) -> bool {
    if arg.starts_with('-') {
        return false;
    }
    let lower = arg.to_ascii_lowercase();
    [".c", ".cc", ".cpp", ".cxx", ".c++", ".m", ".mm"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Procedures the plugin refused, read out of the IR it emitted.
///
/// The plugin writes `// name: reason` where a body would go. Reading that
/// rather than stderr is deliberate: the IR is what gets written to disk and
/// handed to the next phase, so the record of what is missing travels with it.
fn refusals(ir: &str) -> Vec<(String, String)> {
    ir.lines()
        .filter_map(|line| line.strip_prefix("// "))
        .filter_map(|rest| rest.split_once(": "))
        .map(|(name, reason)| (name.to_string(), reason.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_flags_that_define_the_translation_unit_survive() {
        // These are not decoration. Without `-DFEATURE_X` the lowering
        // describes a program nobody compiled, and it does so without
        // complaining.
        let kept = passthrough(&argv(&[
            "clang", "-c", "-I", "include", "-DFEATURE_X=1", "-std=c11",
            "--sysroot=/x", "-target", "arm-none-eabi", "-o", "build/p.o",
            "lib/parse.c",
        ]));
        assert_eq!(
            kept,
            argv(&[
                "-I", "include", "-DFEATURE_X=1", "-std=c11", "--sysroot=/x",
                "-target", "arm-none-eabi"
            ])
        );
    }

    #[test]
    fn output_producing_flags_are_dropped() {
        let kept = passthrough(&argv(&[
            "cc", "-c", "-o", "a.o", "-MD", "-MF", "a.d", "-MT", "a.o", "a.c",
        ]));
        assert!(kept.is_empty(), "{kept:?}");
    }

    #[test]
    fn an_unknown_flag_is_passed_through() {
        // The whole point of a deny-list. A frontend that allow-lists what it
        // understands gets the next project's translation unit wrong, and
        // silently, because the compile still succeeds.
        let kept = passthrough(&argv(&["clang", "-fno-strict-aliasing", "-mcpu=cortex-m4", "a.c"]));
        assert_eq!(kept, argv(&["-fno-strict-aliasing", "-mcpu=cortex-m4"]));
    }

    #[test]
    fn refusals_are_read_from_the_ir_not_from_stderr() {
        // So the record of what is missing survives being written to a file,
        // which is what phase one does with it.
        let ir = "\
.language = c

// parse_header: unsupported expression: VAArgExpr

define main() : i32 !1:5 {
}
";
        assert_eq!(
            refusals(ir),
            vec![(
                "parse_header".to_string(),
                "unsupported expression: VAArgExpr".to_string()
            )]
        );
    }
}
