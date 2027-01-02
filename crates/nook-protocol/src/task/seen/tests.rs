use super::Seen;
use crate::Error;
use crate::task::samples::task;
use crate::task::{Task, TaskState};

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn only_what_was_decided_about_the_run_of_now_counts() {
    for state in [TaskState::Queued, TaskState::Running, TaskState::Failed] {
        let now = Task {
            runs: 2,
            ..task(state)
        };
        let of = |run| Seen { task: now.id, run }.ensure_still(&now);
        of(Some(2)).unwrap();
        of(None).unwrap();
        Seen::from(now.id).ensure_still(&now).unwrap();

        let refused = of(Some(1)).unwrap_err();
        assert!(matches!(refused, Error::TaskRanAgain { .. }), "{refused}");
        assert_eq!(
            refused.to_string(),
            format!(
                "task 1 ran again since you looked at it, so nothing was decided about run 1; \
                 run 2 is {state} now; look at it and decide again"
            )
        );
    }
}
