//! Interrupting and stopping a task.

use super::Scheduler;
use crate::Error;
use crate::event::StateChanged;
use crate::project::{ProjectName, Registry};
use crate::recovery::kept::StopOf;
#[cfg(doc)]
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

impl Scheduler {
    /// Interrupts a task and returns without waiting for its end. An active
    /// task stops what it runs and ends in Error. A waiting or queued one is cancelled,
    /// so it ends in Cleaned without having started, unless it waits to run
    /// again: that one has a worktree, which [`clean`](Self::clean) removes. One
    /// that has ended is left as it is, but it is not resumed by itself: a client that waits for
    /// the end does not see that it was too late.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task waits to run again or has ended and will be retried, and as
    /// [`EventStore::change_state`] does.
    pub async fn interrupt(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        self.blocking(move |this| this.interrupt_now(project, id))
            .await
    }

    fn interrupt_now(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        if let Some(controls) = running.controls.get(&(project, id))
            // First, because the step can take a while to end, and the daemon can be killed then.
            // A task that has just ended can still have its controls.
            && store.keep_stop(StopOf::User, |of| of == id)
        {
            controls.interrupt.send_replace(true);
            return Ok(());
        }
        // Read after that, so that an end which the stop came too late for is known.
        let task = store.task(id)?;
        if task.state.is_pending() {
            if task.runs > 1 {
                return Err(not_stoppable(id, task.state));
            }
            let change = StateChanged::new(
                task.state,
                Trigger::Cancel,
                format!("cancelled by the user while {}", task.state),
            )?;
            store.change_state(id, change)?;
            self.0.ended.send_replace(());
        } else if task.can_decline_resume() {
            store.decline_resume(id)?;
        } else if task.planned_start().is_some() {
            return Err(Error::other(format!(
                "task {id} is {} already, and nook will retry it by itself; `nook task stop {id}` \
                 stops it once it runs again",
                task.state
            )));
        }
        Ok(())
    }

    /// Stops an active task: stops the process group of the step that runs,
    /// waits until the task has ended, and returns it. It is then in Error,
    /// unless it ended in another way before the step could be stopped.
    ///
    /// The run can go on for a moment after that: Nook still compares what the agent changed in
    /// the repository, which waits for whatever else works there. The user does not wait for that.
    ///
    /// # Errors
    ///
    /// Fails if the task has not started or has ended, once the scheduler is closed, and as
    /// [`Scheduler::wait`] does.
    pub async fn stop(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let name = project.clone();
        self.blocking(move |this| this.interrupt_active(name, id))
            .await?;
        // Each record says that something is new, but the end of a run only that it is over.
        let recorded = self.0.stores.subscribe();
        self.until_ended(project, id, recorded).await
    }

    pub(super) fn interrupt_active(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        if let Some(controls) = running.controls.get(&(project, id))
            // First, as in `interrupt_now`. A task that has just ended can still have its controls.
            // Its end does not know of this stop, and Nook may start it again, so the user is told.
            && store.keep_stop(StopOf::User, |of| of == id)
        {
            controls.interrupt.send_replace(true);
            return Ok(());
        }
        Err(not_stoppable(id, store.task(id)?.state))
    }
}

