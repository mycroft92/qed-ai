//! What a finding is.
//!
//! The shape here is fixed by [`docs/CLI.md`](../../../docs/CLI.md): four
//! fields exist from the first release even where their values are trivial
//! today, because an output schema with consumers is the hardest thing to
//! change later.

use qed_ir::{Loc, Procname};
use serde::Serialize;
use std::fmt;

/// How urgently a finding should be dealt with.
///
/// Ordered, and the order is the declaration order: `P1 < P2 < P3`, so sorting
/// a report puts the worst first and `count_at_least(P2)` counts P1s and P2s.
///
/// This is a **priority**, not a classification of the defect. "How bad is this
/// kind of bug in general" is a property of the [`IssueType`]; this is what a
/// reader should do about *this* finding, and it is the field a triage workflow
/// and a CI gate both key on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Highest offenders. Fix before shipping.
    P1,
    /// Minor offences. Worth fixing, not worth blocking on.
    P2,
    /// Warnings. Worth knowing about.
    P3,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::P1 => "P1",
            Severity::P2 => "P2",
            Severity::P3 => "P3",
        })
    }
}

/// On what basis a finding is claimed — CLAUDE.md rule 7.
///
/// This is carried into every finding rather than documented per checker,
/// because the reader deciding whether to act on one report should not have to
/// go and look up the checker that produced it.
/// Ordered **most confident first**, matching `Severity`, so a report can sort
/// by `(severity, soundness)` and put the findings worth reading first without
/// either axis having to encode the other.
///
/// Severity says *how bad if real*; this says *how sure*. Collapsing them —
/// demoting a heuristic finding to P2 — would lose the ability to say
/// "low-confidence report of something catastrophic", and standards assign
/// severity by rule rather than by an analyzer's certainty.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Soundness {
    /// Rests on a sound over-approximation: if the checker is silent, the
    /// property holds. False positives are possible; false negatives are not.
    Sound,
    /// Rests on a bounded search: exhaustive up to some limit (disjunct count,
    /// unrolling depth), and silent beyond it.
    BoundedComplete,
    /// Rests on a pattern that is usually right. Neither direction guaranteed.
    Heuristic,
    /// Sound in principle, but this run rested on incomplete input — a partial
    /// capture, an unresolved callee, a non-convergent fixpoint.
    Degraded,
}

impl fmt::Display for Soundness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Soundness::Sound => "sound",
            Soundness::BoundedComplete => "bounded-complete",
            Soundness::Heuristic => "heuristic",
            Soundness::Degraded => "degraded",
        })
    }
}

/// A kind of finding, declared once by the checker that raises it.
///
/// Checkers declare these as constants; the registry collects them so that
/// `qed checkers describe` can list what a checker may report without running
/// it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub struct IssueType {
    /// Stable, kebab-case, and never reused for a different meaning — it ends
    /// up in suppression files and CI configuration.
    pub id: &'static str,
    pub severity: Severity,
    /// Coarse grouping for report filtering: `correctness`, `performance`,
    /// `maintainability`.
    pub category: &'static str,
    /// One line, shown in listings.
    pub summary: &'static str,
    /// Whether this fires unless explicitly enabled.
    pub default_on: bool,
}

/// One step in the story of a finding.
///
/// CLAUDE.md rule 8: provenance is threaded by the domain from the start, not
/// reconstructed at report time. A step names a program point and says what
/// happened there.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TraceStep {
    #[serde(serialize_with = "serialize_loc")]
    pub loc: Loc,
    /// The procedure this step is in. Always the reporting procedure today;
    /// once summaries exist, steps cross procedure boundaries.
    #[serde(serialize_with = "serialize_procname")]
    pub procedure: Procname,
    pub message: String,
    /// Nesting depth, for renderers that indent. Zero for a flat trace.
    pub depth: u32,
}

impl TraceStep {
    pub fn new(loc: Loc, procedure: Procname, message: impl Into<String>) -> TraceStep {
        TraceStep {
            loc,
            procedure,
            message: message.into(),
            depth: 0,
        }
    }
}

