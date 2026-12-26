//! Tests of what becomes of a task by a rule when its pull request was closed without a merge.

use std::path::PathBuf;

use nook_test_support::LabeledIssue;

use super::label::read;
use super::*;
use crate::event::NotDropped;
use crate::issue::Issue;
use crate::project::unregister;
use crate::pull_request::{AppliedRule, CloseRule, WONTFIX};

/// The issue 7 by `mika`, which `noor` closed as not planned.
const NOT_PLANNED: LabeledIssue = LabeledIssue {
    is_open: false,
    closed_as: "NOT_PLANNED",
    ..LabeledIssue::new(7)
};

/// [`NOT_PLANNED`] by an author without rights in the repository.
const OF_A_STRANGER: LabeledIssue = LabeledIssue {
    role: "CONTRIBUTOR",
    ..NOT_PLANNED
};

const BY_LABEL: &str = "PR #1 was closed, and it has the label \"nook: wontfix\" from mika";
const BY_ISSUE: &str = "PR #1 was closed, and issue #7 was closed as not planned";

/// A change that the agent of a further run makes.
const AGAIN: &str = "echo ours > code";

impl Fixture {
    /// Task 1, whose pull request 1 was closed, as Nook has heard.
    async fn closed() -> Self {
        let mut fixture = Self::with_pull_request("echo mine > code").await;
        fixture.close_on_github().await;
        fixture
    }

    /// The same, made from the issue 7, which GitHub gives as `issue`.
    async fn closed_with(issue: LabeledIssue) -> Self {
        let mut fixture = Self::new();
        fixture.passes_from(read(&LabeledIssue::new(7)), 1).await;
        fixture.github.set_labeled_issues(&[issue]);
        fixture.close_on_github().await;
        fixture
    }

    /// Makes task `number` from `issue`, which passes and gets the pull request of that number.
    async fn passes_from(&self, issue: Issue, number: u64) {
        let new = NewTask {
            issue: Some(issue),
            ..NewTask::new(project(), Work::Prompt("echo mine > code".to_owned()))
        };
        let task = self.scheduler.request(new).await.unwrap();
        let task = self.scheduler.wait(&project(), task.id).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.push(task.id).await;
        let task = self.store().task(id(number)).unwrap();
        assert_eq!(task.pull_request.unwrap().number, number);
    }

    async fn close_on_github(&mut self) {
        self.github.close(1);
        self.round().await;
        assert!(self.task().waits_for_a_rule());
    }

    /// Lets `mika` set the label that drops the task.
    fn label(&self) {
        self.github
            .set_pull_request_labels(1, &[(WONTFIX, Some("mika"))]);
    }

    /// What the details say that the rules did.
    async fn rules(&self) -> Vec<String> {
        let rules = self.details().await.closing_rules.into_iter();
        rules.map(|report| report.to_string()).collect()
    }

    /// Asks GitHub, and checks that task 1 stays as it is without a word.
    async fn assert_nothing_happens(&mut self) {
        let events = self.events();
        self.round().await;
        assert_eq!(self.task().state, TaskState::Passed);
        assert_eq!(self.events(), events);
    }

    /// Asks GitHub, and checks that task 1 is left to a person because of `why`, once.
    async fn assert_left_to_a_person(&mut self, why: &str) {
        self.round().await;
        assert_eq!(self.problems(), ["was closed without a merge"]);
        let details = self.details().await;
        let rules = details.closing_rules.iter();
        let rules: Vec<_> = rules.map(ToString::to_string).collect();
        assert_eq!(rules, [format!("not dropped: {why}")]);
        assert!(details.waits_for_a_rule);
        assert!(details.worktree.exists());
        self.assert_nothing_happens().await;
    }

    #[track_caller]
    fn assert_dropped(&self, number: u64, why: &str) {
        let task = self.store().task(id(number)).unwrap();
        assert_eq!(task.state, TaskState::Dropped, "{}", task.reason);
        assert!(task.reason.contains(why), "{}", task.reason);
        assert!(!task.worktree.exists());
    }

    /// Does what the label says for task 1, as a round does that has read it already.
    async fn drop_by_the_label(&self) {
        let rule = AppliedRule {
            pull_request: 1,
            rule: CloseRule::Label,
            by: Some("mika".to_owned()),
        };
        let scheduler = self.scheduler.clone();
        let dropped = spawn_blocking(move || scheduler.drop_by_rule(&project(), id(1), rule));
        dropped.await.unwrap().unwrap();
    }

