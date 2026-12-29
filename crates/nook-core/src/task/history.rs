//! What happened to one task in its runs.
//!
//! A [`Task`](crate::task::Task) is what a list of tasks shows. The rest of what the events
//! of a task say is here: its details, what another run starts from, and what a change is
//! compared with. This is the only place that takes it out of the events.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use nook_shell::Rules;

use crate::Error;
use crate::bases::Bases;
use crate::by_hand::{ByHand, CommitBy, NewCommit};
use crate::check::EarlierChecks;
use crate::config::{Agent, Worktree};
use crate::during::{self, GatesDuring};
use crate::earlier::event::UpdateConflict;
use crate::event::{
    AccountUsed, AgentNote, AgentUnheard, BranchLeft, BuiltOn, CheckResult, ChecksNotRunAgain,
    CommitsFound, ConfigRecorded, Decision, DiffSummary, Event, IssueOpened, LeadActed,
    PlannedCheck, ProcessGroupStarted, ProcessesLeft, RecordedEvent, RefChange, RefsChanged,
    Replanned, RetryTakenOver, Risk, SessionReported, Signal, StateChanged, TakenConversation,
    TaskCreated, Update, Verdict, WorktreePrepared,
};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::pull_request::{CiRerun, PullRequestStatus, RuleReport};
use crate::reach::{RepoChanged, RepoGiven};
use crate::requests::{AskedBy, AskedPart, Requests};
use crate::resume::undelivered::Undelivered;
use crate::resume::{Conversation, Conversations};
use crate::status::{AgentReport, CheckReport, LeftRunning, OperationsSource};
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};
use crate::task_git::sparse::staged::Expected;
use crate::task_log;
use crate::transition::Trigger;

/// The most runs that begin by themselves to take over a commit if all of them end before its gates.
const MOST_WITHOUT_GATES: u32 = 3;

