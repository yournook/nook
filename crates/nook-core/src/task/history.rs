//! What happened to one task in its runs.
//!
//! A [`Task`](crate::task::Task) is what a list of tasks shows. The rest of what the events
//! of a task say is here: its details, what another run starts from, and what a change is
//! compared with. This is the only place that takes it out of the events.

use std::path::{Path, PathBuf};

use nook_shell::Rules;

use crate::Error;
use crate::bases::Bases;
use crate::check::EarlierChecks;
use crate::config::{Agent, Worktree};
use crate::during::{self, GatesDuring};
use crate::event::{
    AccountUsed, AgentNote, AgentUnheard, BuiltOn, CheckResult, ChecksNotRunAgain, ConfigRecorded,
    Decision, DiffSummary, Event, PlannedCheck, ProcessGroupStarted, ProcessesLeft, RecordedEvent,
    RefChange, RefsChanged, Replanned, Risk, SessionReported, Signal, StateChanged, TaskCreated,
    Update, Verdict, WorktreePrepared,
};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::pull_request::CiRerun;
use crate::requests::{AskedBy, AskedPart, Requests};
use crate::resume::undelivered::Undelivered;
use crate::resume::{Conversation, Conversations};
use crate::status::{AgentReport, CheckReport, LeftRunning, OperationsSource};
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};
use crate::task_git::sparse::staged::Expected;
use crate::task_log;
use crate::transition::Trigger;

/// What was recorded about the runs of a task, up to the one that its events end in.
#[derive(Debug, Default)]
pub(crate) struct History {
    /// The last event of the task that is in it.
    pub(crate) as_of: u64,
    /// Every run, in order.
    pub(crate) runs: Vec<Run>,
    /// Every run of the agent, in order, without its last message. A recheck has none.
    pub(crate) agent_runs: Vec<AgentReport>,
    /// Everything that the task was asked, in order.
    pub(crate) asked: Vec<AskedPart>,
    /// The last text of the user, which is not the last one of `asked` if it was there before.
    last_asked: Option<String>,
    /// The checks that ended in every run, in the order they ran, without the `interrupted`
    /// ones.
    pub(crate) checks: Vec<CheckReport>,
    /// The checks that ended in a run before its checks began again, in the order they ran.
    /// They say nothing about the task, but a later check is compared with them.
    interrupted: Vec<CheckReport>,
    /// The files that the user expects the task to change.
    pub(crate) scope: Vec<PathPattern>,
    /// What the task has its state from.
    pub(crate) found: Found,
    /// What it was before the last run of the agent. It holds again if that changes nothing.
    pub(crate) before: Found,
    /// The last run that ended, without those in which nothing happened.
    stopped_in: u32,
    /// The run that the state is from, if every later one was a conversation in which
    /// nothing happened.
    pub(crate) back_in_run: Option<u32>,
    /// The change that ended the task last, without the runs in which nothing happened.
    pub(crate) stopped: Option<StateChanged>,
    /// What happens to the task if the last run changes nothing, if that is not for the
    /// gates to say: it is as it was before the run.
    pub(crate) if_unchanged: Option<Trigger>,
    /// The run that the state was from before the last one, if the user gave the checks
    /// that did not finish there more time, so that those that finished keep their results.
    pub(crate) goes_on_from: Option<u32>,
    /// The limits that the user gave gates that did not finish, the last one for each.
    pub(crate) limits: Vec<GateLimit>,
    /// The settings of the last run that recorded them.
    config: Option<ConfigRecorded>,
    /// The state of the task, once it has changed.
    state: Option<TaskState>,
    /// Where Nook was about to make the task branch, each time that it was, in order.
    pub(crate) starts: Vec<BuiltOn>,
    /// The commit that the task branch started at. `None` if nook has not
    /// created the branch, or was killed before it recorded that.
    pub(crate) base_commit: Option<String>,
    /// The tasks whose changes that commit has, because this one needs them.
    pub(crate) contains: Vec<TaskId>,
    /// The commits of the base branch that the task started with or may have merged since.
    pub(crate) bases: Bases,
    /// The update with newer changes of earlier tasks that the run brings in, until the branch
    /// has it or the run has ended.
    pub(crate) update: Option<Update>,
    /// What the branch was to be built on after each update since `base_commit` was recorded, in
    /// order, also if the update conflicted. The branch can have any of them: the daemon can have
    /// been killed right after it moved the branch, and an agent can solve a conflict in any
    /// later run.
    pub(crate) offered: Vec<BuiltOn>,
    /// How far the worktree is.
    pub(crate) readiness: Readiness,
    /// What nook and the setup put in the worktree.
    pub(crate) placed: Option<WorktreePrepared>,
    /// Whether an agent has started in the worktree, so that its work can be there.
    pub(crate) has_run_here: bool,
    /// The process group that the last run started last, unless it is known to have ended. A step that
    /// nobody could stop ends its task with an Error, so it is still known then. The ID of one of an
    /// earlier run can be that of another program by now.
    pub(crate) process_group: Option<ProcessGroupStarted>,
    /// That of the run before. It holds again if the last one goes back to where the task was.
    group_before: Option<ProcessGroupStarted>,
    /// What the steps of every run left running, in the order in which they ended.
    pub(crate) left_running: Vec<LeftRunning>,
    /// The notes that no person has decided about yet, each with its run, oldest first. A
    /// recheck or a retry does not read them.
    pub(crate) unread_notes: Vec<(u32, AgentNote)>,
    /// The runs whose agent never told Nook anything, as long as no person has decided about
    /// the task since. A later run keeps what such an agent did.
    pub(crate) unheard: Vec<(u32, AgentUnheard)>,
    /// Whether the user let the agent do the task again after its last pull request, which
    /// was closed. The result may then go to another one without asking again.
    pub(crate) replaces_closed: bool,
    /// Each time that somebody had the checks of the pull request run again, oldest first.
    pub(crate) ci_reruns: Vec<CiRerun>,
    conversations: Conversations,
    /// What the user wrote that no agent got yet. The next one gets it, whatever starts it.
    pub(crate) undelivered: Undelivered,
}

/// What was recorded in one run of a task, apart from the agent and the checks that ended.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the run"
)]
#[derive(Debug, Default)]
pub(crate) struct Run {
    /// Whether the user talks to the agent on a terminal.
    pub(crate) talks: bool,
    /// Whether the agent goes on in its last conversation.
    resumes: bool,
    /// Whether the agent of a new one gets everything that the user asked for, because they said
    /// so if the last one is gone, before the run or by the time it starts.
    or_anew: bool,
    /// Whether its agent is told everything that the user asked for: in a conversation about the
    /// task, and in a run that Nook began by itself.
    tells_all: bool,
    /// Why Nook began it by itself, if it did.
    retried: Option<String>,
    /// Why its agent started in a new conversation, if it was to go on in one.
    anew_because: Option<String>,
    /// How often its checks began again because the daemon had stopped while they ran.
    restarts: u32,
    /// Why they did the last time.
    restarted: Option<String>,
    /// Whether its checks have begun, also if they were interrupted since. Its setup is over then.
    pub(crate) is_set_up: bool,
    /// Whether the command of an agent ran in it.
    agent_started: bool,
    /// Every check that the run is to have. Empty until the first one is about to start.
    pub(crate) planned: Vec<PlannedCheck>,
    /// The name of the check that was started and has no result, if there is
    /// one. It stays when the run was cut short, so that the log still has its
    /// name.
    pub(crate) running: Option<String>,
    /// The refs that changed, as they were recorded one after the other.
    pub(crate) ref_changes: Vec<RefsChanged>,
}

impl Run {
    /// The branches that were pulled while its agent and its checks went on.
    ///
    /// Each comparison is with the last start of the run, and it can have several: when the
    /// conversation of its agent was gone, and when its checks began again. What a later comparison
    /// says about the same commit of a branch replaces what an earlier one said.
    pub(crate) fn pulled(&self) -> Vec<RefChange> {
        let mut pulled: Vec<RefChange> = Vec::new();
        for found in &self.ref_changes {
            pulled.retain(|earlier| {
                let mut now = found.changes.iter().chain(&found.pulled);
                !now.any(|change| (&change.name, &change.old) == (&earlier.name, &earlier.old))
            });
            pulled.extend(found.pulled.iter().cloned());
        }
        pulled
    }

    /// Which pass over the checks the last one is, counted from 1.
    fn pass(&self) -> u32 {
        self.restarts + 1
    }

    /// The name of the `number`th check, from 1, of the last pass within the run.
    pub(crate) fn check_step(&self, number: usize) -> String {
        task_log::pass_step(self.pass(), &task_log::check_step(number))
    }

