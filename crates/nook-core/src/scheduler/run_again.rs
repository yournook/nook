//! Another run of a task that has ended: a retry, a fix, a conversation, a recheck, or an update.
//! Each says in [`Again`] what it asks for, and [`Scheduler::run_again`] does the rest. A retry and a
//! resume can also take over [a run that waits already](super::retry_stop).

use std::path::{Path, PathBuf};

use super::Scheduler;
use crate::Error;
use crate::branch::ensure_at;
use crate::by_hand::{self, ByHand};
use crate::config::{Config, LoadedConfig, load_project};
use crate::event::{Event, Retry, StateChanged, TakenConversation, Update};
use crate::hold::although;
use crate::limit::GateLimit;
use crate::prepared::made::LeftOut;
use crate::project::{Project, ProjectName, Registry};
use crate::pull_request::AppliedRule;
use crate::recheck;
use crate::recovery::ensure_over;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::{TaskGit, worktree_gone};
use crate::transition::Trigger;
use crate::worktree::has_worktree;

/// Another run of a task that has ended.
pub(super) struct Again {
    pub(super) reason: String,
    pub(super) runs: Runs,
    /// The rule about a closed pull request that lets the agent run, if no person in Nook does. It
    /// is in the same event as the run.
    pub(super) rule: Option<Box<AppliedRule>>,
}

/// Whether an agent goes on in the conversation that it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoesOn {
    /// It starts a new one.
    No,
    /// It starts a new one, because the one that it had is gone, and gets everything that the
    /// user asked for.
    Anew,
    /// It does. What happens if that is gone by then is not for this run to say.
    Yes,
    /// It does, or it starts a new one if that is gone by then.
    OrAnew,
}

/// What runs again, and what happens if something [holds the task back](crate::hold).
pub(super) enum Runs {
    /// The agent, in the worktree of the task. It starts with the first trigger, and
    /// waits in Queued with the second if it is held back, and from there in Waiting
    /// if a task that it needs is not done.
    Agent(Retry, (Trigger, Trigger), GoesOn),
    /// The agent, in the automatic retry that the stop of those holds in the queue. It becomes the
    /// run of the person, who decided this about its conversation, and starts when it is its turn.
    HeldRetry(Retry, Option<TakenConversation>),
    /// The agent of a conversation, which nothing holds back, because the user is waiting.
    Conversation(Retry),
    /// The checks, on the commit that was checked, with these limits of the gates that
    /// did not finish. Refused if it is held back, because what was verified could
    /// change while the task waited.
    Checks(Vec<GateLimit>),
    /// The checks, on the commit that this makes of the one that was checked. Refused like a
    /// recheck.
    Update(Update),
    /// The checks, on the commit that the branch has instead of the recorded one. Refused like a
    /// recheck.
    TakeOver(ByHand),
}

impl Scheduler {
    /// Starts or queues another run of a task that has ended, for which a person asked, as `ask`
    /// says, unless it refuses, names an agent that cannot read what the task is to read, or Git is
    /// too old. `ask` is called again if it had to wait for the earlier run, and if something was
    /// recorded for the task before the run is: a person can add a text until then.
    pub(super) fn run_again(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.ensure_git(&read.1.config)?;
        self.run_again_as_read(&read, (project, id), true, ask)
    }

    /// Like [`run_again`](Self::run_again), if nobody asked for the run or Git was looked at.
    pub(super) fn run_again_by_itself(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.run_again_as_read(&read, (project, id), true, ask)
    }

    /// Like [`run_again_by_itself`](Self::run_again_by_itself), for an agent that nobody asked for.
    /// It fails with [`Error::RunNotOver`] instead of waiting for the earlier run, because others wait
    /// for this, and also if a process of that run [may still run](ensure_over): nobody is there who
    /// would see two agents in one worktree.
    pub(super) fn run_again_if_over(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.run_again_as_read(&read, (project, id), false, ask)
    }

    /// `read` is the project and its configuration, as they were just read. `waits` is whether this
    /// waits for the earlier run. If not, it looks at what that left.
    ///
    /// `ask` is called while `running` is locked, so it must not wait for the runtime: the only thread
    /// of that can wait for the lock.
    fn run_again_as_read(
        &self,
        read: &(Project, LoadedConfig),
        (project, id): (&ProjectName, TaskId),
        waits: bool,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = read;
        let mut store = self.open_store(project)?;
        let ask_now = |store: &EventStore| {
            // Read first, so that whatever is newer than it is noticed below.
            let history = store.history(id)?;
            let task = store.task(id)?;
            let again = ask(&task, &history, store, &loaded.config)?;
            if let Runs::Agent(retry, ..) | Runs::HeldRetry(retry, _) | Runs::Conversation(retry) =
                &again.runs
            {
                task.check_reach(project, loaded.config.agent(Some(&retry.agent))?)?;
            }
            Ok((task, history, again))
        };
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (mut task, history, mut again)) =
            self.lock_when_over(project, id, waits, || ask_now(&store))?;
        if !waits {
            ensure_over(&task, history.process_group.clone())?;
        }
        let repo = &registered.git_dir;
        let index = self.0.nook.task_index(project, id);
        // Found again when the run starts.
        ensure_holds(repo, &task, &history, &again.runs, &loaded.config, index)?;
        self.note_commits_before_run(project, repo, id, waits)?;