/// What was recorded about the runs of a task, up to the one that its events end in.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own"
)]
#[derive(Debug, Default)]
pub(crate) struct History {
    /// The last event of the task that is in it.
    pub(crate) as_of: u64,
    /// Every run, in order.
    pub(crate) runs: Vec<Run>,
    /// How many times the task stopped, as its [timeline](crate::timeline) counts it.
    pub(crate) stops: u32,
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
    /// The changes of the task when they were last compared, whatever ran after that. An agent that
    /// failed has none recorded, and those from before are still there.
    pub(crate) last_diff: Option<DiffSummary>,
    /// The run that the state is from, if every later one was a conversation in which
    /// nothing happened.
    pub(crate) back_in_run: Option<u32>,
    /// What ended the task last, without the runs in which nothing happened.
    pub(crate) stopped: Option<Stopped>,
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
    /// The update with newer changes of earlier tasks, or of the base branch, that the run brings in,
    /// until the branch has it or the run has ended.
    pub(crate) update: Option<Update>,
    /// The merges with the base branch that Nook made since `base_commit` was recorded. The branch
    /// can have one that is not the recorded commit, and nobody else made it.
    pub(crate) base_merges: Vec<String>,
    /// What the branch was to be built on after each update since `base_commit` was recorded, in
    /// order, also if the update conflicted. The branch can have any of them: the daemon can have
    /// been killed right after it moved the branch, and an agent can solve a conflict in any
    /// later run.
    pub(crate) offered: Vec<BuiltOn>,
    /// The commit that was recorded last, in any run.
    last_commit: Option<String>,
    /// Where the branch was when the last step of a run was over, if that is known. `None` from the
    /// moment when a step begins, because that can commit too.
    pub(crate) left: Option<BranchLeft>,
    /// Where the last agent left the branch, until a commit is recorded: from then on, the branch
    /// has nothing new of that agent.
    pub(crate) agent_left: Option<AgentLeft>,
    /// What it was before the last run. It holds again if that brings the task back to where it was.
    agent_left_before: Option<AgentLeft>,
    /// What the branch has besides the recorded commit, as it was found last. It is forgotten
    /// whenever [`Task::by_hand`](crate::task::Task::by_hand) is, so while the task has ended, both
    /// say the same.
    pub(crate) by_hand: Option<ByHand>,
    /// The commits that the run takes over, until they are recorded or the run has ended.
    pub(crate) taken: Option<ByHand>,
    /// The commits that were recorded, and those for which only a person begins another run, see
    /// [`Self::end_take_over`] and [`Self::leave_to_person`]. A push of one of them starts no gates.
    pub(crate) had_gates: HashSet<String>,
    /// Whether the last change was a decision of a person while [the branch could not be
    /// read](StateChanged::branch_unread), and nothing was found there since.
    branch_unread: bool,
    /// How many runs that took over a commit ended before they recorded it.
    without_gates: HashMap<String, u32>,
    /// What was said first about who made a commit, by its hash.
    pub(crate) made_by: HashMap<String, CommitBy>,
    /// The commits with which a run went on and that a person made, or of which Nook cannot tell
    /// who did, in the order in which they were found. Only those that the branch or the recorded
    /// commit had when Git [was asked](crate::by_hand::kept) last.
    pub(crate) commits_by_hand: Vec<NewCommit>,
    /// Whether a run went on with newer commits of the base branch that came without a merge commit.
    pub(crate) has_base_commits: bool,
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
    /// The clones of other projects that changed while an agent could read them, or of which that
    /// is not known, each with its run, as long as no person has decided about the task since. A
    /// recheck, an update, or a conversation is no decision, and neither is the earlier one that a
    /// task has again when it goes back.
    pub(crate) others_changed: Vec<(u32, RepoChanged)>,
    /// Those that the last agent could read and that were not compared since.
    pub(crate) uncompared: Vec<RepoGiven>,
    /// Whether the user let the agent do the task again after its last pull request, which
    /// was closed. The result may then go to another one without asking again.
    pub(crate) replaces_closed: bool,
    /// Each time that somebody had the checks of the pull request run again, oldest first.
    pub(crate) ci_reruns: Vec<CiRerun>,
    /// What the rules did about a closed pull request, oldest first.
    pub(crate) closing_rules: Vec<RuleReport>,
    /// How many steps leads have taken for the task by themselves. Nothing sets this back.
    pub(crate) steps_of_leads: usize,
    /// What a lead found out about the task before it left it to the person, until its state changes, or
    /// what is wrong with its pull request.
    pub(crate) left_by_lead: Option<LeadActed>,
    /// See [`PullRequestStatus::what_is_wrong`].
    wrong_on_github: Vec<String>,
    conversations: Conversations,
    /// What the user wrote that no agent got yet. The next one gets it, whatever starts it.
    pub(crate) undelivered: Undelivered,
}

/// Where an agent left the branch of its task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentLeft {
    pub(crate) commit: String,
    /// Whether that was read as soon as the agent was over and nothing of it ran anymore. If not,
    /// others can have committed before.
    pub(crate) is_certain: bool,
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
    /// Whether the user is asked if the conversation is gone by the time the agent starts, although
    /// Nook had begun the run by itself.
    asks_if_gone: bool,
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
    /// Whether it began by taking over commits that were all by a person, when nothing of an earlier
    /// run ran anymore. It has only gates.
    checks_a_person: bool,
    /// Whether its checks have begun, also if they were interrupted since. Its setup is over then.
    pub(crate) is_set_up: bool,
    /// Whether Nook asked its agent to solve a conflict with the base branch before the gates.
    solves: bool,
    /// Whether Nook does not ask that anymore: this run is the one for it, or it goes on by itself with
    /// one that had it. That follows from the events alone, so another daemon does not ask again.
    was_asked_to_solve: bool,
    /// Whether the last changes of the base branch or of earlier tasks were taken in since then. What
    /// conflicts after that is another conflict.
    has_solved: bool,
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

