//! A person, or a lead for them, holds a task back from the merge that Nook does by itself, or ends
//! that, see `docs/task-model.md#what-nook-merges-by-itself`.

use nook_protocol::event::{Event, Origin};

use super::Scheduler;
use crate::Error;
use crate::records::task::{Task, TaskId};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Nook asks GitHub for no merge after a hold was recorded. If it has asked before, the merge
    /// can still come, see [`Held::ByPerson`](crate::records::pull_request::Held::ByPerson).
    ///
    /// A release without `shown` is one of every reason.
    pub(crate) async fn hold_merge(
        &self,
        project: ProjectName,
        id: TaskId,
        held: bool,
        shown: Option<Vec<Origin>>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            let task = store.record_all_checked(id, |task| {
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
