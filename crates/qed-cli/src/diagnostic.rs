//! Everything needed to explain a verdict, packaged to be sent somewhere else.
//!
//! # The problem this solves
//!
//! A user says "the warning on line 42 is wrong". Answering that needs the
//! finding, the IR that produced it, and the build that produced *that* — and
//! the source is usually not something they can share. The IR often is: it has
//! already discarded comments and preprocessor text, and it is exactly what the
//! analyzer actually reasoned about.
//!
//! So a bundle carries the analyzer's *input* and *output* together, and can be
//! replayed by whoever receives it:
//!
//! ```text
//!   manifest.json    tool version, commit, dirtiness, argv, cwd, timestamp
//!   report.txt       the findings, as the user saw them
//!   report.json      the same, machine-readable, with stable finding ids
//!   ir/*.qed         the exact IR analyzed — replay with `qed analyze ir/*.qed`
//! ```
//!
//! # Two formats, on purpose
//!
//! A **directory** is for reading: open `report.txt`, look at the IR beside it,
//! re-run the analyzer on it in place.
//!
//! A **`.gz` file** is for sending: one self-describing JSON document with the
//! IR inlined, gzip-compressed. IR is repetitive text and compresses by roughly
//! an order of magnitude, which matters when the alternative is a support
//! thread asking for one more file at a time.
//!
//! Which one you get is decided by the path: `--diagnostic bundle.json.gz`
//! writes the compressed document, anything else writes the directory.

use flate2::Compression;
use flate2::write::GzEncoder;
use qed_report::ToolInfo;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use tracing::info;

/// Bumped when the layout changes incompatibly, so a receiving version knows
/// whether it can read what it was sent.
pub const FORMAT_VERSION: u32 = 1;

/// One analyzed compile unit, with the IR that was actually read.
#[derive(Clone, Serialize)]
pub struct Unit {
    /// The path as given on the command line — informative, not resolvable on
    /// another machine.
    pub path: String,
    /// The full textual IR. This is the reproducible part: whoever receives
    /// the bundle can run the analyzer over exactly this.
    pub ir: String,
}

#[derive(Serialize)]
struct Manifest<'a> {
    format_version: u32,
    tool: &'a ToolInfo,
    /// Seconds since the Unix epoch.
    created_at: u64,
    /// How the analyzer was invoked, so an argument that changed the outcome
    /// is visible rather than guessed at.
    argv: Vec<String>,
    cwd: String,
    checkers: Vec<&'static str>,
    findings: usize,
    units: usize,
}

#[derive(Serialize)]
struct Document<'a> {
    #[serde(flatten)]
    manifest: Manifest<'a>,
    /// Parsed rather than embedded as a string, so a consumer can read the
    /// findings without a second decode step.
    report: serde_json::Value,
    report_text: String,
    units: &'a [Unit],
}

/// What to package.
pub struct Bundle<'a> {
    pub tool: &'a ToolInfo,
    pub units: Vec<Unit>,
    pub report_text: String,
    pub report_json: String,
    pub checkers: Vec<&'static str>,
    pub findings: usize,
}

impl Bundle<'_> {
    fn manifest(&self) -> Manifest<'_> {
        Manifest {
            format_version: FORMAT_VERSION,
            tool: self.tool,
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            argv: std::env::args().collect(),
            cwd: std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            checkers: self.checkers.clone(),
            findings: self.findings,
            units: self.units.len(),
        }
    }

    /// Write to `path`. A `.gz` suffix selects the single compressed document;
    /// anything else is treated as a directory.
    pub fn write(&self, path: &Path) -> Result<PathBuf, String> {
        if path.extension().is_some_and(|ext| ext == "gz") {
            self.write_compressed(path)
        } else {
            self.write_directory(path)
        }
    }

    fn write_compressed(&self, path: &Path) -> Result<PathBuf, String> {
        let document = Document {
            manifest: self.manifest(),
            // A malformed report should still produce a usable bundle: the
            // whole point is to diagnose something that already went wrong.
            report: serde_json::from_str(&self.report_json)
                .unwrap_or(serde_json::Value::Null),
            report_text: self.report_text.clone(),
            units: &self.units,
        };
        let json = serde_json::to_vec_pretty(&document)
            .map_err(|error| format!("cannot serialize the bundle: {error}"))?;

        let file = std::fs::File::create(path)
            .map_err(|error| format!("cannot create `{}`: {error}", path.display()))?;
        let mut encoder = GzEncoder::new(file, Compression::default());
        encoder
            .write_all(&json)
            .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
        encoder
            .finish()
            .map_err(|error| format!("cannot finish `{}`: {error}", path.display()))?;

        let packed = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        info!(
            path = %path.display(),
            uncompressed = json.len(),
            compressed = packed,
            units = self.units.len(),
            "diagnostic bundle written"
        );
        Ok(path.to_path_buf())
    }

    fn write_directory(&self, dir: &Path) -> Result<PathBuf, String> {
        let ir_dir = dir.join("ir");
        std::fs::create_dir_all(&ir_dir)
            .map_err(|error| format!("cannot create `{}`: {error}", ir_dir.display()))?;

        let write = |name: &str, contents: &str| -> Result<(), String> {
            let path = dir.join(name);
            std::fs::write(&path, contents)
                .map_err(|error| format!("cannot write `{}`: {error}", path.display()))
        };

        let manifest = serde_json::to_string_pretty(&self.manifest())
            .map_err(|error| format!("cannot serialize the manifest: {error}"))?;
        write("manifest.json", &manifest)?;
        write("report.txt", &self.report_text)?;
        write("report.json", &self.report_json)?;

        // Basenames, deduplicated, because two units can share one and the
        // second must not silently overwrite the first.
        let mut used: Vec<String> = Vec::new();
        for unit in &self.units {
            let stem = Path::new(&unit.path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "unit.qed".to_string());
            let mut name = stem.clone();
            let mut at = 1;
            while used.contains(&name) {
                name = format!("{at}-{stem}");
                at += 1;
            }
            used.push(name.clone());

            let path = ir_dir.join(&name);
            std::fs::write(&path, &unit.ir)
                .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
        }

        write(
            "README.txt",
            &format!(
                "QED diagnostic bundle (format {FORMAT_VERSION})\n\
                 \n\
                   manifest.json   which analyzer build ran, how it was invoked\n\
                   report.txt      the findings as the user saw them\n\
                   report.json     the same, with a stable id per finding\n\
                   ir/             the exact IR that was analyzed\n\
                 \n\
                 Reproduce the run:\n\
                 \n\
                     qed analyze ir/*.qed\n\
                 \n\
                 Explain one finding, by the id in report.json:\n\
                 \n\
                     qed analyze --explain <id> ir/*.qed\n"
            ),
        )?;

        info!(path = %dir.display(), units = self.units.len(), "diagnostic bundle written");
        Ok(dir.to_path_buf())
    }
}
