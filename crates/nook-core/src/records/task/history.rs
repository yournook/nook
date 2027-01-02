//! This is the only place that takes out of the events what a [`Task`](crate::records::task::Task)
//! does not have.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nook_agent::Kind;
use nook_protocol::event::{
    AccountUsed, AgentNote, AgentUnheard, BranchLeft, BuiltOn, CheckResult, CommitsFound,
    ConfigRecorded, Decision, DiffSummary, Event, IssueOpened, PlannedCheck, ProcessGroupStarted,
    ProcessesLeft, RecordedEvent, RefChange, RefsChanged, Risk, SessionReported, Signal,
    StateChanged, TaskCreated, Update, UpdateConflict, Verdict, WorktreePrepared,
};
use nook_protocol::limit::GateLimit;
use nook_protocol::pattern::PathPattern;
use nook_protocol::purpose::Purpose;
use nook_protocol::requests::{AskedBy, AskedPart, Requests};
use nook_protocol::tokens::{Tokens, TokensSoFar};
use nook_shell::Rules;

use crate::Error;
use crate::records::config::{Agent, Worktree};
use crate::records::issue::Issue;
use crate::records::status::{AgentReport, CheckReport, LeftRunning, OperationsSource};
use crate::records::store::EventStore;
use crate::records::task::conversations::{Conversation, Conversations};
use crate::records::task::earlier_checks::EarlierChecks;
use crate::records::task::undelivered::Undelivered;
use crate::records::task::{TaskId, TaskState};
use crate::records::task_log;
use crate::records::transition::Trigger;
use crate::repository::bases::Bases;
use crate::repository::task_git::sparse::staged::Expected;
use nook_protocol::base::{SettingsFrom, StartedBase};
use nook_protocol::by_hand::{ByHand, CommitBy, NewCommit};
use nook_protocol::fix::Fault;

