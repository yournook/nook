//! A stop ends the whole run, but if the checks have to run after a conversation in which nothing
//! happened, it was for the conversation and [ends with it](Interruption::ends_with_conversation).
//! The next one stops the checks.

use std::future::{pending, poll_fn};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, ready};

use tokio::sync::watch;

use crate::records::store::EventStore;
use crate::records::task::Task;

/// The returned future can be awaited again after it has completed.
pub(crate) fn lasting(cancel: impl Future<Output = ()>) -> impl Future<Output = ()> {
    let mut left = Some(Box::pin(cancel));
    poll_fn(move |context| {
        if let Some(cancel) = &mut left {
            ready!(cancel.as_mut().poll(context));
            left = None;
        }
        Poll::Ready(())
    })
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Interruption {
    stop: watch::Sender<Stop>,
    /// Held from before the store keeps or forgets a stop until the run is told. Otherwise a stop
    /// could be told and forgotten, and the next daemon would go on with what the user stopped.
    keeping: Arc<Mutex<()>>,
}

#[derive(Debug, Default)]
enum Stop {
    #[default]
    Nothing,
    /// The conversation is over, with the task as it was then, and its checks run.
    Conversation(Box<Task>),
    Task,
    /// The whole project, in which no check starts anymore.
    Project,
}

impl Stop {
    fn ends_the_run(&self) -> bool {
        matches!(self, Self::Task | Self::Project)
    }
}

impl Interruption {
    /// First `keep` has to [keep](EventStore::keep_stop) the stop, because the daemon can be killed
    /// while the step ends. If it returns `false`, the task had ended, and this stops nothing.
    pub(crate) fn stop_task(&self, keep: impl FnOnce() -> bool) -> bool {
        let _keeping = self.keeping();
        let is_kept = keep();
        if is_kept {
            self.stop.send_if_modified(|stop| {
                let is_new = !stop.ends_the_run();
                if is_new {
                    *stop = Stop::Task;
                }
                is_new
            });
        }
        is_kept
    }

    /// First `keep` has to [keep](EventStore::keep_stop) the stop, as in
    /// [`stop_task`](Self::stop_task).
    pub(crate) fn stop_with_project(runs: &[&Self], keep: impl FnOnce()) {
        let _keeping: Vec<_> = runs.iter().map(|run| run.keeping()).collect();
        keep();
        for run in runs {
            run.stop.send_replace(Stop::Project);
        }
    }

    pub(crate) fn requested(&self) -> impl Future<Output = ()> + use<> {
        let mut stop = self.stop.subscribe();
        async move {
            if stop.wait_for(Stop::ends_the_run).await.is_err() {
                // The scheduler closed, so no interruption comes.
                pending::<()>().await;
            }
        }
    }

    /// A stop of the task was only for its conversation, after which `task` is Verifying. A stop of
    /// the whole project stays, because whoever asked for that waits until nothing runs anymore.
    ///
    /// A stop that comes at the same time is either for the conversation too, or it is told to the
    /// run after this and stops the checks. That the daemon stops is not forgotten.
    pub(crate) fn ends_with_conversation(&self, store: &mut EventStore, task: &Task) {
        let _keeping = self.keeping();
        let is_of_task = matches!(*self.stop.borrow(), Stop::Task);
        if is_of_task {
            store.forget_stop_of_user(task.id);
            let over = Stop::Conversation(Box::new(task.clone()));
            self.stop.send_replace(over);
        }
    }

    /// Returns the task as it was when only its conversation ended.
    pub(crate) async fn conversation_stopped(&self) -> Task {
        let mut stop = self.stop.subscribe();
        loop {
            if let Stop::Conversation(task) = &*stop.borrow_and_update() {
                return (**task).clone();
            }
            stop.changed().await.expect("this is a sender");
        }
    }

    pub(crate) fn is_of_same_run(&self, other: &Self) -> bool {
        self.stop.same_channel(&other.stop)
    }

    fn keeping(&self) -> MutexGuard<'_, ()> {
        // A panic leaves nothing half done under this lock.
        self.keeping.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_requested(&self) -> bool {
        self.stop.borrow().ends_the_run()
    }
}

#[cfg(test)]
mod tests;
