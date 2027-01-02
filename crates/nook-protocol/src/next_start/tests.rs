use super::StartReason;
use crate::by_hand::ByHand;
use crate::by_hand::samples::sample_by_hand;
use crate::config::Failure;
use crate::retry::auto::samples::will_be_retried;
use crate::task::Task;

/// Otherwise nook makes a task an Error for a retry that never comes.
#[test]
fn a_task_would_be_retried_only_if_that_is_planned_once_it_has_stopped() {
    let stopped = will_be_retried();
    let with_commits = |after_run| Task {
        by_hand: Some(Box::new(ByHand {
            after_run,
            ..sample_by_hand()
        })),
        ..stopped.clone()
    };
    let closed = Task {
        closed_undecided: true,
        ..stopped.clone()
    };
    for (task, is_retried) in [
        (stopped.clone(), true),
        (with_commits(false), true),
        (with_commits(true), false),
        (closed, false),
    ] {
        assert_eq!(task.would_be_retried(Failure::Check), is_retried);
        let planned = task.planned_start().map(|start| start.why);
        assert_eq!(planned, is_retried.then_some(StartReason::AutoRetry));
    }
    assert!(
        !stopped.would_be_retried(Failure::Timeout),
        "no rule names it"
    );
}