    /// Lets the agent do task 1 again, as a person who confirmed that.
    async fn do_it_again(&self) {
        let plan = self.scheduler.plan_fix(project(), id(1), 0).await.unwrap();
        let faults = plan.faults.into_iter().map(|report| report.fault);
        let (script, scheduler) = (AGAIN.to_owned(), &self.scheduler);
        let fix = scheduler.fix(project(), id(1), faults.collect(), script, 0, None);
        fix.await.unwrap();
        let task = scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!((task.state, task.runs), (TaskState::Passed, 2));
    }

    /// Another daemon, which knows only what was recorded.
    fn start_another_daemon(&mut self) {
        self.memory = Some(Memory::default());
        self.scheduler = Scheduler::new(
            NookDir::new(self.home.nook_dir()),
            Arc::new(Supervisor::new()),
            self.scheduler.0.environment.clone(),
        );
    }
}

#[tokio::test]
async fn the_label_drops_the_task_and_keeps_what_was_not_committed() {
    let mut fixture = Fixture::closed().await;
    fs::write(fixture.task().worktree.join("left"), "not committed\n").unwrap();
    fixture.assert_nothing_happens().await;
    fixture.label();

    // The daemon ended before it asked again, or before it had recorded the drop.
    fixture.start_another_daemon();
    fixture.round().await;

    fixture.assert_dropped(1, &format!("dropped by a rule: {BY_LABEL}"));
    let task = fixture.task();
    assert!(
        task.reason.contains("uncommitted changes are in commit"),
        "{}",
        task.reason
    );
    let left = fixture.repo.git(&["show", "nook/1:left"]);
    assert_eq!(left, "not committed");
    assert_eq!(task.dropped_by.unwrap().rule, CloseRule::Label);
    let dropped = [format!("dropped by a rule: {BY_LABEL}")];
    assert_eq!(fixture.rules().await, dropped);
    assert!(!fixture.details().await.waits_for_a_rule);

    // Nobody asks about a closed task, and nothing is done twice.
    let (events, requests) = (fixture.events(), fixture.github.requests().len());
    fixture.start_another_daemon();
    fixture.round().await;
    assert_eq!(fixture.events(), events);
    assert_eq!(fixture.github.requests().len(), requests);
    assert_eq!(fixture.rules().await, dropped);
}

#[tokio::test]
async fn only_that_label_counts_in_any_case_and_also_if_nobody_is_named() {
    let mut fixture = Fixture::closed().await;
    let labels = &[("wontfix", Some("mika")), ("nook: running", Some("mika"))];
    fixture.github.set_pull_request_labels(1, labels);
    fixture.assert_nothing_happens().await;

    // Who set another label later is not named.
    let labels = &[("Nook: WontFix", None), ("bug", Some("noor"))];
    fixture.github.set_pull_request_labels(1, labels);
    fixture.round().await;

    let why = "PR #1 was closed, and it has the label \"nook: wontfix\"";
    assert_eq!(fixture.task().reason, format!("dropped by a rule: {why}"));
}

#[tokio::test]
async fn an_issue_that_somebody_with_rights_closed_as_not_planned_drops_the_task() {
    let of_a_member = LabeledIssue {
        closed_by: Some(("User", "mika")),
        ..NOT_PLANNED
    };
    // The second one is closed by its author, who has rights.
    for (issue, by) in [
        (NOT_PLANNED, "noor"),
        (OF_A_STRANGER, "noor"),
        (of_a_member, "mika"),
    ] {
        let mut fixture = Fixture::closed_with(issue).await;
        fixture.round().await;
        fixture.assert_dropped(1, &format!("dropped by a rule: {BY_ISSUE} by {by}"));
        let rule = fixture.task().dropped_by.unwrap().rule;
        assert_eq!(rule, CloseRule::IssueNotPlanned { issue: 7 });
    }
}

