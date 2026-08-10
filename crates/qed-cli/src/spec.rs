//! The build spec: what was compiled, and what bundles it.
//!
//! A spec is the decoupling point between *observing* a build and *analyzing*
//! one. Something else — a capture tool, a CMake export, a hand-written file —
//! records what the compiler did; QED reads that record and never runs the
//! build itself. See [`docs/CLI.md`](../../../docs/CLI.md) §3.
//!
//! # The two phases
//!
//! ```text
//!   qed build   --spec build.json    compile commands -> one .qed per unit
//!   qed analyze --spec build.json    pool per artifact -> findings
//! ```
//!
//! The split is not an optimization; it is what makes the tool usable at all.
//!
//! **Phase one needs the toolchain and nothing else.** Lowering a translation
//! unit requires the exact flags it was compiled with, which exist only on the
//! machine that built it. It produces text.
//!
//! **Phase two needs the text and nothing else.** No compiler, no headers, no
//! build tree. So a full build can happen on a build machine and the analysis
//! in CI, or on a laptop, days later — which is what
//! `crates/qed-summaries` was designed for.
//!
//! It also puts the analysis where the *whole program* is. A translation unit
//! on its own cannot answer an interprocedural question: `parse.c` calling
//! `validate()` from `check.c` sees only a declaration. The artifact is where
//! those meet, so the artifact — not the file — is the unit of analysis.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Bumped when the shape changes incompatibly. A producer written in another
/// language checks this before anything else.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spec {
    pub version: u32,
    #[serde(default)]
    pub units: Vec<Unit>,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
}

/// One translation unit: a source file plus the flags that give it meaning.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Unit {
    pub id: String,
    /// The directory the compiler ran in. Relative `-I` paths are meaningless
    /// without it, which is why it is per unit and not per spec.
    pub workdir: PathBuf,
    pub source: PathBuf,
    #[serde(default)]
    pub language: Option<String>,
    /// The compiler's argv, as a list. Never a joined string: shell quoting
    /// does not round-trip, and paths contain spaces.
    pub argv: Vec<String>,
    /// The object file this unit produced. Ties it to an artifact's members.
    #[serde(default)]
    pub object: Option<PathBuf>,
    /// Where the IR lives, or will. Phase one writes it; phase two reads it
    /// and needs no toolchain.
    pub ir: PathBuf,
    #[serde(default)]
    pub content_hash: Option<String>,
}

/// What a build produces, and what bundles units into an analysis scope.
///
/// Called "artifact" rather than "link target" deliberately: the bundling unit
/// is not a link step in every language, and baking a C-ism into the schema
/// would be design rule 1 violated one layer up from the IR.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub workdir: Option<PathBuf>,
    /// Unit ids. The analysis scope.
    pub members: Vec<String>,
    /// Libraries that were linked but not captured. A callee resolving here is
    /// **unknown, not missing** — the distinction matters, because the first is
    /// a fact about the build and the second is a defect in the capture.
    #[serde(default)]
    pub external: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("`{path}` is not a valid spec: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error(
        "`{path}` is spec version {found}, and this qed understands {SCHEMA_VERSION}. \
         Regenerate it with a matching capture tool."
    )]
    Version { path: PathBuf, found: u32 },
    #[error("`{path}` is inconsistent:\n{}", .problems.join("\n"))]
    Inconsistent { path: PathBuf, problems: Vec<String> },
}

impl Spec {
    pub fn load(path: &std::path::Path) -> Result<Spec, Error> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let spec: Spec = serde_json::from_str(&text).map_err(|source| Error::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        if spec.version != SCHEMA_VERSION {
            return Err(Error::Version {
                path: path.to_path_buf(),
                found: spec.version,
            });
        }
        let problems = spec.problems();
        if !problems.is_empty() {
            return Err(Error::Inconsistent {
                path: path.to_path_buf(),
                problems,
            });
        }
        Ok(spec)
    }

