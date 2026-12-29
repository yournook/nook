//! What a client sends to follow a project, and what it gets.

use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::task::{Task, TaskId};

/// The first message of a subscription that starts without `after`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The sequence number of the last event the tasks are derived from,
    /// or 0 if there is none. The events that follow come after it.
    pub seq: u64,
    /// Every task of the project, ordered by ID.
    pub tasks: Vec<Task>,
}

/// What the agent or the check of a task does now, in a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskActivity {
    /// The task.
    pub task: TaskId,
    /// What it does.
    pub activity: Activity,
}

/// What the machine lacks for the queued tasks of a project, see [`crate::room`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoRoom {
    /// Such as `the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB`.
    pub reason: String,
    /// The same where there is little room for text: `3.1 GB free on ~/.nook`.
    pub short: String,
}

/// That something keeps the rules about a closed pull request from deciding about a task, and Nook
/// tries again, see [`TaskDetails::rule_put_off`](crate::status::TaskDetails::rule_put_off).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePutOff {
    /// The task.
    pub task: TaskId,
    /// What it is.
    pub why: String,
}

/// That the pull request of a task was merged and Nook could not close the task, but tries again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNotClosed {
    /// The task.
    pub task: TaskId,
    /// The [event](Task::state_event) of the state that it had. In another one, this is over.
    pub state_event: u64,
    /// What is in the way. `None` after the first try, because that can pass by itself.
    pub why: Option<String>,
    /// Whether that is about what was merged, see [`NotClosed::ByMerge`](crate::task::NotClosed::ByMerge).
    /// An older daemon does not say it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_merge: bool,
}

#[cfg(test)]
pub(crate) mod samples {
    use std::num::NonZeroUsize;
    use std::time::{Duration, UNIX_EPOCH};

    use super::{NoRoom, RulePutOff, Snapshot, TaskActivity, TaskNotClosed};
    use crate::account::event::samples::sample_account;
    use crate::activity::Activity;
    use crate::check::event::samples::sample_waiting;
    use crate::conflicts::FoundConflicts;
    use crate::conflicts::samples::sample_found;
    use crate::dependency::Holder;
    use crate::disk_use::samples::sample_worktrees_disk;
    use crate::earlier::Earlier;
    use crate::earlier::event::samples::sample_conflict;
    use crate::event::CheckStarted;
    use crate::issue::event::samples::{sample_blockers, sample_change};
    use crate::limit_wait::samples::sample_limit_wait;
    use crate::next_start::event::samples::sample_start_failed;
    use crate::protocol::samples::Samples;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::queue::sample_turn;
    use crate::protocol::{Request, Response};
    use crate::pull_request::Closing;
    use crate::pull_request::closing::samples::{
        closed_and_again, sample_label, sample_not_dropped,
    };
    use crate::pull_request::event::samples::{
        sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
    };
    use crate::queue::{Priority, PrioritySource};
    use crate::retry::auto::samples::sample_retries;
    use crate::subscription::Slots;
    use crate::taken_in::event::samples::sample_taken_in;
    use crate::taken_in::{TakenTask, Turned};
    use crate::task::event::samples::sample_limit;
    use crate::task::{BeforeResume, LimitStop, StoppedBy, Task, TaskId, TaskState, Worktrees};

    fn sample_activity() -> Activity {
        Activity {
            last_output: Some(UNIX_EPOCH + Duration::from_millis(1_700_000_000_789)),
            last_operation: Some(UNIX_EPOCH + Duration::from_millis(1_700_000_000_790)),
            waits_for_user: true,
        }
    }