/// What ended a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stopped {
    /// The run that the state is from since. A decision is about the run before it, and so is the
    /// end of one that changed nothing. But a conversation that was gone stopped its own run.
    pub(crate) run: u32,
    pub(crate) change: StateChanged,
}

/// What the checks and a person found about the changes of a task. A retry and a
/// conversation start without any of it, because the agent may change them.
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
    /// Before anything is found about what the agent of the run `run` did.
    fn in_run(run: u32) -> Self {
        Self {
            run,
            agent_run: run,
            ..Self::default()
        }
    }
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
        let mut history = Self::new();
        for recorded in events {
            history.take(recorded);
        }
        history
    }

    /// What is known before the first event of a task.
    pub(crate) fn new() -> Self {
        Self {
            runs: vec![Run::default()],
            found: Found::in_run(1),
            before: Found::in_run(1),
            ..Self::default()
        }
    }

    /// Takes in the next event of the task.
    pub(crate) fn take(&mut self, recorded: RecordedEvent) {
        self.as_of = recorded.seq;
        if let Event::ChecksRunAgain(asked) = &recorded.event {
            self.ci_reruns.push(CiRerun {
                asked: asked.clone(),
                asked_at: recorded.recorded_at,
                refused: None,
            });
        }
        self.closing_rules.extend(RuleReport::of(&recorded));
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
                self.base_commit = Some(created.base_commit);
                self.contains = created.contains;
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
            Event::ReposCompared(compared) => self.take_compared(compared.changed),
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
            Event::IssueOpened(opened) => self.take_opened_issue(opened),
            Event::IssueUpdated(issue) => self.ask_first(Some(issue.text()), AskedBy::Issue),
            Event::Replanned(replanned) => self.replan(*replanned),
            Event::PromptChanged(changed) => self.ask_first(changed.prompt, AskedBy::User),
            Event::PromptAdded(added) => self.ask_more(number, added.prompt),
            Event::Rescheduled(changed) => self.change_agent(changed.agent),
            Event::RetryTakenOver(taken) => self.take_over(taken),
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
            Event::PullRequestObserved(status) => self.observe(*status),
            Event::ChecksNotRunAgain(refused) => self.refuse_rerun(refused),
            Event::LeadActed(acted) if acted.step.is_some() => self.steps_of_leads += 1,
            Event::LeadActed(left) => self.left_by_lead = Some(*left),
            // `read` takes the first two in, with their times.
            Event::ChecksRunAgain(_)
            | Event::NotDropped(_)
            | Event::CheckWaiting(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::IssueChanged(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_)
            | Event::TaskTakenIn(_)
            | Event::StartFailed(_)
            | Event::ResumeDeclined(_)
            | Event::RetriesAllowed(_) => {}
        }
    }

    /// The commit with which the branch is compared: the one that was recorded last, or else the one
    /// at which the branch started.
    pub(crate) fn recorded_commit(&self) -> Option<&str> {
        { self.last_commit.as_deref() }.or(self.base_commit.as_deref())
    }

    /// Takes in where the branch was `left`. While the task is Running, its agent has just ended.
    /// Later, nobody read it in time: Nook lost sight of the step.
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
        self.had_gates.insert(commit.clone());
        self.last_commit = Some(commit.clone());
        self.found.commit = Some(commit);
        self.taken = None;
    }

    fn take_commits(&mut self, taken: ByHand) {
        // It was about other changes.
        self.found.decision = None;
        self.taken = Some(taken.clone());
        self.note_makers(&taken);
        self.by_hand = Some(taken);
    }

    /// The run has ended. If it still takes a commit over, that had no gate. What stopped the run can
    /// be over soon, so a push of the commit may start another one, unless that `is_left_to_person` or
    /// too many ended like this.
    fn end_take_over(&mut self, is_left_to_person: bool) {
        let Some(taken) = self.taken.take() else {
            return;
        };
        let runs = self.without_gates.entry(taken.commit.clone()).or_default();
        *runs += 1;
        if *runs == MOST_WITHOUT_GATES || is_left_to_person {
            self.had_gates.insert(taken.commit);
        }
    }

    /// If a person makes this `change` of a task that has ended, such as a rejection or the start of
    /// an agent, they decide about it later than about the push of a commit that was found before. So
    /// only they begin the gates of that commit.
    fn leave_to_person(&mut self, change: &StateChanged) {
        // A run that takes the commit over is no decision against it.
        let decides = change.from.is_finished() && self.taken.is_none() && !change.is_by_nook();
        if let Some(found) = self.by_hand.as_ref().filter(|_| decides) {
            self.had_gates.insert(found.commit.clone());
        }
        self.branch_unread = change.branch_unread;
    }

    /// Takes in what the branch has besides the recorded commit.
    fn find_commits(&mut self, found: CommitsFound) {
        if let Some(by_hand) = found.by_hand.as_deref().filter(|_| !found.without_base) {
            self.note_makers(by_hand);
        }
        self.commits_by_hand = found.kept;
        self.by_hand = found.by_hand.map(|it| *it);
        if let Some(found) = self.by_hand.as_ref().filter(|_| self.branch_unread) {
            // It can have been there when the person decided.
            self.had_gates.insert(found.commit.clone());
            self.branch_unread = false;
        }
    }

    /// Takes in who made the commits that were `found`. What was said first stays.
    fn note_makers(&mut self, found: &ByHand) {
        for commit in &found.commits {
            let hash = commit.line.hash.clone();
            self.made_by.entry(hash).or_insert(commit.by);
        }
    }

    /// Forgets what the branch has, because that has to be found anew. A run whose agent or gates
    /// begin or go on has those commits from now on.
    fn go_on_with_commits(&mut self) {
        let found = self.by_hand.take();
        let Some(found) = found.filter(|_| self.state.is_some_and(works)) else {
            return;
        };
        self.has_base_commits |= found.from_base;
        // From now on, whoever is not known now can also have been the agent.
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

    /// Changes what is known about the last run of an agent.
    fn in_last_run(&mut self, change: impl FnOnce(&mut AgentReport)) {
        if let Some(last) = self.agent_runs.last_mut() {
            change(last);
        }
    }

    fn start_agent(&mut self) {
        self.runs.last_mut().expect("there is a run").agent_started = true;
        self.undelivered.start();
    }

    /// Its command may never run. But if it is an agent, that it runs may not be recorded either, so
    /// the clones that it could read count as not compared from here on.
    fn start_process(&mut self, started: ProcessGroupStarted) {
        if self.state == Some(TaskState::Running) {
            let given = self
                .agent_runs
                .last()
                .and_then(|it| it.repositories.as_ref());
            self.uncompared = given.map_or_else(Vec::new, |it| it.given.clone());
        }
        // The teardown of a task that has ended is not a step of a run.
        if self.state.is_none_or(TaskState::is_active) {
            self.left = None;
        }
        self.process_group = Some(started);
    }

    /// Takes in which clones of other projects `changed` while the last agent could read them.
    fn take_compared(&mut self, changed: Vec<RepoChanged>) {
        let run = self.run();
        self.uncompared.clear();
        self.others_changed
            .extend(changed.iter().map(|repo| (run, repo.clone())));
        self.in_last_run(|last| {
            // One more if its conversation was gone and another agent started.
            let all = last.repositories_changed.get_or_insert_default();
            all.extend(changed);
        });
    }

    /// The agent has ended, and nobody compared what it could read: the daemon was killed, or could
    /// not record what it found.
    fn miss_compared(&mut self) {
        if self.uncompared.is_empty() {
            return;
        }
        let missed = std::mem::take(&mut self.uncompared).into_iter();
        let why = "it was not compared after the agent had ended";
        self.take_compared(
            missed
                .map(|repo| RepoChanged::unknown(repo, why.to_owned()))
                .collect(),
        );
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
        // merges the latter, which has the same files.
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
        self.scope = created.scope;
        let run = self.run();
        let report = |agent| AgentReport::new(run, agent, None);
        self.agent_runs.extend(created.agent.map(report));
        // The user can have added something to the text of the issue.
        let by = if created.by_lead.is_some() {
            AskedBy::Lead
        } else if created.prompt == created.issue.as_ref().map(Issue::text) {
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
    /// the next one. An agent that goes on is told it in any case. It is no other part if it is only
    /// the last one again, so that one that begins anew is not told the same twice.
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

    /// Takes in the `status` of the pull request. What a lead found out was about what was wrong with
    /// it before.
    fn observe(&mut self, status: PullRequestStatus) {
        let wrong = status.what_is_wrong();
        if self.wrong_on_github != wrong {
            self.left_by_lead = None;
            self.wrong_on_github = wrong;
        }
        self.bases.add(status.base_commit);
    }

    fn change_state(&mut self, mut change: StateChanged) {
        self.stops += u32::from(change.is_stop());
        self.left_by_lead = None;
        if change.from == TaskState::Running {
            self.miss_compared();
        }
        self.leave_to_person(&change);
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
            // What ran before this has ended. The steps from here on record their own groups.
            self.process_group = None;
        }
        if change.to == TaskState::Running {
            self.find_source();
            self.conversations.begin(self.resumes());
            self.undelivered.begin();
        }
        if change.from == TaskState::Running {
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
            // Its agent did nothing that a person has to look at.
            self.unheard.retain(|(unheard, _)| *unheard != run);
            self.back_in_run = Some(self.stopped_in());
        }
        // Its checks can run all the same, because something else needs a look.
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
            self.end_take_over(change.leaves_pushes_to_person());
        }
        if change.decision.is_some() {
            self.found.decision.clone_from(&change.decision);
            // A task that goes back has an earlier decision again. Whoever made that did not know what
            // came after it.
            if change.back_from.is_none() {
                self.unread_notes.clear();
                self.unheard.clear();
                self.others_changed.clear();
            }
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
            let run = stopped_in;
            self.stopped = Some(Stopped { run, change });
        }
    }

    /// The run that the state of a task that has ended is from.
    pub(crate) fn stopped_in(&self) -> u32 {
        self.stopped.as_ref().map_or(1, |stopped| stopped.run)
    }

    /// The decision with which a person rejected the task, if that ended it last.
    pub(crate) fn rejection(&self) -> Option<&Decision> {
        let decision = self.stopped.as_ref()?.change.decision.as_ref();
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

    /// Whether the last run had only gates, on commits that were all by a person, and its end does not
    /// [leave what was pushed while it ran to a person](StateChanged::leaves_pushes_to_person).
    pub(crate) fn checked_a_person(&self) -> bool {
        let stopped = self.stopped.as_ref();
        let is_left = stopped.is_some_and(|it| it.change.leaves_pushes_to_person());
        !is_left && self.runs.last().is_some_and(|run| run.checks_a_person)
    }

    /// Whether the last run is the one in which Nook asked the agent to solve a conflict with the base
    /// branch before the gates.
    pub(crate) fn solves(&self) -> bool {
        self.runs.last().is_some_and(|run| run.solves)
    }

    /// Whether Nook does not ask the agent of the last run to solve a conflict with the base branch,
    /// because it did so already: in this run, or in the one with which it goes on by itself, if that
    /// did not solve the conflict.
    pub(crate) fn was_asked_to_solve(&self) -> bool {
        self.runs.last().is_some_and(|run| run.was_asked_to_solve)
    }

    /// Whether the agent of the run that the task stopped in was asked for that, and did not do it.
    fn has_asked_in_vain(&self) -> bool {
        let stopped = usize::try_from(self.stopped_in()).ok();
        let run = stopped.and_then(|run| self.runs.get(run.checked_sub(1)?));
        run.is_some_and(|run| run.was_asked_to_solve && !run.has_solved)
    }

    /// Whether Nook began the last run by itself.
    fn is_by_nook(&self) -> bool {
        self.runs.last().is_some_and(|run| run.retried.is_some())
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
            // Who made a commit was perhaps said before a later agent ran.
            checks_a_person: { self.taken.as_ref() }.is_some_and(|taken| !taken.needs_a_yes())
                && self.left.as_ref().is_some_and(|left| left.is_quiet),
            ..Run::default()
        });
        let run = self.run();
        // Every run but one of the checks alone has an agent, which can change everything.
        if change.to != TaskState::Verifying {
            self.before = std::mem::replace(&mut self.found, Found::in_run(run));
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
        self.fixes() || run.resumes || run.tells_all || is_anew || has_more
    }

    /// Whether the last run is a fix, whose text the user saw and could change.
    pub(crate) fn fixes(&self) -> bool {
        { self.agent_runs.last() }.is_some_and(|last| !last.fix.is_empty())
    }

    /// Notes which of the prompts that no agent got yet the agent of this run is told now.
    fn tell(&mut self) {
        let has_all = self.has_all();
        let asked = self.agent_runs.last().and_then(AgentReport::asked);
        self.undelivered
            .tell(|prompt| has_all || asked == Some(prompt));
    }

    /// Whether the agent of the last run, which left Running for `to`, probably never began: it
    /// was not heard, its kind knows no usual reason for that, and it did not do its work. The gates
    /// run after one that was to solve a conflict in any case, so they say nothing about that.
    fn was_deaf(&self, to: TaskState) -> bool {
        let run = self.run();
        let last = { self.unheard.last() }.filter(|(unheard, _)| *unheard == run);
        (to != TaskState::Verifying || self.solves())
            && last.is_some_and(|(_, unheard)| unheard.advice.is_none())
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
    pub(crate) fn resumes(&self) -> bool {
        self.runs.last().is_some_and(|run| run.resumes)
    }

    /// Takes in the new `agent` of the run that waits, if the user named one. That run is the
    /// last one of an agent, because no recheck waits. Another agent than that of the conversation
    /// does not know it, so it begins a new one.
    fn change_agent(&mut self, agent: Option<String>) {
        let Some(agent) = agent else {
            return;
        };
        let knows = self.goes_on_in().is_some_and(|it| it.agent == agent);
        if let (Some(run), Some(last)) = (self.runs.last_mut(), self.agent_runs.last_mut()) {
            run.resumes = knows;
            last.resumed = knows;
            last.agent = agent;
        }
    }

    /// The run that waits is that of the user from now on, and not one that Nook began by itself.
    /// Its agent is still told everything, as Nook had planned. `taken` says what the user decided
    /// about its conversation.
    fn take_over(&mut self, taken: RetryTakenOver) {
        // Both are of the run that waits.
        let (Some(run), Some(last)) = (self.runs.last_mut(), self.agent_runs.last_mut()) else {
            return;
        };
        run.retried = None;
        run.was_asked_to_solve = false;
        match taken.conversation {
            None => {}
            Some(TakenConversation::OrAsk) => run.asks_if_gone = true,
            Some(TakenConversation::Gone) => (run.resumes, last.resumed) = (false, false),
        }
    }

    /// Whether the user is asked if the conversation of the last run, which Nook had begun by
    /// itself, is gone by the time its agent starts.
    pub(crate) fn asks_if_gone(&self) -> bool {
        self.runs.last().is_some_and(|run| run.asks_if_gone)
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
        let stopped = self.stopped.clone()?.change;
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

/// Whether the agent or the gates of a task work in `state`.
fn works(state: TaskState) -> bool {
    matches!(state, TaskState::Running | TaskState::Verifying)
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
mod tests;