    /// The degenerate spec: every named `.qed` file is its own unit, and all of
    /// them belong to one artifact.
    ///
    /// This is what makes single-file mode *the same code path* rather than a
    /// parallel one. A second path would drift, and the drift would show up as
    /// findings that appear in one mode and not the other.
    pub fn synthesize(paths: &[&str]) -> Spec {
        Spec {
            version: SCHEMA_VERSION,
            units: paths
                .iter()
                .enumerate()
                .map(|(index, path)| Unit {
                    id: format!("u{index}"),
                    workdir: PathBuf::from("."),
                    source: PathBuf::from(path),
                    language: None,
                    argv: Vec::new(),
                    object: None,
                    ir: PathBuf::from(path),
                    content_hash: None,
                })
                .collect(),
            artifacts: vec![Artifact {
                id: qed_report::DEFAULT_ARTIFACT.to_string(),
                kind: None,
                workdir: None,
                members: (0..paths.len()).map(|i| format!("u{i}")).collect(),
                external: Vec::new(),
            }],
        }
    }

    /// Structural problems, as messages a capture tool's author can act on.
    ///
    /// Checked rather than assumed because the producer is written in another
    /// language and cannot be type-checked against this. A duplicate unit id
    /// silently analyzing the wrong file is exactly the failure that would take
    /// a day to find.
    ///
    /// Note what is *not* an error: an artifact with no members, or a unit with
    /// no artifact. An interrupted build produces both, and partial specs are
    /// normal rather than exceptional — that is a coverage fact carried into
    /// the report, not a reason to refuse the run.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut seen = HashSet::new();
        for unit in &self.units {
            if !seen.insert(&unit.id) {
                problems.push(format!("  duplicate unit id `{}`", unit.id));
            }
        }
        let ids: HashSet<&String> = self.units.iter().map(|u| &u.id).collect();
        let mut seen_artifacts = HashSet::new();
        for artifact in &self.artifacts {
            if !seen_artifacts.insert(&artifact.id) {
                problems.push(format!("  duplicate artifact id `{}`", artifact.id));
            }
            for member in &artifact.members {
                if !ids.contains(member) {
                    problems.push(format!(
                        "  artifact `{}` names unit `{member}`, which the spec does not define",
                        artifact.id
                    ));
                }
            }
        }
        problems
    }

    pub fn unit(&self, id: &str) -> Option<&Unit> {
        self.units.iter().find(|unit| unit.id == id)
    }

    /// Units grouped by the artifact that bundles them.
    ///
    /// A unit in two artifacts is analyzed twice, once per artifact, and that
    /// is correct rather than wasteful: a library compiled into two executables
    /// really is two programs, and a call that is unresolved in one may be
    /// defined in the other.
    pub fn by_artifact(&self) -> Vec<(&Artifact, Vec<&Unit>)> {
        self.artifacts
            .iter()
            .map(|artifact| {
                let units = artifact
                    .members
                    .iter()
                    .filter_map(|id| self.unit(id))
                    .collect();
                (artifact, units)
            })
            .collect()
    }

    /// Units belonging to no artifact.
    ///
    /// Worth surfacing rather than dropping: it usually means the capture saw
    /// a compile and missed the link, so the analysis is about to be narrower
    /// than the user expects.
    pub fn orphans(&self) -> Vec<&Unit> {
        let claimed: HashSet<&String> = self
            .artifacts
            .iter()
            .flat_map(|artifact| artifact.members.iter())
            .collect();
        self.units
            .iter()
            .filter(|unit| !claimed.contains(&unit.id))
            .collect()
    }

    /// The absolute path to a unit's IR, resolved against its workdir.
    pub fn ir_path(&self, unit: &Unit) -> PathBuf {
        if unit.ir.is_absolute() {
            unit.ir.clone()
        } else {
            unit.workdir.join(&unit.ir)
        }
    }

    /// A unit's compile command, for the frontend.
    pub fn compile(&self, unit: &Unit) -> qed_frontend_c::Compile {
        qed_frontend_c::Compile {
            workdir: unit.workdir.clone(),
            source: unit.source.clone(),
            argv: unit.argv.clone(),
        }
    }

    /// Which artifacts each unit belongs to, for reporting.
    #[allow(dead_code)]
    pub fn membership(&self) -> HashMap<&str, Vec<&str>> {
        let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
        for artifact in &self.artifacts {
            for member in &artifact.members {
                out.entry(member.as_str())
                    .or_default()
                    .push(artifact.id.as_str());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_json() -> &'static str {
        r#"{
          "version": 1,
          "units": [
            {"id":"u0","workdir":"/src","source":"a.c","argv":["cc","-c","a.c"],"ir":"build/a.qed"},
            {"id":"u1","workdir":"/src","source":"b.c","argv":["cc","-c","b.c"],"ir":"build/b.qed"}
          ],
          "artifacts": [
            {"id":"prog","kind":"executable","members":["u0","u1"],"external":["/usr/lib/libc.so"]}
          ]
        }"#
    }

    #[test]
    fn a_spec_round_trips() {
        let spec: Spec = serde_json::from_str(spec_json()).unwrap();
        assert_eq!(spec.units.len(), 2);
        assert_eq!(spec.by_artifact()[0].1.len(), 2);
        assert!(spec.problems().is_empty());
    }

    #[test]
    fn a_dangling_member_is_a_problem() {
        // The producer is written in another language, so this cannot be
        // type-checked. Left unchecked it analyzes the wrong set of files and
        // says nothing.
        let text = r#"{"version":1,"units":[],"artifacts":[{"id":"p","members":["missing"]}]}"#;
        let spec: Spec = serde_json::from_str(text).unwrap();
        let problems = spec.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("missing"), "{problems:?}");
    }

    #[test]
    fn a_duplicate_unit_id_is_a_problem() {
        let text = r#"{"version":1,"units":[
            {"id":"u0","workdir":".","source":"a.c","argv":[],"ir":"a.qed"},
            {"id":"u0","workdir":".","source":"b.c","argv":[],"ir":"b.qed"}]}"#;
        let spec: Spec = serde_json::from_str(text).unwrap();
        assert_eq!(spec.problems().len(), 1);
    }

    #[test]
    fn a_partial_capture_is_not_an_error() {
        // An interrupted build leaves units with no artifact. That is a
        // coverage fact for the report, not a reason to refuse to run.
        let text = r#"{"version":1,"units":[
            {"id":"u0","workdir":".","source":"a.c","argv":[],"ir":"a.qed"}],"artifacts":[]}"#;
        let spec: Spec = serde_json::from_str(text).unwrap();
        assert!(spec.problems().is_empty());
        assert_eq!(spec.orphans().len(), 1);
    }

    #[test]
    fn single_file_mode_is_a_degenerate_spec() {
        // One code path, not two. A parallel path would drift, and the drift
        // shows up as findings that appear in one mode and not the other.
        let spec = Spec::synthesize(&["x.qed", "y.qed"]);
        assert_eq!(spec.artifacts.len(), 1);
        assert_eq!(spec.by_artifact()[0].1.len(), 2);
        assert!(spec.problems().is_empty());
    }

    #[test]
    fn a_unit_in_two_artifacts_is_analyzed_in_both() {
        // Correct rather than wasteful: a library linked into two executables
        // really is two programs, and a call unresolved in one may be defined
        // in the other.
        let text = r#"{"version":1,"units":[
            {"id":"lib","workdir":".","source":"l.c","argv":[],"ir":"l.qed"}],
            "artifacts":[{"id":"a","members":["lib"]},{"id":"b","members":["lib"]}]}"#;
        let spec: Spec = serde_json::from_str(text).unwrap();
        assert_eq!(spec.by_artifact().len(), 2);
        assert_eq!(spec.membership()["lib"], vec!["a", "b"]);
    }
}
