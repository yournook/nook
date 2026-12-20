//! What `nook status` tells about a task.
//!
//! The types here are part of the wire format of [`crate::protocol`], and
//! `nook status --json` prints them as they are. `docs/status-json.md`
//! describes that output, so a change here has to update it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{
    AgentNote, CheckResult, CheckWaiting, Decision, DiffSummary, Event, PullRequest, PushFailed,
    RecordedEvent, Risk, Signal,
};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::note::{self, LastMessage};
use crate::pattern::PathPattern;
use crate::pull_request::{self, Problem, PullRequestStatus, PullRequestUnreachable};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log::{self, LogFiles, Step};

/// A task in short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReport {
    /// The ID of the task.
    pub id: TaskId,
    /// The branch of the task.
    pub branch: String,
    /// The state of the task.
    pub state: TaskState,
    /// Why the task is in that state.
    pub reason: String,
    /// The check of a Verifying task that waits for that of another task, if one does.
    pub waiting_check: Option<Box<CheckWaiting>>,
}

impl From<Task> for TaskReport {
    fn from(task: Task) -> Self {
        Self {
            id: task.id,
            branch: task.branch,
            state: task.state,
            reason: task.reason,
            waiting_check: task.waiting_check,
        }
    }
}

/// A task with everything that was recorded about its result so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetails {
    /// The task in short.
    #[serde(flatten)]
    pub task: TaskReport,
    /// The worktree directory. It exists only while the task has a worktree.
    pub worktree: PathBuf,
    /// The name of the agent of its last run, or `None` for a task older than
    /// this field.
    pub agent: Option<String>,
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// What the user wrote for the last run of the agent, or `None` for a task
    /// older than this field and for an interactive run without a prompt.
    pub prompt: Option<String>,
    /// The issue on GitHub that the user started the task from, with its text as they
    /// read it then.
    pub issue: Option<Issue>,
    /// The files that the user expects the task to change, or empty if the user
    /// gave no scope.
    pub scope: Vec<PathPattern>,
    /// The whole text that the agent got in its last run, once it was started with
    /// one.
    pub agent_prompt: Option<String>,
    /// Every run of the agent, in order. A recheck has none. The fields above are
    /// those of the last one.
    pub agent_runs: Vec<AgentReport>,
    /// The commit to verify, once the agent has ended. A retry starts without one.
    pub commit: Option<String>,
    /// How many runs the task has had, counting the one that runs or is queued: 1,
    /// and one more for each recheck and each retry.
    pub runs: u32,
    /// The checks that have ended in every run, in the order they ran.
    pub checks: Vec<CheckReport>,
    /// The risk of the changes, once every check of the last run has ended and
    /// none failed the task. `None` for a task that was checked before this field.
    pub risk: Option<Risk>,
    /// Why a person has to look at the task although no check failed, in
    /// order, as found in the last run. They stay when the person has decided.
    pub signals: Vec<Signal>,
    /// What a person decided about the task, if they did. A retry starts without a
    /// decision.
    pub decision: Option<Decision>,
    /// The changes of all runs against the base, once the agent has ended. A retry
    /// starts without them.
    pub diff: Option<DiffSummary>,
    /// The pull request that Nook opened for the task, if it did. It stays when the
    /// task runs again.
    pub pull_request: Option<PullRequest>,
    /// What GitHub said about the pull request last, if it was asked already.
    pub pull_request_status: Option<PullRequestStatus>,
    /// Why that is old, if GitHub does not answer anymore.
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// Why Nook did not push the commit on its own, if it tried and failed.
    pub push_failed: Option<PushFailed>,
    /// The logs that exist in every run, in the order the steps ran.
    pub logs: Vec<StepLog>,
}

