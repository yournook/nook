//! Where a person sees what happened.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::CauseKind;
use crate::event::{Signal, SignalKind, Subject};
use crate::fix;
use crate::pull_request::PullRequestCheck;
use crate::status::{CheckReport, StepLog, TaskDetails};
use crate::task::history::History;
use crate::task_log::{self, Step};

/// A place where something about a [`Cause`](super::Cause) can be seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// The log of a step of the task, or of a check on GitHub.
    Log {
        /// What people call the step or the check.
        name: String,
        /// The run of the task, counted from 1. `None` for a check on GitHub.
        run: Option<u32>,
        /// Its files. A step has one for the standard output and one for the standard error.
        files: Vec<PathBuf>,
    },
    /// A file that the task changed.
    File {
        /// The path in the repository.
        path: String,
        /// The line, if it is about one.
        line: Option<u32>,
    },
    /// The last message of the agent, with its note if it left one.
    Message {
        /// The run of the agent, counted from 1.
        run: u32,
    },
    /// What the task changed.
    Diff,
    /// The page of its pull request, or of a check of that.
    Page {
        /// The address.
        url: String,
    },
    /// The worktree of the task.
    Worktree {
        /// The directory.
        path: PathBuf,
    },
    /// What a lead found out about the task before it left it to the person. An agent wrote it.
    FromLead {
        /// What people call the project or the group of the lead.
        label: String,
        /// Its words. They can have any characters in them.
        text: String,
    },
}

/// Which run a cause is from. Only the [history](History) knows it, because the last run can be one
/// that says nothing about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Runs {
    /// The one that ended the task as it is.
    pub(super) stopped: u32,
    /// The one of the agent whose work is to be judged.
    pub(super) judged: u32,
    /// Those in which the user talked to the agent on a terminal.
    pub(super) talks: Vec<u32>,
}

impl Runs {
    pub(super) fn of(history: &History) -> Self {
        let talks = { (1..).zip(&history.runs) }.filter(|(_, run)| run.talks);
        Self {
            stopped: history.stopped_in(),
            judged: history.found.agent_run,
            talks: talks.map(|(number, _)| number).collect(),
        }
    }
}

/// Where `cause` can be seen, each place once. `runs` are those of the same task.
pub(super) fn of(cause: CauseKind, details: &TaskDetails, runs: &Runs) -> Vec<Place> {
    let page = || { details.pull_request.iter() }.map(|open| page_of(&open.url));
    let worktree = || Place::Worktree {
        path: details.worktree.clone(),
    };
    let mut places: Vec<Place> = match cause {
        CauseKind::Review
        | CauseKind::NoteLeft
        | CauseKind::NothingChanged
        | CauseKind::ResultChanged => {
            let signals = details.signals.iter();
            { signals.flat_map(|it| of_signal(it, details, runs)) }.collect()
        }
        CauseKind::GateFailed | CauseKind::GateTimedOut => {
            let gates = fix::failed_gates(details);
            gates.filter_map(|gate| log_of(gate, details)).collect()
        }
        CauseKind::Rejected => vec![Place::Diff],
        CauseKind::ConversationGone
        | CauseKind::LimitReached
        | CauseKind::PreparationFailed
        | CauseKind::AgentFailed
        | CauseKind::AgentTimedOut
        | CauseKind::StoppedByPerson
        | CauseKind::DaemonStopped
        | CauseKind::GitSettingsChanged
        | CauseKind::GateNotRun
        | CauseKind::Unknown => last_log(details, runs.stopped).into_iter().collect(),
        CauseKind::CommitFailed => {
            let log = last_log(details, runs.stopped).into_iter();
            log.chain([worktree()]).collect()
        }
        CauseKind::PullRequestClosed
        | CauseKind::PullRequestMerged
        | CauseKind::PullRequestConflict
        | CauseKind::ChangesRequested
        | CauseKind::UpdateFailed
        | CauseKind::PushFailed => page().collect(),
        CauseKind::NotClosed => [worktree()].into_iter().chain(page()).collect(),
        CauseKind::CiFailed => {
            let checks = checks(details, |check| check.outcome.counts_as_failed());
            checks.into_iter().chain(page()).collect()
        }
        CauseKind::CiCutOff => {
            let checks = checks(details, |check| check.times_cut_off() > 0);
            checks.into_iter().chain(page()).collect()
        }
        // The words say all: it is about other tasks, or about something that never began.
        CauseKind::StuckBehind
        | CauseKind::StartConflict
        | CauseKind::NotPlanned
        | CauseKind::Answer
        | CauseKind::StartFailed
        | CauseKind::EarlierChanged
        | CauseKind::UpdateConflict => Vec::new(),
    };
    let mut seen = Vec::new();
    places.retain(|place| {
        let is_new = !seen.contains(place);
        seen.push(place.clone());
        is_new
    });
    places
}