    /// Where the logs of the checks of the last pass are, in the directory `run` of the run.
    pub(crate) fn check_logs(&self, run: &Path) -> PathBuf {
        task_log::pass_dir(run, self.pass())
    }

    /// What a step of this run, the `number`th, left running, with the names of the step.
    fn name_left(&self, number: u32, left: ProcessesLeft) -> LeftRunning {
        // Only a check has a name of its own, and logs for each pass. One that was interrupted
        // is still the running one when the teardown ends.
        let (step, name) = if left.step.starts_with("check-") {
            let step = task_log::pass_step(self.pass(), &left.step);
            (step, self.running.clone())
        } else {
            (left.step.clone(), None)
        };
        LeftRunning {
            step: task_log::step_id(number, &step),
            run: number,
            name: name.unwrap_or(left.step),
            processes: left.processes,
        }
    }

    /// Begins the checks again because of `reason`, so that nothing of those that were interrupted
    /// counts.
    fn restart_checks(&mut self, reason: String) {
        self.restarts += 1;
        self.restarted = Some(reason);
        self.planned.clear();
        self.running = None;
    }
}

/// What the checks and a person found about the changes of a task. A retry and a
/// conversation start without any of it, because the agent may change them.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The run that found it: the last one, but not one in which the agent changed nothing.
    pub(crate) run: u32,
    pub(crate) commit: Option<String>,
    pub(crate) diff: Option<DiffSummary>,
    pub(crate) risk: Option<Risk>,
    pub(crate) signals: Vec<Signal>,
    pub(crate) decision: Option<Decision>,
}

/// How far the worktree of a task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Readiness {
    /// No preparation has succeeded, and the worktree may not exist.
    #[default]
    Unprepared,
    /// A preparation succeeded.
    Ready,
    /// Dropping the task removed the worktree, and no run has made a new one from
    /// the branch since.
    Removed,
}

impl EventStore {
    /// What happened to the task `id` so far.
    ///
    /// # Errors
    ///
    /// Fails as [`EventStore::events`] does.
    pub(crate) fn history(&self, id: TaskId) -> Result<History, Error> {
        Ok(History::read(self.events(id)?))
    }
}

impl History {
    /// Reads `events`, which are those of one task.
    pub(crate) fn read(events: Vec<RecordedEvent>) -> Self {
        let mut history = Self {
            runs: vec![Run::default()],
            found: Found {
                run: 1,
                ..Found::default()
            },
            stopped_in: 1,
            ..Self::default()
        };
        for recorded in events {
            history.as_of = recorded.seq;
            if let Event::ChecksRunAgain(asked) = &recorded.event {
                history.ci_reruns.push(CiRerun {
                    asked: asked.clone(),
                    asked_at: recorded.recorded_at,
                    refused: None,
                });
            }
            history.apply(recorded.event);
        }
        history
    }

