//! Verdict and report types.

use serde::Serialize;
use serde_json::Value;

/// The overall verdict of a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The backend enforces the schema in both directions.
    Sound,
    /// A witness exists that the backend can emit and the schema
    /// forbids.
    Unsound,
    /// A witness exists that the schema allows and the backend
    /// cannot emit.
    Incomplete,
    /// The check could not decide; see the reason.
    Inconclusive,
}

impl Verdict {
    /// Process exit code for CI gating.
    #[must_use]
    pub const fn exit_code(self) -> i32 {
        match self {
            Self::Sound => 0,
            Self::Unsound | Self::Incomplete => 1,
            Self::Inconclusive => 2,
        }
    }
}

/// Which inclusion direction a witness violates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    /// Backend emits what the schema forbids.
    Soundness,
    /// Schema allows what the backend cannot emit.
    Completeness,
}

/// A three-valued outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "status")]
pub enum TriState {
    /// The property holds.
    Yes,
    /// The property does not hold.
    No,
    /// The property could not be decided.
    Unknown {
        /// Why it could not be decided.
        reason: String,
    },
}

/// A counterexample witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Witness {
    /// Direction the witness violates.
    pub direction: Direction,
    /// The witness output text: a JSON serialization for value
    /// witnesses, raw decoder output for text witnesses.
    pub text: String,
    /// The witness value, when the text is valid JSON.
    pub value: Option<Value>,
    /// The violated constraint, in reference-validator terms.
    pub violated: String,
    /// True when the backend oracle confirmed membership.
    pub oracle_confirmed: bool,
    /// True when the reference validator confirmed the schema
    /// side of the witness.
    pub validator_confirmed: bool,
}

/// The outcome of one inclusion direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "status")]
pub enum DirectionOutcome {
    /// The inclusion holds.
    Holds,
    /// The inclusion fails; a witness is attached.
    Witness {
        /// The counterexample.
        witness: Box<Witness>,
    },
    /// The inclusion could not be decided.
    Inconclusive {
        /// Why it could not be decided.
        reason: String,
    },
}

/// A full check report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Backend name.
    pub backend: String,
    /// Backend version.
    pub backend_version: String,
    /// Overall verdict.
    pub verdict: Verdict,
    /// Soundness direction outcome.
    pub soundness: DirectionOutcome,
    /// Completeness direction outcome.
    pub completeness: DirectionOutcome,
    /// Whether the schema admits any value.
    pub schema_satisfiable: TriState,
    /// Whether the backend language is empty.
    pub backend_empty: TriState,
    /// Whether verdicts were confirmed by a backend oracle.
    pub oracle_used: bool,
    /// Additional notes (subset declarations, profile caveats).
    pub notes: Vec<String>,
}

impl Report {
    /// Renders the report as human-readable text.
    #[must_use]
    pub fn to_text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ =
            writeln!(out, "backend: {} {}", self.backend, self.backend_version);
        let _ = writeln!(
            out,
            "verdict: {}",
            match self.verdict {
                Verdict::Sound => "SOUND",
                Verdict::Unsound => "UNSOUND",
                Verdict::Incomplete => "INCOMPLETE",
                Verdict::Inconclusive => "INCONCLUSIVE",
            }
        );
        let _ =
            writeln!(out, "soundness: {}", describe_outcome(&self.soundness));
        let _ = writeln!(
            out,
            "completeness: {}",
            describe_outcome(&self.completeness)
        );
        let _ = writeln!(
            out,
            "schema satisfiable: {}",
            describe_tri(&self.schema_satisfiable)
        );
        let _ = writeln!(
            out,
            "backend language empty: {}",
            describe_tri(&self.backend_empty)
        );
        let _ = writeln!(
            out,
            "oracle confirmation: {}",
            if self.oracle_used {
                "yes"
            } else {
                "no (profile only)"
            }
        );
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        out
    }
}

fn describe_outcome(outcome: &DirectionOutcome) -> String {
    match outcome {
        DirectionOutcome::Holds => "holds".to_owned(),
        DirectionOutcome::Witness { witness } => format!(
            "witness {}\n  violated: {}\n  oracle confirmed: {}\n  \
             validator confirmed: {}",
            witness.text,
            witness.violated,
            yes_no(witness.oracle_confirmed),
            yes_no(witness.validator_confirmed),
        ),
        DirectionOutcome::Inconclusive { reason } => {
            format!("inconclusive ({reason})")
        }
    }
}

fn describe_tri(state: &TriState) -> String {
    match state {
        TriState::Yes => "yes".to_owned(),
        TriState::No => "no".to_owned(),
        TriState::Unknown { reason } => format!("unknown ({reason})"),
    }
}

const fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}
