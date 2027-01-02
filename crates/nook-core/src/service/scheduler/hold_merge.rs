//! A person, or a lead for them, holds a task back from the merge that Nook does by itself, or ends
//! that, see `docs/task-model.md#what-nook-merges-by-itself`.

use nook_protocol::event::{Event, Origin};

use super::Scheduler;
use crate::Error;
use crate::records::task::{Seen, Task};
use crate::repository::project::{ProjectName, Registry};
use crate::run::by_hand::files::FilesAt;

impl Scheduler {
    /// Nook asks GitHub for no merge after a hold was recorded. If it has asked before, the merge
    /// can still come, see [`Task::is_held_too_late`].
    ///
    /// Only the end of a hold is for the run that was `seen`, because nook may then merge what the
    /// task has. A hold is safe whatever the task does now, and holds every later run too.
    ///
    /// A release without `shown` is one of every reason. It counts for the files as they are at this
    /// moment: what somebody changes later holds the task back again.
    pub(crate) async fn hold_merge(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        held: bool,
        shown: Option<Vec<Origin>>,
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
                if let Some(files) = files.files_to_release(&task, &history) {
                    files.accept();
                }
            }
            let task = store.record_all_checked(id, |task| {
                if !held {
                    seen.ensure_still(task)?;
                }
                if task.state.is_closed() {
                    return Err(Error::other(format!("task {id} is {}", task.state)));
                }
                let changes = task.change_merge_holds(held, shown.as_deref()).into_iter();
                Ok(changes.map(Event::MergeHeld).collect())
            })?;
            this.try_merge_soon(&project, id);
            this.0.pushed.notify_one();
            Ok(task)
        })
        .await
    }
}