#[derive(Debug, Default)]
pub(crate) struct History {
    /// The last event that is in here.
    pub(crate) as_of: u64,
    pub(crate) runs: Vec<Run>,
    /// Counts the stops like the [timeline](crate::records::timeline).
    pub(crate) stops: u32,
    /// Every run of the agent, in order, without its last message. A recheck has none.
    pub(crate) agent_runs: Vec<AgentReport>,
    pub(crate) asked: Vec<AskedPart>,
    /// The last text of the user, which is not the last one of `asked` if it was there before.
    last_asked: Option<String>,
    /// The checks of every run, in the order they ran, without the `interrupted` ones.
    pub(crate) checks: Vec<CheckReport>,
    /// The checks that ended in a run before its checks began again. They say nothing about the
    /// task, but a later check is compared with them.
    interrupted: Vec<CheckReport>,
    pub(crate) scope: Vec<PathPattern>,
    pub(crate) found: Found,
    /// This holds again if the last run of the agent changes nothing.
    pub(crate) before: Found,
    /// The changes when they were last compared, whatever ran after that. An agent that failed has
    /// none recorded.
    pub(crate) last_diff: Option<DiffSummary>,
    /// The run that the state is from, if every later one was a conversation in which
    /// nothing happened.
    pub(crate) back_in_run: Option<u32>,
    /// What ended the task last, without the runs in which nothing happened.
    pub(crate) stopped: Option<Stopped>,
    /// What happens if the last run changes nothing, and that is not for the gates to say.
    pub(crate) if_unchanged: Option<Trigger>,
    /// The run that the state was from, if the user gave the checks that did not finish there more
    /// time. Those that finished keep their results.
    pub(crate) goes_on_from: Option<u32>,
    /// The limits that the user gave gates that did not finish, the last one for each.
    pub(crate) limits: Vec<GateLimit>,
    config: Option<ConfigRecorded>,
    /// The state of the task, once it has changed.
    state: Option<TaskState>,
    /// Where Nook was about to make the task branch each time, in order.
    pub(crate) starts: Vec<BuiltOn>,
    /// Where the task branch started. `None` if nook has not created it, or was killed before it
    /// recorded that.
    pub(crate) base_commit: Option<String>,
    /// The tasks whose changes `base_commit` has.
    pub(crate) contains: Vec<TaskId>,
    /// Why the first worktree started where it did.
    pub(crate) started_base: Option<StartedBase>,
    /// The commit of it. `base_commit` can be a newer one by now.
    pub(crate) started_at: Option<String>,
    /// The commits that the task started with or may have merged since.
    pub(crate) bases: Bases,
    /// The update that the run brings in, until the branch has it or the run has ended.
    pub(crate) update: Option<Update>,
    /// The merges that Nook made since `base_commit` was recorded. The branch can have one that is
    /// not the recorded commit.
    pub(crate) base_merges: Vec<String>,
    /// What each update since `base_commit` was recorded was built on, in order, also if it
    /// conflicted. The branch can have any of them: the daemon can have been killed right after it
    /// moved the branch, and an agent can solve a conflict in any later run.
    pub(crate) offered: Vec<BuiltOn>,
    last_commit: Option<String>,
    /// Where the branch was after the last step, if that is known. `None` from the moment when a
    /// step begins, because that can commit too.
    pub(crate) left: Option<BranchLeft>,
    /// Where the last agent left the branch. Once a commit is recorded, the branch has nothing new
    /// of that agent.
    pub(crate) agent_left: Option<AgentLeft>,
    /// The `agent_left` before the last run. It holds again if that brings the task back.
    agent_left_before: Option<AgentLeft>,
    /// What the branch has besides the recorded commit. It is forgotten whenever
    /// [`Task::by_hand`](crate::records::task::Task::by_hand) is, so while the task has ended, both
    /// say the same.
    pub(crate) by_hand: Option<ByHand>,
    /// The commits that the run takes over, until they are recorded or the run has ended.
    pub(crate) taken: Option<ByHand>,
    /// What was said first about who made a commit, by its hash.
    pub(crate) made_by: HashMap<String, CommitBy>,
    /// The commits with which a run went on and that a person made, or of which Nook cannot tell
    /// who did. Only those that were there when Git [was asked](crate::run::by_hand::kept) last.
    pub(crate) commits_by_hand: Vec<NewCommit>,
    /// Whether a run went on with newer commits of the base branch that came without a merge commit.
    pub(crate) has_base_commits: bool,
    pub(crate) readiness: Readiness,
    pub(crate) placed: Option<WorktreePrepared>,
    /// The work of an agent can be in the worktree then.
    pub(crate) has_run_here: bool,
    /// The process group of the last run, unless it is known to have ended. A step that nobody
    /// could stop ends its task with an Error, so it is still known then. The ID of one of an
    /// earlier run can be that of another program by now.
    pub(crate) process_group: Option<ProcessGroupStarted>,
    /// This holds again if the last run goes back to where the task was.
    group_before: Option<ProcessGroupStarted>,
    /// What the steps of every run left, in the order in which they ended.
    pub(crate) left_running: Vec<LeftRunning>,
    /// The notes that no person has decided about yet, each with its run, oldest first. A
    /// recheck or a retry does not read them.
    pub(crate) unread_notes: Vec<(u32, AgentNote)>,
    /// The runs whose agent never told Nook anything, as long as no person has decided about
    /// the task since. A later run keeps what such an agent did.
    pub(crate) unheard: Vec<(u32, AgentUnheard)>,
    /// The last run whose agent was told that its time was nearly over, however that run ended, as
    /// long as no agent has said since that everything is done, and no person has decided.
    pub(crate) unfinished: Option<u32>,
    /// Whether the user let the agent do the task again after its pull request was closed. The
    /// result may then go to another one without asking again.
    pub(crate) replaces_closed: bool,
    conversations: Conversations,
    /// The next agent gets this, whatever starts it.
    pub(crate) undelivered: Undelivered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentLeft {
    pub(crate) commit: String,
    /// Whether the branch was read as soon as nothing of the agent ran anymore. If not, others can
    /// have committed before.
    pub(crate) is_certain: bool,
}

/// What was recorded in one run, without the agent and the checks that ended.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the run"
)]
#[derive(Debug, Default)]
pub(crate) struct Run {
    /// The user talks to the agent on a terminal.
    pub(crate) talks: bool,
    /// The agent goes on in its last conversation.
    resumes: bool,
    /// Whether the agent of a new conversation gets everything that the user asked for, because
    /// they said so if the last one is gone.
    or_anew: bool,
    /// True in a conversation about the task, and in a run that Nook began by itself.
    tells_all: bool,
    retried: Option<String>,
    /// Why a new conversation began, if the agent was to go on in one.
    anew_because: Option<String>,
    restarts: u32,
    restarted: Option<String>,
    /// Whether its checks have begun, also if they were interrupted since.
    pub(crate) is_set_up: bool,
    /// A conflict with the base branch, before the gates.
    solves: bool,
    /// Whether Nook does not ask the agent to solve it anymore. That follows from the events alone,
    /// so another daemon does not ask again.
    was_asked_to_solve: bool,
    /// Whether the last changes were taken in since it was asked. What conflicts after that is
    /// another conflict.
    has_solved: bool,
    agent_started: bool,
    tokens: TokensSoFar,
    /// Whether those of the agent that started last are in `tokens`.
    are_tokens_told: bool,
    /// Of the agent that starts or started last in this run, each with the file that it named
    /// last.
    sessions: Vec<SessionReported>,
    /// The agent was told that its time is nearly over.
    end_announced: bool,
    /// The agent said that everything is done.
    done_said: bool,
    /// This is empty until the first check is about to start.
    pub(crate) planned: Vec<PlannedCheck>,
    /// The check that was started and has no result. It stays when the run was cut short, so that
    /// the log still has its name.
    pub(crate) running: Option<String>,
    pub(crate) ref_changes: Vec<RefsChanged>,
}