fn page_of(url: &str) -> Place {
    Place::Page {
        url: url.to_owned(),
    }
}

/// The places of `signal`.
fn of_signal(signal: &Signal, details: &TaskDetails, runs: &Runs) -> Vec<Place> {
    match &signal.subject {
        Some(Subject::File { path, line }) => vec![Place::File {
            path: path.clone(),
            line: *line,
        }],
        Some(Subject::Note { run }) => vec![Place::Message { run: *run }],
        Some(Subject::Agent { run }) => last_words(details, *run, runs).into_iter().collect(),
        Some(Subject::Check { name }) => logs_of(name, signal.kind, details),
        // These are not in the diff, and the detail of the signal names them.
        Some(Subject::Ref { .. } | Subject::Refs { .. } | Subject::Repository(_)) => Vec::new(),
        Some(Subject::MovedTests { .. }) => vec![Place::Diff],
        None => match signal.kind {
            SignalKind::NothingChanged => {
                let said = last_words(details, runs.judged, runs);
                said.into_iter().collect()
            }
            // An unheard agent that an older Nook recorded has its run only in the detail.
            // The detail of the others says all.
            SignalKind::AgentUnheard
            | SignalKind::EarlierTaskChanged
            | SignalKind::BaseConflict
            | SignalKind::RefChanged => Vec::new(),
            SignalKind::NoGate
            | SignalKind::GateNotPassed
            | SignalKind::ProtectedFileChanged
            | SignalKind::HighRisk
            | SignalKind::ResultChanged
            | SignalKind::TestWeakened
            | SignalKind::TestFocused
            | SignalKind::TestsNotCompared
            | SignalKind::NoteLeft
            | SignalKind::OtherRepositoryChanged => vec![Place::Diff],
        },
    }
}

/// What the agent of the run `run` said last. One that talked to the user on a terminal has no last
/// message, so its log is there.
fn last_words(details: &TaskDetails, run: u32, runs: &Runs) -> Option<Place> {
    let step = task_log::step_id(run, &Step::Agent.id());
    let log = details.logs.iter().find(|log| log.step == step)?;
    let message = log.ended && !runs.talks.contains(&run);
    Some(if message {
        Place::Message { run }
    } else {
        of_step(log)
    })
}

/// The log of the check `name`. If it had another result before, also those of the runs on the same
/// commit that ended otherwise, the last one first.
fn logs_of(name: &str, kind: SignalKind, details: &TaskDetails) -> Vec<Place> {
    let run = details.checked_run();
    let is_it = |check: &CheckReport| check.run == run && check.result.name == name;
    let Some(at) = details.checks.iter().rposition(is_it) else {
        return Vec::new();
    };
    let now = &details.checks[at];
    let before = { details.checks[..at].iter().rev() }.filter(|before| {
        kind == SignalKind::ResultChanged
            && before.command == now.command
            && before.result.commit == now.result.commit
            && before.result.env_hash == now.result.env_hash
            && before.result.outcome != now.result.outcome
    });
    let all = [now].into_iter().chain(before);
    all.filter_map(|check| log_of(check, details)).collect()
}

fn log_of(check: &CheckReport, details: &TaskDetails) -> Option<Place> {
    let log = details.logs.iter().find(|log| log.step == check.step)?;
    Some(of_step(log))
}

/// The log of the last step that ran in the run `run`, which stopped the task, if there is one. A
/// teardown stopped nothing.
fn last_log(details: &TaskDetails, run: u32) -> Option<Place> {
    let mut logs = details.logs.iter().filter(|log| log.run == run);
    logs.rfind(|log| !log.step.ends_with("teardown"))
        .map(of_step)
}

fn of_step(log: &StepLog) -> Place {
    Place::Log {
        name: log.name.clone(),
        run: Some(log.run),
        files: vec![log.stdout.clone(), log.stderr.clone()],
    }
}

/// The logs of the checks on GitHub that Nook has, and the pages of the others.
fn checks(details: &TaskDetails, is: impl Fn(&PullRequestCheck) -> bool) -> Vec<Place> {
    let checks = { details.pull_request_status.iter() }.flat_map(|status| &status.checks);
    let places = checks.filter(|check| is(check)).filter_map(|check| {
        let log = check.log.as_ref().map(|log| Place::Log {
            name: check.name.clone(),
            run: None,
            files: vec![log.clone()],
        });
        log.or_else(|| check.url.as_deref().map(page_of))
    });
    places.collect()
}
