use nook_protocol::event::TaskCreated;

use crate::records::store::fixture::{change, created};
use crate::records::task::TaskState;
use crate::service::scheduler::fixture::App;

/// Before the agent starts, and while the gates run, nobody can end a session that is not there.
#[tokio::test]
async fn a_session_can_be_finished_only_while_the_agent_runs() {
    let app = App::new("");
    let mut store = app.open_store();
    let task = store.create_task(|_| TaskCreated {
        interactive: true,
        ..created("nook/1")
    });
    let id = task.unwrap().id;
    app.hang(id);
    let finish = || app.scheduler.finish_session(app.project.clone(), id);

    let error = finish().await.unwrap_err().to_string();
    assert_eq!(error, "task 1 is preparing; no session runs");

    let starts = change(TaskState::Preparing, TaskState::Running, "it runs");
    store.change_state(id, starts).unwrap();
    finish().await.unwrap();
}