/// Something the analysis could not determine, and what it assumed instead.
///
/// Every variant is a place a finding could go wrong. Together they are the
/// answer to the question a customer actually asks — not "how does the
/// analyzer work" but "why did it say *this*, here".
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Approximation {
    /// A variable's address escaped, so it is opaque to a non-relational
    /// domain and was treated conservatively.
    AddressTaken { variable: String },
    /// A call whose target is not statically known — a function pointer, a
    /// virtual dispatch, a closure in a variable. Its effects are unknown.
    UnresolvedCall {
        #[serde(serialize_with = "serialize_loc")]
        at: Loc,
    },
    /// A callee was named but had no summary: not analyzed, or analyzed and
    /// silent. Treated as unknown, never as harmless.
    MissingSummary { callee: String },
    /// A loop invariant was widened, so the values here are weaker than the
    /// program guarantees. The commonest cause of a false positive inside a
    /// loop.
    WidenedLoop {
        #[serde(serialize_with = "serialize_loc")]
        at: Loc,
    },
    /// A call applied a callee's spec that was itself derived from a path
    /// through an abstraction (a loop left by summary). The finding's witness is
    /// real in this procedure and abstracted below the call.
    AbstractedCallee { callee: String },
    /// The fixpoint hit its iteration limit. Everything derived from it is a
    /// guess; a checker should normally refuse to report at all.
    NonConvergent,
    /// The run did not see everything it needed — a partial capture, a
    /// translation unit that failed to lower, a cache from another build.
    IncompleteInput { reason: String },
    /// A callee had no source and was described by a model instead.
    ///
    /// A wrong model silently poisons every caller of the function it
    /// describes, and in most tools it is invisible in the finding. Recording
    /// it is what turns "why did it say that?" into "the `memcpy` model is
    /// wrong". See `docs/MODELS.md` §5.
    ModelUsed { function: String },
    /// A bounded search gave up: states dropped at a path budget, or a loop
    /// unrolled to its limit.
    ///
    /// The finding is real; the *absence* of other findings past this point no
    /// longer means anything. This is the cost of an under-approximating
    /// search, and the reason `BoundedComplete` is a different claim from
    /// `Sound`. `docs/HEAP.md` §6.
    /// The run assumed its artifacts are the whole program: no code outside
    /// them writes a global, so a global they never write was read as its
    /// initializer (`--whole-program`). If a library or plugin loaded at run time
    /// does write one, a finding that depended on it may be wrong.
    AssumedWholeProgram,
    SearchTruncated {
        /// Which limit: `paths` or `unroll`.
        budget: String,
        #[serde(serialize_with = "serialize_loc")]
        at: Loc,
    },
}

impl fmt::Display for Approximation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Approximation::AddressTaken { variable } => write!(
                f,
                "`{variable}` has its address taken, so its value is tracked conservatively"
            ),
            Approximation::UnresolvedCall { at } => {
                write!(f, "the call at {at} has no statically known target")
            }
            Approximation::MissingSummary { callee } => {
                write!(f, "`{callee}` has no summary; its effects are unknown")
            }
            Approximation::WidenedLoop { at } => {
                write!(f, "the loop at {at} was widened, weakening what is known inside it")
            }
            Approximation::AbstractedCallee { callee } => write!(
                f,
                "`{callee}` was applied from a summary that left a loop abstractly, so the \
                 path below the call is not one real execution"
            ),
            Approximation::AssumedWholeProgram => f.write_str(
                "the artifact was assumed to be the whole program, so a global nothing in it \
                 writes was read as its initializer",
            ),
            Approximation::NonConvergent => {
                f.write_str("the analysis did not reach a fixpoint")
            }
            Approximation::IncompleteInput { reason } => {
                write!(f, "the run had incomplete input: {reason}")
            }
            Approximation::ModelUsed { function } => {
                write!(f, "`{function}` was described by a model, not analyzed from source")
            }
            Approximation::SearchTruncated { budget, at } => write!(
                f,
                "the search was cut off at {at} (the `{budget}` limit); \
                 paths beyond it were not explored"
            ),
        }
    }
}

/// What a stage concluded about a finding it was handed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The stage that first raised it.
    Proposed,
    /// A later stage found a real path, or a proof, that the defect is there.
    Confirmed,
    /// A later stage kept the finding and added to it: a trace, a witness, a
    /// better location.
    Enriched,
    /// A later stage tried and could not decide. The finding is kept, and says so.
    Unconfirmed,
}

/// One stage's say on a finding. A finding that passed through several
/// checkers carries them in order, which is how a reader (and a test) can tell
/// *who* stands behind it — rule 8 applied to the pipeline instead of the
/// program.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Stage {
    pub checker: &'static str,
    pub verdict: Verdict,
    pub note: String,
}

