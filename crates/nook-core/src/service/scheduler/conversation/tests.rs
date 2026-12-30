use tokio::runtime::Handle;

use crate::records::task::TaskState;
use crate::repository::project::ProjectName;
use crate::service::scheduler::Scheduler;
use crate::service::scheduler::tests::run_again_while_the_earlier_run_ends;

#[tokio::test]
async fn a_conversation_waits_for_a_run_that_has_yet_to_compare_the_refs() {
    let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
        Handle::current().block_on(scheduler.start_conversation(project.clone(), id))
    };
    run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Running, ask).await;
}
