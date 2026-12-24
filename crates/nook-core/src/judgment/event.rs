//! What is recorded about the signals.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Error;
#[cfg(doc)]
use crate::config::{OnFail, Protect, RiskLevel, RiskRule};
use crate::event::{Event, RefChange};
use crate::store::EventStore;
use crate::task::TaskId;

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
    /// Every test that moved to another file with the same code.
    MovedTests {
        /// The tests, ordered by where they were. Never empty.
        tests: Vec<MovedTest>,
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
    /// Several branches and tags that changed.
    Refs {
        /// Every one, ordered by name. At least two.
        refs: Vec<RefChange>,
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
            Self::MovedTests { tests } => write!(f, "moved tests ({})", tests.len()),
            Self::Check { name } => write!(f, "check {name:?}"),
            Self::Ref { name, .. } => f.write_str(name),
            Self::Refs { refs } => write!(f, "changed branches and tags ({})", refs.len()),
            Self::Note { run } => write!(f, "note of run {run}"),
        }
    }
}

/// A test that is in another file than before.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MovedTest {
    /// Its name after the modules in the file where it was, such as `tests::adds`.
    pub name: String,
    /// Where it was in the base commit.
    pub from: Place,
    /// Where it is in the commit of the task.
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

/// The name of a test as it is in a sentence: in quotes if it is a sentence itself, as in
/// Ginkgo.
pub(super) fn quoted(name: &str) -> Cow<'_, str> {
    if name.contains(' ') {
        format!("\"{name}\"").into()
    } else {
        name.into()
    }
}

/// A line of a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Place {
    /// The path of the file, relative to the repository root.
    pub path: String,
    /// The line, from 1.
    pub line: u32,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.path, self.line)
    }
}

/// What a [`Signal`] says.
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
    /// A test was removed, runs less often, or asserts less, or tests moved to other files.
    TestWeakened,
    /// A test or a group of tests was focused, so that the others do not run.
    TestFocused,
    /// The tests of a changed file could not be read, so a weakened one may have been
    /// missed.
    TestsNotCompared,
    /// A branch or tag other than the task branch, or a shared Git setting,
    /// changed while the task ran.
    RefChanged,
    /// The agent left a note for the user, and nobody has decided about the task since.
    NoteLeft,
    /// An agent whose kind tells Nook that it has started ended without doing so, and nobody
    /// has decided about the task since.
    AgentUnheard,
    /// An earlier task whose changes the task started from has another commit now, which the
    /// task does not have.
    EarlierTaskChanged,
}

impl SignalKind {
    /// The stored name of the kind, which is also its serde name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

impl EventStore {
    /// Records every signal that was found for a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_signals(&mut self, id: TaskId, found: SignalsFound) -> Result<(), Error> {
        self.record(id, Event::SignalsFound(found))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{MovedTest, Place, Signal, SignalKind, SignalsFound, Subject};
    use crate::event::{Event, RefChange};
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

#[cfg(test)]
mod tests {
    use super::{MovedTest, Place, RefChange, Signal, SignalKind, SignalsFound, Subject};
    use crate::store::fixture::{Fixture, created};

    #[test]
    fn signals_are_stored_with_stable_names() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let signal = |subject| Signal {
            kind: SignalKind::NothingChanged,
            subject,
            detail: "look".to_owned(),
        };
        let file = |line| Subject::File {
            path: "a.rs".to_owned(),
            line,
        };
        let place = |path: &str, line| Place {
            path: path.to_owned(),
            line,
        };
        let moved = MovedTest {
            name: "adds".to_owned(),
            from: place("a.rs", 7),
            to: place("b.rs", 2),
        };
        let found = SignalsFound {
            signals: vec![
                signal(None),
                signal(Some(file(None))),
                signal(Some(file(Some(7)))),
                signal(Some(Subject::MovedTests { tests: vec![moved] })),
                signal(Some(Subject::Check {
                    name: "test".to_owned(),
                })),
                signal(Some(Subject::Ref {
                    name: "refs/heads/main".to_owned(),
                    old: Some("ba5e".to_owned()),
                    new: None,
                })),
                signal(Some(Subject::Refs {
                    refs: vec![RefChange {
                        name: "refs/tags/v1".to_owned(),
                        old: None,
                        new: Some("ba5e".to_owned()),
                    }],
                })),
                signal(Some(Subject::Note { run: 2 })),
            ],
        };
        store.record_signals(id, found).unwrap();
        let (kind, data): (String, String) = store
            .conn()
            .query_row("SELECT kind, data FROM events WHERE seq = 2", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(kind, "signals_found");
        let signal = |subject: serde_json::Value| {
            serde_json::json!({
                "kind": "nothing_changed",
                "subject": subject,
                "detail": "look",
            })
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&data).unwrap(),
            serde_json::json!({ "signals": [
                { "kind": "nothing_changed", "detail": "look" },
                signal(serde_json::json!({ "type": "file", "path": "a.rs" })),
                signal(serde_json::json!({ "type": "file", "path": "a.rs", "line": 7 })),
                signal(serde_json::json!({ "type": "moved_tests", "tests": [{
                    "name": "adds",
                    "from": { "path": "a.rs", "line": 7 },
                    "to": { "path": "b.rs", "line": 2 },
                }] })),
                signal(serde_json::json!({ "type": "check", "name": "test" })),
                signal(serde_json::json!({
                    "type": "ref", "name": "refs/heads/main", "old": "ba5e", "new": null,
                })),
                signal(serde_json::json!({ "type": "refs", "refs": [
                    { "name": "refs/tags/v1", "old": null, "new": "ba5e" },
                ] })),
                signal(serde_json::json!({ "type": "note", "run": 2 })),
            ] })
        );
    }
}
