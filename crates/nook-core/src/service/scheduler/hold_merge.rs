//! A person, or a lead for them, holds a task back from the merge that Nook does by itself, or ends
//! that, see `docs/task-model.md#what-nook-merges-by-itself`.

use nook_protocol::event::Event;

use super::Scheduler;
use crate::Error;
use crate::records::task::{Seen, Task};
use crate::repository::project::{ProjectName, Registry};
use crate::run::by_hand::files::FilesAt;
use crate::service::protocol::Request;

impl Scheduler {
    /// What a person has to know before they agree to the `request` of a lead: what a release would
    /// let Nook merge. Nothing for every other request.
    pub(crate) async fn to_know_before(&self, request: &Request) -> Result<Vec<String>, Error> {
        let Request::HoldMerge {
            project,
            task,
            held: false,
            shown,
            ..
        } = request
        else {
            return Ok(Vec::new());
        };
        let (project, id, shown) = (project.clone(), *task, shown.clone());
        self.blocking(move |this| {
            let task = this.open_store(&project)?.task(id)?;
            let holds = task.holds_shown(&shown).into_iter();
            Ok(holds.map(|hold| hold.why().to_string()).collect())
        })
        .await
    }

    /// Nook asks GitHub for no merge after a hold was recorded. If it has asked before, the merge
    /// can still come, see [`Task::is_held_too_late`].
    ///
    /// Only the end of a hold is for the run that was `seen`, because nook may then merge what the
    /// task has. A hold is safe whatever the task does now, and holds every later run too.
    ///
    /// A release ends the holds with the numbers `shown`. If nobody knew what the files were, it
    /// counts for them as they are at this moment: what somebody changes later holds the task back
    /// again.
    pub(crate) async fn hold_merge(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        held: bool,
        shown: Vec<u64>,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        self.blocking(move |this| {
            let registered = Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            if !held {
                let files = FilesAt {
                    nook: &this.0.nook,
                    project: &project,
                    repo: &registered.git_dir,
                    in_gates: false,
                };
                let (task, history) = (store.task(id)?, store.history(id)?);
                if let Some(files) = files.files_to_release(&task, &history, &shown) {
                    files.accept();
                }
            }
            let mut task = store.record_all_checked(id, |task| {
                if !held {
                    seen.ensure_still(task)?;
                }
                if task.state.is_closed() {
                    return Err(Error::other(format!("task {id} is {}", task.state)));
                }
                let changes = task.change_merge_holds(held, &shown).into_iter();
                Ok(changes.map(Event::MergeHeld).collect())
            })?;
            // The answer says who merges it now, like [`Self::tasks`].
            task.project_is_stopped = store.stop()?.is_some();
            task.not_merged = this.why_not_merged(&project, &task);
            this.try_merge_soon(&project, id);
            this.0.pushed.notify_one();
            Ok(task)
        })
        .await
    }
}
