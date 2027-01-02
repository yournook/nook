//! A person, or a lead for them, holds a task back from the merge that Nook does by itself, or ends
//! that, see `docs/task-model.md#what-nook-merges-by-itself`.

use nook_protocol::event::Event;

use super::Scheduler;
use crate::Error;
use crate::records::pull_request::PullRequestStatus;
use crate::records::task::{Task, TaskId};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// A hold counts from when this returns. Once Nook has asked GitHub for the merge, or is about
    /// to, it is refused, because nothing could keep GitHub from it.
    pub(crate) async fn hold_merge(
        &self,
        project: ProjectName,
        id: TaskId,
        held: bool,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            let task = {
                // A merge begins only after it has taken its place in there.
                let running = this.running();
                let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
                let is_merging = running.pushing.contains(&(project.clone(), id));
                store.record_all_checked(id, |task| {
                    ensure_may_change(task, held, is_merging)?;
                    let changes = task.change_merge_holds(held).into_iter();
                    Ok(changes.map(Event::MergeHeld).collect())
                })?
            };
            if !held {
                this.try_merge_soon(&project, id);
                this.0.pushed.notify_one();
            }
            Ok(task)
        })
        .await
    }
}

fn ensure_may_change(task: &Task, held: bool, is_merging: bool) -> Result<(), Error> {
    let id = task.id;
    if task.state.is_closed() {
        return Err(Error::other(format!("task {id} is {}", task.state)));
    }
    if !held {
        return Ok(());
    }
    if is_merging && task.has_begun_to_merge() {
        let now = format!("nook is merging task {id} now, so it cannot be held back anymore");
        return Err(Error::other(now));
    }
    let status = task.pull_request_status.as_ref();
    if status.is_some_and(PullRequestStatus::is_in_merge_queue) {
        return Err(Error::other(format!(
            "the pull request of task {id} is in the merge queue, so only GitHub can keep it from \
             the merge; take it out of the queue there"
        )));
    }
    Ok(())
}
