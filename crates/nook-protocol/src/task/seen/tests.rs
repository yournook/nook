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
                "task 1 ran again since you looked at it, so nothing was done now; run 2 is \
                 {state} now; look at it and decide again"
            )
        );
    }
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`, "A stop is about
/// the work on the task."
#[test]
fn a_stop_counts_also_for_the_runs_that_nook_began_by_itself_after_the_one_that_was_seen() {
    for (unasked_runs, of_them) in [(0, [4, 4]), (1, [3, 4]), (2, [2, 4]), (3, [1, 4])] {
        let now = Task {
            runs: 4,
            unasked_runs,
            ..task(TaskState::Running)
        };
        let [first, last] = of_them;
        for run in 0..6 {
            let seen = Seen {
                task: now.id,
                run: Some(run),
            };
            let counts = seen.ensure_same_work(&now).is_ok();
            assert_eq!(
                counts,
                (first..=last).contains(&run),
                "{unasked_runs} {run}"
            );
            assert_eq!(seen.ensure_still(&now).is_ok(), run == 4, "{run}");
        }
        Seen::from(now.id).ensure_same_work(&now).unwrap();
    }
}
