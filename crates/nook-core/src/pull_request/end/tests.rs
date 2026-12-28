use super::{Allowed, MergeMethod, MergePlan, MergeTarget};
use crate::by_hand::ByHand;
use crate::by_hand::samples::sample_by_hand;
use crate::pull_request::event::samples::sample_pull_request;
use crate::pull_request::{Checks, Open, Problem, Readiness, Review, ReviewVerdict, reviews_said};
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};

fn with_pull_request(state: TaskState) -> Task {
    Task {
        id: TaskId::new(7).unwrap(),
        pull_request: Some(sample_pull_request()),
        ..task(state)
    }
}

#[test]
fn a_pull_request_that_is_not_ready_says_why_it_is_not_merged() {
    let open = |checks, stops: &[&str]| {
        Readiness::Open(Open {
            has_other_commits: false,
            checks,
            stops: stops.iter().copied().map(str::to_owned).collect(),
        })
    };
    let why = |state, readiness| {
        let task = with_pull_request(state);
        let found = task.to_merge(&readiness);
        found.map(|found| found.number).map_err(|e| e.to_string())
    };
    let passed = TaskState::Passed;
    let main = "main".into();
    assert_eq!(why(passed, open(Checks::Passed, &[])), Ok(40));
    assert_eq!(why(passed, open(Checks::None, &[])), Ok(40));
    for (state, readiness, says) in [
        (passed, open(Checks::Run, &[]), "its checks still run"),
        (
            passed,
            open(Checks::Undecided, &["draft"]),
            "GitHub has not decided about its last commit yet",
        ),
        (
            passed,
            open(Checks::Passed, &["draft", "behind main"]),
            "draft, behind main",
        ),
        (
            passed,
            Readiness::NeedsYou(vec![Problem::Conflict(&main), Problem::Closed]),
            "conflicts with main",
        ),
        (
            passed,
            Readiness::NotPushed,
            "it lacks the last commit of the task",
        ),
        (
            TaskState::Running,
            Readiness::NotPushed,
            "the task is running",
        ),
    ] {
        let expected = format!("pull request #40 cannot be merged now: {says}");
        assert_eq!(why(state, readiness), Err(expected));
    }
    // The checks on GitHub change nothing, because no gate checked those commits.
    for checks in [Checks::Run, Checks::Undecided, Checks::Passed, Checks::None] {
        let other = Readiness::Open(Open {
            has_other_commits: true,
            checks,
            stops: vec!["draft".to_owned()],
        });
        let expected = "pull request #40 has commits that no gate checked, \
                        so merge it at https://github.com/yournook/app/pull/40";
        assert_eq!(why(passed, other), Err(expected.to_owned()), "{checks:?}");
    }
    let none = "task 7 has no open pull request";
    let refused = |state, readiness| why(state, readiness).unwrap_err();
    assert_eq!(refused(TaskState::Merged, Readiness::Merged), none);
    assert_eq!(refused(TaskState::Dropped, Readiness::NotPushed), none);
    let without = Task {
        pull_request: None,
        ..with_pull_request(passed)
    };
    let missing = without.to_merge(&Readiness::NotPushed);
    assert_eq!(missing.unwrap_err().to_string(), none);
    assert!(without.pull_request_to_close().is_err());
}

#[test]
fn a_pull_request_that_lacks_commits_of_the_branch_says_so_instead_of_being_merged() {
    let ready = Readiness::Open(Open {
        has_other_commits: false,
        checks: Checks::Passed,
        stops: Vec::new(),
    });
    let mut task = with_pull_request(TaskState::Passed);
    let found = ByHand {
        lost: Vec::new(),
        ..sample_by_hand()
    };
    task.by_hand = Some(Box::new(found));
    let expected = "the branch has 1 commit by you that is not in pull request #40; let the gates \
                    run on it with c, or undo it";
    assert_eq!(task.to_merge(&ready).unwrap_err().to_string(), expected);
    // What else is in the way is said first.
    let not_pushed = task.to_merge(&Readiness::NotPushed).unwrap_err();
    assert!(not_pushed.to_string().contains("it lacks the last commit"));
}

#[test]
fn every_task_on_the_board_can_have_its_open_pull_request_closed() {
    for (state, can_be_closed) in [
        (TaskState::Passed, true),
        (TaskState::Failed, true),
        (TaskState::Running, true),
        (TaskState::Merged, false),
        (TaskState::Dropped, false),
        (TaskState::Cleaned, false),
    ] {
        let task = with_pull_request(state);
        let found = task.pull_request_to_close();
        assert_eq!(found.is_ok(), can_be_closed, "{state}");
    }
}

#[test]
fn the_reviews_say_who_asks_for_changes_before_who_approved() {
    use ReviewVerdict::{Approved, ChangesRequested};
    let review = |author: &str, verdict, is_answered| Review {
        id: author.to_owned(),
        author: author.to_owned(),
        verdict,
        is_answered,
    };
    let approved = review("mika", Approved, false);
    let answered = review("sam", ChangesRequested, true);
    let waits = review("kim", ChangesRequested, false);
    for (reviews, said) in [
        (vec![], "none yet"),
        (vec![approved.clone()], "approved by mika"),
        (
            vec![approved.clone(), review("lee", Approved, true)],
            "approved by mika, lee",
        ),
        (vec![waits.clone()], "changes requested by kim"),
        (
            vec![approved, answered, waits],
            "changes requested by kim; \
             changes requested by sam, before the last push; approved by mika",
        ),
    ] {
        assert_eq!(reviews_said(&reviews), said);
    }
}

#[test]
fn a_plan_says_how_many_checks_passed() {
    for (checks, said) in [
        (0, "none"),
        (1, "✓ 1 check passed"),
        (2, "✓ 2 checks passed"),
    ] {
        let plan = MergePlan {
            target: MergeTarget {
                repository: "yournook/app".to_owned(),
                number: 40,
                base: "main".to_owned(),
                commit: "c0de".to_owned(),
            },
            title: "Fix it".to_owned(),
            checks,
            reviews: Vec::new(),
            methods: vec![MergeMethod::Merge],
        };
        assert_eq!(plan.checks_said(), said);
    }
}

#[test]
fn only_what_the_repository_allows_is_offered_with_the_default_first() {
    use MergeMethod::{Merge, Rebase, Squash};
    let methods = |[merge, squash, rebase]: [bool; 3], default: &str| {
        let allowed = Allowed {
            merge,
            squash,
            rebase,
            default: default.to_owned(),
        };
        allowed.methods()
    };
    assert_eq!(methods([true; 3], "MERGE"), [Merge, Squash, Rebase]);
    assert_eq!(methods([true; 3], "REBASE"), [Rebase, Merge, Squash]);
    assert_eq!(methods([false, true, true], "SQUASH"), [Squash, Rebase]);
    assert_eq!(methods([true, false, false], "SQUASH"), [Merge]);
    // One that Nook does not know.
    assert_eq!(methods([true; 3], "QUEUE"), [Merge, Squash, Rebase]);
    assert_eq!(methods([false; 3], "MERGE"), []);
}