#[tokio::test]
async fn an_issue_that_was_closed_in_another_way_or_is_another_one_changes_nothing() {
    let completed = LabeledIssue {
        closed_as: "COMPLETED",
        ..NOT_PLANNED
    };
    let duplicate = LabeledIssue {
        closed_as: "DUPLICATE",
        ..NOT_PLANNED
    };
    let moved = LabeledIssue {
        repository: "yournook/other",
        ..NOT_PLANNED
    };
    let mut fixture = Fixture::closed_with(LabeledIssue::new(7)).await;
    fixture.assert_nothing_happens().await;
    for issue in [completed, duplicate, moved] {
        fixture.github.set_labeled_issues(&[issue]);
        fixture.assert_nothing_happens().await;
    }
    // It was deleted, and the label still counts.
    fixture.github.set_labeled_issues(&[]);
    fixture.assert_nothing_happens().await;
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn an_issue_of_another_repository_is_not_taken_for_one_with_the_same_number() {
    let mut fixture = Fixture::new();
    let elsewhere = Issue {
        url: "https://github.com/yournook/other/issues/7".to_owned(),
        ..read(&LabeledIssue::new(7))
    };
    fixture.passes_from(elsewhere, 1).await;
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.close_on_github().await;
    fixture.assert_nothing_happens().await;
}

#[tokio::test]
async fn the_author_without_rights_an_app_and_nobody_leave_the_task_to_a_person() {
    for (closed_by, why) in [
        (
            Some(("User", "mika")),
            " by mika, but mika wrote the issue and has no rights in the repository",
        ),
        (
            Some(("Bot", "stale")),
            " by stale, but stale is not a person",
        ),
        (None, ", but GitHub does not say who closed it"),
    ] {
        let issue = LabeledIssue {
            closed_by,
            ..OF_A_STRANGER
        };
        let mut fixture = Fixture::closed_with(issue).await;
        fixture
            .assert_left_to_a_person(&format!("{BY_ISSUE}{why}"))
            .await;
        // Another daemon does not say it again.
        fixture.start_another_daemon();
        fixture.assert_nothing_happens().await;

        // Then somebody with rights closes it.
        fixture.github.set_labeled_issues(&[OF_A_STRANGER]);
        fixture.round().await;
        fixture.assert_dropped(1, &format!("{BY_ISSUE} by noor"));
        assert_eq!(fixture.rules().await.len(), 2);
    }
}

#[tokio::test]
async fn the_label_wins_over_an_issue_that_nobody_with_rights_closed() {
    let issue = LabeledIssue {
        closed_by: None,
        ..NOT_PLANNED
    };
    let mut fixture = Fixture::closed_with(issue).await;
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn two_tasks_from_one_issue_are_both_dropped_and_need_one_request() {
    let mut fixture = Fixture::new();
    for number in [1, 2] {
        fixture
            .passes_from(read(&LabeledIssue::new(7)), number)
            .await;
    }
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.github.close(2);
    fixture.close_on_github().await;

    let requests = fixture.github.requests().len();
    fixture.round().await;

    assert_eq!(fixture.github.requests().len(), requests + 1);
    fixture.assert_dropped(1, "PR #1 was closed, and issue #7");
    fixture.assert_dropped(2, "PR #2 was closed, and issue #7");
}

#[tokio::test]
async fn a_label_drops_only_the_task_of_its_pull_request() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.github.close(2);
    fixture.close_on_github().await;
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
    let other = fixture.store().task(id(2)).unwrap();
    assert_eq!(other.state, TaskState::Passed);
    assert!(other.waits_for_a_rule());
}

#[tokio::test]
async fn nothing_happens_to_an_open_pull_request_nor_to_one_that_is_open_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.label();
    fixture.round().await;
    fixture.assert_nothing_happens().await;
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.close_on_github().await;

    fixture.label();
    fixture.github.reopen(1);
    fixture.round().await;
    assert_eq!(fixture.status().state, PullRequestState::Open);
    fixture.assert_nothing_happens().await;

    // It is followed as before, so the next close counts.
    fixture.close_on_github().await;
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn if_github_does_not_say_what_the_rules_need_a_person_decides_until_it_does() {
    let mut fixture = Fixture::closed().await;
    fixture.label();
    fixture.github.break_closed(true);
    fixture.assert_nothing_happens().await;
    assert_eq!(fixture.task().pull_request_unreachable, None);

    fixture.github.break_closed(false);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_person_who_let_the_agent_do_it_again_has_decided() {
    let mut fixture = Fixture::closed().await;
    fixture.do_it_again().await;
    fixture.label();

    // Nobody asks about it any more.
    let requests = fixture.github.requests().len();
    fixture.assert_nothing_happens().await;
    assert_eq!(fixture.github.requests().len(), requests);

    // A round that had read the label before does not undo it either.
    let events = fixture.events();
    fixture.drop_by_the_label().await;
    let left = NotDropped {
        rule: AppliedRule {
            pull_request: 1,
            rule: CloseRule::IssueNotPlanned { issue: 7 },
            by: None,
        },
        why: "nobody knows".to_owned(),
    };
    let scheduler = &fixture.scheduler;
    scheduler.leave_it(&project(), id(1), left).unwrap();
    assert_eq!(fixture.task().state, TaskState::Passed);
    assert_eq!(fixture.events(), events);
}

#[tokio::test]
async fn a_task_is_not_dropped_while_its_agent_talks() {
    let mut fixture = Fixture::closed().await;
    fixture.label();
    fixture.talk().await;
    let events = fixture.events();
    fixture.round().await;
    fixture.drop_by_the_label().await;
    assert_eq!(fixture.task().state, TaskState::Running);
    assert_eq!(fixture.events(), events);

    fixture.say("true").await;
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn an_issue_that_github_does_not_show_keeps_no_label_from_counting() {
    let mut fixture = Fixture::closed_with(NOT_PLANNED).await;
    fixture.github.forbid_issues();
    fixture.assert_nothing_happens().await;
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.github.close(2);
    fixture.round().await;

    let labels = &[(WONTFIX, Some("mika"))];
    fixture.github.set_pull_request_labels(2, labels);
    fixture.round().await;
    fixture.assert_dropped(2, "PR #2 was closed, and it has the label");
    assert_eq!(fixture.task().state, TaskState::Passed);

    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

impl Fixture {
    /// [`Self::closed_with`] an open issue, and a copied file that was edited, which refuses a
    /// drop. Returns the file too.
    async fn closed_with_an_edited_copy() -> (Self, PathBuf) {
        let mut fixture = Self::new();
        let settings = fixture.repo.git(&["show", "main:nook.toml"]);
        let settings = format!("{settings}\n[worktree]\ncopy = [\".env\"]\n");
        fixture.repo.write_nook_toml(&settings);
        fixture.repo.commit("copy a file");
        fixture.repo.write(".env", "TOKEN=1\n");
        let issue = LabeledIssue::new(7);
        fixture.passes_from(read(&issue), 1).await;
        fixture.github.set_labeled_issues(&[issue]);
        fixture.close_on_github().await;
        let copy = fixture.task().worktree.join(".env");
        fs::write(&copy, "TOKEN=2\n").unwrap();
        (fixture, copy)
    }
}

#[tokio::test]
async fn the_issue_still_counts_after_the_drop_for_the_label_was_refused() {
    let (mut fixture, copy) = Fixture::closed_with_an_edited_copy().await;
    fixture.label();
    fixture.round().await;
    assert_eq!(fixture.rules().await.len(), 1);

    fs::write(&copy, "TOKEN=1\n").unwrap();
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.round().await;
    fixture.assert_dropped(1, &format!("{BY_ISSUE} by noor"));
}

#[tokio::test]
async fn two_rules_whose_drops_were_refused_do_not_take_turns() {
    let (mut fixture, _) = Fixture::closed_with_an_edited_copy().await;
    fixture.label();
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.round().await;
    fixture.round().await;
    let rules = fixture.rules().await;
    assert_eq!(rules.len(), 2, "{rules:?}");
    assert!(rules[0].contains(BY_LABEL), "{rules:?}");
    assert!(rules[1].contains(BY_ISSUE), "{rules:?}");
    fixture.assert_nothing_happens().await;
    fixture.assert_nothing_happens().await;
}

#[tokio::test]
async fn a_label_whose_drop_is_only_put_off_comes_before_what_the_issue_says() {
    let of_nobody = LabeledIssue {
        closed_by: None,
        ..NOT_PLANNED
    };
    let mut fixture = Fixture::closed_with(LabeledIssue::new(7)).await;
    fixture.github.set_labeled_issues(&[of_nobody]);
    fixture.label();
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.assert_nothing_happens().await;
    drop(pushing);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_drop_that_is_refused_leaves_the_task_with_the_reason_and_is_not_tried_again() {
    let (mut fixture, copy) = Fixture::closed_with_an_edited_copy().await;
    fixture.label();

    fixture.round().await;

    let rules = fixture.rules().await;
    assert_eq!(rules.len(), 1, "{rules:?}");
    let begin = format!("not dropped: {BY_LABEL}, but ");
    assert!(rules[0].starts_with(&begin), "{rules:?}");
    assert!(rules[0].contains(".env"), "{rules:?}");
    assert_eq!(fixture.problems(), ["was closed without a merge"]);
    assert_eq!(fs::read_to_string(&copy).unwrap(), "TOKEN=2\n");

    // A person was told, so they decide, also if it would work now.
    fs::write(&copy, "TOKEN=1\n").unwrap();
    fixture.assert_nothing_happens().await;
    let scheduler = &fixture.scheduler;
    let dropped = scheduler.drop_task(project(), id(1), None).await.unwrap();
    assert_eq!(dropped.task.reason, "dropped by the user");
    assert_eq!(fixture.task().dropped_by, None);
    assert_eq!(fixture.rules().await, rules);
}

#[tokio::test]
async fn a_push_that_goes_on_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    fixture.label();
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.assert_nothing_happens().await;
    drop(pushing);

    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_project_that_is_removed_meanwhile_is_no_problem_of_the_task() {
    let fixture = Fixture::closed().await;
    let events = fixture.events();
    unregister(&NookDir::new(fixture.home.nook_dir()), &project()).unwrap();
    fixture.drop_by_the_label().await;
    assert_eq!(fixture.events(), events);
}
