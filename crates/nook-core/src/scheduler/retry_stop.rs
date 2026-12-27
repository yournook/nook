//! What a person can do while the automatic retries of a project are stopped, and what each task
//! says about that, see [`crate::retry_stop`]. The tests are beside those of the retries, in
//! `next_start/tests/retry_stop.rs`.

use super::Scheduler;
use super::run_again::{GoesOn, Runs};
use crate::Error;
use crate::event::{Retry, TakenConversation};
use crate::hold;
use crate::next_start::StartReason;
use crate::project::{ProjectName, Registry};
use crate::resume::{check_state, refuse};
use crate::retry::ensure_retryable;
use crate::retry_stop::resume as held;
use crate::status::TaskReport;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

/// A task for which a person asks for a run of its agent. It has ended, or it waits in the queue for
/// an automatic retry that the stop holds back, and the person takes over that run.
///
/// The same functions decide about both. What differs is only here.
#[derive(Clone, Copy)]
pub(super) struct Asked<'a> {
    pub(super) task: &'a Task,
    pub(super) history: &'a History,
    pub(super) is_held: bool,
}

impl<'a> Asked<'a> {
    /// `store` is that of the project.
    pub(super) fn of(
        store: &EventStore,
        task: &'a Task,
        history: &'a History,
    ) -> Result<Self, Error> {
        Ok(Self {
            is_held: store.holds_retry(task.id)?,
            ..Self::ended(task, history)
        })
    }

    /// A task that has ended, or for which Nook itself wants the run.
    pub(super) fn ended(task: &'a Task, history: &'a History) -> Self {
        Self {
            task,
            history,
            is_held: false,
        }
    }

    /// Whether the person talks to the agent. Nook had planned a held run without them.
    pub(super) fn talks(self) -> bool {
        !self.is_held && self.history.was_created_to_talk()
    }

    /// Whether Nook had planned the run that waits in a new conversation.
    pub(super) fn begins_anew(self) -> bool {
        self.is_held && self.history.goes_on_in().is_none()
    }

    pub(super) fn ensure_retryable(self) -> Result<(), Error> {
        if self.is_held {
            return Ok(());
        }
        ensure_retryable(self.task)
    }

    /// Fails unless a task in this state can be resumed.
    pub(super) fn ensure_resumable(self) -> Result<(), Error> {
        if self.is_held {
            return Ok(());
        }
        check_state(self.task.state).map_err(|why| self.refuse(&why))
    }

    /// The error for a person who wanted to resume the task, with `why` that is not possible.
    pub(super) fn refuse(self, why: &str) -> Error {
        if self.is_held {
            Error::other(held::refusal(self.task.id, why))
        } else {
            refuse(self.task, why)
        }
    }

    /// Refuses the text `new` if an agent in a new conversation could not get it. For a held run it
    /// is always recorded as a text of its own, also if it repeats an earlier one.
    pub(super) fn ensure_fits(self, new: &str) -> Result<(), Error> {
        if self.is_held {
            self.history.ensure_all_fits(new)
        } else {
            self.history.ensure_fits(new)
        }
    }

    /// The run for which the person asked, once it was looked at whether `retry` is possible.
    /// `triggers` and `goes_on` are as for [`Runs::Agent`].
    pub(super) fn runs(self, retry: Retry, triggers: (Trigger, Trigger), goes_on: GoesOn) -> Runs {
        if !self.is_held {
            return Runs::Agent(retry, triggers, goes_on);
        }
        let conversation = match goes_on {
            GoesOn::Yes => Some(TakenConversation::OrAsk),
            GoesOn::Anew => Some(TakenConversation::Gone),
            // As Nook had planned.
            GoesOn::OrAnew | GoesOn::No => None,
        };
        Runs::HeldRetry(retry, conversation)
    }
}

impl Scheduler {
    /// Lets Nook retry the tasks of `project` by itself again, those that wait in the queue in the
    /// order that they have by now. Does nothing if the retries are not stopped.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or the event store does.
    pub async fn allow_retries(&self, project: ProjectName) -> Result<(), Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            this.open_store(&project)?.allow_retries()?;
            this.0.to_start.notify_one();
            this.start_queued_of_now(&project);
            Ok(())
        })
        .await
    }

    /// Says on each of `tasks` of `project` that starts next as an automatic retry that those are
    /// stopped, if they are.
    pub(super) fn tell_retry_stop(&self, project: &ProjectName, tasks: &mut [&mut TaskReport]) {
        let is_retry = |task: &TaskReport| task.started_by_nook() == Some(StartReason::AutoRetry);
        if !tasks.iter().any(|task| is_retry(task)) {
            return;
        }
        let stop = { self.open_store(project) }.and_then(|store| store.retry_stop());
        // Without the store, nothing else can be said than what is recorded.
        let Ok(Some(stop)) = stop else {
            return;
        };
        for task in tasks.iter_mut().filter(|task| is_retry(task)) {
            task.starts.retry_stop = Some(stop);
            if task.state == TaskState::Queued {
                task.reason = hold::as_held_retry();
            }
        }
    }
}