impl Run {
    /// Each comparison is with the last start of the run, and it can have several. What a later one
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

    fn pass(&self) -> u32 {
        self.restarts + 1
    }

    pub(crate) fn check_step(&self, number: usize) -> String {
        task_log::pass_step(self.pass(), &task_log::check_step(number))
    }

    pub(crate) fn check_logs(&self, run: &Path) -> PathBuf {
        task_log::pass_dir(run, self.pass())
    }

    /// `number` is that of this run.
    fn name_left(&self, number: u32, left: ProcessesLeft) -> LeftRunning {
        // Only a check has a name of its own. One that was interrupted is still the running one
        // when the teardown ends.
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

    /// The results of the interrupted checks do not count.
    fn restart_checks(&mut self, reason: String) {
        self.restarts += 1;
        self.restarted = Some(reason);
        self.planned.clear();
        self.running = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stopped {
    /// The run that the state is from. A decision is about the run before it, and so is the end of
    /// one that changed nothing. But a conversation that was gone stopped its own run.
    pub(crate) run: u32,
    pub(crate) change: StateChanged,
}

/// What the checks and a person found. A retry and a conversation start without any of it, because
/// the agent may change the task.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The run that found it: the last one, but not one in which the agent changed nothing.
    pub(crate) run: u32,
    /// The run of the agent whose work it is about: not a recheck, which has none, and not a
    /// conversation in which nothing happened.
    pub(crate) agent_run: u32,
    pub(crate) commit: Option<String>,
    pub(crate) diff: Option<DiffSummary>,
    pub(crate) risk: Option<Risk>,
    pub(crate) signals: Vec<Signal>,
    pub(crate) decision: Option<Decision>,
}

impl Found {
    fn in_run(run: u32) -> Self {
        Self {
            run,
            agent_run: run,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Readiness {
    /// The worktree may not exist.
    #[default]
    Unprepared,
    Ready,
    /// Dropping the task removed the worktree, and no run has made a new one since.
    Removed,
}

impl EventStore {
    pub(crate) fn history(&self, id: TaskId) -> Result<History, Error> {
        Ok(History::read(self.events(id)?))
    }
}

impl History {
    pub(crate) fn read(events: Vec<RecordedEvent>) -> Self {
        let mut history = Self::new();
        for recorded in events {
            history.take(recorded);
        }
        history
    }

    pub(crate) fn new() -> Self {
        Self {
            runs: vec![Run::default()],
            found: Found::in_run(1),
            before: Found::in_run(1),
            ..Self::default()
        }
    }

    pub(crate) fn take(&mut self, recorded: RecordedEvent) {
        self.as_of = recorded.seq;
        self.apply(recorded.event);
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
                self.started_at = Some(created.base_commit.clone());
                self.base_commit = Some(created.base_commit);
                self.contains = created.contains;
                self.started_base = created.base;
                self.bases.add(created.from_github);
                if self.readiness == Readiness::Removed {
                    self.readiness = Readiness::Unprepared;
                }
            }
            Event::ChangesTaken(built_on) => self.take_changes(built_on),
            Event::UpdatePrepared(update) => self.prepare_update(*update),
            Event::UpdateConflicted(conflict) => self.offer(*conflict),
            Event::WorktreePrepared(placed) => self.placed = Some(placed),
            Event::ProcessGroupStarted(started) => self.start_process(started),
            Event::AgentStarted(_) => self.start_agent(),
            Event::AgentPrompted(prompted) => {
                run.anew_because = prompted.anew_because;
                if let Some(last) = self.agent_runs.last_mut() {
                    if run.anew_because.is_some() {
                        last.begin_anew();
                    }
                    last.agent_prompt = Some(prompted.prompt);
                }
                self.tell();
            }
            Event::ConversationLeft(_) => {
                self.undelivered.begin();
                self.runs
                    .last_mut()
                    .expect("there is a run")
                    .sessions
                    .clear();
                // The next agent can wait for days, such as for its project.
                self.process_group = None;
            }
            Event::AgentExtended(added) => self.in_last_run(|last| last.added = added),
            Event::AccountTaken(taken) => self.in_last_run(|last| last.account = taken.account),
            Event::NoteLeft(note) => self.take_note(number, note),
            Event::OperationRefused(refused) => {
                if let Some(last) = self.agent_runs.last_mut() {
                    last.operations.add_refused(refused);
                }
            }
            Event::SessionReported(reported) => self.take_session(reported),
            Event::TokensUsed(used) => self.take_tokens(used.tokens),
            Event::AgentUnheard(unheard) => self.add_unheard(unheard),
            Event::EndAnnounced(_) => run.end_announced = true,
            Event::DoneSaid(_) => run.done_said = true,
            Event::IssueOpened(opened) => self.take_opened_issue(opened),
            Event::IssueUpdated(issue) => self.ask_first(Some(issue.text()), AskedBy::Issue),
            Event::PromptChanged(changed) => self.ask_first(changed.prompt, AskedBy::User),
            Event::PromptAdded(added) => self.ask_more(number, added.prompt),
            Event::Rescheduled(changed) => self.change_agent(changed.agent),
            Event::RefsChanged(changed) => run.ref_changes.push(changed),
            Event::CommitRecorded(recorded) => self.record_commit(recorded.commit),
            Event::BranchLeft(left) => self.leave_branch(left),
            Event::CommitsFound(found) => self.find_commits(found),
            Event::CommitsTaken(taken) => self.take_commits(*taken),
            Event::DiffSummaryRecorded(summary) => self.record_diff(summary),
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
            Event::CheckWaiting(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::MergeHeld(_)
            | Event::MergeStarted(_)
            | Event::MergeFailed(_)
            | Event::IssueChanged(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_)
            | Event::StartFailed(_)
            | Event::ResumeDeclined(_) => {}
        }
    }

    /// The branch is compared with this commit: the last one, or else the one at which the branch
    /// started.
    pub(crate) fn recorded_commit(&self) -> Option<&str> {
        { self.last_commit.as_deref() }.or(self.base_commit.as_deref())
    }

    /// While the task is Running, its agent has just ended. Later, nobody read it in time: Nook
    /// lost sight of the step.
    pub(crate) fn leave_branch(&mut self, left: BranchLeft) {
        let is_running = self.state == Some(TaskState::Running);
        if self.agent_started() && (is_running || self.found.commit.is_none()) {
            self.agent_left = Some(AgentLeft {
                commit: left.commit.clone(),
                is_certain: is_running && left.is_quiet,
            });
        }
        self.left = Some(left);
        self.go_on_with_commits();
    }

    fn record_commit(&mut self, commit: String) {
        self.agent_left = None;
        self.last_commit = Some(commit.clone());
        self.found.commit = Some(commit);
        self.taken = None;
    }

    fn take_commits(&mut self, taken: ByHand) {
        self.found.decision = None;
        self.taken = Some(taken.clone());
        self.note_makers(&taken);
        self.by_hand = Some(taken);
    }

    fn find_commits(&mut self, found: CommitsFound) {
        if let Some(by_hand) = found.by_hand.as_deref().filter(|_| !found.without_base) {
            self.note_makers(by_hand);
        }
        self.commits_by_hand = found.kept;
        self.by_hand = found.by_hand.map(|it| *it);
    }

    /// What was said first about a commit stays.
    fn note_makers(&mut self, found: &ByHand) {
        for commit in &found.commits {
            let hash = commit.line.hash.clone();
            self.made_by.entry(hash).or_insert(commit.by);
        }
    }

    /// What the branch has must be found anew. A run whose agent or gates begin or go on has those
    /// commits from now on.
    fn go_on_with_commits(&mut self) {
        let found = self.by_hand.take();
        let Some(found) = found.filter(|_| self.state.is_some_and(works)) else {
            return;
        };
        self.has_base_commits |= found.from_base;
        // From now on, the maker can also have been the agent.
        self.note_makers(&found);
        for commit in found.commits {
            let is_same = |known: &NewCommit| known.line.hash == commit.line.hash;
            if commit.by != CommitBy::Agent && !self.commits_by_hand.iter().any(is_same) {
                self.commits_by_hand.push(commit);
            }
        }
    }

    fn take_opened_issue(&mut self, opened: IssueOpened) {
        let mut reports = self.agent_runs.iter_mut();
        if let Some(report) = reports.find(|report| report.run == opened.run) {
            report.issue = Some(opened.issue);
        }
    }

    fn in_last_run(&mut self, change: impl FnOnce(&mut AgentReport)) {
        if let Some(last) = self.agent_runs.last_mut() {
            change(last);
        }
    }

    fn start_agent(&mut self) {
        let run = self.runs.last_mut().expect("there is a run");
        run.agent_started = true;
        run.are_tokens_told = false;
        run.tokens.start();
        let tokens = run.tokens.sum();
        self.in_last_run(|last| last.tokens = tokens);
        self.undelivered.start();
    }

    fn take_tokens(&mut self, used: Tokens) {
        let run = self.runs.last_mut().expect("there is a run");
        run.are_tokens_told = true;
        run.tokens.add(used);
        let tokens = run.tokens.sum();
        self.in_last_run(|last| last.tokens = tokens);
    }

    /// The conversations of the agent that started last in the last run, if nobody has recorded
    /// what it used.
    pub(crate) fn to_count(&self) -> Option<&[SessionReported]> {
        let run = self.runs.last()?;
        (run.agent_started && !run.are_tokens_told).then_some(&run.sessions)
    }

    /// `None` if nook does not know it.
    pub(crate) fn kind_of_agent(&self) -> Option<Kind> {
        agent_in(self.config.as_ref(), self.agent()?)?.kind
    }

    fn start_process(&mut self, started: ProcessGroupStarted) {
        // The teardown of a task that has ended is no step of a run.
        if self.state.is_none_or(TaskState::is_active) {
            self.left = None;
        }
        self.process_group = Some(started);
    }

    pub(crate) fn expected(&self) -> Expected {
        let offered = self.offered.iter().map(|built_on| &built_on.start);
        let merges = offered.chain(self.bases.named());
        Expected {
            merges: merges.cloned().collect(),
        }
    }

    /// The last note of a run counts.
    fn take_note(&mut self, number: u32, note: AgentNote) {
        self.unread_notes.retain(|(run, _)| *run != number);
        self.unread_notes.push((number, note.clone()));
        if let Some(last) = self.agent_runs.last_mut() {
            last.note = Some(note);
        }
    }

    fn add_left(&mut self, number: u32, left: ProcessesLeft) {
        let run = self.runs.last().expect("there is a run");
        run.name_left(number, left).add_to(&mut self.left_running);
    }

    fn prepare_update(&mut self, update: Update) {
        if update.base.is_some() {
            self.base_merges.push(update.merged.clone());
        }
        self.offered.push(update.built_on.clone());
        self.update = Some(update);
    }

    fn offer(&mut self, conflict: UpdateConflict) {
        if conflict.is_before_gates() {
            // Something else was taken in right before, or the merge is there and not solved.
            self.runs.last_mut().expect("there is a run").has_solved = false;
        }
        if conflict.is_merged() {
            return;
        }
        let built_on = conflict.built_on;
        // After a squash, the start is a commit of Nook on top of that of the base branch. A person
        // merges the latter.
        let on_github = { built_on.from_github.clone() }.filter(|_| conflict.base.is_some());
        if let Some(start) = on_github.filter(|start| *start != built_on.start) {
            let of = built_on.clone();
            self.offered.push(BuiltOn { start, ..of });
        }
        self.offered.push(built_on);
    }

    fn take_changes(&mut self, built_on: BuiltOn) {
        self.base_commit = Some(built_on.start);
        self.contains = built_on.of.iter().map(|of| of.task).collect();
        self.bases.add(built_on.from_github);
        self.update = None;
        self.base_merges.clear();
        self.offered.clear();
        self.runs.last_mut().expect("there is a run").has_solved = true;
    }

    fn take_created(&mut self, created: TaskCreated) {
        let purpose = Purpose::of_first(&created);
        self.scope = created.scope;
        let run = self.run();
        let report = |agent| AgentReport {
            purpose,
            ..AgentReport::new(run, agent, None)
        };
        self.agent_runs.extend(created.agent.map(report));
        // The user can have added something to the text of the issue.
        let by = if created.prompt == created.issue.as_ref().map(Issue::text) {
            AskedBy::Issue
        } else {
            AskedBy::User
        };
        self.ask_first(created.prompt, by);
    }

    /// Replaces what the task was asked before. It has not started.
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

    /// The run `number` asks for it if that has not started yet, or else the next one. It is no
    /// other part if it is only the last one again, so that an agent that begins anew is not told
    /// the same twice.
    fn ask_more(&mut self, number: u32, prompt: String) {
        self.undelivered.add(&prompt, self.as_of);
        self.last_asked = Some(prompt.clone());
        if self.asked.last().is_some_and(|last| last.text == prompt) {
            return;
        }
        let has_run = self.state.is_some_and(TaskState::is_pending);
        self.asked.push(AskedPart {
            text: prompt,
            by: AskedBy::User,
            run: has_run.then_some(number),
        });
    }

    fn change_state(&mut self, mut change: StateChanged) {
        self.stops += u32::from(change.is_stop());
        if change.starts_run() {
            self.start_run(&change);
        }
        if (change.from, change.to) == (TaskState::Verifying, TaskState::Verifying) {
            self.restart_checks(change.reason.clone());
        }
        self.state = Some(change.to);
        if change.goes_back() {
            // The run did nothing with them.
            self.by_hand = None;
        }
        self.go_on_with_commits();
        if change.to != TaskState::Error {
            // The steps from here on record their own groups.
            self.process_group = None;
        }
        if change.to == TaskState::Running {
            self.find_source();
            self.conversations.begin(self.resumes());
            self.undelivered.begin();
        }
        let run = self.runs.last_mut().expect("there is a run");
        run.tokens.change_state(&change);
        let tokens = run.tokens.sum();
        self.in_last_run(|last| last.tokens = tokens);
        if change.from == TaskState::Running {
            // However it ended: the next run has to know it.
            self.unfinished = self.unfinished_by_now();
            // The conversation in which it got something does not go on, or never did: Nook takes a
            // run that it began by itself back only before the agent starts.
            let goes_on = self.resumes() && !self.is_by_nook();
            let is_lost = change.conversation_gone || (change.back_from.is_some() && !goes_on);
            let in_doubt = change.agent_in_doubt && !self.is_often_silent();
            let is_unused = change.unused.is_some();
            if !is_lost && !in_doubt && !is_unused && !self.was_deaf(change.to) {
                self.undelivered.deliver();
            } else {
                self.undelivered.begin();
            }
        }
        let run = self.run();
        if change.back_from.is_some() {
            // The agent of this run did nothing.
            self.unheard.retain(|(unheard, _)| *unheard != run);
            self.back_in_run = Some(self.stopped_in());
        }
        // The checks can run all the same.
        let is_checked_anyway = change.unused.is_some() && change.to == TaskState::Verifying;
        // Before Running, the run had begun none.
        if change.from == TaskState::Running && (change.back_from.is_some() || is_checked_anyway) {
            self.conversations.go_back();
        }
        if is_checked_anyway {
            self.found.agent_run = self.before.agent_run;
        }
        let changed_nothing = change.goes_back() && !change.conversation_gone;
        let stopped_in = if change.from.is_finished() || changed_nothing {
            self.stopped_in()
        } else {
            run
        };
        if change.goes_back() {
            self.found = std::mem::take(&mut self.before);
            self.process_group = self.group_before.take();
            self.agent_left = self.agent_left_before.take();
        } else if change.to.is_finished() && !change.from.is_finished() {
            // Only the run that it started brings it in.
            self.update = None;
            self.taken = None;
        }
        if change.decision.is_some() {
            self.found.decision.clone_from(&change.decision);
            // A task that goes back has an earlier decision again. Whoever made that did not know what
            // came after it.
            if change.back_from.is_none() {
                self.unread_notes.clear();
                self.unheard.clear();
                self.unfinished = None;
            }
        }
        for limit in &change.more_time {
            self.limits.retain(|earlier| earlier.name != limit.name);
            self.limits.push(limit.clone());
        }
        self.has_run_here |= change.to == TaskState::Running;
        // A worktree stays ready if its setup fails when it runs again.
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
            let run = stopped_in;
            self.stopped = Some(Stopped { run, change });
        }
    }

    pub(crate) fn stopped_in(&self) -> u32 {
        self.stopped.as_ref().map_or(1, |stopped| stopped.run)
    }

    pub(crate) fn rejection(&self) -> Option<&Decision> {
        let decision = self.stopped.as_ref()?.change.decision.as_ref();
        decision.filter(|decision| matches!(decision.verdict, Verdict::Rejected { .. }))
    }

    /// The checks run on the same commit. What the interrupted ones found does not count, but the
    /// new ones are compared with them.
    ///
    /// Only the last one that ended is left out if a signal killed it. What stopped the daemon,
    /// such as the shutdown of the machine, can have sent that signal.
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
        // Neither does what the run before found.
        self.goes_on_from = None;
        self.found.risk = None;
        self.found.signals.clear();
        let run = self.runs.last_mut().expect("there is a run");
        run.restart_checks(reason);
    }

    pub(crate) fn agent_started(&self) -> bool {
        self.runs.last().is_some_and(|run| run.agent_started)
    }

    /// Nothing else ran for the task yet.
    pub(crate) fn was_left_by_setup(&self, commit: &str) -> bool {
        let left = self.left.as_ref();
        let is_quiet = left.is_some_and(|left| left.is_quiet && left.commit == commit);
        is_quiet && !self.runs.iter().any(|run| run.agent_started)
    }

    /// A conflict with the base branch, before the gates.
    pub(crate) fn solves(&self) -> bool {
        self.runs.last().is_some_and(|run| run.solves)
    }

    /// What [`unfinished`](Self::unfinished) is once the agent has ended, in any way. An agent that
    /// solves a conflict does nothing else, and whether it did shows without its words.
    pub(crate) fn unfinished_by_now(&self) -> Option<u32> {
        let run = self.runs.last().filter(|run| !run.solves);
        match run {
            Some(run) if run.done_said => None,
            Some(run) if run.end_announced => Some(self.run()),
            _ => self.unfinished,
        }
    }

    /// Whether the agent is to say if everything is done. It is asked that either before it starts
    /// or when it is told that its time is nearly over.
    pub(crate) fn asks_whether_done(&self) -> bool {
        !self.solves() && self.unfinished_by_now().is_some()
    }

    /// Whether it did so already in the last run, or in the one with which that goes on by itself,
    /// if that did not solve the conflict.
    pub(crate) fn was_asked_to_solve(&self) -> bool {
        self.runs.last().is_some_and(|run| run.was_asked_to_solve)
    }

    /// The run is the one that the task stopped in.
    fn has_asked_in_vain(&self) -> bool {
        let stopped = usize::try_from(self.stopped_in()).ok();
        let run = stopped.and_then(|run| self.runs.get(run.checked_sub(1)?));
        run.is_some_and(|run| run.was_asked_to_solve && !run.has_solved)
    }

    fn is_by_nook(&self) -> bool {
        self.runs.last().is_some_and(|run| run.retried.is_some())
    }

    pub(crate) fn restarts(&self) -> u32 {
        self.runs.last().map_or(0, |run| run.restarts)
    }

    /// Why Nook began the run, its conversation, and then its checks again by itself.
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

    pub(crate) fn earlier_checks(&self) -> EarlierChecks<'_> {
        EarlierChecks {
            counted: &self.checks,
            interrupted: &self.interrupted,
        }
    }

    /// `logs` is the log directory of the task.
    pub(crate) fn check_logs(&self, logs: &Path) -> PathBuf {
        let run = self.runs.last().expect("there is a run");
        run.check_logs(&task_log::run_dir(logs, self.run()))
    }

    fn record_diff(&mut self, diff: DiffSummary) {
        self.last_diff = Some(diff.clone());
        self.found.diff = Some(diff);
    }

    fn start_run(&mut self, change: &StateChanged) {
        self.back_in_run = None;
        self.group_before = self.process_group.take();
        self.agent_left_before.clone_from(&self.agent_left);
        self.if_unchanged = if_unchanged(change);
        self.goes_on_from = (!change.more_time.is_empty()).then_some(self.found.run);
        let retried = { self.stopped.as_ref() }.filter(|_| change.is_by_nook());
        let how = if change.resumes { "resumed" } else { "retried" };
        // It says why the conversation that was to go on after a limit cannot.
        let says_all = change.limit_step.is_some() && !change.resumes;
        self.runs.push(Run {
            solves: change.asks_to_solve(),
            was_asked_to_solve: change.asks_to_solve()
                || (change.is_by_nook() && self.has_asked_in_vain()),
            retried: retried.map(|stop| {
                if says_all {
                    change.reason.clone()
                } else {
                    let after = &stop.change.reason;
                    format!("nook {how} the task by itself after: {after}")
                }
            }),
            talks: change.interactive().unwrap_or(self.talks()),
            resumes: change.resumes,
            or_anew: change.or_anew,
            tells_all: change.starts_conversation() || change.is_by_nook(),
            ..Run::default()
        });
        let run = self.run();
        // The agent of every other run can change everything.
        if change.to != TaskState::Verifying {
            self.before = std::mem::replace(&mut self.found, Found::in_run(run));
        }
        if let Some(retry) = change.retry.clone() {
            self.replaces_closed |= retry.fix.contains(&Fault::Closed);
            let report = AgentReport {
                purpose: Purpose::of(change),
                resumed: change.resumes,
                fix: retry.fix,
                ..AgentReport::new(run, retry.agent, retry.prompt)
            };
            // A conversation has the last prompt again.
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
            // What was added is for this run, unless its agent is not told.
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

    /// Of the last run that has recorded its settings.
    pub(crate) fn settings_from(&self) -> Option<&SettingsFrom> {
        self.config.as_ref()?.settings_from.as_ref()
    }

    fn take_config(&mut self, config: ConfigRecorded) {
        self.config = Some(config);
        // A conversation starts before its settings are recorded. Those of checks that begin again
        // say nothing about the agent before.
        if self.state == Some(TaskState::Running) {
            self.find_source();
        }
    }

    /// Whether the agent that starts now tells Nook what it does, and whether it has an account. A
    /// recheck has no agent.
    fn find_source(&mut self) {
        let run = self.run();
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
    }

    /// Whether the agent is told every prompt that no agent got yet, by [`Self::prompt`], the
    /// opening of its conversation, or the text of a fix.
    fn has_all(&self) -> bool {
        let (Some(run), Some(last)) = (self.runs.last(), self.agent_runs.last()) else {
            return false;
        };
        let has_more = last.asked().is_some() && last.asked() != self.first_prompt();
        let is_anew = run.or_anew && last.prompt.is_some();
        self.fixes() || run.resumes || run.tells_all || is_anew || has_more
    }

    pub(crate) fn fixes(&self) -> bool {
        { self.agent_runs.last() }.is_some_and(|last| !last.fix.is_empty())
    }

    /// Notes which of the prompts that no agent got yet are told now.
    fn tell(&mut self) {
        let has_all = self.has_all();
        let asked = self.agent_runs.last().and_then(AgentReport::asked);
        self.undelivered
            .tell(|prompt| has_all || asked == Some(prompt));
    }

    /// Whether the agent of the last run, which left Running for `to`, probably never began. The
    /// gates run after one that was to solve a conflict in any case, so they say nothing about
    /// that.
    fn was_deaf(&self, to: TaskState) -> bool {
        let run = self.run();
        let last = { self.unheard.last() }.filter(|(unheard, _)| *unheard == run);
        (to != TaskState::Verifying || self.solves())
            && last.is_some_and(|(_, unheard)| unheard.advice.is_none())
    }

    /// Whether the agent can work without a word to Nook, for a usual reason.
    fn is_often_silent(&self) -> bool {
        let agent = { self.agent() }.and_then(|name| agent_in(self.config.as_ref(), name));
        let hook = agent.and_then(|agent| agent.kind?.hook());
        hook.is_some_and(|hook| hook.is_often_silent)
    }

    fn take_session(&mut self, reported: SessionReported) {
        let sessions = &mut self.runs.last_mut().expect("there is a run").sessions;
        match { sessions.iter_mut() }.find(|known| known.session == reported.session) {
            Some(known) => *known = reported.clone(),
            None => sessions.push(reported.clone()),
        }
        if let Some(last) = self.agent_runs.last_mut() {
            last.session = Some(reported.session.clone());
            let agent = agent_in(self.config.as_ref(), &last.agent);
            let kind = agent.and_then(|agent| agent.kind);
            let account = last.account.clone();
            self.conversations
                .report(last.agent.clone(), kind, account, reported);
        }
    }

    pub(crate) fn account(&self) -> Option<&AccountUsed> {
        self.agent_runs.last()?.account.as_ref()
    }

    /// The conversation of the last run whose agent started, if its ID is known. It is an earlier
    /// one if nothing happened in the last.
    pub(crate) fn conversation(&self) -> Option<&Conversation> {
        self.conversations.last()
    }

    /// `None` if the last run does not go on in a conversation.
    pub(crate) fn goes_on_in(&self) -> Option<&Conversation> {
        self.conversation().filter(|_| self.resumes())
    }

    pub(crate) fn resumes(&self) -> bool {
        self.runs.last().is_some_and(|run| run.resumes)
    }

    /// The run that waits is the last one of an agent, because no recheck waits. Another agent does
    /// not know the conversation, so it begins a new one.
    fn change_agent(&mut self, agent: Option<String>) {
        let Some(agent) = agent else {
            return;
        };
        let knows = self.goes_on_in().is_some_and(|it| it.agent == agent);
        if let (Some(run), Some(last)) = (self.runs.last_mut(), self.agent_runs.last_mut()) {
            run.resumes = knows;
            last.resumed = knows;
            if !knows && last.purpose == Purpose::Resume {
                last.purpose = Purpose::Retry;
            }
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
        // The log is in the run in which the check ran.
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

    pub(crate) fn run(&self) -> u32 {
        u32::try_from(self.runs.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn talks(&self) -> bool {
        self.runs.last().is_some_and(|run| run.talks)
    }

    /// The state that the task goes back to if nothing happens in the conversation. `None` in the
    /// first run, and if the user resumed a Passed task: that one is Passed again only after its
    /// gates or by a person.
    pub(crate) fn if_untouched(&self) -> Option<StateChanged> {
        let stopped = self.stopped.clone()?.change;
        (!self.resumes() || stopped.to != TaskState::Passed).then_some(stopped)
    }

    /// A retry runs as the task was created, also after a conversation.
    pub(crate) fn was_created_to_talk(&self) -> bool {
        self.runs[0].talks
    }

    pub(crate) fn first_prompt(&self) -> Option<&str> {
        self.agent_runs.first()?.prompt.as_deref()
    }

    /// This can be the first prompt again.
    pub(crate) fn last_asked(&self) -> Option<&str> {
        self.last_asked.as_deref()
    }

    /// `None` if the user is to be asked, who is there if they talk to the agent.
    pub(crate) fn prompt_if_gone(&self) -> Option<String> {
        { self.runs.last() }.filter(|run| run.or_anew && !run.talks)?;
        let now = self.agent_runs.last()?.prompt.as_deref();
        let now = now.or(self.last_asked())?;
        Some(Requests::of(&self.asked).whole(now))
    }

    /// What the user confirmed for a fix, or else what they wrote for the run, after what they had
    /// asked for before.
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

    pub(crate) fn agent(&self) -> Option<&str> {
        self.agent_runs.last().map(|run| run.agent.as_str())
    }

    pub(crate) fn worktree(&self) -> Option<&Worktree> {
        self.config.as_ref().map(|config| &config.worktree)
    }

    /// The rules are as they were recorded when the last run started.
    pub(crate) fn forbidden(&self) -> Rules {
        let config = self.config.as_ref();
        config.map_or_default(|config| config.forbid.clone())
    }

    pub(crate) fn ran_with_auto(&self) -> bool {
        { self.config.as_ref() }.is_some_and(|config| config.auto_pull_request)
    }
}

fn agent_in<'a>(config: Option<&'a ConfigRecorded>, name: &str) -> Option<&'a Agent> {
    config?.agents.iter().find(|agent| agent.name == name)
}

fn works(state: TaskState) -> bool {
    matches!(state, TaskState::Running | TaskState::Verifying)
}

/// A resumed task needs a new verdict, also if it had passed.
fn if_unchanged(change: &StateChanged) -> Option<Trigger> {
    let is_fix = { change.retry.as_ref() }.is_some_and(|retry| !retry.fix.is_empty());
    match change.from {
        TaskState::Passed if !change.resumes => Some(Trigger::NothingChanged),
        TaskState::Failed if is_fix => Some(Trigger::NothingFixed),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
