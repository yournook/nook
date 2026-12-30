//! Bringing newer changes of the earlier tasks into a task that started from them, see
//! [`crate::run::earlier`]. A person asks for it, or Nook does before it pushes the task.
//!
//! The merge is made before the task runs again, because it can find a conflict. Then no run
//! starts, and the agent of the task can solve it with a fix.

use nook_protocol::event::Event;

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::records::config::load_project;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::project::ProjectName;
use crate::run::earlier::{self, Merged};
use crate::run::recheck;
use crate::run::start::{Start, Starts};

impl Scheduler {
    /// Merges what the earlier tasks changed since into the branch of the task, and runs its
    /// checks again, as a new run of the task. Returns the task, which is then Verifying,
    /// without waiting for the checks.
    ///
    /// # Errors
    ///
    /// Fails if Git is too old, if the task did not start from the changes of another one or
    /// has them all, if they conflict, which is recorded so that a fix can solve it, if one of the earlier
    /// tasks is not done, if the task is not Needs review, Passed, or Failed or a person
    /// rejected it, and as [`Scheduler::recheck`] does.
    pub async fn update(&self, project: ProjectName, id: TaskId) -> Result<Task, Error> {
        let reason = "the user asked for the new changes of the tasks that it needs";
        self.blocking(move |this| {
            let (_, loaded) = load_project(&this.0.nook, &project)?;
            this.ensure_git(&loaded.config)?;
            this.bring_up_to_date(&project, id, reason, |_, _, again| Ok(again))
        })
        .await
    }

    /// Does what [`Scheduler::update`] does, for this `reason`. `as_asked` gets the run before it is
    /// recorded, and can refuse it or say who asked for it.
    pub(super) fn bring_up_to_date(
        &self,
        project: &ProjectName,
        id: TaskId,
        reason: &str,
        as_asked: impl Fn(&Task, &History, Again) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        let (task, history) = (store.task(id)?, store.history(id)?);
        ensure_updatable(&task, &history)?;
        let (commit, changes) = recheck::verified(id, &history)?;
        // The merge below makes commits, and Nook tries it again and again.
        self.ensure_room(&registered, &loaded.config, &store, id)?;
        let starts = Starts {
            repo: &registered.git_dir,
            base: loaded.base_branch(),
            environment: &self.0.environment,
        };
        let built_on = match starts.find_newer(&store, &task, &changes.base_commit)? {
            Start::At(built_on) => built_on,
            Start::Conflict(conflict) => {
                return Err(Error::other(format!("{conflict}; correct one of them")));
            }
        };
        let recorded = task.built_on(&changes.base_commit);
        let merged = earlier::update(starts.repo, id, None, built_on, commit, &recorded)?;
        let update = match merged {
            Merged::To(update) => update,
            Merged::Nothing => {
                return Err(Error::other(format!(
                    "task {id} already has the last changes of the tasks that it needs"
                )));
            }
            Merged::Conflict(conflict) => {
                let refused = Error::other(format!(
                    "the last changes of {} conflict with those of task {id} in {}; a fix, in \
                     the terminal UI or with `nook task fix {id}`, lets its agent solve that",
                    conflict.built_on.tasks(),
                    conflict.files.join(", ")
                ));
                let found = Event::UpdateConflicted(Box::new(conflict));
                store.record_if(id, vec![found], |now| {
                    (now.state, &now.commit) == (task.state, &task.commit)
                })?;
                return Err(refused);
            }
        };
        self.run_again_by_itself(project, id, |task, history, _, _| {
            ensure_updatable(task, history)?;
            let (now, _) = recheck::verified(id, history)?;
            if now != update.commit {
                return Err(Error::other(format!(
                    "task {id} has another commit by now, so it was not updated; try again"
                )));
            }
            let again = Again {
                reason: reason.to_owned(),
                runs: Runs::Update(update.clone()),
            };
            as_asked(task, history, again)
        })
    }
}

pub(crate) fn ensure_updatable(task: &Task, history: &History) -> Result<(), Error> {
    let id = task.id;
    if task.earlier.is_empty() {
        return Err(Error::other(format!(
            "task {id} did not start from the changes of another task"
        )));
    }
    if !matches!(
        task.verdict_state(),
        TaskState::NeedsReview | TaskState::Passed | TaskState::Failed
    ) {
        return Err(Error::other(format!(
            "task {id} {}; only a task that needs review, passed, or failed can be updated",
            task.describe_state()
        )));
    }
    if history.rejection().is_some() {
        return Err(Error::other(format!(
            "task {id} was rejected by the user, so it is not updated"
        )));
    }
    if let Some(conflict) = task.base_conflict() {
        // Its merge would conflict as well, or say nothing about this one anymore.
        return Err(Error::other(format!(
            "{}, and that comes before an update of task {id}; a fix, in the terminal UI or with \
             `nook task fix {id}`, lets its agent solve it",
            conflict.describe()
        )));
    }
    Ok(())
}