impl TaskDetails {
    /// Why the pull request of the task needs the user, with the most important reason
    /// first.
    #[must_use]
    pub fn pull_request_problems(&self) -> Vec<Problem<'_>> {
        pull_request::problems(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// The run whose gates say what the state of the task is: the last one, or an earlier
    /// one if the task is as it was because a conversation or a fix changed nothing.
    #[must_use]
    pub fn checked_run(&self) -> u32 {
        let last = self.checks.last().map(|check| check.run);
        match (self.task.state, last) {
            (TaskState::Passed | TaskState::Failed, Some(run)) => run,
            _ => self.runs,
        }
    }
}

/// One run of the agent, which may still be waiting to start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReport {
    /// The run of the task, counted from 1.
    pub run: u32,
    /// The name of the agent, or `None` for a task older than this field.
    pub agent: Option<String>,
    /// What the user wrote, or `None` for a task older than this field and for an
    /// interactive run without a prompt.
    pub prompt: Option<String>,
    /// The whole text that the agent got, once it was started with one.
    pub agent_prompt: Option<String>,
    /// What the agent was to fix, if the user let it fix something. The prompt is then the
    /// one that they confirmed.
    pub fix: Vec<Fault>,
    /// What the agent printed last, read from its log once it has ended. `None` for a
    /// conversation, if it printed nothing, and if its log is gone.
    pub last_message: Option<LastMessage>,
    /// The note that the agent left for the user in that message, if it did.
    pub note: Option<AgentNote>,
}

impl AgentReport {
    /// A run whose agent has not started.
    fn new(run: u32, agent: Option<String>, prompt: Option<String>) -> Self {
        Self {
            run,
            agent,
            prompt,
            agent_prompt: None,
            fix: Vec::new(),
            last_message: None,
            note: None,
        }
    }
}

/// A check that has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    /// The step of the check, which its [`StepLog`] has too. Unique among the
    /// steps of the task.
    pub step: String,
    /// The run that the check belongs to, counted from 1.
    pub run: u32,
    /// The recorded result.
    #[serde(flatten)]
    pub result: CheckResult,
}

/// Where the output of one step of a task is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLog {
    /// `setup`, `agent`, or `check-<number>` in the first run, and the same after
    /// `run-<run>/` in a later one. Unique among the steps of the
    /// task.
    pub step: String,
    /// The run that the step belongs to, counted from 1.
    pub run: u32,
    /// What a person calls the step: the name of the check, `setup`, or `agent`.
    /// The same as `step` for a check whose name was not recorded.
    pub name: String,
    /// Whether the step has ended, so that its files no longer change.
    pub ended: bool,
    /// The file that holds the standard output.
    pub stdout: PathBuf,
    /// The file that holds the standard error.
    pub stderr: PathBuf,
}

/// What the events say about the checks of one run.
#[derive(Debug, Default)]
struct RunChecks {
    /// The checks that have ended.
    ended: Vec<CheckResult>,
    /// The name of the check that was started and has no result, if there is
    /// one. It stays when the run was cut short, so that the log still has its
    /// name.
    running: Option<String>,
}

/// Reads the details of task `id`, whose log directory is `logs`.
///
/// # Errors
///
/// Returns [`Error::TaskNotFound`] if there is no such task, and the errors of
/// [`EventStore::events`].
pub(crate) fn details(store: &EventStore, logs: &Path, id: TaskId) -> Result<TaskDetails, Error> {
    // Read before the events, so that a task that ends meanwhile is never
    // reported as ended without its last results.
    let task = store.task(id)?;
    let events = store.events(id)?;
    Ok(describe(task, logs, events))
}

/// What the checks and a person found about the changes of a task. A retry and a
/// conversation start without any of it, because the agent may change them.
#[derive(Debug, Default)]
struct Found {
    commit: Option<String>,
    diff: Option<DiffSummary>,
    risk: Option<Risk>,
    signals: Vec<Signal>,
    decision: Option<Decision>,
}