    fn sample_task(running_check: Option<CheckStarted>) -> Task {
        Task {
            id: TaskId::new(7).unwrap(),
            branch: "nook/7".to_owned(),
            by_hand: Some(Box::new(crate::by_hand::samples::sample_by_hand())),
            worktree: "/n/worktrees/app/nook-7".into(),
            state: TaskState::Verifying,
            reason: "the agent exited".to_owned(),
            state_event: 40,
            run_event: 38,
            prompt: Some("fix \"it\"\nnow".to_owned()),
            has_own_prompt: true,
            interactive: true,
            talks: true,
            scope: vec!["src/**".parse().unwrap()],
            reach: Some(crate::reach::event::samples::sample_reach()),
            after: [5, 6].map(|id| TaskId::new(id).unwrap()).to_vec(),
            blocked_by: sample_blockers(),
            held_back_by: vec![Holder {
                task: TaskId::new(5).unwrap(),
                state: TaskState::NeedsReview,
            }],
            earlier: vec![Earlier {
                task: TaskId::new(5).unwrap(),
                had: Some("c1".to_owned()),
                now: Some("c2".to_owned()),
                closed: Some(TaskState::Merged),
            }],
            update_conflict: Some(Box::new(sample_conflict())),
            taken_in: vec![TakenTask {
                taken: sample_taken_in(),
                turned: Some(Turned::AutoMergeOff),
                is_missing: true,
            }],
            priority: Priority::Low,
            priority_from: PrioritySource::Labels,
            turn: Some(Box::new(sample_turn())),
            state_since: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
            runs: 2,
            previous_state: Some(TaskState::Running),
            before_resume: Some(Box::new(BeforeResume {
                state: TaskState::Failed,
                reason: "the change is wrong".to_owned(),
                previous_state: Some(TaskState::NeedsReview),
            })),
            running_check,
            waiting_check: None,
            checks_passed: Some(false),
            commit: Some("c0ffee".to_owned()),
            is_uncommitted: true,
            was_uncommitted: true,
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(sample_status()),
            pull_request_unreachable: Some(sample_unreachable()),
            push_failed: Some(sample_push_failed()),
            closing: Some(Box::new(Closing {
                left: vec![sample_not_dropped()],
            })),
            dropped_by: Some(Box::new(sample_label())),
            rule_retries: closed_and_again().rule_retries,
            issue: Some(sample_issue()),
            by_label: true,
            by_lead: Some(Box::new(crate::lead::event::samples::sample_by_lead())),
            issue_change: sample_change(),
            given_title: Some("Fix \"it\"".parse().unwrap()),
            from_file: None,
            agent: Some("claude".to_owned()),
            note: Some("the docs".to_owned()),
            account: Some(sample_account().id),
            stopped_at_limit: Some(LimitStop {
                limit: sample_limit(),
                account: Some(sample_account().id),
                at: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
                is_last_end: true,
            }),
            retries: sample_retries(),
            limit_wait: sample_limit_wait(),
            start_failed: Some(sample_start_failed()),
            activity: None,
            no_room: None,
            queue_hold: None,
            rule_put_off: None,
            stopped_by: Some(StoppedBy::Preparation),
            not_closed: None,
            conflicts: None,
            worktrees: Worktrees::default(),
        }
    }

    fn sample_responses() -> Vec<Response> {
        vec![
            Response::Snapshot(Snapshot {
                seq: 41,
                tasks: vec![
                    sample_task(Some(CheckStarted {
                        name: "test".to_owned(),
                        number: 2,
                        total: 3,
                    })),
                    Task {
                        waiting_check: Some(Box::new(sample_waiting(Some("web")))),
                        activity: Some(Activity {
                            last_output: None,
                            last_operation: None,
                            waits_for_user: false,
                        }),
                        prompt: None,
                        given_title: None,
                        ..sample_task(None)
                    },
                ],
            }),
            Response::Snapshot(Snapshot {
                seq: 0,
                tasks: Vec::new(),
            }),
            Response::Slots(Slots {
                max_parallel: NonZeroUsize::new(3),
                used: 1,
            }),
            Response::Slots(Slots {
                max_parallel: None,
                used: 0,
            }),
            Response::Activity(TaskActivity {
                task: TaskId::new(7).unwrap(),
                activity: sample_activity(),
            }),
            Response::NoRoom {
                no_room: Some(NoRoom {
                    reason: "memory is short, and wait_for_memory is true".to_owned(),
                    short: "memory is short".to_owned(),
                }),
            },
            Response::NoRoom { no_room: None },
            Response::RulesPutOff {
                tasks: vec![RulePutOff {
                    task: TaskId::new(7).unwrap(),
                    why: "Nook could not drop the task yet, and tries again".to_owned(),
                }],
            },
            Response::TasksNotClosed {
                tasks: vec![
                    TaskNotClosed {
                        task: TaskId::new(7).unwrap(),
                        state_event: 41,
                        why: Some("the worktree has a file that Nook does not know".to_owned()),
                        by_merge: false,
                    },
                    TaskNotClosed {
                        task: TaskId::new(8).unwrap(),
                        state_event: 43,
                        why: None,
                        by_merge: false,
                    },
                    TaskNotClosed {
                        task: TaskId::new(9).unwrap(),
                        state_event: 44,
                        why: Some("git fetch failed: no login".to_owned()),
                        by_merge: true,
                    },
                ],
            },
            Response::WorktreesDisk(sample_worktrees_disk()),
            Response::Conflicts(sample_found()),
            Response::Conflicts(FoundConflicts::default()),
        ]
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::Subscribe {
                    project: "app".parse().unwrap(),
                    after: None,
                },
                Request::Subscribe {
                    project: "app".parse().unwrap(),
                    after: Some(41),
                },
            ],
            responses: sample_responses(),
            ..Samples::default()
        }
    }
}
