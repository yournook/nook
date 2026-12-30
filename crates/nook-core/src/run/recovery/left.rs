//! What becomes of one task that an earlier daemon left active.
//!
//! | It was | It becomes |
//! | --- | --- |
//! | Preparing | Error |
//! | Running | Error, with how its agent ended if that daemon still knew it |
//! | Verifying | Verifying, and its checks run again on the commit that was recorded, or on the merge with the base branch if its branch has that already |
//!
//! Each of them becomes an Error, and nothing goes on by itself, if somebody had stopped it on
//! purpose: the user the task or its project, or the daemon everything when it stopped in order.
//! The task just had not ended yet.
//!
//! `[retry]` applies to a task that was Running as it does after a failed agent, and one whose agent
//! had stopped at a limit of its plan waits for the end of that. For either, the Git settings have
//! to be compared first, because another run would hide a changed one. A resume after a limit that
//! never came to its agent [is tried again](crate::records::limit_wait::start). A Verifying
//! task becomes an Error if its checks cannot run again as they were, and nothing is committed here.

use std::cell::LazyCell;
use std::path::Path;

use nook_protocol::event::{HeardOfRefs, RefsChanged, RefsRead, StateChanged};

use super::REASON;
use crate::Error;
use crate::records::config::Failure;
use crate::records::pull_request::BaseBranch;
use crate::records::store::EventStore;
use crate::records::store::kept::{Kept, StopOf};
use crate::records::task::{Task, TaskState};
use crate::records::task_log;
use crate::records::transition::Trigger;
use crate::records::transition::out_of_sight;
use crate::repository::branch::ensure_at;
use crate::repository::project::ProjectName;
use crate::repository::task_git::{TaskGit, worktree_gone};
use crate::run::earlier::event::Update;
use crate::run::recheck;
use crate::run::refs::{self, Snapshot, why_not_compared};
use crate::run::worktree::has_worktree;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::paths::NookDir;

/// How often the checks of one run begin again by themselves. The checks can be what stops the
/// daemon, for example because they need all of the memory.
const MAX_RESTARTS: u32 = 3;

/// A task that an earlier daemon left active, after its process group was stopped.
pub(super) struct Left<'a> {
    pub(super) nook: &'a NookDir,
    pub(super) project: &'a ProjectName,
    /// The Git directory of the repository.
    pub(super) git_dir: &'a Path,
    pub(super) task: &'a Task,
    /// That a process of it may still run, if so. No other run may start then.
    pub(super) still_runs: Option<String>,
    /// Whether that may be so of its agent. It can still change where the remote is then. To find that out can take seconds, and hardly any task needs it, so nobody asks
    /// before the answer matters. What the agent can change is trusted only as it is after the answer.
    pub(super) agent_may_run: LazyCell<bool, Box<dyn FnOnce() -> bool + 'a>>,
    /// Whether the caller settles it again after an error of the store, which can be over soon.
    /// Otherwise such an error counts as one of the comparison, so that the task ends.
    pub(super) is_repeated: bool,
    /// The environment with which the remote is asked whether a branch that moved was only pulled.
    /// `None` if a daemon starts, which would wait for the answer.
    pub(super) asks_with: Option<&'a Environment>,
}