    fn apply(&mut self, event: Event) {
        let number = self.run();
        let run = self.runs.last_mut().expect("there is a run");
        match event {
            Event::TaskCreated(created) => {
                run.talks = created.interactive;
                self.take_created(created);
            }
            Event::StateChanged(change) => self.change_state(change),
            Event::ConfigRecorded(config) => self.take_config(config),
            Event::StartFound(built_on) => self.starts.push(built_on),
            Event::WorktreeCreated(created) => {
                self.base_commit = Some(created.base_commit);
                self.contains = created.contains;
                self.bases.add(created.from_github);
                if self.readiness == Readiness::Removed {
                    self.readiness = Readiness::Unprepared;
                }
            }
            Event::ChangesTaken(built_on) => self.take_changes(built_on),
            Event::UpdatePrepared(update) => {
                self.offered.push(update.built_on.clone());
                self.update = Some(*update);
            }
            Event::UpdateConflicted(conflict) => self.offered.push(conflict.built_on),
            Event::WorktreePrepared(placed) => self.placed = Some(placed),
            // Its command may never run.
            Event::ProcessGroupStarted(started) => self.process_group = Some(started),
            Event::AgentStarted(_) => {
                run.agent_started = true;
                self.undelivered.start();
            }
            Event::AgentPrompted(prompted) => {
                run.anew_because = prompted.anew_because;
                if let Some(last) = self.agent_runs.last_mut() {
                    last.agent_prompt = Some(prompted.prompt);
                }
                self.tell();
            }
            Event::ConversationLeft(_) => {
                self.undelivered.begin();
                // The agent has ended, and the next one can wait for days, such as for its project.
                self.process_group = None;
            }
            Event::AgentExtended(added) => self.in_last_run(|last| last.added = added),
            Event::AccountTaken(taken) => self.in_last_run(|last| last.account = taken.account),
            Event::ReposGiven(repos) => self.in_last_run(|last| last.repositories = Some(repos)),
            Event::NoteLeft(note) => self.take_note(number, note),
            Event::OperationRefused(refused) => {
                if let Some(last) = self.agent_runs.last_mut() {
                    last.operations.add_refused(refused);
                }
            }
            Event::AgentSentBack(sent) => {
                self.gates_during(|it| it.sent_back.push(sent.gates));
                if let Some(note) = sent.note {
                    self.take_note(number, note);
                }
            }
            Event::GateWithoutResult(gate) => self.gates_during(|it| it.no_result.push(gate)),
            Event::SessionReported(reported) => self.take_session(reported),
            Event::AgentUnheard(unheard) => self.add_unheard(unheard),
            Event::IssueOpened(opened) => {
                let mut reports = self.agent_runs.iter_mut();
                if let Some(report) = reports.find(|report| report.run == opened.run) {
                    report.issue = Some(opened.issue);
                }
            }
            Event::IssueUpdated(issue) => self.ask_first(Some(issue.text()), AskedBy::Issue),
            Event::Replanned(replanned) => self.replan(*replanned),
            Event::PromptChanged(changed) => self.ask_first(changed.prompt, AskedBy::User),
            Event::PromptAdded(added) => self.ask_more(number, added.prompt),
            Event::Rescheduled(changed) => self.change_agent(changed.agent),
            Event::RefsChanged(changed) => run.ref_changes.push(changed),
            Event::CommitRecorded(recorded) => self.found.commit = Some(recorded.commit),
            Event::DiffSummaryRecorded(summary) => self.found.diff = Some(summary),
            Event::ChecksPlanned(planned) => {
                run.planned = planned.checks;
                run.is_set_up = true;
            }
            Event::CheckStarted(started) => run.running = Some(started.name),
            Event::CheckResult(result) => {
                run.running = None;
                self.end_check(number, result);
            }
            Event::ProcessesLeft(left) => self.add_left(number, left),
            Event::RiskJudged(judged) => self.found.risk = Some(judged),
            Event::SignalsFound(signals) => self.found.signals = signals.signals,
            Event::PullRequestRecorded(_) => self.replaces_closed = false,
            Event::PullRequestObserved(status) => self.bases.add(status.base_commit),
            Event::ChecksNotRunAgain(refused) => self.refuse_rerun(refused),
            // `read` takes the first one in, with its time.
            Event::ChecksRunAgain(_)
            | Event::CheckWaiting(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::IssueChanged(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_)
            | Event::StartFailed(_)
            | Event::ResumeDeclined(_) => {}
        }
    }

    /// Changes what is known about the last run of an agent.
    fn in_last_run(&mut self, change: impl FnOnce(&mut AgentReport)) {
        if let Some(last) = self.agent_runs.last_mut() {
            change(last);
        }
    }

    /// What the index of the worktree can have without a commit because of Nook.
    pub(crate) fn expected(&self) -> Expected {
        let offered = self.offered.iter().map(|built_on| &built_on.start);
        let merges = offered.chain(self.bases.named());
        Expected {
            merges: merges.cloned().collect(),
        }
    }

    /// Takes in what GitHub refused of the last time that checks were to run again.
    fn refuse_rerun(&mut self, refused: ChecksNotRunAgain) {
        if let Some(last) = self.ci_reruns.last_mut() {
            last.refused = Some(refused);
        }
    }

    /// Takes in the `note` that the agent of the run `number` left. The last one of a run counts.
    fn take_note(&mut self, number: u32, note: AgentNote) {
        self.unread_notes.retain(|(run, _)| *run != number);
        self.unread_notes.push((number, note.clone()));
        if let Some(last) = self.agent_runs.last_mut() {
            last.note = Some(note);
        }
    }

    /// Changes what is known about the gates that run before the last agent ends.
    fn gates_during(&mut self, change: impl FnOnce(&mut GatesDuring)) {
        let last = self.agent_runs.last_mut();
        if let Some(during) = last.and_then(|last| last.gates_during.as_mut()) {
            change(during);
        }
    }

    /// Takes in what a step of the run `number` left. The name of a gate that ran before the
    /// agent ended is not in its step.
    fn add_left(&mut self, number: u32, left: ProcessesLeft) {
        let gates = self.config.as_ref().map(|config| config.gates.as_slice());
        let during = during::gate_name(gates.unwrap_or_default(), &left.step);
        let run = self.runs.last().expect("there is a run");
        let mut left = run.name_left(number, left);
        left.name = during.unwrap_or(left.name);
        left.add_to(&mut self.left_running);
    }

    fn take_changes(&mut self, built_on: BuiltOn) {
        self.base_commit = Some(built_on.start);
        self.contains = built_on.of.iter().map(|of| of.task).collect();
        self.bases.add(built_on.from_github);
        self.update = None;
        self.offered.clear();
    }

    fn take_created(&mut self, created: TaskCreated) {
        self.scope = created.scope;
        let run = self.run();
        let report = |agent| AgentReport::new(run, agent, None);
        self.agent_runs.extend(created.agent.map(report));
        // The user can have added something to the text of the issue.
        let by = if created.prompt == created.issue.as_ref().map(Issue::text) {
            AskedBy::Issue
        } else {
            AskedBy::User
        };
        self.ask_first(created.prompt, by);
    }

    /// Takes in what the file of the task says about it now. A text that stays the same is still of
    /// whom it was.
    fn replan(&mut self, replanned: Replanned) {
        self.scope = replanned.scope;
        let asked = self.asked.first().map(|first| &first.text);
        if asked != replanned.prompt.as_ref() {
            let of_issue = replanned.issue.as_ref().map(Issue::text);
            let by = if of_issue == replanned.prompt {
                AskedBy::Issue
            } else {
                AskedBy::User
            };
            self.ask_first(replanned.prompt, by);
        }
    }

    /// The task is asked `prompt` when it starts, instead of anything before. It has not started,
    /// so there is only the first run.
    fn ask_first(&mut self, prompt: Option<String>, by: AskedBy) {
        self.undelivered = Undelivered::default();
        self.asked.clear();
        self.last_asked.clone_from(&prompt);
        if let Some(prompt) = &prompt {
            self.undelivered.add(prompt, self.as_of);
            self.asked.push(AskedPart {
                text: prompt.clone(),
                by,
                run: Some(1),
            });
        }
        if let Some(first) = self.agent_runs.first_mut() {
            first.prompt = prompt;
        }
    }

    /// The task is asked `prompt` too, by the run `number` if that has not started yet, or else by
    /// the next one.
    fn ask_more(&mut self, number: u32, prompt: String) {
        self.undelivered.add(&prompt, self.as_of);
        self.last_asked = Some(prompt.clone());
        let has_run = self.state.is_some_and(TaskState::is_pending);
        self.asked.push(AskedPart {
            text: prompt,
            by: AskedBy::User,
            run: has_run.then_some(number),
        });
    }

    fn change_state(&mut self, mut change: StateChanged) {
        if change.starts_run() {
            self.start_run(&change);
        }
        if (change.from, change.to) == (TaskState::Verifying, TaskState::Verifying) {
            self.restart_checks(change.reason.clone());
        }
        self.state = Some(change.to);
        if change.to != TaskState::Error {
            // What ran before this has ended. The steps from here on record their own groups.
            self.process_group = None;
        }
        if change.to == TaskState::Running {
            self.find_source();
            self.conversations.begin(self.resumes());
            self.undelivered.begin();
        }
        if change.from == TaskState::Running {
            // The conversation in which it got something does not go on.
            let is_lost =
                change.conversation_gone || (change.back_from.is_some() && !self.resumes());
            let in_doubt = change.agent_in_doubt && !self.is_often_silent();
            let is_unused = change.unused.is_some();
            if !is_lost && !in_doubt && !is_unused && !self.was_deaf(change.to) {
                self.undelivered.deliver();
            }
        }
        let run = self.run();
        if change.back_from.is_some() {
            // Its agent did nothing that a person has to look at.
            self.unheard.retain(|(unheard, _)| *unheard != run);
            self.back_in_run = Some(self.stopped_in);
            self.conversations.go_back();
        }
        if change.goes_back() {
            self.found = std::mem::take(&mut self.before);
            self.process_group = self.group_before.take();
        } else if change.to.is_finished() && !change.from.is_finished() {
            self.stopped_in = run;
            // Only the run that it started brings it in.
            self.update = None;
        }
        if change.decision.is_some() {
            self.found.decision.clone_from(&change.decision);
            self.unread_notes.clear();
            self.unheard.clear();
        }
        for limit in &change.more_time {
            self.limits.retain(|earlier| earlier.name != limit.name);
            self.limits.push(limit.clone());
        }
        self.has_run_here |= change.to == TaskState::Running;
        // A worktree that was ready stays so if its setup fails when it runs again.
        if change.from == TaskState::Preparing && change.to == TaskState::Running {
            self.readiness = Readiness::Ready;
        }
        if change.to == TaskState::Dropped {
            self.placed = None;
            self.has_run_here = false;
            self.readiness = if self.base_commit.is_some() {
                Readiness::Removed
            } else {
                Readiness::Unprepared
            };
        }
        if change.to.is_finished() && change.back_from.is_none() {
            if change.conversation_gone {
                change.decision = self.rejection().cloned();
            }
            self.stopped = Some(change);
        }
    }

    /// The decision with which a person rejected the task, if that ended it last.
    pub(crate) fn rejection(&self) -> Option<&Decision> {
        let decision = self.stopped.as_ref()?.decision.as_ref();
        decision.filter(|decision| matches!(decision.verdict, Verdict::Rejected { .. }))
    }

    /// Lets the checks of the run begin again on the same commit because of `reason`. What the
    /// interrupted ones found does not count, but the new ones are compared with them.
    ///
    /// Only the last one that ended is left out if a signal killed it. What stopped the daemon,
    /// such as the shutdown of the machine, can have sent that signal and reached the check first.
    fn restart_checks(&mut self, reason: String) {
        let number = self.run();
        let mut ended: Vec<_> =
            { self.checks.extract_if(.., |check| check.run == number) }.collect();
        let last = ended
            .iter()
            .rposition(|check| check.result.taken_from.is_none());
        if let Some(last) = last.filter(|&last| ended[last].result.was_killed()) {
            ended.remove(last);
        }
        self.interrupted.extend(ended);
        self.found.risk = None;
        self.found.signals.clear();
        let run = self.runs.last_mut().expect("there is a run");
        run.restart_checks(reason);
    }

    /// Whether an agent of the last run has started, also if its conversation was gone.
    pub(crate) fn agent_started(&self) -> bool {
        self.runs.last().is_some_and(|run| run.agent_started)
    }

    /// How often the checks of the last run began again because the daemon had stopped.
    pub(crate) fn restarts(&self) -> u32 {
        self.runs.last().map_or(0, |run| run.restarts)
    }

    /// Why Nook began the last run, its conversation, and then its checks again, by itself, as far
    /// as it did.
    pub(crate) fn began_again(&self) -> Vec<String> {
        let Some(run) = self.runs.last() else {
            return Vec::new();
        };
        let anew = run.anew_because.as_ref();
        let anew = anew.map(|why| {
            format!("its conversation could not go on, so the agent started a new one: {why}")
        });
        let (retried, restarted) = (run.retried.clone(), run.restarted.clone());
        [retried, anew, restarted].into_iter().flatten().collect()
    }

    /// What the next checks are compared with.
    pub(crate) fn earlier_checks(&self) -> EarlierChecks<'_> {
        EarlierChecks {
            counted: &self.checks,
            interrupted: &self.interrupted,
        }
    }

    /// Where the logs of the checks that run now or ran last are, in the log directory `logs`
    /// of the task.
    pub(crate) fn check_logs(&self, logs: &Path) -> PathBuf {
        let run = self.runs.last().expect("there is a run");
        run.check_logs(&task_log::run_dir(logs, self.run()))
    }

