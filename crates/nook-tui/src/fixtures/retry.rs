//! Tasks that ran more than once.

use nook_protocol::task::Task;

use super::*;

/// The task 1, which failed 20 seconds ago because of the gate `test`. Nook retries it by itself
/// up to twice, one minute after the first failure, and has done so `had` times. `twice` is the
/// gate that also failed the time before.
pub(crate) fn failed_with_retries(had: u32, twice: Option<&str>) -> Task {
    let stop = |failure: Option<&str>, failed_twice: Option<&str>| {
        serde_json::json!({
            "failure": failure,
            "failing": [],
            "failing_again": [],
            "failed_last": ["test"],
            "failed_twice": Vec::from_iter(failed_twice),
            "changed_settings": false,
        })
    };
    let retries = serde_json::json!({
        "rule": { "max": 2, "wait_ms": 60_000, "on": ["check"] },
        "had": had,
        "stop": stop(Some("check"), twice),
        "before": stop(None, None),
    });
    Task {
        retries: serde_json::from_value(retries).unwrap(),
        runs: had + 1,
        ..task(1, TaskState::Failed, "test: exit code 1", 20)
    }
}

/// The board of [`like_the_design`], where some tasks of every group ran more than once,
/// with an issue and without one.
pub(crate) fn like_the_design_and_run_again() -> Vec<Task> {
    let (mut tasks, _) = like_the_design();
    for (id, runs) in [
        (10, 2),
        (12, 2),
        (15, 2),
        (17, 12),
        (19, 3),
        (20, 2),
        (23, 2),
    ] {
        by_id(&mut tasks, id).runs = runs;
    }
    tasks
}
