//! The decision of a person about a task that needs review.

use super::Scheduler;
use crate::Error;
use crate::decision;
use crate::event::Verdict;
use crate::project::{ProjectName, Registry};
use crate::task::{Task, TaskId};

impl Scheduler {
    /// Records the decision of a person about a task that needs review, as
    /// [`decision::decide`] does, and returns the task after it, and whether Nook now
    /// pushes it to a pull request without being asked.
    ///
    /// The branch is looked at first, because the decision comes after whatever a person has
    /// pushed until then. A branch or a `nook.toml` that cannot be read does not stop a decision.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and as [`decision::decide`] does.
    pub async fn decide(
        &self,
        project: ProjectName,
        id: TaskId,
        shown: Option<u32>,
        verdict: Verdict,
    ) -> Result<(Task, bool), Error> {
        let is_branch_read = self.reads_new_commits(&project, id).await;
        self.blocking(move |this| this.decide_now(&project, (id, is_branch_read), shown, verdict))
            .await
    }

    fn decide_now(
        &self,
        project: &ProjectName,
        (id, is_branch_read): (TaskId, bool),
        shown: Option<u32>,
        verdict: Verdict,
    ) -> Result<(Task, bool), Error> {
        let registered = Registry::load(&self.0.nook)?.find_by_name(project)?;
        let mut store = self.open_store(project)?;
        let lock = self.0.nook.project_lock(project);
        let (repo, about) = (&registered.git_dir, (id, is_branch_read));
        let task = decision::decide(&mut store, &lock, repo, about, shown, verdict)?;
        // The decision is recorded, so it is no error if this cannot be found out.
        let is_pushed = { self.tasks_to_push_of(project) }.is_ok_and(|tasks| tasks.contains(&id));
        self.0.to_push.notify_one();
        // An approval can be what other tasks waited for.
        self.start_queued_of_now(project);
        Ok((task, is_pushed))
    }
}
