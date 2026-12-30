use std::future::{pending, ready};
use std::pin::pin;

use super::{StoppedBy, wait_until_started};
use crate::records::store::fixture::Fixture;
use crate::system::supervisor::Supervisor;

#[tokio::test]
async fn a_step_waits_until_the_start_unless_its_task_or_the_daemon_is_stopped() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let supervisor = Supervisor::new();
    // Nothing holds it, also if the task was interrupted, which the step then notices.
    wait_until_started(&supervisor, &mut store, "the agent", pin!(ready(())))
        .await
        .unwrap();

    store.stop_project(StoppedBy::User, None).unwrap();
    let cancelled = wait_until_started(&supervisor, &mut store, "the agent", pin!(ready(())))
        .await
        .unwrap_err();
    assert_eq!(
        cancelled.to_string(),
        "the agent was interrupted by the user"
    );
    let mut never = pin!(pending());
    let held = wait_until_started(&supervisor, &mut store, "the agent", never.as_mut());
    let (held, shutdown) = tokio::join!(held, supervisor.shutdown());
    shutdown.unwrap();
    let held = held.unwrap_err().to_string();
    assert!(held.contains("the daemon is stopping"), "{held}");
}
