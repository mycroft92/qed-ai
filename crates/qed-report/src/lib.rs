//! Findings, and how they reach a reader.
//!
//! A finding is not just a location and a message. CLAUDE.md commits this
//! crate to three things that are painful to add later, so all three are here
//! from the first version even though the first checker barely exercises them:
//!
//! - **Soundness is declared** (rule 7). Every finding says on what basis it
//!   is claimed. A reader should never have to guess whether silence means
//!   "no bug" or "did not look".
//! - **Traces are carried, not reconstructed** (rule 8). A finding arrives
//!   with the steps that produced it, because provenance cannot be retrofitted
//!   into a domain that did not thread it.
//! - **Artifact scope exists from day one** (`docs/CLI.md`). Findings carry
//!   the opaque artifact ids they are reachable in. Today that is always
//!   `default`; the field exists so that adding real ones is not a schema
//!   break for consumers.
//!
//! Nothing here knows what an artifact *is*. Resolution happens in a pass
//! before the analyzer runs, which is what keeps linking out of the engine.

pub mod issue;
pub mod log;
pub mod output;
pub mod source;

pub use issue::{Approximation, Issue, IssueType, Severity, Soundness, Stage, TraceStep, Verdict};
pub use log::{Coverage, IssueLog};
pub use output::{
    ToolInfo, json, json_with_source, sarif, sarif_with_source, text, text_with_source,
};
pub use source::{SourceMap, node_anchor};

/// The artifact id used when no spec has supplied real ones.
///
/// Single-file mode synthesizes one compile unit and one artifact; that
/// artifact is this. See `docs/CLI.md` §1.
pub const DEFAULT_ARTIFACT: &str = "default";