fn not_stoppable(id: TaskId, state: TaskState) -> Error {
    let why = if state.is_pending() {
        format!("it has not started, so cancel it with `nook task drop {id}`")
    } else {
        "only a preparing, running, or verifying task can be stopped".to_owned()
    };
    Error::other(format!("task {id} is {state}; {why}"))
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, run_until_stopped, wait_until_exists, write_executable};

    use crate::event::{Event, Unused};
    use crate::lock::ProjectLock;
    use crate::scheduler::fixture::{App, DO_NOTHING, until};
    use crate::task::TaskState;

    #[tokio::test]
    async fn a_person_who_stops_a_task_does_not_wait_for_other_work_in_the_project() {
        // Codex often says nothing, so Nook looks what it changed before it records the end.
        let codex = "kind = \"codex\"\n";
        for (kind, change, is_locked, unused) in [
            ("", "", true, None),
            (codex, "", false, Some(Unused::DidNothing)),
            (codex, "echo x > code", false, None),
            // Nobody could look, so the next agent gets the text again.
            (codex, "echo x > code", true, Some(Unused::DidNothing)),
        ] {
            let home = TempHome::new();
            let (agent, started) = (home.path().join("agent"), home.path().join("started"));
            let runs = run_until_stopped();
            let script = format!("#!/bin/sh\n{change}\ntouch {started:?}\nexec {runs}\n");
            write_executable(&agent, &script);
            let app = App::in_home(
                home,
                &format!(
                    "[[agent]]\nname = \"fake\"\n{kind}command = {agent:?}\n\
                     args = [\"exec\", \"{{prompt}}\"]\n"
                ),
            );
            let id = app.request().await;
            until("the agent has started", || started.exists()).await;
            let lock = app.nook.project_lock(&app.project);
            let lock = is_locked.then(|| ProjectLock::acquire(&lock).unwrap());

            let stopped = app.stop(id).await;

            assert_eq!(stopped.state, TaskState::Error, "{}", stopped.reason);
            drop(lock);
            app.until_over(id).await;
            let events = app.open_store().events(id).unwrap();
            let last = events
                .iter()
                .rev()
                .find_map(|recorded| match &recorded.event {
                    Event::StateChanged(change) => Some(change),
                    _ => None,
                });
            assert_eq!(last.unwrap().unused, unused, "{kind}{change} {is_locked}");
        }
    }

    #[tokio::test]
    async fn what_an_agent_changed_is_found_also_if_something_else_worked_in_the_project() {
        let home = TempHome::new();
        let agent = home.path().join("agent");
        let [started, go, done] = ["started", "go", "done"].map(|name| home.path().join(name));
        let waits = wait_until_exists(&format!("{go:?}"));
        let script = format!(
            "#!/bin/sh\necho x > code\ntouch {started:?}\n{waits}\ntouch {done:?}\nexit 1\n"
        );
        write_executable(&agent, &script);
        let app = App::in_home(
            home,
            &format!(
                "[[agent]]\nname = \"fake\"\nkind = \"codex\"\ncommand = {agent:?}\n\
                 args = [\"exec\", \"{{prompt}}\"]\n"
            ),
        );
        let id = app.request().await;
        until("the agent has started", || started.exists()).await;
        let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
        std::fs::write(&go, "").unwrap();
        until("the agent has ended", || done.exists()).await;
        drop(lock);

        app.until_over(id).await;

        let events = app.open_store().events(id).unwrap();
        let ends = events.iter().filter_map(|recorded| match &recorded.event {
            Event::StateChanged(change) if change.from == TaskState::Running => Some(change),
            _ => None,
        });
        let ends: Vec<_> = ends.map(|end| (end.to, end.unused)).collect();
        assert_eq!(ends, [(TaskState::Error, None)]);
    }

    #[tokio::test]
    async fn a_task_that_has_just_ended_is_not_stopped_while_its_controls_are_there() {
        let app = App::new(&DO_NOTHING.replacen("\"true\"", "\"false\"", 1));
        let (scheduler, project) = (&app.scheduler, &app.project);
        let store = app.open_store();
        let id = app.request().await;
        app.end(id).await;
        let interrupted = app.hang(id);
        let events = store.events(id).unwrap();

        let stopped = scheduler.stop(project, id).await;

        assert_eq!(
            stopped.unwrap_err().to_string(),
            format!(
                "task {id} is error; only a preparing, running, or verifying task can be stopped"
            )
        );
        assert!(!*interrupted.borrow());
        assert_eq!(store.events(id).unwrap(), events);
    }

    /// The start of a run can be a conflict, so the task waits again before that run lets go.
    #[tokio::test]
    async fn a_waiting_task_is_cancelled_also_while_its_last_run_lets_go() {
        let app = App::new(DO_NOTHING);
        let name = || app.project.clone();
        let stop = app.scheduler.stop_project(name(), None, false);
        stop.await.unwrap();
        let id = app.request().await;
        let interrupted = app.hang(id);

        app.scheduler.interrupt(name(), id).await.unwrap();

        let cancelled = app.open_store().task(id).unwrap();
        assert_eq!(cancelled.state, TaskState::Cleaned, "{}", cancelled.reason);
        assert!(!*interrupted.borrow());
    }
}
