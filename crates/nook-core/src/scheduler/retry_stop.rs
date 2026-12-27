//! What a person can do while the automatic retries of a project are stopped, and what each task
//! says about that, see [`crate::retry_stop`]. The tests are beside those of the retries, in
//! `next_start/tests/retry_stop.rs`.

use super::Scheduler;
use crate::Error;
use crate::config::load_project;
use crate::hold;
use crate::next_start::StartReason;
use crate::project::{ProjectName, Registry};
use crate::retry_stop::resume as held;
use crate::status::TaskReport;
use crate::task::{Task, TaskId, TaskState};

/// What a person asks for about a task whose retry is held.
#[derive(Clone, Copy)]
pub(super) enum Asks<'a> {
    /// The run, in `agent` if they named one.
    Retry { agent: Option<&'a str> },
    /// That its agent goes on in its conversation, or begins a new one if it cannot and they want
    /// that then.
    Resume { or_retry: bool },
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

    /// Gives the person who asks for a run of the task `id` the one for which it waits in the
    /// queue, if that is an automatic retry that the stop holds back. It starts when it is its
    /// turn. `prompt` is as for [`Scheduler::retry`]. Returns the task then, and `None` in any other
    /// case, in which nothing is changed.
    ///
    /// # Errors
    ///
    /// Fails, and changes nothing, if the run cannot have the agent that they named, if they
    /// [resume](held::conversation) the task and its agent cannot go on, and as
    /// [`EventStore::take_over_retry`](crate::store::EventStore::take_over_retry) does.
    pub(super) fn take_over_retry(
        &self,
        project: &ProjectName,
        id: TaskId,
        prompt: Option<&str>,
        asks: Asks<'_>,
    ) -> Result<Option<Task>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let mut store = self.open_store(project)?;
        let taken = {
            // One after the other, or two texts that fit only alone would both be taken. Another
            // agent is given to the run only under this too, so what is found here holds.
            let _running = self.running();
            if !store.holds_retry(id)? {
                return Ok(None);
            }
            let history = store.history(id)?;
            let (agent, conversation) = match asks {
                Asks::Retry { agent } => {
                    if let Some(name) = agent {
                        // Another one than before begins a new conversation, and is told all that
                        // was asked.
                        self.ensure_can_have(project, &store.task(id)?, &history, name)?;
                    }
                    (agent, None)
                }
                Asks::Resume { or_retry } => {
                    let (_, loaded) = load_project(&self.0.nook, project)?;
                    let (accounts, config) = (&self.0.accounts, &loaded.config);
                    let taken = held::conversation(id, &history, accounts, config, or_retry)?;
                    (None, taken)
                }
            };
            store.take_over_retry(id, prompt, agent, conversation)?
        };
        self.start_queued_of_now(project);
        // It is recorded, so the request did not fail.
        Ok(taken.map(|taken| store.task(id).unwrap_or(taken)))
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
