use std::path::Path;

use nook_protocol::event::{Decider, Decision, StateChanged, Verdict};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Seen, Task, TaskId, TaskState};
use crate::repository::branch::ensure_at;
use crate::system::lock::ProjectLock;

pub(crate) mod event;

/// `shown` is the run whose results the person saw, as in [`Task::runs`], and the decision is
/// refused if it is not the last one, whatever the task does in that. The commit would not tell,
/// because a recheck judges the same one again.
///
/// An approval also needs the task branch to still point to the last recorded commit, so that
/// nothing that was not checked is approved.
///
/// The notes on lines that are not settled go along with a rejection, so that the agent gets them
/// whoever rejects the task, and however.
///
/// `lock` is that of [`NookDir::project_lock`](crate::system::paths::NookDir::project_lock). The
/// [`ProjectLock`] is held while the task is read and changed, so that the task is not cleaned
/// meanwhile.
pub fn decide(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    id: TaskId,
    shown: Option<u32>,
    verdict: Verdict,
) -> Result<Task, Error> {
    let _lock = ProjectLock::acquire(lock)?;
    let task = store.task(id)?;
    Seen {
        task: id,
        run: shown,
    }
    .ensure_still(&task)?;
    let commit = ensure_decidable(&task, &store.history(id)?)?.to_owned();
    if matches!(verdict, Verdict::Approved { .. }) {
        ensure_at(repo, id, &task.branch, &commit, "approved")?;
    }
    let verdict = match verdict {
        Verdict::Rejected { reason } => {
            let reason = task.why_rejected(&reason);
            if reason.is_empty() {
                return Err(Error::other(format!(
                    "say why task {id} is rejected, or write a note on a line"
                )));
            }
            Verdict::Rejected { reason }
        }
        approved @ Verdict::Approved { .. } => approved,
    };
    let decision = Decision {
        by: Decider::User,
        commit,
        verdict,
    };
    store.change_state(id, StateChanged::decided(task.state, decision)?)
}

fn ensure_decidable<'a>(task: &Task, history: &'a History) -> Result<&'a str, Error> {
    let id = task.id;
    if task.state != TaskState::NeedsReview {
        return Err(Error::other(format!(
            "task {id} is {}; only a task that needs review can be approved or rejected",
            task.state
        )));
    }
    { history.found.commit.as_deref() }
        .ok_or_else(|| Error::other(format!("task {id} has no recorded commit")))
}
