//! What is recorded about the signals.

use std::fmt;

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::config::{OnFail, Protect, RiskLevel, RiskRule};
#[cfg(doc)]
use crate::event::{Event, RefChange};

/// The data of [`Event::SignalsFound`]. No check failed the task, but something speaks
/// against trusting the result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalsFound {
    /// Every signal of the task, in order. Never empty.
    pub signals: Vec<Signal>,
}

/// A fact that keeps a task that no check failed from being Passed until a person
/// has looked at it.
///
/// Signals are ordered by their kind, in the order of [`SignalKind`], then by
/// their subject, and then by their detail.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Signal {
    /// What was found.
    pub kind: SignalKind,
    /// What it is about, or `None` if that is the whole task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Subject>,
    /// What a person has to know, in words that do not need the subject.
    pub detail: String,
}

/// What a [`Signal`] is about, so that a client can lead there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Subject {
    /// A file that the task changed.
    File {
        /// The path of the file, relative to the repository root.
        path: String,
        /// The line, from 1, if the signal is about one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    /// A check that ran.
    Check {
        /// The name of the gate.
        name: String,
    },
    /// A ref or a shared Git setting that changed, as in [`RefChange`].
    Ref {
        /// The full name.
        name: String,
        /// What it held before, or `None` if it did not exist.
        old: Option<String>,
        /// What it held after, or `None` if it was deleted.
        new: Option<String>,
    },
    /// The note that an agent left.
    Note {
        /// The run of the agent, counted from 1.
        run: u32,
    },
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { path, line: None } => f.write_str(path),
            Self::File {
                path,
                line: Some(line),
            } => write!(f, "{path}:{line}"),
            Self::Check { name } => write!(f, "check {name:?}"),
            Self::Ref { name, .. } => f.write_str(name),
            Self::Note { run } => write!(f, "note of run {run}"),
        }
    }
}

/// What a [`Signal`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    /// The task has the same files as its base commit.
    NothingChanged,
    /// The task has no gate.
    NoGate,
    /// A gate with [`OnFail::Review`] did not pass.
    GateNotPassed,
    /// The task added, changed, or deleted a file that a
    /// [`Protect`] rule matches, or the `nook.toml`.
    ProtectedFileChanged,
    /// The task added, changed, or deleted a file that a [`RiskRule`] with
    /// [`RiskLevel::High`] matches, or that is outside the scope of the task.
    HighRisk,
    /// A check had another outcome in an earlier run of the task, on the same
    /// commit, with the same command and the same environment.
    ResultChanged,
    /// A Rust test was removed, runs less often, or asserts less.
    TestWeakened,
    /// The tests of a changed Rust file could not be read, so a weakened one may
    /// have been missed.
    TestsNotCompared,
    /// A branch or tag other than the task branch, or a shared Git setting,
    /// changed while the task ran.
    RefChanged,
    /// The agent left a note for the user, and nobody has decided about the task since.
    NoteLeft,
}

impl SignalKind {
    /// The stored name of the kind, which is also its serde name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NothingChanged => "nothing_changed",
            Self::NoGate => "no_gate",
            Self::GateNotPassed => "gate_not_passed",
            Self::ProtectedFileChanged => "protected_file_changed",
            Self::HighRisk => "high_risk",
            Self::ResultChanged => "result_changed",
            Self::TestWeakened => "test_weakened",
            Self::TestsNotCompared => "tests_not_compared",
            Self::RefChanged => "ref_changed",
            Self::NoteLeft => "note_left",
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{Signal, SignalKind, SignalsFound, Subject};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    /// One signal without a subject and one with each subject.
    pub(crate) fn sample_signals() -> Vec<Signal> {
        let subjects = [
            None,
            Some(Subject::File {
                path: "src/lib.rs".to_owned(),
                line: Some(12),
            }),
            Some(Subject::File {
                path: "src/lib.rs".to_owned(),
                line: None,
            }),
            Some(Subject::Check {
                name: "test".to_owned(),
            }),
            Some(Subject::Ref {
                name: "refs/heads/main".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            }),
            Some(Subject::Note { run: 2 }),
        ];
        subjects
            .map(|subject| Signal {
                kind: SignalKind::NothingChanged,
                subject,
                detail: "nothing changed compared to the base commit ba5e".to_owned(),
            })
            .to_vec()
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            16,
            Event::SignalsFound(SignalsFound {
                signals: sample_signals(),
            }),
        )]
    }
}
