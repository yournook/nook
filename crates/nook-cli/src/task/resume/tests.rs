use super::{TaskId, TaskState, says};

#[test]
fn a_task_that_runs_again_is_no_failure_if_nobody_can_say_how() {
    let id = TaskId::new(1).unwrap();
    let expected =
        "task 1 runs again, but the daemon could not say whether it was resumed or retried";
    for state in [TaskState::Preparing, TaskState::Queued, TaskState::Waiting] {
        assert_eq!(says(id, state, "waits for task 2", None), expected);
    }
}