    fn start_run(&mut self, change: &StateChanged) {
        self.back_in_run = None;
        self.group_before = self.process_group.take();
        self.if_unchanged = if_unchanged(change);
        self.goes_on_from = (!change.more_time.is_empty()).then_some(self.found.run);
        let retried = { self.stopped.as_ref() }.filter(|_| change.is_by_nook());
        let how = if change.resumes { "resumed" } else { "retried" };
        // It says why the conversation that was to go on after a limit cannot.
        let says_all = change.limit_step.is_some() && !change.resumes;
        self.runs.push(Run {
            retried: retried.map(|stop| {
                if says_all {
                    change.reason.clone()
                } else {
                    format!("nook {how} the task by itself after: {}", stop.reason)
                }
            }),
            talks: change.interactive().unwrap_or(self.talks()),
            resumes: change.resumes,
            or_anew: change.or_anew,
            tells_all: change.starts_conversation() || change.is_by_nook(),
            ..Run::default()
        });
        let run = self.run();
        // Every run but one of the checks alone has an agent, which can change everything.
        if change.to != TaskState::Verifying {
            self.before = std::mem::take(&mut self.found);
        }
        if let Some(retry) = change.retry.clone() {
            self.replaces_closed |= retry.fix.contains(&Fault::Closed);
            let report = AgentReport {
                resumed: change.resumes,
                fix: retry.fix,
                ..AgentReport::new(run, retry.agent, retry.prompt)
            };
            // A conversation has the last prompt again, and a retry without a text the first.
            if !change.starts_conversation()
                && let Some(asked) = report.asked()
            {
                if change.resumes || self.first_prompt() != Some(asked) {
                    self.undelivered.add(asked, self.as_of);
                }
                // Only a plain retry has the first one without a word of the user.
                if change.resumes || change.or_anew || self.first_prompt() != Some(asked) {
                    self.last_asked = Some(asked.to_owned());
                }
                if Requests::of(&self.asked).is_new(asked) {
                    self.asked.push(AskedPart {
                        text: asked.to_owned(),
                        by: AskedBy::User,
                        run: Some(run),
                    });
                }
            }
            self.agent_runs.push(report);
            // What was added for the next run is for this one, unless its agent is not told.
            if self.has_all() {
                for part in &mut self.asked {
                    part.run.get_or_insert(run);
                }
            }
        }
        self.found.run = run;
        self.found.risk = None;
        self.found.signals.clear();
    }

    fn take_config(&mut self, config: ConfigRecorded) {
        self.config = Some(config);
        // A conversation starts before its settings are recorded. Those of checks that begin again
        // in the same run say nothing about the agent that ended before.
        if self.state == Some(TaskState::Running) {
            self.find_source();
        }
    }

    /// Notes whether the agent of this run, which starts now, tells Nook what it does, whether it
    /// gets the result of gates before it ends, and whether it has an account. A recheck has no
    /// agent.
    fn find_source(&mut self) {
        let (run, talks) = (self.run(), self.talks());
        let Some(last) = self.agent_runs.last_mut().filter(|last| last.run == run) else {
            return;
        };
        let agent = agent_in(self.config.as_ref(), &last.agent);
        let of_accounts = agent.and_then(Agent::probable_kind);
        last.has_account = of_accounts.is_some_and(|kind| kind.login().is_some());
        let kind = agent.and_then(|agent| agent.kind);
        last.operations.source = match kind.map(|kind| kind.hook().is_some()) {
            None => OperationsSource::NoKind,
            Some(false) => OperationsSource::NoHook,
            Some(true) => OperationsSource::Hook,
        };
        let gates = self.config.as_ref().map(|config| config.gates.as_slice());
        last.gates_during = GatesDuring::of(gates.unwrap_or_default(), kind, talks);
    }

    /// Whether the agent of this run is told every prompt that no agent got yet: those that
    /// [`Self::prompt`], the opening of its conversation, or the text of a fix has. The last has
    /// everything that the user asked for.
    fn has_all(&self) -> bool {
        let (Some(run), Some(last)) = (self.runs.last(), self.agent_runs.last()) else {
            return false;
        };
        let has_more = last.asked().is_some() && last.asked() != self.first_prompt();
        let is_anew = run.or_anew && last.prompt.is_some();
        !last.fix.is_empty() || run.resumes || run.tells_all || is_anew || has_more
    }

    /// Notes which of the prompts that no agent got yet the agent of this run is told now.
    fn tell(&mut self) {
        let has_all = self.has_all();
        let asked = self.agent_runs.last().and_then(AgentReport::asked);
        self.undelivered
            .tell(|prompt| has_all || asked == Some(prompt));
    }

    /// Whether the agent of the last run, which left Running for `to`, probably never began: it
    /// was not heard, its kind knows no usual reason for that, and it did not do its work.
    fn was_deaf(&self, to: TaskState) -> bool {
        let run = self.run();
        let last = { self.unheard.last() }.filter(|(unheard, _)| *unheard == run);
        to != TaskState::Verifying && last.is_some_and(|(_, unheard)| unheard.advice.is_none())
    }

    /// Whether the agent of the last run can work without a word to Nook, for a usual reason.
    fn is_often_silent(&self) -> bool {
        let agent = { self.agent() }.and_then(|name| agent_in(self.config.as_ref(), name));
        let hook = agent.and_then(|agent| agent.kind?.hook());
        hook.is_some_and(|hook| hook.is_often_silent)
    }

    fn take_session(&mut self, reported: SessionReported) {
        if let Some(last) = self.agent_runs.last_mut() {
            last.session = Some(reported.session.clone());
            let agent = agent_in(self.config.as_ref(), &last.agent);
            let kind = agent.and_then(|agent| agent.kind);
            let account = last.account.clone();
            self.conversations
                .report(last.agent.clone(), kind, account, reported);
        }
    }

    /// The account that the agent of the last run uses, as far as it was recorded.
    pub(crate) fn account(&self) -> Option<&AccountUsed> {
        self.agent_runs.last()?.account.as_ref()
    }

    /// The conversation in which the agent of the last run that started was, if its ID is
    /// known. It is an earlier one if nothing happened in the last.
    pub(crate) fn conversation(&self) -> Option<&Conversation> {
        self.conversations.last()
    }

    /// The conversation in which the agent of the last run goes on, if it does.
    pub(crate) fn goes_on_in(&self) -> Option<&Conversation> {
        self.conversation().filter(|_| self.resumes())
    }

    /// Whether the agent of the last run goes on in the conversation before.
    fn resumes(&self) -> bool {
        self.runs.last().is_some_and(|run| run.resumes)
    }

    /// Takes in the new `agent` of the run that waits, if the user named one. That run is the
    /// last one of an agent, because no recheck waits.
    fn change_agent(&mut self, agent: Option<String>) {
        if let (Some(last), Some(agent)) = (self.agent_runs.last_mut(), agent) {
            last.agent = agent;
        }
    }

    fn add_unheard(&mut self, unheard: AgentUnheard) {
        self.unheard.push((self.run(), unheard));
        if let Some(last) = self.agent_runs.last_mut() {
            last.operations.source = OperationsSource::Unheard;
        }
    }

    fn end_check(&mut self, run: u32, result: CheckResult) {
        let mut gates = self.config.iter().flat_map(|config| &config.gates);
        let command = gates.find(|gate| gate.name == result.name);
        let command = command.map(|gate| gate.command.clone());
        // The log of a check that kept its result is in the run in which it ran.
        let ran = result.taken_from.and_then(|from| {
            let mut of_the_run = self.checks.iter().filter(|check| check.run == from);
            of_the_run.rfind(|check| check.command == command)
        });
        let step = ran.map_or_else(
            || {
                let number = self.checks.iter().filter(|check| check.run == run).count() + 1;
                let last = self.runs.last().expect("there is a run");
                task_log::step_id(run, &last.check_step(number))
            },
            |ran| ran.step.clone(),
        );
        self.checks.push(CheckReport {
            step,
            run,
            command,
            result,
        });
    }

    /// The number of the last run, counted from 1.
    pub(crate) fn run(&self) -> u32 {
        u32::try_from(self.runs.len()).unwrap_or(u32::MAX)
    }

    /// Whether the user talks to the agent on a terminal in the last run.
    pub(crate) fn talks(&self) -> bool {
        self.runs.last().is_some_and(|run| run.talks)
    }

    /// The change that the task goes back to if nothing happens in the conversation of the last
    /// run. `None` in the first run, and if the user resumed a Passed task: that one is Passed
    /// again only after its gates or by a person.
    pub(crate) fn if_untouched(&self) -> Option<StateChanged> {
        let stopped = self.stopped.clone()?;
        (!self.resumes() || stopped.to != TaskState::Passed).then_some(stopped)
    }

    /// Whether the task was created for that. A retry runs as the task was created,
    /// also after a conversation.
    pub(crate) fn was_created_to_talk(&self) -> bool {
        self.runs[0].talks
    }

    /// What the user asked for when they created the task.
    pub(crate) fn first_prompt(&self) -> Option<&str> {
        self.agent_runs.first()?.prompt.as_deref()
    }

    /// The last thing that the user asked for. It can be the first prompt again.
    pub(crate) fn last_asked(&self) -> Option<&str> {
        self.last_asked.as_deref()
    }

    /// What the agent of the last run is asked if the conversation in which it was to go on is
    /// gone, or `None` if the user is to be asked. They are there if they talk to it.
    pub(crate) fn prompt_if_gone(&self) -> Option<String> {
        { self.runs.last() }.filter(|run| run.or_anew && !run.talks)?;
        let now = self.agent_runs.last()?.prompt.as_deref();
        let now = now.or(self.last_asked())?;
        Some(Requests::of(&self.asked).whole(now))
    }

