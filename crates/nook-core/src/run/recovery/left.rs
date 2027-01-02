//! | It was | It becomes |
//! | --- | --- |
//! | Preparing | Error |
//! | Running | Error, with how its agent ended if that daemon still knew it |
//! | Verifying | Verifying, and its checks run again on the commit that was recorded, or on the merge with the base branch if its branch has that already |
//!
//! Each of them becomes an Error, and nothing goes on by itself, if the user or the daemon had
//! stopped it on purpose.
//!
//! `[retry]` applies to a task that was Running as it does after a failed agent, and one whose
//! agent had stopped at a limit of its plan waits for the end of that. For either, the Git settings
//! have to be compared first, because another run would hide a changed one. A resume after a limit
//! that never came to its agent [is tried again](crate::records::limit_wait::start). Nothing is
//! committed here.

use std::cell::{Cell, LazyCell};
use std::path::Path;
use std::time::Duration;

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
use crate::run::tokens;
use crate::run::worktree::has_worktree;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::paths::NookDir;

/// How often the checks of one run begin again by themselves. The checks can be what stops the
/// daemon, for example because they need all of the memory.
const MAX_RESTARTS: u32 = 3;

pub(super) struct Left<'a> {
    pub(super) nook: &'a NookDir,
    pub(super) project: &'a ProjectName,
    pub(super) git_dir: &'a Path,
    pub(super) task: &'a Task,
    /// That a process of the task may still run. No other run may start then.
    pub(super) still_runs: Option<String>,
    /// Whether the agent may still run. To find that out can take seconds, so nobody asks before
    /// the answer matters. The agent can still change where the remote is then, so what it can
    /// change is trusted only as it is after the answer.
    pub(super) agent_may_run: LazyCell<bool, Box<dyn FnOnce() -> bool + 'a>>,
    /// Whether the caller tries again after an error of the store. Otherwise such an error counts
    /// as one of the comparison, so that the task ends.
    pub(super) is_repeated: bool,
    /// For asking the remote whether a branch that moved was only pulled. `None` if a daemon
    /// starts, which would wait for the answer.
    pub(super) asks_with: Option<&'a Environment>,
    /// For reading what the agent used. If a daemon starts, all tasks share it.
    pub(super) time_to_count: &'a Cell<Duration>,
}

impl Left<'_> {
    /// If the returned task is still Verifying, its checks are to run again. If this fails, the
    /// task is as it was.
    pub(super) fn settle(&self, store: &mut EventStore) -> Result<Task, Error> {
        // The move of the branch is finished before the task ends, so that this is done again if
        // this daemon is killed too. Whether a merge was interrupted is left to who opens the
        // worktree next: for that, Git reads every file, which can run filters, and the daemon
        // would start only after it.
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
                let logs = self.nook.task_logs(self.project, self.task.id);
                tokens::record_left(
                    store,
                    self.task.id,
                    &task_log::run_dir(&logs, self.task.runs),
                    self.time_to_count,
                );
                let end = self.end_agent(ended, stopped)?;
                let end = store.end_of_start(self.task.id, end, false)?;
                self.end_run(end, compared.err())
            }
            (TaskState::Verifying, Ok(task)) if task.state != TaskState::Verifying => {
                return Ok(task);
            }
            (TaskState::Verifying, compared) => {
                // The end of the agent is recorded already.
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
            // The checks can wait for hours until their project is started, and a person can change
            // something meanwhile.
            store.forget_refs_read(self.task.id)?;
        }
        if let Some(error) = not_moved {
            // A person can go on in the worktree meanwhile.
            change.reason = format!("{}; {}", change.reason, describe(&error));
        }
        store.change_state(self.task.id, change)
    }

    fn reopen(&self) -> Result<TaskGit, Error> {
        let index = self.nook.task_index(self.project, self.task.id);
        TaskGit::reopen_as_it_is(self.task.id, self.git_dir, &self.task.worktree, index)
    }

    /// Records what changed as the run would have when its agent or its checks ended. The tasks
    /// that are still active are expected to change their branches. Returns the task, which is an
    /// Error if it was Verifying and a changed setting stops it.
    ///
    /// This can [ask the remote](Self::asks_with), and holds no lock meanwhile. If it fails, what
    /// could be is recorded all the same.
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
        // What the remote said before still holds.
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
        // Nobody knows anymore what was heard.
        let heard = HeardOfRefs::Nothing;
        // If nobody knows whether a setting changed, the remote can be another repository.
        let mut asks_with = self.asks_with.filter(|environment| {
            let to_ask = || snapshot.to_ask(&changes, heard, self.git_dir, environment);
            git.is_ok() && !to_ask().is_empty()
        });
        if asks_with.is_some() {
            // With no record of it, the remote is asked again and again.
            store.ensure_writable(id)?;
            if *self.agent_may_run {
                asks_with = None;
            }
            // Until the agent had ended, it could change all of it, also where the remote is.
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

    /// `stopped` is `None` if nobody is known to have stopped it.
    fn end_agent(
        &self,
        ended: Option<StateChanged>,
        stopped: Option<StopOf>,
    ) -> Result<StateChanged, Error> {
        // What a successful agent left is not committed here.
        let after = " after the agent had finished";
        Ok(match (ended, stopped) {
            // The user stopped the task before this was recorded.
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
                // only once the settings were read. If they are not kept anymore, what it changed
                // was compared already.
                change.with_failure((!self.task.talks).then_some(Failure::Agent))
            }
        })
    }

    /// Nothing follows by itself while a process of the run may still run, nor if nobody knows
    /// whether the settings changed or who stopped the task (`not_compared`).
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
    /// they run on the merge with that, which is not recorded as the commit yet. Fails if they must
    /// not begin again.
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
                    // The text of that error is about the settings.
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
            // The commit of these changes is not recorded.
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
