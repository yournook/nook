//! A person, or a lead for them, holds a task back from the merge that Nook does by itself, or ends
//! that, see `docs/task-model.md#what-nook-merges-by-itself`.

use nook_protocol::event::Event;

use super::{Pushing, Scheduler};
use crate::Error;
use crate::records::pull_request::{PullRequestState, PullRequestStatus};
use crate::records::task::{Seen, Task, TaskId};
use crate::repository::project::{ProjectName, Registry};
use crate::system::error::describe;

impl Scheduler {
    /// A hold counts from when this returns. Once Nook has asked GitHub for the merge, or is about
    /// to, it is refused, because nothing could keep GitHub from it.
    ///
    /// Only the end of a hold is for the run that was `seen`, because nook may then merge what the
    /// task has. A hold is safe whatever the task does now, and holds every later run too.
    pub(crate) async fn hold_merge(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        held: bool,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            // Nook begins no merge meanwhile.
            let alone = if held && store.task(id)?.has_begun_to_merge() {
                Some(this.ensure_not_merged(&project, id)?)
            } else {
                None
            };
            let task = {
                // A merge begins only after it has taken its place in there.
                let running = this.running();
                let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
                let is_merging =
                    alone.is_none() && running.pushing.contains(&(project.clone(), id));
                store.record_all_checked(id, |task| {
                    if !held {
                        seen.ensure_still(task)?;
                    }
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

    /// Nook has asked GitHub for the merge. If that had no answer, only GitHub knows what became of
    /// it, so a hold counts only if GitHub says that the pull request is open.
    fn ensure_not_merged(&self, project: &ProjectName, id: TaskId) -> Result<Pushing<'_>, Error> {
        let may_be = |why: &str| {
            Error::other(format!(
                "nook has asked GitHub to merge task {id}, so the merge may be under way already, \
                 and the task is not held back: {why}"
            ))
        };
        let pushing = Pushing::new(self, project, id).map_err(|error| match error {
            Error::PushInProgress { .. } => is_merging_now(id),
            error => error,
        })?;
        match self.ask_anew(project, id) {
            Ok(Some(status)) if status.state == PullRequestState::Open => Ok(pushing),
            Ok(Some(_)) => Err(may_be("the pull request is not open anymore")),
            Ok(None) => Err(may_be("GitHub does not show the pull request")),
            Err(error) => Err(may_be(&describe(&error))),
        }
    }
}

fn is_merging_now(id: TaskId) -> Error {
    Error::other(format!(
        "nook is merging task {id} now, so it cannot be held back anymore"
    ))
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
        return Err(is_merging_now(id));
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
