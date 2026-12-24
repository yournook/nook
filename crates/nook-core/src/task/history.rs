//! What happened to one task in its runs.
//!
//! A [`Task`](crate::task::Task) is what a list of tasks shows. The rest of what the events
//! of a task say is here: its details, what another run starts from, and what a change is
//! compared with. This is the only place that takes it out of the events.

use nook_shell::Rules;

use crate::Error;
use crate::bases::Bases;
use crate::config::Worktree;
use crate::event::{
    AgentNote, AgentUnheard, CheckResult, ConfigRecorded, Decision, DiffSummary, Event,
    PlannedCheck, ProcessGroupStarted, RecordedEvent, RefsChanged, Risk, Signal, StateChanged,
    Update, UpdateConflict, WorktreePrepared,
};
use crate::fix::Fault;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::requests::Requests;
use crate::status::{AgentReport, CheckReport, LeftRunning, OperationsSource};
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};
use crate::task_log;
use crate::transition::Trigger;

/// What was recorded about the runs of a task, up to the one that its events end in.
#[derive(Debug, Default)]
pub(crate) struct History {
    /// Every run, in order.
    pub(crate) runs: Vec<Run>,
    /// Every run of the agent, in order, without its last message. A recheck has none.
    pub(crate) agent_runs: Vec<AgentReport>,
    /// The checks that ended in every run, in the order they ran.
    pub(crate) checks: Vec<CheckReport>,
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
    /// The last update that conflicted, until the branch has newer changes. The agent of any
    /// later run can solve it.
    pub(crate) update_conflict: Option<UpdateConflict>,
    /// How far the worktree is.
    pub(crate) readiness: Readiness,
    /// What nook and the setup put in the worktree.
    pub(crate) placed: Option<WorktreePrepared>,
    /// Whether an agent has started in the worktree, so that its work can be there.
    pub(crate) has_run_here: bool,
    /// The process group that was started last.
    pub(crate) process_group: Option<ProcessGroupStarted>,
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
}

