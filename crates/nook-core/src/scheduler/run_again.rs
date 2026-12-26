//! Another run of a task that has ended: a retry, a fix, a conversation, a recheck, or an update.
//! Each says in [`Again`] what it asks for, and [`Scheduler::run_again`] does the rest.

use super::Scheduler;
use crate::Error;
use crate::branch::ensure_at;
use crate::config::{Config, LoadedConfig, load_project};
use crate::event::{Event, Retry, StateChanged, Update};
use crate::hold::although;
use crate::limit::GateLimit;
use crate::prepared::made::LeftOut;
use crate::project::{Project, ProjectName, Registry};
use crate::recheck;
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
}

/// What runs again, and what happens if something [holds the task back](crate::hold).
pub(super) enum Runs {
    /// The agent, in the worktree of the task. It starts with the first trigger, and
    /// waits in Queued with the second if it is held back, and from there in Waiting
    /// if a task that it needs is not done. The last is whether it goes on in the conversation
    /// that it had.
    Agent(Retry, (Trigger, Trigger), bool),
    /// The agent of a conversation, which nothing holds back, because the user is waiting.
    Conversation(Retry),
    /// The checks, on the commit that was checked, with these limits of the gates that
    /// did not finish. Refused if it is held back, because what was verified could
    /// change while the task waited.
    Checks(Vec<GateLimit>),
    /// The checks, on the commit that this makes of the one that was checked. Refused like a
    /// recheck.
    Update(Update),
}

impl Scheduler {
    /// Starts or queues another run of a task that has ended, for which a person asked, as `ask`
    /// says, unless it refuses or Git is too old. `ask` is called again if it had to wait for the
    /// earlier run.
    pub(super) fn run_again(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.ensure_git(&read.1.config)?;
        self.run_again_as_read(&read, project, id, ask)
    }

    /// Like [`run_again`](Self::run_again), if nobody asked for the run or Git was looked at.
    pub(super) fn run_again_by_itself(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let read = load_project(&self.0.nook, project)?;
        self.run_again_as_read(&read, project, id, ask)
    }

    /// `read` is the project and its configuration, as they were just read.
    fn run_again_as_read(
        &self,
        read: &(Project, LoadedConfig),
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&Task, &History, &EventStore, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = read;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, history, again)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            let history = store.history(id)?;
            let again = ask(&task, &history, &store, &loaded.config)?;
            Ok((task, history, again))
        })?;
        let repo = &registered.git_dir;
        let index = self.0.nook.task_index(project, id);
        // Found again when the run starts.
        let checks = match again.runs {
            Runs::Checks(_) => Some("rechecked"),
            Runs::Update(_) => Some("updated"),
            Runs::Agent(..) | Runs::Conversation(_) => None,
        };
        if let Some(done) = checks {
            let (commit, _) = recheck::verified(id, &history)?;
            ensure_at(repo, id, &task.branch, commit, done)?;
            if !has_worktree(repo, &task)? || !task.worktree.exists() {
                return Err(worktree_gone(id, &task.worktree));
            }
            // What the agent may have changed in the worktree is compared here, and
            // again when the run starts.
            let worktree = history.worktree().unwrap_or(&loaded.config.worktree);
            let left_out = LeftOut::new(worktree, history.placed.as_ref());
            TaskGit::reopen(id, repo, &task.worktree, index)?.ensure_matches(commit, &left_out)?;
        } else {
            history.find_worktree(repo, &task, index)?;
        }

        let short = self.measure(registered, &loaded.config);
        let read = (read, &short);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let Again { reason, runs } = again;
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
                    Ok(change?.with_retry(retry).resuming(goes_on))
                })?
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
        };
        Ok(self.start_requested(running, &mut store, project, read, task))
    }
}
