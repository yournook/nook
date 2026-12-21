//! The decision of a person about a task that needs review.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::decision;
use crate::event::Verdict;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
use crate::protocol::TaskDecided;
use crate::task::TaskId;

impl Scheduler {
    /// Records the decision of a person about a task that needs review, as
    /// [`decision::decide`] does, and returns the task after it.
    ///
    /// A `nook.toml` that cannot be read does not stop a decision.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project, and the
    /// errors of [`decision::decide`].
    ///
    /// # Panics
    ///
    /// Panics if deciding panics.
    pub async fn decide(
        &self,
        project: ProjectName,
        id: TaskId,
        shown: Option<u32>,
        verdict: Verdict,
    ) -> Result<TaskDecided, Error> {
        let this = self.clone();
        spawn_blocking(move || this.decide_now(&project, id, shown, verdict))
            .await
            .expect("deciding about a task does not panic")
    }

    fn decide_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        shown: Option<u32>,
        verdict: Verdict,
    ) -> Result<TaskDecided, Error> {
        let registered = Registry::load(&self.0.nook)?.find_by_name(project)?;
        let mut store = self.open_store(project)?;
        let lock = self.0.nook.project_lock(project);
        let task = decision::decide(&mut store, &lock, &registered.git_dir, id, shown, verdict)?;
        // The decision is recorded, so it is no error if this cannot be found out.
        let is_pushed = { self.tasks_to_push_of(project) }.is_ok_and(|tasks| tasks.contains(&id));
        self.0.to_push.notify_one();
        Ok(TaskDecided {
            task: task.into(),
            is_pushed,
        })
    }
}
