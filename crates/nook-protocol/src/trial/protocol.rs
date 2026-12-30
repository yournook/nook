//! What a client that tries the gates of a project gets.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::event::{LeftProcess, WaitsFor, millis};

#[cfg(doc)]
use crate::protocol::Request;

/// A message about the trial that [`Request::TryGates`] started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "progress", rename_all = "snake_case")]
pub enum TrialProgress {
    /// An exclusive gate cannot start yet, because that of a task or of another trial runs, or a
    /// gate cannot, because memory is short.
    Waiting {
        step: TrialStep,
        waits_for: WaitsFor,
    },
    Started {
        step: TrialStep,
    },
    Ended(EndedStep),
    /// The last message. The worktree of the trial is gone by then.
    Over {
        /// Whether the client stopped it before its end.
        is_stopped: bool,
        /// What the steps started and what still runs, because it left their process
        /// groups and works elsewhere. Nook does not stop it, as after a task.
        left: Vec<LeftProcess>,
    },
}

/// What a trial runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialStep {
    /// The `worktree.setup`.
    Setup,
    /// The gate of this name.
    Gate(String),
    /// The `worktree.teardown`.
    Teardown,
}

impl fmt::Display for TrialStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup => f.write_str("the setup"),
            Self::Gate(name) => write!(f, "the gate {name:?}"),
            Self::Teardown => f.write_str("the teardown"),
        }
    }
}

/// How a step of a trial ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedStep {
    pub step: TrialStep,
    /// How long it ran, to the millisecond.
    #[serde(rename = "duration_ms", with = "millis")]
    pub duration: Duration,
    /// Why it did not pass, or `None` if it passed.
    pub failure: Option<StepFailure>,
}

/// Why a step of a trial did not pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepFailure {
    /// Such as `exited with code 1` or `did not finish in 10m`.
    pub reason: String,
    /// The last lines of its standard output and then those of its standard error, without
    /// escape sequences.
    pub output: String,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{EndedStep, StepFailure, TrialProgress, TrialStep};
    use crate::event::{OtherTask, WaitsFor};
    use crate::left::event::samples::sample_process;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;
    use std::time::Duration;

    pub fn all() -> Samples {
        let test = || TrialStep::Gate("test".to_owned());
        let messages = [
            TrialProgress::Started {
                step: TrialStep::Setup,
            },
            TrialProgress::Ended(EndedStep {
                step: TrialStep::Setup,
                duration: Duration::from_millis(1234),
                failure: None,
            }),
            TrialProgress::Waiting {
                step: test(),
                waits_for: WaitsFor::Task(OtherTask {
                    project: Some("web".parse().unwrap()),
                    task: TaskId::new(19),
                }),
            },
            TrialProgress::Waiting {
                step: test(),
                waits_for: WaitsFor::MEMORY,
            },
            TrialProgress::Ended(EndedStep {
                step: test(),
                duration: Duration::from_secs(2),
                failure: Some(StepFailure {
                    reason: "exited with code 1".to_owned(),
                    output: "1 failed\n".to_owned(),
                }),
            }),
            TrialProgress::Started {
                step: TrialStep::Teardown,
            },
            TrialProgress::Over {
                is_stopped: false,
                left: vec![sample_process()],
            },
        ];
        Samples {
            requests: vec![Request::TryGates {
                dir: "/home/me/app".into(),
            }],
            responses: messages.map(Response::Trial).into(),
            ..Samples::default()
        }
    }
}