/// A finding.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Issue {
    /// The checker's `NAME`.
    pub checker: &'static str,
    pub issue_type: IssueType,
    #[serde(serialize_with = "serialize_procname")]
    pub procedure: Procname,
    #[serde(serialize_with = "serialize_loc")]
    pub loc: Loc,
    pub message: String,
    pub soundness: Soundness,
    /// The artifacts this finding is reachable in. Always `["default"]` until
    /// a spec supplies real ones — see `docs/CLI.md`. The analyzer never
    /// learns what produces these ids.
    pub artifacts: Vec<String>,
    /// How the finding was arrived at. May be empty, but a checker that can
    /// produce one and does not is failing rule 8.
    pub trace: Vec<TraceStep>,
    /// Every place the analysis gave up precision on the way to this finding.
    ///
    /// This is the field a wrong verdict is diagnosed from. A finding is wrong
    /// because some approximation was too coarse; listing the approximations
    /// that actually applied turns "why did it say that?" from a debugging
    /// session into a reading exercise. Empty means the checker claims the
    /// answer rests on nothing it knowingly gave up.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub approximations: Vec<Approximation>,
    /// Which checkers handled this finding, in order. Empty for a finding that
    /// one checker raised and nothing refined, which is nearly all of them, so
    /// the field is absent from their output.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<Stage>,
}

impl Issue {
    /// A finding with no trace, in the default artifact.
    pub fn new(
        checker: &'static str,
        issue_type: IssueType,
        procedure: Procname,
        loc: Loc,
        message: impl Into<String>,
        soundness: Soundness,
    ) -> Issue {
        Issue {
            checker,
            issue_type,
            procedure,
            loc,
            message: message.into(),
            soundness,
            artifacts: vec![crate::DEFAULT_ARTIFACT.to_string()],
            trace: Vec::new(),
            approximations: Vec::new(),
            stages: Vec::new(),
        }
    }

    /// Record that `checker` handled this finding, and what it made of it.
    pub fn with_stage(mut self, checker: &'static str, verdict: Verdict, note: impl Into<String>) -> Issue {
        self.stages.push(Stage {
            checker,
            verdict,
            note: note.into(),
        });
        self
    }

    /// This finding, handed on by another checker: the new owner is `checker`,
    /// and the history is kept. The first stage is recorded as
    /// [`Verdict::Proposed`] if nothing had been before.
    pub fn handed_to(mut self, checker: &'static str, verdict: Verdict, note: impl Into<String>) -> Issue {
        if self.stages.is_empty() {
            self.stages.push(Stage {
                checker: self.checker,
                verdict: Verdict::Proposed,
                note: self.message.clone(),
            });
        }
        self.checker = checker;
        self.with_stage(checker, verdict, note)
    }

    pub fn with_trace(mut self, trace: Vec<TraceStep>) -> Issue {
        self.trace = trace;
        self
    }

    /// Record what the analysis gave up on the way to this finding.
    pub fn with_approximations(mut self, approximations: Vec<Approximation>) -> Issue {
        self.approximations = approximations;
        self
    }

    /// A short, stable handle for this finding.
    ///
    /// The point is support. When someone says "the warning on line 42 is
    /// wrong", the first two questions are *which* warning and *which* run,
    /// and a file-and-line is neither unique nor stable. This is: the same
    /// finding gets the same id on any machine, from any build, in any order,
    /// because it is a hash of what the finding *is* rather than of where it
    /// landed in a list.
    ///
    /// Deliberately **excludes** the line number. A finding that moves down
    /// the file because something above it grew is the same finding, and a
    /// support ticket about it should not be invalidated by an unrelated edit.
    /// The procedure, the checker, the issue type and the message are what
    /// identify it.
    pub fn id(&self) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= *byte as u64;
                hash = hash.wrapping_mul(0x1000_0000_01b3);
            }
        };
        eat(self.checker.as_bytes());
        eat(&[0]);
        eat(self.issue_type.id.as_bytes());
        eat(&[0]);
        eat(self.procedure.to_string().as_bytes());
        eat(&[0]);
        eat(self.message.as_bytes());
        // Twelve hex digits: short enough to read out over a call, wide enough
        // that a collision within one report is not a practical worry.
        format!("{hash:012x}")[..12].to_string()
    }

    /// The key two findings must agree on to be considered the same.
    ///
    /// Deliberately excludes the trace: the same bug found along two paths is
    /// one bug, and reporting it twice trains readers to ignore the tool.
    pub(crate) fn dedup_key(&self) -> (&'static str, String, String, String) {
        (
            self.issue_type.id,
            self.procedure.to_string(),
            self.loc.to_string(),
            self.message.clone(),
        )
    }
}

/// `Loc` and `Procname` are interned handles, so they serialize as their
/// rendered form rather than as the `u32` a consumer cannot resolve.
fn serialize_loc<S: serde::Serializer>(loc: &Loc, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut out = s.serialize_struct("Loc", 3)?;
    out.serialize_field("file", &loc.file.map(|f| f.to_string()))?;
    out.serialize_field("line", &loc.line)?;
    out.serialize_field("column", &loc.col)?;
    out.end()
}

fn serialize_procname<S: serde::Serializer>(name: &Procname, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&name.to_string())
}