    /// What the agent of the last run is asked: what the user confirmed for a fix, or else
    /// what they wrote for the run, after what they had asked for before.
    pub(crate) fn prompt(&self) -> Option<String> {
        let last = self.agent_runs.last()?;
        let prompt = last.prompt.as_deref()?;
        let requests = Requests::of(&self.asked);
        Some(if !last.fix.is_empty() {
            prompt.to_owned()
        } else if self.runs.last().is_some_and(|run| run.or_anew) {
            requests.whole(prompt)
        } else {
            requests.text(prompt)
        })
    }

    /// What the user wrote for the last run that is no fix, or before that if they resumed the
    /// task without a word.
    pub(crate) fn asked(&self) -> Option<&str> {
        self.agent_runs.iter().rev().find_map(AgentReport::asked)
    }

    /// The agent of the last run that has one.
    pub(crate) fn agent(&self) -> Option<&str> {
        self.agent_runs.last().map(|run| run.agent.as_str())
    }

    /// The settings of the worktree in the last run that recorded them.
    pub(crate) fn worktree(&self) -> Option<&Worktree> {
        self.config.as_ref().map(|config| &config.worktree)
    }

    /// The commands that are forbidden in the last run, as they were recorded when it started.
    pub(crate) fn forbidden(&self) -> Rules {
        let config = self.config.as_ref();
        config.map_or_default(|config| config.forbid.clone())
    }

    /// Whether the last run was to be pushed if it passed.
    pub(crate) fn ran_with_auto(&self) -> bool {
        { self.config.as_ref() }.is_some_and(|config| config.auto_pull_request)
    }
}

/// The agent `name` in the settings `config`.
fn agent_in<'a>(config: Option<&'a ConfigRecorded>, name: &str) -> Option<&'a Agent> {
    config?.agents.iter().find(|agent| agent.name == name)
}

