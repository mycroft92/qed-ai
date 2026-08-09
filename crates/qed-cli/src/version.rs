//! Who built this binary, from what, and when.
//!
//! Versioning is `major.minor.patch`, carried by the workspace and read from
//! `CARGO_PKG_VERSION`. Provenance beyond that — commit, tag, dirtiness — is
//! stamped in by [`build.rs`](../build.rs).
//!
//! Every log stream opens with [`banner`], and every machine-readable output
//! embeds [`Build::current`], so that a finding can always be traced back to
//! the exact analyzer that produced it. A finding without that is not
//! reproducible, and an analyzer whose findings are not reproducible cannot be
//! trusted in CI.

use std::fmt;

/// The semantic version of the `qed` binary: `major.minor.patch`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Build provenance, resolved at compile time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Build {
    /// `major.minor.patch`.
    pub version: &'static str,
    /// The full commit hash, or `unknown` when git was unavailable.
    pub commit: &'static str,
    /// The first twelve hex digits of the commit.
    pub commit_short: &'static str,
    /// `git describe --tags --always --dirty`: the nearest tag when there is
    /// one, the commit otherwise, suffixed `-dirty` for an unclean tree.
    pub describe: &'static str,
    /// Whether the working tree had uncommitted changes at build time.
    pub dirty: bool,
    /// Committer date of the build commit, ISO 8601.
    pub commit_date: &'static str,
    /// `debug` or `release`.
    pub profile: &'static str,
}

impl Build {
    pub const fn current() -> Build {
        Build {
            version: VERSION,
            commit: env!("QED_GIT_COMMIT"),
            commit_short: env!("QED_GIT_COMMIT_SHORT"),
            describe: env!("QED_GIT_DESCRIBE"),
            dirty: matches!(env!("QED_GIT_DIRTY").as_bytes(), b"true"),
            commit_date: env!("QED_GIT_COMMIT_DATE"),
            profile: env!("QED_BUILD_PROFILE"),
        }
    }

    /// One line, for a log banner or a `--version` with nothing after it.
    ///
    /// ```text
    /// qed 0.1.0 (3e6f384d7834 dirty, debug)
    /// ```
    pub fn short(&self) -> String {
        let dirty = if self.dirty { " dirty" } else { "" };
        format!(
            "qed {} ({}{}, {})",
            self.version, self.commit_short, dirty, self.profile
        )
    }
}

/// The multi-line form printed by `qed version`.
impl fmt::Display for Build {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "qed {}", self.version)?;
        writeln!(f, "  commit:   {}", self.commit)?;
        writeln!(f, "  describe: {}", self.describe)?;
        writeln!(f, "  date:     {}", self.commit_date)?;
        writeln!(f, "  profile:  {}", self.profile)?;
        write!(f, "  tree:     {}", if self.dirty { "dirty" } else { "clean" })
    }
}

/// The line every log stream opens with.
pub fn banner() -> String {
    Build::current().short()
}
