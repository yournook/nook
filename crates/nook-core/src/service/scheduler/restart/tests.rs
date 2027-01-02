use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::timeout;

use super::super::{Running, Scheduler};
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::system::paths::NookDir;

/// The paused clock moves on only while nothing else does.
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

        let (tasks, terminals) = scheduler.plan_restart().await;

        assert_eq!(tasks, u32::from(number == 0), "{number}");
        assert_eq!(terminals, []);
        assert!(!closes(&scheduler).await, "{number} goes on");
        assert!(scheduler.running().is_some(), "{number}");

        if let Some(running) = scheduler.running().as_mut() {
            running.tasks.abort_all();
            running.closing.clear();
            running.pushing.clear();
        }
        scheduler.plan_restart().await;
        assert!(closes(&scheduler).await, "{number} is over");
        assert!(scheduler.running().is_none(), "{number}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_lead_alone_can_plan_it() {
    let scheduler = Scheduler::new(
        NookDir::new("/nonexistent"),
        Arc::default(),
        std::iter::empty::<(&str, &str)>().collect(),
    );
    scheduler.for_a_lead().plan_restart().await;
    assert!(closes(&scheduler).await);
}