/// What was recorded in one run of a task, apart from the agent and the checks that ended.
#[derive(Debug, Default)]
pub(crate) struct Run {
    /// Whether the user talks to the agent on a terminal.
    pub(crate) talks: bool,
    /// Whether the user resumed the task with it.
    resumes: bool,
    /// Every check that the run is to have. Empty until the first one is about to start.
    pub(crate) planned: Vec<PlannedCheck>,
    /// The name of the check that was started and has no result, if there is
    /// one. It stays when the run was cut short, so that the log still has its
    /// name.
    pub(crate) running: Option<String>,
    /// The refs that changed, as they were recorded one after the other.
    pub(crate) ref_changes: Vec<RefsChanged>,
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
    /// The last preparation succeeded.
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
                self.scope = created.scope;
                let report = |agent| AgentReport::new(number, agent, created.prompt);
                self.agent_runs.extend(created.agent.map(report));
            }
            Event::StateChanged(change) => self.change_state(change),
            Event::ConfigRecorded(config) => self.take_config(config),
            Event::WorktreeCreated(created) => {
                self.base_commit = Some(created.base_commit);
                self.contains = created.contains;
                self.bases.add(created.from_github);
                if self.readiness == Readiness::Removed {
                    self.readiness = Readiness::Unprepared;
                }
            }
            Event::ChangesTaken(built_on) => {
                self.base_commit = Some(built_on.start);
                self.bases.add(built_on.from_github);
                self.update = None;
                self.update_conflict = None;
            }
            Event::UpdatePrepared(update) => self.update = Some(*update),
            Event::UpdateConflicted(conflict) => self.update_conflict = Some(*conflict),
            Event::WorktreePrepared(placed) => self.placed = Some(placed),
            Event::ProcessGroupStarted(started) => self.process_group = Some(started),
            Event::AgentPrompted(prompted) => {
                if let Some(last) = self.agent_runs.last_mut() {
                    last.agent_prompt = Some(prompted.prompt);
                }
            }
            Event::AgentExtended(added) => {
                if let Some(last) = self.agent_runs.last_mut() {
                    last.added = added;
                }
            }
            Event::NoteLeft(note) => {
                self.unread_notes.push((number, note.clone()));
                if let Some(last) = self.agent_runs.last_mut() {
                    last.note = Some(note);
                }
            }
            Event::OperationRefused(refused) => {
                if let Some(last) = self.agent_runs.last_mut() {
                    last.operations.add_refused(refused);
                }
            }
            Event::SessionReported(reported) => {
                if let Some(last) = self.agent_runs.last_mut() {
                    last.session = Some(reported.session);
                }
            }
            Event::AgentUnheard(unheard) => self.add_unheard(unheard),
            Event::IssueOpened(opened) => {
                let mut reports = self.agent_runs.iter_mut();
                if let Some(report) = reports.find(|report| report.run == opened.run) {
                    report.issue = Some(opened.issue);
                }
            }
            // The task has not started, so there is only the first run.
            Event::IssueUpdated(issue) => {
                if let Some(first) = self.agent_runs.first_mut() {
                    first.prompt = Some(issue.text());
                }
            }
            Event::Rescheduled(changed) => self.change_agent(changed.agent),
            Event::RefsChanged(changed) => run.ref_changes.push(changed),
            Event::CommitRecorded(recorded) => self.found.commit = Some(recorded.commit),
            Event::DiffSummaryRecorded(summary) => self.found.diff = Some(summary),
            Event::ChecksPlanned(planned) => run.planned = planned.checks,
            Event::CheckStarted(started) => run.running = Some(started.name),
            Event::CheckResult(result) => {
                run.running = None;
                self.end_check(number, result);
            }
            Event::ProcessesLeft(left) => {
                // Only a check has a name of its own. One that was interrupted is still the
                // running one when the teardown ends.
                let check = (run.running.clone()).filter(|_| left.step.starts_with("check-"));
                self.left_running.push(LeftRunning {
                    step: task_log::step_id(number, &left.step),
                    run: number,
                    name: check.unwrap_or_else(|| left.step.clone()),
                    processes: left.processes,
                });
            }
            Event::RiskJudged(judged) => self.found.risk = Some(judged),
            Event::SignalsFound(signals) => self.found.signals = signals.signals,
            Event::PullRequestRecorded(_) => self.replaces_closed = false,
            Event::PullRequestObserved(status) => self.bases.add(status.base_commit),
            Event::CheckWaiting(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::IssueChanged(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::StartConflicted(_) => {}
        }
    }

    fn change_state(&mut self, change: StateChanged) {
        if change.starts_run() {
            self.start_run(&change);
        }
        if change.to == TaskState::Running {
            self.find_source();
        }
        let run = self.run();
        if change.back_from.is_some() {
            self.back_in_run = Some(self.stopped_in);
        }
        if change.goes_back() {
            self.found = std::mem::take(&mut self.before);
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
        if change.from == TaskState::Preparing {
            self.readiness = match self.readiness {
                _ if change.to == TaskState::Running => Readiness::Ready,
                Readiness::Removed => Readiness::Removed,
                Readiness::Unprepared | Readiness::Ready => Readiness::Unprepared,
            };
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
            self.stopped = Some(change);
        }
    }

    fn start_run(&mut self, change: &StateChanged) {
        self.back_in_run = None;
        self.if_unchanged = if_unchanged(change);
        self.goes_on_from = (!change.more_time.is_empty()).then_some(self.found.run);
        self.runs.push(Run {
            talks: change.interactive().unwrap_or(self.talks()),
            resumes: change.resumes,
            ..Run::default()
        });
        let run = self.run();
        if let Some(retry) = change.retry.clone() {
            self.before = std::mem::take(&mut self.found);
            self.replaces_closed |= retry.fix.contains(&Fault::Closed);
            self.agent_runs.push(AgentReport {
                fix: retry.fix,
                ..AgentReport::new(run, retry.agent, retry.prompt)
            });
        }
        self.found.run = run;
        self.found.risk = None;
        self.found.signals.clear();
    }

    fn take_config(&mut self, config: ConfigRecorded) {
        self.config = Some(config);
        // A conversation starts before its settings are recorded.
        let mut last = self.agent_runs.last().into_iter();
        if last.any(|last| last.operations.source != OperationsSource::NotStarted) {
            self.find_source();
        }
    }

    /// Notes whether the agent of this run, which starts now, tells Nook what it does. A
    /// recheck has no agent.
    fn find_source(&mut self) {
        let run = self.run();
        let Some(last) = self.agent_runs.last_mut().filter(|last| last.run == run) else {
            return;
        };
        let mut agents = self.config.iter().flat_map(|config| &config.agents);
        let agent = agents.find(|agent| agent.name == last.agent);
        let kind = agent.and_then(|agent| agent.kind);
        last.operations.source = match kind.map(|kind| kind.hook().is_some()) {
            None => OperationsSource::NoKind,
            Some(false) => OperationsSource::NoHook,
            Some(true) => OperationsSource::Hook,
        };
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
                task_log::step_id(run, &task_log::check_step(number))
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
        let resumes = self.runs.last().is_some_and(|run| run.resumes);
        let stopped = self.stopped.clone()?;
        (!resumes || stopped.to != TaskState::Passed).then_some(stopped)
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

    /// What the agent of the last run is asked: what the user confirmed for a fix, or else
    /// what they wrote for the run, after what they had asked for before.
    pub(crate) fn prompt(&self) -> Option<String> {
        let last = self.agent_runs.last()?;
        let prompt = last.prompt.as_deref()?;
        Some(if last.fix.is_empty() {
            Requests::of(&self.agent_runs).text(prompt)
        } else {
            prompt.to_owned()
        })
    }

    /// What the user wrote for the last run that is no fix. Nook writes most of a fix.
    pub(crate) fn asked(&self) -> Option<&str> {
        let mut by_a_person = self.agent_runs.iter().filter(|run| run.fix.is_empty());
        by_a_person.next_back()?.prompt.as_deref()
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

    use super::{History, OperationsSource};
    use crate::config::Agent;
    use crate::config::event::samples::sample_config;
    use crate::event::{
        AgentUnheard, CommitRecorded, CopiedFile, Event, OperationRefused, PullRequest, Retry,
        StateChanged, WorktreePrepared,
    };
    use crate::fix::Fault;
    use crate::operation::{Operation, Refusal};
    use crate::status::LAST_REFUSED;
    use crate::store::fixture::{created, recorded};
    use crate::task::TaskState;
    use crate::transition::{Trigger, transitions};

    fn history(events: Vec<Event>) -> History {
        History::read(recorded(events))
    }

    fn changed(from: TaskState, trigger: Trigger) -> StateChanged {
        StateChanged::new(from, trigger, "test".to_owned()).unwrap()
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
                let if_unchanged = history(vec![Event::StateChanged(change)]).if_unchanged;
                assert_eq!(
                    if_unchanged == Some(Trigger::NothingChanged),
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
        events.push(configured);
        expected.push(Hook);
        assert_eq!(sources(&events), expected);
        events.push(Event::AgentUnheard(AgentUnheard {
            advice: None,
            agent: "Claude Code".to_owned(),
        }));
        *expected.last_mut().unwrap() = Unheard;
        assert_eq!(sources(&events), expected);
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