/// Describes `task`, whose log directory is `logs`, as of `events`, which are those
/// of the task up to its state.
pub(crate) fn describe(task: Task, logs: &Path, events: Vec<RecordedEvent>) -> TaskDetails {
    let agent_runs = agent_runs(&events);
    let interactive = agent_runs.last().is_some_and(|(_, talks)| *talks);
    let mut scope = Vec::new();
    let mut runs = vec![RunChecks::default()];
    let mut found = Found::default();
    // What holds again if an agent changed nothing.
    let mut before_run = Found::default();
    for recorded in events {
        let run = runs.last_mut().expect("there is a run");
        match recorded.event {
            Event::CommitRecorded(recorded) => found.commit = Some(recorded.commit),
            Event::DiffSummaryRecorded(summary) => found.diff = Some(summary),
            Event::CheckStarted(started) => run.running = Some(started.name),
            Event::CheckResult(result) => {
                run.running = None;
                run.ended.push(result);
            }
            Event::RiskJudged(judged) => found.risk = Some(judged),
            Event::SignalsFound(signals) => found.signals = signals.signals,
            Event::TaskCreated(created) => scope = created.scope,
            Event::StateChanged(change) => {
                if change.starts_run() {
                    runs.push(RunChecks::default());
                    if change.retry.is_some() {
                        before_run = std::mem::take(&mut found);
                    }
                    found.risk = None;
                    found.signals.clear();
                }
                // Only an agent that changed nothing leads from here to there.
                if change.from == TaskState::Running
                    && matches!(change.to, TaskState::Passed | TaskState::Failed)
                {
                    found = std::mem::take(&mut before_run);
                }
                found.decision = change.decision.or(found.decision);
                if change.retry.is_some() {
                    (found.commit, found.diff, found.decision) = (None, None, None);
                }
            }
            Event::AgentPrompted(_)
            | Event::NoteLeft(_)
            | Event::CheckWaiting(_)
            | Event::ProcessGroupStarted(_)
            | Event::WorktreeCreated(_)
            | Event::WorktreePrepared(_)
            | Event::RefsChanged(_)
            | Event::PullRequestRecorded(_)
            | Event::PullRequestObserved(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::ConfigRecorded(_) => {}
        }
    }
    let (checks, logs) = reports(&runs, logs, task.state);
    let agent_runs: Vec<AgentReport> = agent_runs
        .into_iter()
        .map(|(report, talks)| AgentReport {
            // The log of a conversation holds what its terminal showed.
            last_message: last_message(report.run, &logs).filter(|_| !talks),
            ..report
        })
        .collect();
    let last = agent_runs.last().cloned();
    let (agent, prompt, agent_prompt) = last.map_or((None, None, None), |last| {
        (last.agent, last.prompt, last.agent_prompt)
    });
    let Found {
        commit,
        diff,
        risk,
        signals,
        decision,
    } = found;
    TaskDetails {
        worktree: task.worktree.clone(),
        pull_request: task.pull_request.clone(),
        pull_request_status: task.pull_request_status.clone(),
        pull_request_unreachable: task.pull_request_unreachable.clone(),
        push_failed: task.push_failed.clone(),
        issue: task.issue.clone(),
        task: task.into(),
        agent,
        interactive,
        prompt,
        scope,
        agent_prompt,
        agent_runs,
        commit,
        runs: u32::try_from(runs.len()).unwrap_or(u32::MAX),
        checks,
        risk,
        signals,
        decision,
        diff,
        logs,
    }
}

/// Every run of the agent, without its last message, and whether the user talks to the
/// agent in it.
fn agent_runs(events: &[RecordedEvent]) -> Vec<(AgentReport, bool)> {
    let mut run = 1;
    let mut interactive = false;
    let mut reports: Vec<(AgentReport, bool)> = Vec::new();
    for recorded in events {
        match &recorded.event {
            Event::TaskCreated(created) => {
                interactive = created.interactive;
                let report = AgentReport::new(run, created.agent.clone(), created.prompt.clone());
                reports.push((report, interactive));
            }
            Event::AgentPrompted(prompted) => {
                if let Some((last, _)) = reports.last_mut() {
                    last.agent = Some(prompted.agent.clone());
                    last.agent_prompt = Some(prompted.prompt.clone());
                }
            }
            Event::NoteLeft(note) => {
                if let Some((last, _)) = reports.last_mut() {
                    last.note = Some(note.clone());
                }
            }
            Event::StateChanged(change) => {
                run += u32::from(change.starts_run());
                interactive = change.interactive().unwrap_or(interactive);
                if let Some(retry) = &change.retry {
                    let report = AgentReport {
                        fix: retry.fix.clone(),
                        ..AgentReport::new(run, Some(retry.agent.clone()), retry.prompt.clone())
                    };
                    reports.push((report, interactive));
                }
            }
            _ => {}
        }
    }
    reports
}

/// The last message of the agent of run `run`, if it has ended and its log is in `logs`.
fn last_message(run: u32, logs: &[StepLog]) -> Option<LastMessage> {
    let step = task_log::step_id(run, &Step::Agent.id());
    let log = logs.iter().find(|log| log.step == step && log.ended)?;
    note::last_message(&log.stdout).unwrap_or_else(|error| {
        tracing::error!(path = %log.stdout.display(), %error, "could not read a task log");
        None
    })
}

/// The checks that have ended and the logs of every run. `logs` is the log directory
/// of the task, and `state` its state.
fn reports(runs: &[RunChecks], logs: &Path, state: TaskState) -> (Vec<CheckReport>, Vec<StepLog>) {
    let mut checks = Vec::new();
    let mut step_logs = Vec::new();
    for (index, run_checks) in runs.iter().enumerate() {
        let run = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let ended = run_checks.ended.iter().zip(1..);
        checks.extend(ended.map(|(result, number)| CheckReport {
            step: task_log::step_id(run, &task_log::check_step(number)),
            run,
            result: result.clone(),
        }));
        // Only the last run can still be going on.
        let state = (index + 1 == runs.len()).then_some(state);
        let files = task_log::existing(&task_log::run_dir(logs, run));
        step_logs.extend(
            files
                .into_iter()
                .map(|files| step_log(files, run, run_checks, state)),
        );
    }
    (checks, step_logs)
}

/// Describes the log `files` of a step of run `run`. `checks` are what the
/// events say about the checks of that run, and `state` is the state of the
/// task if the run is the last one, and `None` if it is over.
fn step_log(files: LogFiles, run: u32, checks: &RunChecks, state: Option<TaskState>) -> StepLog {
    use TaskState::{Preparing, Queued, Running, Verifying};

    let LogFiles {
        step,
        stdout,
        stderr,
    } = files;
    // A log can be newer than `state`, so a step has ended only if the task is
    // past it, not merely somewhere else.
    let past = |active: &[TaskState]| state.is_none_or(|state| !active.contains(&state));
    let (name, ended) = match step {
        Step::Setup => (Some("setup"), past(&[Queued, Preparing])),
        Step::Agent => (Some("agent"), past(&[Queued, Preparing, Running])),
        Step::Check(number) => {
            let ended = checks.ended.get(number - 1).map(|check| &*check.name);
            let is_next = number == checks.ended.len() + 1;
            (
                ended.or(checks.running.as_deref().filter(|_| is_next)),
                ended.is_some() || past(&[Queued, Preparing, Running, Verifying]),
            )
        }
    };
    let step = task_log::step_id(run, &step.id());
    StepLog {
        name: name.map_or_else(|| step.clone(), str::to_owned),
        run,
        ended,
        step,
        stdout,
        stderr,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use nook_test_support::TempHome;

    use super::{TaskDetails, details};
    use crate::config::{OnFail, RiskLevel};
    use crate::event::{
        AgentNote, CheckOutcome, CheckResult, CheckStarted, Retry, Risk, Signal, SignalKind,
        SignalsFound, StateChanged, TaskCreated,
    };
    use crate::paths::NookDir;
    use crate::store::EventStore;
    use crate::task::{Task, TaskState};
    use crate::task_log;
    use crate::transition::Trigger;

    /// A task in the project `app` whose events and log files are written step
    /// by step.
    struct Fixture {
        _home: TempHome,
        store: EventStore,
        task: Task,
        logs: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let nook = NookDir::new(home.nook_dir());
            let project = "app".parse().unwrap();
            let mut store = EventStore::open(&nook, &project).unwrap();
            let created = TaskCreated::new(
                Trigger::Run,
                "nook/1".to_owned(),
                PathBuf::from("/w"),
                "run".to_owned(),
            );
            let task = store.create_task(|_| created.unwrap()).unwrap();
            let logs = nook.task_logs(&project, task.id);
            Self {
                _home: home,
                store,
                task,
                logs,
            }
        }

        fn change(&mut self, trigger: Trigger) {
            let change = StateChanged::new(self.task.state, trigger, "test".to_owned());
            self.task = self
                .store
                .change_state(self.task.id, change.unwrap())
                .unwrap();
        }

        /// Starts check `number` of `total` called `name` and, unless `ends` is
        /// `None`, ends it, and writes its logs in the directory of `run`.
        fn check(&mut self, run: u32, number: u32, name: &str, ends: Option<CheckOutcome>) {
            let started = CheckStarted {
                name: name.to_owned(),
                number,
                total: 2,
            };
            self.store
                .record_check_started(self.task.id, started)
                .unwrap();
            if let Some(outcome) = ends {
                let result = CheckResult {
                    name: name.to_owned(),
                    on_fail: OnFail::Fail,
                    outcome,
                    exit_code: Some(0),
                    duration: Duration::ZERO,
                    commit: "c0ffee".to_owned(),
                    config_commit: "c0f1".to_owned(),
                    env_hash: "e1".to_owned(),
                };
                self.store.record_check(self.task.id, result).unwrap();
            }
            let dir = task_log::run_dir(&self.logs, run);
            fs::create_dir_all(&dir).unwrap();
            let step = task_log::check_step(number as usize);
            for stream in ["stdout", "stderr"] {
                fs::write(dir.join(format!("{step}.{stream}")), "").unwrap();
            }
        }

        fn signal(&mut self, detail: &str) {
            let signals = vec![Signal {
                kind: SignalKind::NoGate,
                subject: None,
                detail: detail.to_owned(),
            }];
            let found = SignalsFound { signals };
            self.store.record_signals(self.task.id, found).unwrap();
        }

        /// Starts another run of the agent.
        fn retry(&mut self, trigger: Trigger, to: TaskState, interactive: bool) {
            let change = StateChanged::new(self.task.state, trigger, "test".to_owned());
            let change = StateChanged {
                to,
                retry: Some(Retry {
                    prompt: None,
                    agent: "plain".to_owned(),
                    interactive: Some(interactive),
                    fix: Vec::new(),
                }),
                ..change.unwrap()
            };
            self.task = self.store.change_state(self.task.id, change).unwrap();
        }

        /// Writes what the agent of `run` printed.
        fn agent_says(&self, run: u32, text: &str) {
            let dir = task_log::run_dir(&self.logs, run);
            fs::create_dir_all(&dir).unwrap();
            fs::write(task_log::agent_stdout(&dir), text).unwrap();
        }

        fn details(&self) -> TaskDetails {
            details(&self.store, &self.logs, self.task.id).unwrap()
        }
    }

    /// The step, run, name, and whether it has ended, of each log.
    fn logs(details: &TaskDetails) -> Vec<(&str, u32, &str, bool)> {
        let logs = details.logs.iter();
        logs.map(|log| (&*log.step, log.run, &*log.name, log.ended))
            .collect()
    }

    #[test]
    fn each_run_has_the_last_message_and_the_note_of_its_agent() {
        let mut fixture = Fixture::new();
        let messages = |fixture: &Fixture| -> Vec<(u32, Option<String>)> {
            let runs = fixture.details().agent_runs.into_iter();
            runs.map(|run| (run.run, run.last_message.map(|message| message.text)))
                .collect()
        };
        let said = |text: &str| Some(text.to_owned());
        fixture.change(Trigger::PreparationSucceeded);
        fixture.agent_says(1, "working\n");
        assert_eq!(messages(&fixture), [(1, None)], "it is not its last yet");

        // The daemon was killed, so nothing says how the agent ended.
        fixture.change(Trigger::DaemonCrashed);
        assert_eq!(messages(&fixture), [(1, said("working"))]);

        fixture.change(Trigger::Recheck);
        fixture.change(Trigger::CheckFailed);
        fixture.retry(Trigger::Retry, TaskState::Preparing, false);
        fixture.change(Trigger::PreparationSucceeded);
        fixture.agent_says(3, "second\n");
        let note = AgentNote {
            text: "look".to_owned(),
            is_cut: false,
            is_complete: true,
        };
        { fixture.store.record_note(fixture.task.id, note.clone()) }.unwrap();
        fixture.change(Trigger::AgentSucceeded);
        assert_eq!(
            messages(&fixture),
            [(1, said("working")), (3, said("second"))]
        );

        // The log of a conversation holds what its terminal showed.
        fixture.change(Trigger::CheckFailed);
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.agent_says(4, "a screen\n");
        fixture.change(Trigger::AgentSucceeded);
        assert_eq!(
            messages(&fixture),
            [(1, said("working")), (3, said("second")), (4, None)]
        );
        let details = fixture.details();
        assert!(details.interactive);
        let notes: Vec<_> = details.agent_runs.into_iter().map(|run| run.note).collect();
        assert_eq!(notes, [None, Some(note), None]);

        fs::remove_dir_all(&fixture.logs).unwrap();
        assert_eq!(messages(&fixture), [(1, None), (3, None), (4, None)]);
    }

    #[test]
    fn the_checks_logs_risk_and_signals_of_several_runs_are_told_apart() {
        use CheckOutcome::Passed;

        let mut fixture = Fixture::new();
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::AgentSucceeded);
        fixture.check(1, 1, "fmt", Some(Passed));
        fixture.check(1, 2, "test", Some(Passed));
        let risk = Risk {
            level: RiskLevel::Medium,
            rules: Vec::new(),
        };
        fixture
            .store
            .record_risk(fixture.task.id, risk.clone())
            .unwrap();
        fixture.signal("first");
        fixture.change(Trigger::SignalsFound);
        let details = fixture.details();
        assert_eq!(details.runs, 1);
        assert_eq!(details.signals.len(), 1);
        assert_eq!(details.risk, Some(risk));

        // The second run is cut short while its second check runs.
        fixture.change(Trigger::Recheck);
        fixture.check(2, 1, "fmt", Some(Passed));
        fixture.check(2, 2, "test", None);
        let details = fixture.details();
        assert_eq!(details.runs, 2);
        assert_eq!(details.signals, []);
        assert_eq!(details.risk, None);
        assert_eq!(
            logs(&details),
            [
                ("check-1", 1, "fmt", true),
                ("check-2", 1, "test", true),
                ("run-2/check-1", 2, "fmt", true),
                ("run-2/check-2", 2, "test", false),
            ]
        );

        fixture.change(Trigger::Interrupted);
        fixture.change(Trigger::Recheck);
        fixture.check(3, 1, "fmt", Some(Passed));
        fixture.check(3, 2, "test", Some(Passed));
        fixture.signal("third");
        fixture.change(Trigger::SignalsFound);
        let details = fixture.details();

        assert_eq!(details.runs, 3);
        let steps: Vec<(&str, u32)> = details
            .checks
            .iter()
            .map(|check| (&*check.step, check.run))
            .collect();
        assert_eq!(
            steps,
            [
                ("check-1", 1),
                ("check-2", 1),
                ("run-2/check-1", 2),
                ("run-3/check-1", 3),
                ("run-3/check-2", 3),
            ]
        );
        let details_signals: Vec<&str> = details.signals.iter().map(|s| &*s.detail).collect();
        assert_eq!(details_signals, ["third"]);
        // The check that was cut short keeps its name, and its log has ended.
        assert_eq!(
            logs(&details),
            [
                ("check-1", 1, "fmt", true),
                ("check-2", 1, "test", true),
                ("run-2/check-1", 2, "fmt", true),
                ("run-2/check-2", 2, "test", true),
                ("run-3/check-1", 3, "fmt", true),
                ("run-3/check-2", 3, "test", true),
            ]
        );
        assert_eq!(details.task.state, TaskState::NeedsReview);
    }
}