impl Left<'_> {
    /// Records what changed while the task ran, and what becomes of it. Returns the task as it is
    /// then. If it is still Verifying, its checks are to run again.
    ///
    /// # Errors
    ///
    /// Fails if what becomes of it cannot be recorded, and with each error of the store if it
    /// [is repeated](Self::is_repeated). The task is as it was then.
    pub(super) fn settle(&self, store: &mut EventStore) -> Result<Task, Error> {
        // Before the task ends, so that this is done again if this daemon is killed too.
        // Why the worktree cannot be opened at all is said where its settings are compared.
        // Whether a merge was interrupted is left to who opens it next. For that, Git reads every file,
        // which can run filters, and the daemon would start only after it.
        let not_moved = { self.reopen().ok() }.and_then(|git| match git.has_old_index() {
            Ok(true) => git.finish_move().err(),
            Ok(false) => None,
            Err(error) => Some(error),
        });
        if let Some(error) = &not_moved {
            tracing::error!(
                project = self.project.as_str(),
                task = %self.task.id,
                error = describe(error),
                "could not bring the index of a worktree up to date"
            );
        }
        let (read, ended, stopped) = match store.kept(self.task.id) {
            Ok(kept) => {
                let Kept {
                    read,
                    ended,
                    stopped,
                    stopped_too: _,
                } = kept;
                // Its checks would run again and again otherwise, if the stop could not be kept.
                let stopped = store.stopped_here(self.task.id).or(stopped);
                (Ok(read), ended, stopped)
            }
            Err(error) => (Err(error), None, None),
        };
        let compared = match read.and_then(|read| self.record_ref_changes(store, read)) {
            Err(error @ Error::EventStore { .. }) if self.is_repeated => return Err(error),
            compared => compared,
        };
        if let Err(error) = &compared {
            tracing::error!(
                project = self.project.as_str(),
                task = %self.task.id,
                error = describe(error),
                "could not compare the refs and the settings of a task left active by an earlier \
                 daemon"
            );
        }
        let mut change = match (self.task.state, compared) {
            (TaskState::Running, compared) => {
                let end = self.end_agent(ended, stopped)?;
                let end = store.end_of_start(self.task.id, end, false)?;
                self.end_run(end, compared.err())
            }
            (TaskState::Verifying, Ok(task)) if task.state != TaskState::Verifying => {
                return Ok(task);
            }
            (TaskState::Verifying, compared) => {
                // The end of its agent can be there too, and is recorded already.
                match (ended, stopped) {
                    (Some(ended), _) if ended.from == TaskState::Verifying => ended,
                    (_, Some(by)) => self.stop(by, "")?,
                    (_, None) => self.check_again(store, compared.err())?,
                }
            }
            (_, compared) => {
                let end = match stopped {
                    Some(by) => self.stop(by, "")?,
                    None => self.crash(REASON.to_owned())?,
                };
                let end = store.end_of_start(self.task.id, end, false)?;
                self.end_run(end, compared.err())
            }
        };
        if change.to == TaskState::Verifying {
            // The checks can wait for hours until their project is started. What a person changes
            // meanwhile would be taken for a change by the task if the daemon stopped again.
            store.forget_refs_read(self.task.id)?;
        }
        if let Some(error) = not_moved {
            // A person can go on in the worktree before Nook opens it again.
            change.reason = format!("{}; {}", change.reason, describe(&error));
        }
        store.change_state(self.task.id, change)
    }

    /// The worktree, also if its index cannot be brought up to date.
    fn reopen(&self) -> Result<TaskGit, Error> {
        let index = self.nook.task_index(self.project, self.task.id);
        TaskGit::reopen_as_it_is(self.task.id, self.git_dir, &self.task.worktree, index)
    }

    /// Records the refs and the settings that changed since the last run of the task `read` them,
    /// as that run would have when its agent or its checks ended. The tasks that are still active
    /// are expected to change their branches. Returns the task, which is an Error if it was
    /// Verifying and a changed setting stops it.
    ///
    /// This can [ask the remote](Self::asks_with), and holds no lock meanwhile.
    ///
    /// # Errors
    ///
    /// Fails if not everything could be compared. What could be is recorded all the same.
    fn record_ref_changes(
        &self,
        store: &mut EventStore,
        read: Option<RefsRead>,
    ) -> Result<Task, Error> {
        let Some(read) = read else {
            return Ok(self.task.clone());
        };
        let (id, project) = (self.task.id, self.project);
        let snapshot = Snapshot::kept(store, read)?;
        let lock = self.nook.project_lock(project);
        // What the remote said in this run before still holds.
        let run = store.history(id)?.runs.pop().expect("there is a run");
        let known = run.ref_changes.iter().flat_map(|changed| &changed.pulled);
        let compare = |store: &EventStore| -> Result<_, Error> {
            // The refs can still be compared if the agent removed the worktree.
            let git = self.reopen();
            let changes = snapshot.changes(store, &lock, self.git_dir, git.as_ref().ok())?;
            let (pulled, changes): (Vec<_>, Vec<_>) =
                { changes.into_iter() }.partition(|change| known.clone().any(|it| it == change));
            Ok((git, pulled, changes))
        };
        let (mut git, mut pulled, mut changes) = compare(store)?;
        // Nobody knows anymore what the agent told.
        let heard = HeardOfRefs::Nothing;
        // As in a run that goes on, for a person can pull while the daemon serves them. If nobody knows
        // whether a setting changed, the remote can be another repository.
        let mut asks_with = self.asks_with.filter(|environment| {
            let to_ask = || snapshot.to_ask(&changes, heard, self.git_dir, environment);
            git.is_ok() && !to_ask().is_empty()
        });
        if asks_with.is_some() {
            // Or it would be asked again and again while nothing can be recorded.
            store.ensure_writable(id)?;
            if *self.agent_may_run {
                asks_with = None;
            }
            // Until that was known, the agent could change all of it, also where the remote is.
            (git, pulled, changes) = compare(store)?;
        }
        let mut found = match asks_with {
            Some(environment) if git.is_ok() => {
                snapshot.sort_out(changes, heard, self.git_dir, environment)
            }
            _ => RefsChanged {
                changes,
                pulled: Vec::new(),
                heard,
            },
        };
        found.pulled.extend(pulled);
        found.pulled.sort_by(|a, b| a.name.cmp(&b.name));
        let task = refs::record(store, self.task.clone(), found)?;
        git.map(|_| task)
    }

    /// The end of the Running task, whose agent `ended` so, and which was `stopped` by somebody, as
    /// far as that is known.
    fn end_agent(
        &self,
        ended: Option<StateChanged>,
        stopped: Option<StopOf>,
    ) -> Result<StateChanged, Error> {
        // What a successful agent left is not committed yet, and nothing is committed here.
        let after = " after the agent had finished";
        Ok(match (ended, stopped) {
            // The user stopped it before it was recorded, so no other run may follow.
            (Some(mut ended), Some(StopOf::User)) if ended.lets_nook_go_on() => {
                ended.stop_by_user();
                ended
            }
            (Some(ended), _) if ended.to != TaskState::Verifying => ended,
            (ended, Some(by)) => self.stop(by, if ended.is_some() { after } else { "" })?,
            (ended, None) => {
                let change = if ended.is_some() {
                    let reason = format!("{REASON}{after}");
                    StateChanged::new(self.task.state, Trigger::DaemonCrashed, reason)?
                } else {
                    self.crash(REASON.to_owned())?
                };
                // The user saw how far the agent of a conversation came. Any other one is Running
                // only once the settings were read. If they are not kept anymore, its conversation
                // was gone, and what it changed was compared before the next one was to start.
                change.with_failure((!self.task.talks).then_some(Failure::Agent))
            }
        })
    }

    /// The end of the run with this `change`. Nothing follows by itself while a process of it may
    /// still run, nor if nobody knows whether the settings changed or who stopped the task, which
    /// `not_compared` tells.
    fn end_run(&self, mut change: StateChanged, not_compared: Option<Error>) -> StateChanged {
        let compared = not_compared.map(|error| why_not_compared(&error));
        if change.lets_nook_go_on()
            && let Some(why) = self.still_runs.clone().or(compared)
        {
            (change.failure, change.limit_step) = (None, None);
            change.reason = format!("{}; {why}", change.reason);
        }
        change
    }

    /// Lets the checks of the Verifying task begin again, or ends it and says why they cannot.
    fn check_again(
        &self,
        store: &EventStore,
        not_compared: Option<Error>,
    ) -> Result<StateChanged, Error> {
        let not_compared = not_compared.map(|error| why_not_compared(&error));
        let restart = match self.still_runs.clone().or(not_compared) {
            Some(why) => Err(why),
            None => { self.next_restart(store) }.map_err(|error| describe(&error)),
        };
        match restart {
            Ok((number, base)) => {
                let on = match base {
                    Some(base) => format!("on the merge with {base}"),
                    None => "again on the same commit".to_owned(),
                };
                let reason =
                    format!("{REASON}, so the checks run {on} ({number} of {MAX_RESTARTS})");
                StateChanged::new(self.task.state, Trigger::ChecksRestarted, reason)
            }
            Err(why) => self.crash(format!("{REASON}; {why}")),
        }
    }

    /// How often the checks of the run have begun again if they do so now, and the base branch if
    /// they run on the merge with that, which the last daemon had not recorded as the commit yet.
    ///
    /// # Errors
    ///
    /// Fails if they must not, because they have too often, or because the commit that was recorded
    /// is not there to be checked.
    fn next_restart(&self, store: &EventStore) -> Result<(u32, Option<BaseBranch>), Error> {
        let (repo, task) = (self.git_dir, self.task);
        let history = store.history(task.id)?;
        let restarts = history.restarts();
        if restarts >= MAX_RESTARTS {
            return Err(Error::other(format!(
                "its checks have begun again {restarts} times already"
            )));
        }
        let ensure_at = |commit: &str| {
            ensure_at(repo, task.id, &task.branch, commit, "checked again").map_err(|error| {
                match error {
                    // Its text is about a wrong name in the settings.
                    Error::BranchNotFound { branch } => Error::other(format!(
                        "the branch {branch:?} or its commit {commit} is gone"
                    )),
                    other => other,
                }
            })
        };
        let base = match &history.update {
            Some(Update {
                base: Some(base),
                merged,
                ..
            }) => ensure_at(merged).is_ok().then(|| base.clone()),
            // It takes a commit that nothing has recorded for the task yet.
            Some(_) => {
                return Err(Error::other(
                    "the new changes of the earlier tasks were not brought in yet",
                ));
            }
            None => None,
        };
        if base.is_none() {
            ensure_at(recheck::to_check(task.id, &history)?)?;
        }
        if !has_worktree(repo, task)? {
            return Err(worktree_gone(task.id, &task.worktree));
        }
        self.reopen()?;
        Ok((restarts + 1, base))
    }

    /// The end of the task that was stopped `by` somebody. `after` says how far it was, if that is
    /// known.
    fn stop(&self, by: StopOf, after: &str) -> Result<StateChanged, Error> {
        let (trigger, why) = match by {
            StopOf::User => (Trigger::Interrupted, "the task was interrupted by the user"),
            StopOf::Daemon => (Trigger::DaemonCrashed, "the daemon was stopped"),
        };
        self.cut_short(trigger, format!("{why}{after}"))
    }

    fn crash(&self, reason: String) -> Result<StateChanged, Error> {
        self.cut_short(Trigger::DaemonCrashed, reason)
    }

    /// The end of the task because of `reason`, after which nobody knows how far it came.
    fn cut_short(&self, trigger: Trigger, reason: String) -> Result<StateChanged, Error> {
        let logs = self.nook.task_logs(self.project, self.task.id);
        let change = StateChanged::new(self.task.state, trigger, reason)?;
        Ok(out_of_sight(
            change,
            &task_log::run_dir(&logs, self.task.runs),
        ))
    }
}

#[cfg(test)]
mod tests;
