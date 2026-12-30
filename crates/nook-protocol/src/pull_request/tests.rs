use std::collections::HashSet;

use crate::event::PullRequest;
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::transitions;

#[test]
fn only_a_passed_task_with_changes_that_were_not_pushed_has_something_to_push() {
    let task = |state, commit: Option<&str>, pull_request| Task {
        id: TaskId::new(7).unwrap(),
        commit: commit.map(str::to_owned),
        pull_request,
        ..task(state)
    };
    let states: HashSet<TaskState> = transitions().map(|(_, _, to)| to).collect();
    assert!(states.contains(&TaskState::Passed));
    for state in states {
        match task(state, Some("c2"), None).commit_to_push() {
            Ok(commit) => assert_eq!((state, commit), (TaskState::Passed, "c2")),
            Err(error) => {
                assert_eq!(
                    error.to_string(),
                    format!("task 7 is {state}, and only a passed task gets a pull request")
                );
                assert_ne!(state, TaskState::Passed);
            }
        }
    }

    let passed = |commit, pull_request| task(TaskState::Passed, commit, pull_request);
    assert_eq!(
        passed(None, None).commit_to_push().unwrap_err().to_string(),
        "task 7 changed nothing, so there is nothing for a pull request"
    );
    let pushed = |commit: &str| PullRequest {
        number: 40,
        url: String::new(),
        title: String::new(),
        commit: commit.to_owned(),
    };
    let behind = passed(Some("c2"), Some(pushed("c1")));
    assert_eq!(behind.commit_to_push().unwrap(), "c2");
    let up_to_date = passed(Some("c2"), Some(pushed("c2")));
    assert_eq!(
        up_to_date.commit_to_push().unwrap_err().to_string(),
        "pull request #40 already has every commit of task 7"
    );
}