        let short = self.measure(registered, &loaded.config);
        let read = (read, &short);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Texts are taken only under `running` too, so none can come between this and the run.
        if store.history(id)?.as_of != history.as_of {
            let now;
            (task, now, again) = ask_now(&store)?;
            // The system cannot be asked here, see above. What it said holds for the same group.
            if !waits && now.process_group != history.process_group {
                return Err(Error::other("another process was started for it meanwhile"));
            }
        }
        let Again { reason, runs, rule } = again;
        let change = |trigger, reason| StateChanged::new(task.state, trigger, reason);
        let task = match runs {
            Runs::Agent(retry, (starts, waits), goes_on) => {
                let talks = retry.interactive;
                let limits = running.limits(&loaded.config, &short);
                store.request_retry(id, &limits, talks, |hold| {
                    let change = match hold {
                        None => change(starts, although(&reason, short.disk())),
                        Some(hold) => {
                            let why = hold.why(&limits);
                            change(waits, format!("{reason}, which waits {why}"))
                        }
                    };
                    let resumes = matches!(goes_on, GoesOn::Yes | GoesOn::OrAnew);
                    let or_anew = matches!(goes_on, GoesOn::Anew | GoesOn::OrAnew);
                    let mut change = change?.with_retry(retry).resuming(resumes, or_anew);
                    change.rule = rule;
                    Ok(change)
                })?
            }
            Runs::HeldRetry(retry, conversation) => {
                store.take_over_retry(id, retry, conversation)?
            }
            Runs::Conversation(retry) => {
                let reason = although(&reason, short.disk());
                store.change_state(id, change(Trigger::Talk, reason)?.with_retry(retry))?
            }
            Runs::Checks(more_time) => {
                // Queued tasks have waited longer, so they take free slots first.
                self.fill(running, &mut store, project, read)?;
                let change = change(Trigger::Recheck, reason)?.with_more_time(more_time);
                let limits = running.limits(&loaded.config, &short);
                { store.change_state_in_slot(id, Vec::new(), change, &limits) }
                    .inspect_err(|error| self.note_refused(project, error))?
            }
            Runs::Update(update) => {
                self.fill(running, &mut store, project, read)?;
                let update = vec![Event::UpdatePrepared(Box::new(update))];
                let limits = running.limits(&loaded.config, &short);
                let change = change(Trigger::Update, reason)?;
                { store.change_state_in_slot(id, update, change, &limits) }
                    .inspect_err(|error| self.note_refused(project, error))?
            }
            Runs::TakeOver(found) => {
                self.fill(running, &mut store, project, read)?;
                let taken = vec![Event::CommitsTaken(Box::new(found))];
                let limits = running.limits(&loaded.config, &short);
                let change = change(Trigger::Recheck, reason)?;
                { store.change_state_in_slot(id, taken, change, &limits) }
                    .inspect_err(|error| self.note_refused(project, error))?
            }
        };
        Ok(self.start_requested(running, &mut store, project, read, task))
    }
}

/// Fails unless the branch and the worktree of `task` have exactly what `runs` checks, or, for a run
/// of the agent, unless the worktree is there.
fn ensure_holds(
    repo: &Path,
    task: &Task,
    history: &History,
    runs: &Runs,
    config: &Config,
    index: PathBuf,
) -> Result<(), Error> {
    let (id, branch) = (task.id, &task.branch);
    // What the agent may have changed in the worktree is compared here, and again when the run
    // starts.
    let worktree = history.worktree().unwrap_or(&config.worktree);
    let left_out = LeftOut::new(worktree, history.placed.as_ref());
    let done = match runs {
        Runs::Agent(..) | Runs::HeldRetry(..) | Runs::Conversation(_) => {
            return history.find_worktree(repo, task, index).map(drop);
        }
        Runs::TakeOver(found) => {
            let git = TaskGit::reopen(id, repo, &task.worktree, index)?;
            return by_hand::ensure_all_committed(&git, branch, &found.commit, &left_out);
        }
        Runs::Checks(_) => "rechecked",
        Runs::Update(_) => "updated",
    };
    let (commit, _) = recheck::verified(id, history)?;
    ensure_at(repo, id, branch, commit, done)?;
    if !has_worktree(repo, task)? {
        return Err(worktree_gone(id, &task.worktree));
    }
    TaskGit::reopen(id, repo, &task.worktree, index)?.ensure_matches(commit, &left_out)
}
