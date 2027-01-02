use std::borrow::Cow;
use std::fmt;

#[cfg(doc)]
use crate::config::{OnFail, Protect, RiskLevel, RiskRule};
use crate::event::RefChange;
use nook_words::say;
use serde::{Deserialize, Serialize};

/// The data of [`Event::SignalsFound`](crate::event::Event::SignalsFound). No check failed the
/// task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalsFound {
    /// In order, and never empty.
    pub signals: Vec<Signal>,
}

/// A fact that keeps a task that no check failed from being Passed until a person has looked at it.
///
/// Signals are ordered by their kind, then by their subject, and then by their detail.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Signal {
    pub kind: SignalKind,
    /// This is `None` if it is about the whole task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Subject>,
    /// Words for a person that do not need the subject.
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Subject {
    File {
        /// Relative to the repository root.
        path: String,
        /// From 1, if the signal is about a line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    MovedTests {
        /// Ordered by where they were, and never empty.
        tests: Vec<MovedTest>,
    },
    Check {
        /// The name of the gate.
        name: String,
    },
    /// A ref or a shared Git setting, as in [`RefChange`].
    Ref {
        /// The full name.
        name: String,
        /// This is `None` if it did not exist.
        old: Option<String>,
        /// This is `None` if it was deleted.
        new: Option<String>,
    },
    Refs {
        /// Ordered by name, at least two.
        refs: Vec<RefChange>,
    },
    Note {
        /// Counted from 1.
        run: u32,
    },
    Agent {
        /// Counted from 1.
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
            Self::MovedTests { tests } => write!(f, "moved tests ({})", tests.len()),
            Self::Check { name } => write!(f, "check {name:?}"),
            Self::Ref { name, .. } => f.write_str(name),
            Self::Refs { refs } => write!(f, "changed branches and tags ({})", refs.len()),
            Self::Note { run } => write!(f, "note of run {run}"),
            Self::Agent { run } => write!(f, "agent of run {run}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MovedTest {
    /// With the modules in the file where it was, such as `tests::adds`.
    pub name: String,
    /// In the base commit.
    pub from: Place,
    pub to: Place,
}

impl fmt::Display for MovedTest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} from {} to {}",
            quoted(&self.name),
            self.from,
            self.to
        )
    }
}

/// In quotes if the name is a sentence itself, as in Ginkgo.
#[must_use]
pub fn quoted(name: &str) -> Cow<'_, str> {
    if name.contains(' ') {
        format!("\"{name}\"").into()
    } else {
        name.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Place {
    /// Relative to the repository root.
    pub path: String,
    /// From 1.
    pub line: u32,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.path, self.line)
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    strum::IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SignalKind {
    /// The task has the same files as its base commit.
    NothingChanged,
    NoGate,
    /// Only a gate with [`OnFail::Review`].
    GateNotPassed,
    /// A gate passed, but it ran no test.
    NoTestRan,
    /// A [`Protect`] rule matches the file, or it is the `nook.toml`.
    ProtectedFileChanged,
    /// A test was removed, runs less often, or asserts less, or tests moved to other files.
    TestWeakened,
    /// A test or a group of tests was focused, so that the others do not run.
    TestFocused,
    /// The tests of a changed file could not be read, so a weakened one may have been
    /// missed.
    TestsNotCompared,
    /// A [`RiskRule`] with [`RiskLevel::High`] matches a changed file, or one is outside the scope
    /// of the task.
    HighRisk,
    /// A check had another outcome in an earlier run, on the same commit, with the same command and
    /// the same environment.
    ResultChanged,
    /// A branch or tag other than the task branch, or a shared Git setting,
    /// changed while the task ran.
    RefChanged,
    /// Nobody has decided about the task since.
    NoteLeft,
    /// An agent whose kind tells Nook that it has started ended without doing so, and nobody
    /// has decided about the task since.
    AgentUnheard,
    /// An agent was told that its time was nearly over and ended, and since then neither an agent
    /// said that everything is done nor anybody decided about the task.
    WorkUnfinished,
    /// The task started from the changes of an earlier task, which has another commit now.
    EarlierTaskChanged,
    /// The base branch conflicts with the task, so the gates ran without its last changes.
    BaseConflict,
}

impl SignalKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }

    /// What a person reads.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::NothingChanged => say!("Nothing changed"),
            Self::NoGate => say!("No gate"),
            Self::GateNotPassed => say!("Gate not passed"),
            Self::NoTestRan => say!("No test ran"),
            Self::ProtectedFileChanged => say!("Protected file changed"),
            Self::TestWeakened => say!("Test weakened"),
            Self::TestFocused => say!("Test focused"),
            Self::TestsNotCompared => say!("Tests not compared"),
            Self::HighRisk => say!("High risk"),
            Self::ResultChanged => say!("Result changed"),
            Self::RefChanged => say!("Branch or tag changed"),
            Self::NoteLeft => say!("Note left"),
            Self::AgentUnheard => say!("Agent unheard"),
            Self::WorkUnfinished => say!("Maybe unfinished"),
            Self::EarlierTaskChanged => say!("Earlier task changed"),
            Self::BaseConflict => say!("Conflict with the base branch"),
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{MovedTest, Place, Signal, SignalKind, SignalsFound, Subject};
    use crate::event::{Event, RefChange};
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_signals() -> Vec<Signal> {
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
            Some(Subject::MovedTests {
                tests: vec![MovedTest {
                    name: "tests::adds".to_owned(),
                    from: Place {
                        path: "src/lib.rs".to_owned(),
                        line: 12,
                    },
                    to: Place {
                        path: "src/add.rs".to_owned(),
                        line: 7,
                    },
                }],
            }),
            Some(Subject::Check {
                name: "test".to_owned(),
            }),
            Some(Subject::Ref {
                name: "refs/heads/main".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            }),
            Some(Subject::Refs {
                refs: [("refs/heads/a", None), ("refs/tags/b", Some("ba5e"))]
                    .map(|(name, old)| RefChange {
                        name: name.to_owned(),
                        old: old.map(str::to_owned),
                        new: Some("c0ffee".to_owned()),
                    })
                    .to_vec(),
            }),
            Some(Subject::Note { run: 2 }),
            Some(Subject::Agent { run: 2 }),
        ];
        subjects
            .map(|subject| Signal {
                kind: SignalKind::NothingChanged,
                subject,
                detail: "nothing changed compared to the base commit ba5e".to_owned(),
            })
            .to_vec()
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(
            16,
            Event::SignalsFound(SignalsFound {
                signals: sample_signals(),
            }),
        )]
    }
}
