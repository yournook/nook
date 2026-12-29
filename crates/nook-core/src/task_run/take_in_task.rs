//! Taking in another task whose pull request GitHub is about to merge, before the gates.
//!
//! [`crate::taken_in`] says which tasks that is about. The task gets the commit of the other one only if
//! the two conflict, so there is always something for its agent to solve, and Nook itself moves no
//! branch here. If the agent cannot be [asked](super::solve), nothing is taken in: the one that is
//! merged later takes in the base branch then, as without this.
//!
//! As with the base branch, this holds no run up: what fails is only logged. Until the dependency, the
//! conflict, and the question to the agent are recorded, which is one transaction, there are only
//! objects that nothing points to. So a daemon that is killed before that leaves the task as it was, and
//! one that is killed after it leaves a task whose agent is to solve a conflict.

use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::SystemTime;

use super::move_branch::goes_on;
use super::solve::{Ask, question};
use super::take_in::LIMIT;
use super::{Before, TaskRun};
use crate::Error;
use crate::bases::{has_commit, is_ancestor};
use crate::config::LoadedConfig;
use crate::during::git_step::Worked;
use crate::earlier::event::{BuiltOn, Taken, UpdateConflict};
use crate::error::describe;
use crate::event::{CommitRecorded, DiffSummary};
use crate::github::lines;
use crate::refs;
use crate::start::{commit_tree, merge, needed_by};
use crate::store::EventStore;
use crate::taken_in::Merging;
use crate::task::{Task, TaskId, TaskState};

/// What the other tasks are merged with.
#[derive(Debug)]
struct Own {
    repo: PathBuf,
    id: TaskId,
    /// The commit of the task.
    commit: String,
    /// What that is built on.
    recorded: BuiltOn,
}

impl TaskRun<'_> {
    /// Lets the Verifying `task`, which has the `recorded` commit with these `changes`, come after
    /// another one that it conflicts with, if there is one whose pull request is about to be merged, and
    /// asks its agent to solve that. Returns the task if it is not Verifying anymore: it is Running if
    /// the agent is asked, and otherwise it has ended.
    pub(super) async fn take_task_in(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        before: &Before,
        (recorded, changes): (&CommitRecorded, &DiffSummary),
    ) -> Result<Option<Task>, Error> {
        let found = self.conflicting_task(store, task, loaded, (recorded, changes));
        let (other, conflict) = match found.await {
            Ok(Some(found)) => found,
            Ok(None) => return Ok(None),
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(task = %task.id, error, "could not take another task in");
                return Ok(None);
            }
        };
        let history = store.history(task.id)?;
        let may_ask = self.may_ask(&history, loaded, &before.git, &conflict.commit);
        if may_ask.await != Ask::Yes {
            return Ok(None);
        }
        let change = match question(task, &history, loaded, &conflict) {
            Ok(change) => change,
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(task = %task.id, error, "could not ask the agent to take a task in");
                return Ok(None);
            }
        };
        // The next agent is compared with what is there when it starts.
        let refs = self.changed_refs(task, before).await?;
        let compared = refs::record(store, task.clone(), refs)?;
        if compared.state != TaskState::Verifying {
            return Ok(Some(compared));
        }
        match store.take_in_task(task.id, loaded.base_branch(), &other, conflict, change) {
            Err(Error::ProjectStopped { .. }) => Ok(None),
            taken => taken,
        }
    }

    /// The first task that `task` can take in and that conflicts with it, and that conflict.
    async fn conflicting_task(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        (recorded, changes): (&CommitRecorded, &DiffSummary),
    ) -> Result<Option<(Merging, UpdateConflict)>, Error> {
        let task_now = store.task(task.id)?;
        let is_on = loaded.config.take_in_base && !changes.files.is_empty();
        if !is_on || !task_now.may_take_in() {
            return Ok(None);
        }
        let tasks = store.tasks()?.into_iter().map(|it| (it.id, it)).collect();
        let mut others = Merging::others(&tasks, task.id, loaded.base_branch());
        {
            let questions = self.questions.lock();
            let questions = questions.unwrap_or_else(PoisonError::into_inner);
            let now = SystemTime::now();
            others.retain(|other| questions.knows(self.project, other.task, now));
        }
        if others.is_empty() {
            return Ok(None);
        }
        let own = Own {
            repo: self.git_dir.clone(),
            id: task.id,
            commit: recorded.commit.clone(),
            recorded: task_now.built_on(&changes.base_commit),
        };
        let work = move |_: &Path| own.first_conflict(others);
        let found = self.run_git(store, task, LIMIT, self.interruption(), work);
        match found.await? {
            Worked::Done(found) => found,
            Worked::TimedOut => Err(Error::other(format!(
                "it took longer than {} s",
                LIMIT.as_secs()
            ))),
            // It makes objects only, so the gates can run beside it.
            Worked::GoesOn(error) => Err(goes_on(error)),
        }
    }
}

impl Own {
    /// The first of `others` that conflicts with the task. Those that do not stay independent.
    fn first_conflict(
        &self,
        others: Vec<Merging>,
    ) -> Result<Option<(Merging, UpdateConflict)>, Error> {
        for other in others {
            if !has_commit(&self.repo, &other.commit)? {
                continue;
            }
            let Some(start) = self.start_with(&other.commit)? else {
                return Ok(None);
            };
            let merged = merge(&self.repo, &start, &self.commit, &start)?;
            if merged.files.is_empty() {
                continue;
            }
            let conflict = UpdateConflict {
                commit: self.commit.clone(),
                built_on: self.built_on(start, &other),
                files: lines(&merged.files),
                base: None,
                taken_in: Some(other.task),
                left_in: None,
                not_asked: None,
            };
            return Ok(Some((other, conflict)));
        }
        Ok(None)
    }

    /// A commit with what the task is built on and with `commit`. `None` if these two conflict, which
    /// is nothing that the agent of this task can solve.
    fn start_with(&self, commit: &str) -> Result<Option<String>, Error> {
        let (repo, start) = (&*self.repo, &*self.recorded.start);
        if is_ancestor(repo, start, commit)? {
            return Ok(Some(commit.to_owned()));
        }
        let merged = merge(repo, start, start, commit)?;
        if !merged.files.is_empty() {
            return Ok(None);
        }
        let message = needed_by(self.id);
        commit_tree(repo, &message, &merged.tree, [start, commit]).map(Some)
    }

    /// What the task is built on once it has `start`, which has the changes of `other` too.
    fn built_on(&self, start: String, other: &Merging) -> BuiltOn {
        let mut of = self.recorded.of.clone();
        of.push(Taken {
            task: other.task,
            commit: Some(other.commit.clone()),
        });
        of.sort_by_key(|taken| taken.task);
        BuiltOn {
            start,
            of,
            from_github: None,
        }
    }
}

#[cfg(test)]
mod tests;
