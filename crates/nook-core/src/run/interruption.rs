//! How a run hears that the user stops it, and whoever stopped it what came of that.
//!
//! A stop ends the whole run, with one exception. After a conversation in which nothing happened,
//! the checks can have to run all the same, for example because another repository changed that the
//! agent could read. The stop was for the conversation then, and
//! [ends with it](Interruption::ends_with_conversation). The next one stops the checks.

use std::future::{pending, poll_fn};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, ready};

use tokio::sync::watch;

use crate::records::store::EventStore;
use crate::records::task::Task;

/// `cancel`, which can be awaited again once it has completed, and then completes at once.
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

/// Reaches one run. Each clone is about the same run.
#[derive(Debug, Clone, Default)]
pub(crate) struct Interruption {
    stop: watch::Sender<Stop>,
    /// Held by whoever changes `stop`, from before the store keeps or forgets that until the run is
    /// told. Otherwise a stop could be told and forgotten, and the next daemon would go on with what
    /// the user stopped.
    keeping: Arc<Mutex<()>>,
}

/// What the user stopped last.
#[derive(Debug, Default)]
enum Stop {
    #[default]
    Nothing,
    /// The conversation of the run, which is over. The task was so then, and its checks run.
    Conversation(Box<Task>),
    /// The task.
    Task,
    /// Everything that runs in the project, in which no check starts anymore.
    Project,
}

impl Stop {
    fn ends_the_run(&self) -> bool {
        matches!(self, Self::Task | Self::Project)
    }
}

impl Interruption {
    /// Stops the task after `keep` has [kept](EventStore::keep_stop) that, because the step can take
    /// a while to end, and the daemon can be killed then. Returns what `keep` does: if that is
    /// `false`, the task had ended, and this stops nothing.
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

    /// Stops all of `runs` together with their project, after `keep` has
    /// [kept](EventStore::keep_stop) that, as in [`stop_task`](Self::stop_task).
    pub(crate) fn stop_with_project(runs: &[&Self], keep: impl FnOnce()) {
        let _keeping: Vec<_> = runs.iter().map(|run| run.keeping()).collect();
        keep();
        for run in runs {
            run.stop.send_replace(Stop::Project);
        }
    }

    /// Completes when the run has to end, also if that was said before.
    pub(crate) fn requested(&self) -> impl Future<Output = ()> + use<> {
        let mut stop = self.stop.subscribe();
        async move {
            if stop.wait_for(Stop::ends_the_run).await.is_err() {
                // The scheduler closed, so no interruption can come anymore.
                pending::<()>().await;
            }
        }
    }

    /// Says that a stop of the task was only for its conversation, after which `task` is Verifying,
    /// and forgets what the `store` keeps of it. A stop of the whole project stays, because whoever
    /// asked for that waits until nothing runs anymore.
    ///
    /// One that comes at the same time is either for the conversation too, or it is told to the run
    /// after this and stops the checks. If the daemon stops meanwhile, no check starts, and the task
    /// is an Error. If it is gone before that is recorded, the next one records it, because that the
    /// daemon stops is not forgotten. After a crash, the next one runs the checks.
    pub(crate) fn ends_with_conversation(&self, store: &mut EventStore, task: &Task) {
        let _keeping = self.keeping();
        let is_of_task = matches!(*self.stop.borrow(), Stop::Task);
        if is_of_task {
            store.forget_stop_of_user(task.id);
            let over = Stop::Conversation(Box::new(task.clone()));
            self.stop.send_replace(over);
        }
    }

    /// Completes once a stop ended only the conversation of the run, and returns the task as it was
    /// then.
    pub(crate) async fn conversation_stopped(&self) -> Task {
        let mut stop = self.stop.subscribe();
        loop {
            if let Stop::Conversation(task) = &*stop.borrow_and_update() {
                return (**task).clone();
            }
            stop.changed().await.expect("this is a sender");
        }
    }

    /// Whether `other` reaches the same run.
    pub(crate) fn is_of_same_run(&self, other: &Self) -> bool {
        self.stop.same_channel(&other.stop)
    }

    fn keeping(&self) -> MutexGuard<'_, ()> {
        // There is nothing in it that a panic could leave half done.
        self.keeping.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the run has to end.
    pub(crate) fn is_requested(&self) -> bool {
        self.stop.borrow().ends_the_run()
    }
}

#[cfg(test)]
mod tests;
