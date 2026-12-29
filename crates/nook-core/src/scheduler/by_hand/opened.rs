//! Following the pull request of a passed task whose commit a person has pushed, whoever opened it.
//!
//! If Nook pushes the task itself, that push finds the open pull request of the branch. This is for
//! all others, such as those of a project with `auto = false`. Nothing is pushed here.
//!
//! If Nook knows the pull request already, GitHub is not asked. Otherwise it is asked for the one of
//! the branch when the task has passed, and then less and less often, because a person can also open
//! it later or never. By then, it can also be merged. That is recorded like an open one, and the
//! next question about it says how it is.

use std::collections::HashMap;
use std::sync::PoisonError;
use std::time::Duration;

use tokio::time::Instant;

use super::refs;
use crate::Error;
use crate::by_hand::pushed;
use crate::config::load_project;
use crate::error::describe;
use crate::project::{Project, ProjectName, Registry};
use crate::pull_request::{is_as_before, opened_by_hand};
use crate::scheduler::{FOLLOW_INTERVAL, Pushing, Scheduler};
use crate::task::TaskId;

/// The longest wait before GitHub is asked again for the pull request of a branch.
const LONGEST_WAIT: Duration = Duration::from_hours(1);

/// When GitHub is asked again for the pull requests of the tasks that have none.
#[derive(Debug, Default)]
pub(in crate::scheduler) struct Asked(HashMap<(ProjectName, TaskId), Next>);

#[derive(Debug)]
struct Next {
    /// The commit that a person has pushed. For another one, everything begins anew.
    commit: String,
    wait: Duration,
    at: Instant,
}

impl Asked {
    /// Whether GitHub is to be asked at `now` for the pull request that has `commit` of the task
    /// `key`. Then the next time is later.
    fn is_due(&mut self, key: (ProjectName, TaskId), commit: &str, now: Instant) -> bool {
        let known = self.0.get(&key).filter(|next| next.commit == commit);
        if known.is_some_and(|next| now < next.at) {
            return false;
        }
        let wait = known.map_or(FOLLOW_INTERVAL, |next| (next.wait * 2).min(LONGEST_WAIT));
        let next = Next {
            commit: commit.to_owned(),
            wait,
            at: now + wait,
        };
        self.0.insert(key, next);
        true
    }
}

impl Scheduler {
    /// The passed tasks of every project whose commit a person has pushed, and whose pull request
    /// is to be looked for now. Those that Nook pushes itself, which are `left` to it, are not among
    /// them.
    pub(in crate::scheduler) fn tasks_to_follow(
        &self,
        left: &[(ProjectName, TaskId)],
    ) -> Vec<(ProjectName, TaskId)> {
        // Whoever looks for the tasks to push has said in the log why it cannot be read.
        let Ok(registry) = Registry::load(&self.0.nook) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for project in registry.projects() {
            if self.look_for_database(&project.name) != Some(true) {
                continue;
            }
            match self.tasks_to_follow_of(&project, left) {
                Ok(tasks) => found.extend(tasks.into_iter().map(|id| (project.name.clone(), id))),
                Err(error) => tracing::warn!(
                    project = project.name.as_str(),
                    error = describe(&error),
                    "could not find the tasks that were pushed by hand"
                ),
            }
        }
        found
    }

    fn tasks_to_follow_of(
        &self,
        project: &Project,
        left: &[(ProjectName, TaskId)],
    ) -> Result<Vec<TaskId>, Error> {
        let mut tasks = self.open_store(&project.name)?.tasks()?;
        tasks.retain(|task| {
            let is_left = left.contains(&(project.name.clone(), task.id));
            !is_left && pushed::lacks_passed_commit(task).is_some()
        });
        if tasks.is_empty() {
            // Without starting git.
            return Ok(Vec::new());
        }
        let refs = refs(&project.git_dir)?;
        let mut asked = self.0.asked.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        tasks.retain(|task| {
            let key = (project.name.clone(), task.id);
            let commit = pushed::may_be_to_follow(task, refs.on_remote_of(task));
            commit
                .is_some_and(|commit| task.pull_request.is_some() || asked.is_due(key, commit, now))
        });
        Ok(tasks.iter().map(|task| task.id).collect())
    }

    /// Follows the pull request that has the commit of the passed task `id`, if there is one.
    pub(in crate::scheduler) fn follow_opened(&self, project: &ProjectName, id: TaskId) {
        // Whoever pushes it now records its pull request.
        let Ok(mut pushing) = Pushing::new(self, project, id) else {
            return;
        };
        // It would find the same task again at once.
        pushing.looks_again = false;
        if let Err(error) = self.try_follow_opened(project, id) {
            tracing::warn!(
                project = project.as_str(),
                task = %id,
                error = describe(&error),
                "could not look for the pull request of a branch that was pushed by hand"
            );
        }
    }

    fn try_follow_opened(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let registered = Registry::load(&self.0.nook)?.find_by_name(project)?;
        let repo = &registered.git_dir;
        let mut store = self.open_store(project)?;
        let task = store.task(id)?;
        let refs = refs(repo)?;
        let history = store.history(id)?;
        let Some(commit) = pushed::to_follow(&task, &history, refs.on_remote_of(&task)) else {
            return Ok(());
        };
        let events = store.events(id)?;
        // One that is open or that Nook knows is followed also while the settings cannot be read.
        let base =
            || load_project(&self.0.nook, project).map(|(_, it)| it.base_branch().to_owned());
        let opened = opened_by_hand(repo, &self.0.environment, (&task, &events), commit, base)?;
        let Some((pull_request, status)) = opened else {
            return Ok(());
        };
        let url = pull_request.url.clone();
        // GitHub can have taken a while.
        if store.record_push_if(id, pull_request, status, |now| is_as_before(now, &task))? {
            tracing::info!(task = %id, url, "follows the pull request that has what was pushed by hand");
            self.0.pushed.notify_one();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