/// What happens to the task if the run that starts with `change` changes nothing. A resumed task
/// needs a new verdict, also if it had passed.
fn if_unchanged(change: &StateChanged) -> Option<Trigger> {
    let is_fix = { change.retry.as_ref() }.is_some_and(|retry| !retry.fix.is_empty());
    match change.from {
        TaskState::Passed if !change.resumes => Some(Trigger::NothingChanged),
        TaskState::Failed if is_fix => Some(Trigger::NothingFixed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nook_agent::{Adapter, Kind, Sandbox};
    use nook_shell::{Rule, Rules};

    use super::{History, OperationsSource, Readiness};
    use crate::agent::event::AgentExtended;
    use crate::agent::event::samples::sample_extended;
    use crate::check::event::samples::sample_result;
    use crate::config::Agent;
    use crate::config::event::samples::sample_config;
    use crate::earlier::event::samples::{sample_built_on, sample_conflict};
    use crate::earlier::event::{BuiltOn, Update, UpdateConflict};
    use crate::event::{
        AgentPrompted, AgentUnheard, CheckOutcome, CheckResult, CommitRecorded, CopiedFile, Event,
        OperationRefused, ProcessGroupStarted, PullRequest, Retry, SessionReported, StateChanged,
        TaskCreated, WorktreeCreated, WorktreePrepared,
    };
    use crate::fix::Fault;
    use crate::operation::{Operation, Refusal};
    use crate::reach::event::samples::sample_repos;
    use crate::recovery::event::Leader;
    use crate::status::LAST_REFUSED;
    use crate::store::fixture::{created, recorded};
    use crate::task::{TaskId, TaskState};
    use crate::transition::{Trigger, transitions};

    fn history(events: Vec<Event>) -> History {
        History::read(recorded(events))
    }

    fn changed(from: TaskState, trigger: Trigger) -> StateChanged {
        StateChanged::new(from, trigger, "test".to_owned()).unwrap()
    }

    /// The end of the check `name`. No exit code means that a signal killed it.
    fn ended(name: &str, outcome: CheckOutcome, exit_code: Option<i32>) -> Event {
        Event::CheckResult(CheckResult {
            name: name.to_owned(),
            outcome,
            exit_code,
            taken_from: None,
            ..sample_result()
        })
    }

    fn group(pgid: u32) -> ProcessGroupStarted {
        let leader = Leader {
            pgid,
            started: None,
            mark: None,
        };
        ProcessGroupStarted::new(leader, "a boot".to_owned(), None)
    }

    /// After a while, the ID of the group of an earlier run can be that of another program, which
    /// nobody may stop or wait for. A task whose step could not be stopped is an Error.
    #[test]
    fn a_process_group_is_known_until_its_step_has_ended_or_after_an_error_until_the_next_run() {
        let find = |events: &[Event]| history(events.to_vec()).process_group;
        let mut events = vec![Event::TaskCreated(created("nook/1"))];
        for (pgid, from, trigger, is_known) in [
            (
                7,
                TaskState::Preparing,
                Trigger::PreparationSucceeded,
                false,
            ),
            (8, TaskState::Running, Trigger::AgentSucceeded, false),
            (9, TaskState::Verifying, Trigger::CheckNotStarted, true),
        ] {
            events.push(Event::ProcessGroupStarted(group(pgid)));
            assert_eq!(find(&events), Some(group(pgid)));
            events.push(Event::StateChanged(changed(from, trigger)));
            let expected = is_known.then(|| group(pgid));
            assert_eq!(find(&events), expected, "{trigger}");
        }
        let retry = changed(TaskState::Error, Trigger::Retry);
        events.push(Event::StateChanged(retry));
        assert_eq!(find(&events), None);
    }

    /// Whatever the run before a conversation left can still run after that, if nothing happened in
    /// it.
    #[test]
    fn a_process_group_is_known_again_after_a_conversation_in_which_nothing_happened() {
        let failed = changed(TaskState::Preparing, Trigger::PreparationFailed);
        let mut events = vec![
            Event::TaskCreated(created("nook/1")),
            Event::ProcessGroupStarted(group(7)),
            Event::StateChanged(failed.clone()),
        ];
        let find = |events: &[Event]| history(events.to_vec()).process_group;
        for pgid in [8, 9] {
            events.push(again(TaskState::Error, Trigger::Talk, None));
            assert_eq!(find(&events), None);
            events.push(Event::ProcessGroupStarted(group(pgid)));
            let mut ended = events.clone();
            events.push(Event::StateChanged(StateChanged::back_to(failed.clone())));

            assert_eq!(find(&events), Some(group(7)));
            // Something happened in this one.
            let end = changed(TaskState::Running, Trigger::AgentFailed);
            ended.push(Event::StateChanged(end));
            assert_eq!(find(&ended), Some(group(pgid)));
        }
    }

    #[test]
    fn only_the_last_check_that_ended_before_a_stop_can_have_been_killed_by_it() {
        use CheckOutcome::{Failed, Passed, TimedOut};
        let taken = |name: &str| {
            Event::CheckResult(CheckResult {
                name: name.to_owned(),
                outcome: Passed,
                taken_from: Some(1),
                ..sample_result()
            })
        };
        let restart = || {
            let (from, trigger) = (TaskState::Verifying, Trigger::ChecksRestarted);
            Event::StateChanged(changed(from, trigger))
        };
        let compared = |events: Vec<Event>| -> Vec<String> {
            let history = history(events);
            let interrupted = history.earlier_checks().interrupted.iter();
            interrupted.map(|check| check.result.name.clone()).collect()
        };

        let killed = |name| ended(name, Failed, None);
        assert_eq!(compared(vec![killed("a"), restart()]), [""; 0]);
        assert_eq!(compared(vec![killed("a"), killed("b"), restart()]), ["a"]);
        let passed = ended("b", Passed, Some(0));
        assert_eq!(compared(vec![killed("a"), passed, restart()]), ["a", "b"]);
        // One that did not run after it says nothing about when the signal came.
        let events = vec![killed("a"), taken("b"), restart()];
        assert_eq!(compared(events), ["b"]);
        // Nook or the check itself ended these.
        for last in [ended("a", TimedOut, None), ended("a", Failed, Some(143))] {
            assert_eq!(compared(vec![last, restart()]), ["a"]);
        }
        // Each stop explains only one, and nothing of the checks before it.
        let events = vec![ended("a", Failed, Some(1)), restart(), restart()];
        assert_eq!(compared(events), ["a"]);
    }

    #[test]
    fn why_a_run_and_its_checks_began_by_themselves_is_known_until_the_next_run() {
        let because = |mut change: StateChanged, reason: &str| {
            reason.clone_into(&mut change.reason);
            Event::StateChanged(change)
        };
        let restart = |reason: &str| {
            let (from, trigger) = (TaskState::Verifying, Trigger::ChecksRestarted);
            because(changed(from, trigger), reason)
        };
        let state = |events: &[Event]| {
            let history = history(events.to_vec());
            (history.restarts(), history.began_again())
        };
        let by_itself = |resumes| {
            let mut change = changed(TaskState::Error, Trigger::Retry);
            change.auto_retry = true;
            change.resumes = resumes;
            Event::StateChanged(change)
        };

        let mut events = vec![Event::TaskCreated(created("nook/1"))];
        assert_eq!(state(&events), (0, vec![]));
        let stopped = changed(TaskState::Running, Trigger::DaemonCrashed);
        events.push(because(stopped, "the daemon stopped"));
        assert_eq!(state(&events), (0, vec![]));
        let resumed = "nook resumed the task by itself after: the daemon stopped";
        events.push(by_itself(true));
        assert_eq!(state(&events), (0, vec![resumed.to_owned()]));
        events.extend([restart("first"), restart("second")]);
        let both = vec![resumed.to_owned(), "second".to_owned()];
        assert_eq!(state(&events), (2, both));

        let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
        events.push(because(failed, "checks failed"));
        let mut retried = events.clone();
        retried.push(by_itself(false));
        let why = "nook retried the task by itself after: checks failed";
        assert_eq!(state(&retried), (0, vec![why.to_owned()]));
        // The user asked for this one.
        let recheck = changed(TaskState::Failed, Trigger::Recheck);
        events.push(Event::StateChanged(recheck));
        assert_eq!(state(&events), (0, vec![]));
    }

    #[test]
    fn a_run_after_a_limit_says_why_it_is_not_in_the_conversation_of_before() {
        let because = |from, trigger, reason: &str| {
            StateChanged::new(from, trigger, reason.to_owned()).unwrap()
        };
        let prompted = |anew_because: Option<&str>| {
            Event::AgentPrompted(AgentPrompted {
                agent: "plain".to_owned(),
                prompt: "go on".to_owned(),
                anew_because: anew_because.map(str::to_owned),
            })
        };
        let anew = "retried in a new conversation, because the old one is gone";
        let resumed = "nook resumed the task by itself after: usage limit";
        let lost = "its conversation could not go on, so the agent started a new one: it is gone";
        for (resumes, gone, expected) in [
            (true, None, &[resumed][..]),
            (true, Some("it is gone"), &[resumed, lost]),
            // The reason of the change says all of it.
            (false, None, &[anew]),
        ] {
            let stop = because(TaskState::Running, Trigger::AgentFailed, "usage limit");
            let start = because(TaskState::Error, Trigger::ConditionMet, anew);
            let mut events = vec![
                Event::TaskCreated(created("nook/1")),
                Event::StateChanged(stop.waiting_for_limit(true)),
                Event::StateChanged(start.resuming(resumes, false)),
                prompted(gone),
            ];
            assert_eq!(history(events.clone()).began_again(), expected);

            // The checks begin again after all that.
            let restart = because(TaskState::Verifying, Trigger::ChecksRestarted, "a crash");
            events.push(Event::StateChanged(restart));
            let with_checks: Vec<_> = expected.iter().copied().chain(["a crash"]).collect();
            assert_eq!(history(events).began_again(), with_checks);
        }
    }

    #[test]
    fn only_the_first_pull_request_after_a_closed_one_needs_no_new_answer() {
        let mut fix = changed(TaskState::Passed, Trigger::Fix);
        fix.retry = Some(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: vec![Fault::Closed],
        });
        let mut events = vec![Event::StateChanged(fix)];
        assert!(history(events.clone()).replaces_closed);
        events.push(Event::PullRequestRecorded(PullRequest {
            number: 41,
            url: "https://github.com/yournook/app/pull/41".to_owned(),
            title: "Fix it".to_owned(),
            commit: "c0de".to_owned(),
        }));
        assert!(!history(events).replaces_closed);
    }

    /// The branch can turn out to have any of them in a later run, but only the run that
    /// prepared an update brings it in.
    #[test]
    fn every_update_counts_in_its_order_until_one_is_recorded_as_taken() {
        let at = |start: &str| BuiltOn {
            start: start.to_owned(),
            ..sample_built_on()
        };
        let prepared = |start| {
            Event::UpdatePrepared(Box::new(Update {
                commit: "c0ffee".to_owned(),
                merged: "c0de".to_owned(),
                built_on: at(start),
            }))
        };
        let conflicted = Event::UpdateConflicted(Box::new(UpdateConflict {
            built_on: at("two"),
            ..sample_conflict()
        }));
        let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
        let mut events = vec![prepared("one"), Event::StateChanged(failed), conflicted];
        assert!(history(events[..1].to_vec()).update.is_some());
        assert!(history(events.clone()).update.is_none());
        events.push(prepared("three"));
        let before = history(events.clone());
        assert_eq!(before.offered, ["one", "two", "three"].map(at));
        events.push(Event::ChangesTaken(at("three")));
        let after = history(events);
        assert_eq!(after.offered, []);
        assert!(after.update.is_none());
    }

    /// The details name the tasks next to the commit.
    #[test]
    fn the_start_and_the_tasks_that_it_has_change_together() {
        let created = Event::WorktreeCreated(WorktreeCreated {
            base_commit: "ba5e".to_owned(),
            contains: vec![TaskId::new(5).unwrap()],
            from_github: None,
        });
        let taken = history(vec![created, Event::ChangesTaken(sample_built_on())]);
        assert_eq!(taken.base_commit, Some(sample_built_on().start));
        assert_eq!(taken.contains, [TaskId::new(1).unwrap()]);
    }

    #[test]
    fn the_forbidden_commands_are_those_that_were_recorded_for_the_last_run() {
        let recorded = |command: &str| {
            let mut config = sample_config();
            config.forbid = Rules {
                off: Vec::new(),
                own: vec![Rule {
                    commands: vec![command.parse().unwrap()],
                    reason: "it changes the servers".to_owned(),
                }],
            };
            config
        };
        let (first, last) = (recorded("terraform apply"), recorded("kubectl delete"));
        let expected = last.forbid.clone();
        let events = vec![
            Event::ConfigRecorded(first),
            Event::StateChanged(changed(TaskState::Failed, Trigger::Retry)),
            Event::ConfigRecorded(last),
        ];
        assert_eq!(history(events).forbidden(), expected);
    }

    /// The proofs in `formal/` take this for granted, because the transition table does not
    /// say it.
    #[test]
    fn only_a_run_that_began_from_passed_and_resumes_nothing_passes_without_a_change() {
        let mut starts = 0;
        for (from, trigger, _) in transitions() {
            let Some(from) = from else { continue };
            for fix in [Vec::new(), vec![Fault::Closed]] {
                let mut change = changed(from, trigger);
                if !change.starts_run() {
                    continue;
                }
                starts += 1;
                change.retry = Some(Retry {
                    prompt: None,
                    agent: "fake".to_owned(),
                    interactive: false,
                    fix,
                });
                let resumes = [Trigger::Resume, Trigger::ResumeAtLimit].contains(&trigger);
                let history = history(vec![Event::StateChanged(change)]);
                assert_eq!(history.agent_runs[0].resumed, resumes, "{trigger}");
                assert_eq!(
                    history.if_unchanged == Some(Trigger::NothingChanged),
                    from == TaskState::Passed && !resumes,
                    "{from} on {trigger}"
                );
            }
        }
        assert_ne!(starts, 0);
    }

    /// The proofs take this for granted too.
    #[test]
    fn an_untouched_conversation_goes_back_but_not_to_passed_if_it_was_resumed() {
        let back = |ended: Trigger, again: Option<Trigger>| {
            let mut change = changed(TaskState::Verifying, ended);
            let mut events = vec![Event::StateChanged(change.clone())];
            if let Some(again) = again {
                change = changed(change.to, again);
                events.push(Event::StateChanged(change));
            }
            history(events).if_untouched().map(|stop| stop.to)
        };
        for (ended, state) in [
            (Trigger::ChecksPassed, TaskState::Passed),
            (Trigger::CheckFailed, TaskState::Failed),
            (Trigger::SignalsFound, TaskState::NeedsReview),
        ] {
            assert_eq!(back(ended, Some(Trigger::Talk)), Some(state));
            let resumed = (state != TaskState::Passed).then_some(state);
            assert_eq!(back(ended, Some(Trigger::Resume)), resumed);
            assert_eq!(back(ended, Some(Trigger::ResumeAtLimit)), resumed);
        }
        let first = vec![Event::TaskCreated(created("nook/1"))];
        assert_eq!(history(first).if_untouched(), None);
    }

    fn said(session: &str) -> Event {
        Event::SessionReported(SessionReported {
            session: session.to_owned(),
            transcript: Some(format!("/{session}").into()),
        })
    }

    /// A run that begins with `trigger`, in which the user writes `prompt`.
    fn again(from: TaskState, trigger: Trigger, prompt: Option<&str>) -> Event {
        let mut change = changed(from, trigger);
        change.retry = Some(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "plain".to_owned(),
            interactive: trigger == Trigger::Talk,
            fix: Vec::new(),
        });
        Event::StateChanged(change)
    }

    #[test]
    fn a_task_goes_on_in_its_last_conversation_in_which_something_happened() {
        let step = |from, trigger| Event::StateChanged(changed(from, trigger));
        let ready = || step(TaskState::Preparing, Trigger::PreparationSucceeded);
        let fails = || step(TaskState::Running, Trigger::AgentFailed);
        let gone = |from| step(from, Trigger::ConversationGone);
        let failed = changed(TaskState::Running, Trigger::AgentFailed);
        let nothing_happened = Event::StateChanged(StateChanged::back_to(failed));
        let first = vec![
            Event::TaskCreated(created("nook/1")),
            Event::ConfigRecorded(sample_config()),
            ready(),
            said("a"),
            said("b"),
            fails(),
        ];
        let error = TaskState::Error;
        let retry = || again(error, Trigger::Retry, Some("x"));
        let resume = || again(error, Trigger::Resume, Some("x"));
        let talk = || again(error, Trigger::Talk, None);
        for (then, session, goes_on) in [
            (vec![], Some("b"), false),
            // The agent of the retry has not started, so the one before is still the last.
            (vec![retry()], Some("b"), false),
            (vec![retry(), ready()], None, false),
            (vec![retry(), ready(), said("c"), fails()], Some("c"), false),
            (vec![resume()], Some("b"), true),
            (vec![resume(), ready()], Some("b"), true),
            (vec![resume(), ready(), said("c")], Some("c"), true),
            (vec![resume(), gone(TaskState::Preparing)], Some("b"), true),
            (
                vec![resume(), ready(), gone(TaskState::Running)],
                Some("b"),
                true,
            ),
            (vec![talk()], None, false),
            (vec![talk(), said("c"), fails()], Some("c"), false),
            (vec![talk(), said("c"), nothing_happened], Some("b"), false),
            (vec![step(error, Trigger::Recheck)], Some("b"), false),
            (vec![step(error, Trigger::Drop)], Some("b"), false),
        ] {
            let history = history([first.clone(), then.clone()].concat());
            let last = history.conversation().map(|it| it.session.as_str());
            assert_eq!(last, session, "{then:?}");
            assert_eq!(history.goes_on_in().is_some(), goes_on, "{then:?}");
        }
    }

    #[test]
    fn a_task_that_was_resumed_without_a_word_still_has_what_was_asked_before() {
        let first = again(TaskState::Error, Trigger::Retry, Some("first"));
        let resume = again(TaskState::Error, Trigger::Resume, None);
        assert_eq!(history(vec![first, resume]).asked(), Some("first"));
    }

    #[test]
    fn what_was_found_holds_again_if_the_conversation_to_go_on_with_is_gone() {
        let commit = Event::CommitRecorded(CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        });
        let mut resume = changed(TaskState::Failed, Trigger::Resume);
        resume.retry = Some(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        });
        let resumed = vec![commit, Event::StateChanged(resume)];
        assert_eq!(history(resumed.clone()).found.commit, None);

        let gone = |from| Event::StateChanged(changed(from, Trigger::ConversationGone));
        let started = changed(TaskState::Preparing, Trigger::PreparationSucceeded);
        for last in [
            vec![gone(TaskState::Preparing)],
            vec![Event::StateChanged(started), gone(TaskState::Running)],
        ] {
            let history = history([resumed.clone(), last].concat());
            assert_eq!(history.found.commit.as_deref(), Some("c0ffee"));
        }
    }

    #[test]
    fn a_conversation_that_is_gone_leaves_the_worktree_as_ready_as_it_was() {
        let state = |from, trigger| Event::StateChanged(changed(from, trigger));
        let started = state(TaskState::Preparing, Trigger::PreparationSucceeded);
        let not_prepared = state(TaskState::Preparing, Trigger::PreparationFailed);
        let ready_and_not_set_up_again = vec![
            started.clone(),
            state(TaskState::Running, Trigger::AgentFailed),
            state(TaskState::Error, Trigger::Retry),
            not_prepared.clone(),
        ];
        let dropped = vec![
            started.clone(),
            state(TaskState::Running, Trigger::AgentFailed),
            state(TaskState::Error, Trigger::Drop),
            state(TaskState::Dropped, Trigger::Retry),
            Event::WorktreeCreated(WorktreeCreated {
                base_commit: "ba5e".to_owned(),
                contains: Vec::new(),
                from_github: None,
            }),
            not_prepared.clone(),
        ];
        for (ended, readiness) in [
            (ready_and_not_set_up_again, Readiness::Ready),
            (dropped, Readiness::Unprepared),
            (
                vec![
                    started.clone(),
                    state(TaskState::Running, Trigger::AgentFailed),
                ],
                Readiness::Ready,
            ),
            (vec![not_prepared], Readiness::Unprepared),
        ] {
            assert_eq!(history(ended.clone()).readiness, readiness);
            let mut events = ended;
            events.push(state(TaskState::Error, Trigger::Resume));
            events.push(state(TaskState::Preparing, Trigger::ConversationGone));
            assert_eq!(history(events).readiness, readiness);
        }
        let from_running = vec![
            started.clone(),
            state(TaskState::Running, Trigger::AgentFailed),
            state(TaskState::Error, Trigger::Resume),
            started,
            state(TaskState::Running, Trigger::ConversationGone),
        ];
        assert_eq!(history(from_running).readiness, Readiness::Ready);
    }

    #[test]
    fn an_agent_that_goes_on_by_itself_does_not_keep_the_commit_from_before() {
        let commit = Event::CommitRecorded(CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        });
        for (from, trigger, kept) in [
            (TaskState::Error, Trigger::ConditionMet, false),
            (TaskState::Error, Trigger::ConditionMetAtLimit, false),
            (TaskState::Failed, Trigger::AutoRetry, false),
            // No agent runs in it.
            (TaskState::Failed, Trigger::Recheck, true),
        ] {
            let again = Event::StateChanged(changed(from, trigger));
            let found = history(vec![commit.clone(), again]).found.commit;
            assert_eq!(found.is_some(), kept, "{trigger}");
        }
    }

    #[test]
    fn a_task_that_waits_for_memory_is_still_in_the_run_that_it_was_queued_for() {
        let mut retry = changed(TaskState::Failed, Trigger::RetryAtLimit);
        retry.retry = Some(Retry {
            prompt: Some("again".to_owned()),
            agent: "fake".to_owned(),
            interactive: false,
            fix: vec![Fault::Closed],
        });
        let low = changed(TaskState::Queued, Trigger::ResourcesLow);
        let met = changed(TaskState::Queued, Trigger::ConditionMet);
        let created = Event::TaskCreated(created("nook/1"));
        let events = [retry, low, met].map(Event::StateChanged);
        let history = history([vec![created], events.to_vec()].concat());
        assert_eq!((history.run(), history.agent_runs.len()), (2, 2));
        assert_eq!(history.asked(), None);
        assert_eq!(history.prompt().as_deref(), Some("again"));
        assert_eq!(history.if_unchanged, Some(Trigger::NothingFixed));
    }

    #[test]
    fn refused_operations_are_counted_for_the_run_that_they_were_in() {
        let refused = Event::OperationRefused(OperationRefused {
            operation: Operation::Command {
                command: "git push".to_owned(),
            },
            refusal: Refusal {
                reason: "It leaves the machine.".to_owned(),
                instead: "Commit it.".to_owned(),
            },
        });
        let mut retry = changed(TaskState::Failed, Trigger::Retry);
        retry.retry = Some(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        });

        let history = history(vec![
            Event::TaskCreated(created("nook/1")),
            refused.clone(),
            refused.clone(),
            Event::StateChanged(retry),
            refused,
        ]);

        let runs = history.agent_runs.iter();
        let counts: Vec<u32> = runs.map(|run| run.operations.refused).collect();
        assert_eq!(counts, [2, 1]);
    }

    #[test]
    fn a_run_has_the_last_operations_that_were_refused_in_order() {
        let refused = |number: usize| OperationRefused {
            operation: Operation::Read {
                path: number.to_string(),
            },
            refusal: Refusal {
                reason: "no".to_owned(),
                instead: "go on".to_owned(),
            },
        };
        let last_refused = |count: usize| {
            let mut events = vec![Event::TaskCreated(created("nook/1"))];
            events.extend((1..=count).map(|number| Event::OperationRefused(refused(number))));
            history(events).agent_runs.remove(0).operations.last_refused
        };
        let all: Vec<_> = (1..=LAST_REFUSED).map(refused).collect();
        assert_eq!(last_refused(LAST_REFUSED), all);
        let last: Vec<_> = (3..=LAST_REFUSED + 2).map(refused).collect();
        assert_eq!(last_refused(LAST_REFUSED + 2), last);
    }

    /// A kind of agent that cannot tell what it does.
    #[derive(Debug)]
    struct Mute;

    impl Adapter for Mute {
        fn name(&self) -> &'static str {
            "mute"
        }

        fn title(&self) -> &'static str {
            "Mute"
        }

        fn program(&self) -> &'static str {
            "mute"
        }

        fn settings(&self) -> &'static str {
            ".mute"
        }

        fn template(&self, _: &[&str], _: &Sandbox) -> String {
            String::new()
        }
    }

    #[test]
    fn each_run_says_whether_nook_hears_of_the_operations_and_if_not_why() {
        use OperationsSource::{Hook, NoHook, NoKind, NotStarted, Unheard};
        let mut config = sample_config();
        let agent = config.agents.remove(0);
        let kinds = [
            ("bare", None),
            ("mute", Some(Kind::new(&Mute))),
            ("asks", Some(Kind::of_template())),
        ];
        config.agents.extend(kinds.map(|(name, kind)| Agent {
            name: name.to_owned(),
            kind,
            ..agent.clone()
        }));
        let configured = Event::ConfigRecorded(config);
        let retry = |trigger, to, agent: &str| {
            Event::StateChanged(StateChanged {
                to,
                retry: Some(Retry {
                    prompt: None,
                    agent: agent.to_owned(),
                    interactive: false,
                    fix: Vec::new(),
                }),
                ..changed(TaskState::Failed, trigger)
            })
        };
        let starts = || {
            let trigger = Trigger::PreparationSucceeded;
            Event::StateChanged(changed(TaskState::Preparing, trigger))
        };
        let sources = |events: &[Event]| -> Vec<OperationsSource> {
            let runs = history(events.to_vec()).agent_runs.into_iter();
            runs.map(|run| run.operations.source).collect()
        };

        let mut events = vec![Event::TaskCreated(created("nook/1"))];
        let mut expected = vec![NotStarted];
        for (agent, source) in [("bare", NoKind), ("mute", NoHook), ("asks", Hook)] {
            events.push(retry(Trigger::Retry, TaskState::Queued, agent));
            events.push(configured.clone());
            expected.push(NotStarted);
            assert_eq!(sources(&events), expected, "{agent} has not started");
            events.push(starts());
            *expected.last_mut().unwrap() = source;
            assert_eq!(sources(&events), expected, "{agent}");
        }
        // Another kind in the settings for a recheck says nothing about the agent before it.
        let recheck = changed(TaskState::Failed, Trigger::Recheck);
        events.push(Event::StateChanged(recheck));
        events.push(Event::ConfigRecorded(sample_config()));
        assert_eq!(sources(&events), expected);

        // A conversation starts at once, and its settings are recorded then.
        events.push(retry(Trigger::Talk, TaskState::Running, "asks"));
        events.push(configured.clone());
        expected.push(Hook);
        assert_eq!(sources(&events), expected);
        events.push(Event::AgentUnheard(AgentUnheard {
            advice: None,
            agent: "Claude Code".to_owned(),
        }));
        *expected.last_mut().unwrap() = Unheard;
        assert_eq!(sources(&events), expected);

        // Its checks begin again in the same run, and the settings are recorded for them.
        for (from, trigger) in [
            (TaskState::Running, Trigger::AgentSucceeded),
            (TaskState::Verifying, Trigger::ChecksRestarted),
        ] {
            events.push(Event::StateChanged(changed(from, trigger)));
        }
        events.push(configured);
        assert_eq!(sources(&events), expected);
    }

    #[test]
    fn a_run_has_an_account_once_its_agent_has_started_if_its_kind_has_any() {
        let named = |kind: Option<Kind>, command: &str| {
            let mut config = sample_config();
            let agent = Agent {
                name: "it".to_owned(),
                kind,
                command: command.to_owned(),
                ..config.agents.remove(0)
            };
            config.agents = vec![agent];
            let first = TaskCreated {
                agent: Some("it".to_owned()),
                ..created("nook/1")
            };
            let mut events = vec![Event::TaskCreated(first), Event::ConfigRecorded(config)];
            let name = |events: &[Event]| {
                let run = history(events.to_vec()).agent_runs.remove(0);
                run.account_name().map(str::to_owned)
            };
            assert_eq!(name(&events), None, "it has not started");
            let starts = changed(TaskState::Preparing, Trigger::PreparationSucceeded);
            events.push(Event::StateChanged(starts));
            name(&events)
        };
        let kind = |name: &str| Some(name.parse::<Kind>().unwrap());
        for (kind, command, has_one) in [
            (kind("claude-code"), "wrapper", true),
            (kind("codex"), "codex", true),
            // It is known by its command.
            (None, "claude", true),
            (kind("opencode"), "opencode", false),
            (None, "wrapper", false),
        ] {
            let expected = has_one.then(|| "default".to_owned());
            assert_eq!(named(kind, command), expected, "{kind:?} {command}");
        }
    }

    #[test]
    fn each_run_has_the_repositories_and_arguments_that_its_agent_got_last() {
        let first = sample_repos();
        let mut anew = sample_repos();
        anew.given.clear();
        let created = TaskCreated {
            agent: Some("claude".to_owned()),
            ..created("nook/1")
        };
        let history = history(vec![
            Event::TaskCreated(created),
            Event::ReposGiven(first.clone()),
            again(TaskState::Error, Trigger::Retry, None),
            Event::ReposGiven(first.clone()),
            Event::ReposGiven(anew.clone()),
            Event::AgentExtended(sample_extended()),
            again(TaskState::Error, Trigger::Retry, None),
        ]);
        let got = { history.agent_runs.into_iter() }.map(|run| (run.repositories, run.added));
        assert_eq!(
            got.collect::<Vec<_>>(),
            [
                (Some(first), AgentExtended::default()),
                (Some(anew), sample_extended()),
                (None, AgentExtended::default()),
            ]
        );
    }

    #[test]
    fn an_agent_that_was_not_heard_needs_no_look_if_nothing_happened_in_its_run() {
        let unheard = Event::AgentUnheard(AgentUnheard {
            advice: None,
            agent: "Claude Code".to_owned(),
        });
        let failed = changed(TaskState::Running, Trigger::AgentFailed);
        let talk = again(TaskState::Error, Trigger::Talk, None);
        let mut events = vec![
            Event::TaskCreated(created("nook/1")),
            unheard.clone(),
            Event::StateChanged(failed.clone()),
            talk.clone(),
            unheard.clone(),
        ];
        let runs = |events: &[Event]| {
            let unheard = history(events.to_vec()).unheard.into_iter();
            unheard.map(|(run, _)| run).collect::<Vec<_>>()
        };
        assert_eq!(runs(&events), [1, 2]);
        events.push(Event::StateChanged(StateChanged::back_to(failed.clone())));
        assert_eq!(runs(&events), [1]);
        events.extend([talk, unheard, Event::StateChanged(failed)]);
        assert_eq!(runs(&events), [1, 3]);
    }

    #[test]
    fn what_was_put_in_a_worktree_is_forgotten_when_it_is_removed() {
        let copied = CopiedFile {
            path: PathBuf::from(".env"),
            sha256: "5ec7e7".to_owned(),
        };
        let mut events = vec![Event::WorktreePrepared(WorktreePrepared {
            copied: vec![copied],
            ..WorktreePrepared::default()
        })];
        assert!(history(events.clone()).placed.is_some());
        events.push(Event::StateChanged(changed(
            TaskState::Failed,
            Trigger::Drop,
        )));
        assert!(history(events).placed.is_none());
    }

    #[test]
    fn the_work_of_an_agent_can_be_in_a_worktree_until_that_is_removed() {
        let mut events = Vec::new();
        for (from, trigger, has_run) in [
            (TaskState::Preparing, Trigger::PreparationFailed, false),
            (TaskState::Preparing, Trigger::PreparationSucceeded, true),
            (TaskState::Running, Trigger::AgentFailed, true),
            // Another preparation, which was cut short.
            (TaskState::Preparing, Trigger::PreparationFailed, true),
            (TaskState::Preparing, Trigger::PreparationSucceeded, true),
            (TaskState::Error, Trigger::Drop, false),
        ] {
            events.push(Event::StateChanged(changed(from, trigger)));
            let history = history(events.clone());
            assert_eq!(history.has_run_here, has_run, "{from} {trigger}");
        }
    }
}
