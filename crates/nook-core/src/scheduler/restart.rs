//! Ending the daemon when nothing is active, so that the program that an update has put in its
//! place can go on.

use std::time::Duration;

use tokio::time::sleep;

use super::{Running, Scheduler};

/// How often a daemon that is to start again looks whether something is still active.
const LOOK_AGAIN: Duration = Duration::from_millis(200);

impl Running {
    /// Whether a stop would interrupt nothing: no task, no clean or drop, and no push.
    fn is_idle(&mut self) -> bool {
        while self.tasks.try_join_next().is_some() {}
        self.tasks.is_empty() && self.closing.is_empty() && self.pushing.is_empty()
    }
}

impl Scheduler {
    /// Lets [`Self::closed_to_restart`] go on, and returns how many tasks it waits for.
    pub(crate) fn plan_restart(&self) -> u32 {
        // Kept if nobody waits for it yet.
        self.0.restart.notify_one();
        self.active_tasks()
    }

    /// Waits until a restart is planned and nothing is active, and closes the scheduler in
    /// that moment, so that no task starts after it. Queued tasks start until then, and the
    /// next daemon goes on with the others.
    pub(crate) async fn closed_to_restart(&self) {
        self.0.restart.notified().await;
        while !self.close_if_idle() {
            sleep(LOOK_AGAIN).await;
        }
    }

    fn close_if_idle(&self) -> bool {
        let mut running = self.running();
        let is_idle = running.as_mut().is_none_or(Running::is_idle);
        if is_idle {
            running.take();
        }
        is_idle
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::time::timeout;

    use super::super::{Running, Scheduler};
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::task::TaskId;

    /// Whether the scheduler closes. The paused clock moves on only while nothing else does.
    async fn closes(scheduler: &Scheduler) -> bool {
        let closed = scheduler.closed_to_restart();
        timeout(Duration::from_hours(1), closed).await.is_ok()
    }

    fn app() -> ProjectName {
        "app".parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn it_closes_only_if_a_restart_is_planned_and_nothing_is_active() {
        let begins: [fn(&mut Running); 3] = [
            |running| drop(running.tasks.spawn(pending())),
            |running| running.closing.push(app()),
            |running| assert!(running.pushing.insert((app(), TaskId::new(1).unwrap()))),
        ];
        for (number, begin) in begins.into_iter().enumerate() {
            let scheduler = Scheduler::new(
                NookDir::new("/nonexistent"),
                Arc::default(),
                std::iter::empty::<(&str, &str)>().collect(),
            );
            assert!(!closes(&scheduler).await, "nobody has planned it");
            begin(scheduler.running().as_mut().unwrap());

            let tasks = scheduler.plan_restart();

            assert_eq!(tasks, u32::from(number == 0), "{number}");
            assert!(!closes(&scheduler).await, "{number} goes on");
            assert!(scheduler.running().is_some(), "{number}");

            if let Some(running) = scheduler.running().as_mut() {
                running.tasks.abort_all();
                running.closing.clear();
                running.pushing.clear();
            }
            scheduler.plan_restart();
            assert!(closes(&scheduler).await, "{number} is over");
            assert!(scheduler.running().is_none(), "{number}");
        }
    }
}
