//! Tests of what becomes of a task by a rule when its pull request was closed without a merge.
//! They protect `docs/terminal-ui/closed-pull-requests.md#who-may-close-the-issue` and
//! `docs/terminal-ui/closed-pull-requests.md#when-nook-does-not-drop-the-task`.

use std::path::PathBuf;

use nook_test_support::{LabeledIssue, git};

use super::label::read;
use super::*;
use crate::event::NotDropped;
use crate::issue::Issue;
use crate::lock::ProjectLock;
use crate::project::unregister;
use crate::pull_request::closing::samples::sample_label;
use crate::pull_request::{AppliedRule, CloseRule, WONTFIX};

mod at_limit;
mod inventory;
mod queued;
mod retry;
mod untouched;

/// The issue 7 by `mika`, which `noor` closed as not planned.
const NOT_PLANNED: LabeledIssue = LabeledIssue {
    is_open: false,
    closed_as: "NOT_PLANNED",
    event_as: Some("NOT_PLANNED"),
    ..LabeledIssue::new(7)
};

/// [`NOT_PLANNED`] by an author without rights in the repository.
const OF_A_STRANGER: LabeledIssue = LabeledIssue {
    role: "CONTRIBUTOR",
    ..NOT_PLANNED
};

pub(super) const BY_LABEL: &str =
    "PR #1 was closed, and it has the label \"nook: wontfix\" from mika";
const BY_ISSUE: &str = "PR #1 was closed, and issue #7 was closed as not planned";

/// A change that the agent of a further run makes.
const AGAIN: &str = "echo ours > code";

/// Whether each rule that is looked for was refused already.
fn refused(details: &TaskDetails) -> Vec<bool> {
    let rules = details.drop_rules.iter();
    rules.map(|rule| rule.refused).collect()
}

impl Fixture {
    /// Task 1, whose pull request 1 was closed, as Nook has heard.
    async fn closed() -> Self {
        let mut fixture = Self::with_pull_request("echo mine > code").await;
        fixture.close_on_github().await;
        fixture
    }

    /// The same, made from the issue 7, which GitHub gives as `issue`.
    async fn closed_with(issue: LabeledIssue) -> Self {
        let mut fixture = Self::from_issue().await;
        fixture.github.set_labeled_issues(&[issue]);
        fixture.close_on_github().await;
        fixture
    }

    /// Task 1, which was made from the issue 7, passed, and is in pull request 1.
    async fn from_issue() -> Self {
        let begin = async || {
            let fixture = Self::new();
            fixture.passes_from(read(&LabeledIssue::new(7)), 1).await;
            fixture
        };
        Self::copied(&["from_issue"], begin).await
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
        self.until_over(number).await;
    }

    /// Waits until the run of task `number` that has ended has let go of everything. A drop by a
    /// rule does not wait for that.
    pub(super) async fn until_over(&self, number: u64) {
        let over = move |this: &Scheduler| this.wait_until_over(&project(), id(number));
        self.scheduler.blocking(over).await.unwrap();
    }

    /// The lock of the project, if nobody has it.
    fn lock(&self) -> Option<ProjectLock> {
        let lock = NookDir::new(self.home.nook_dir()).project_lock(&project());
        ProjectLock::try_acquire(&lock).unwrap()
    }

    /// What Git says about task 1: its branch, what is not committed, and what is staged.
    fn kept(&self) -> [String; 3] {
        let task = self.task();
        // Git cannot look into the submodule that a test breaks.
        let status = "status --porcelain --untracked-files=all --ignore-submodules=dirty";
        [
            self.repo.git(&["rev-parse", &task.branch]),
            git(&task.worktree, &status.split(' ').collect::<Vec<_>>()),
            git(&task.worktree, &["ls-files", "--stage"]),
        ]
    }

    pub(super) async fn close_on_github(&mut self) {
        self.until_over(1).await;
        self.github.close(1);
        self.round().await;
        assert!(self.task().waits_for_a_rule());
    }

    /// Lets `mika` set the label that drops the task.
    pub(super) fn label(&self) {
        self.github
            .set_pull_request_labels(1, &[(WONTFIX, Some("mika"))]);
    }

    /// What the details say that the rules did.
    pub(super) async fn rules(&self) -> Vec<String> {
        let rules = self.details().await.closing_rules.into_iter();
        rules.map(|report| report.to_string()).collect()
    }

    /// Asks GitHub, and checks that task 1 stays as it is without a word.
    async fn assert_nothing_happens(&mut self) {
        let (events, kept) = (self.events(), self.kept());
        self.round().await;
        assert_eq!(self.task().state, TaskState::Passed);
        assert_eq!(self.events(), events);
        assert_eq!(self.kept(), kept);
    }

    /// What the details say that keeps the rules from deciding now.
    pub(super) async fn put_off(&self) -> String {
        self.details().await.rule_put_off.unwrap_or_default()
    }

    /// Asks GitHub, and checks that nothing is recorded about the drop for the label, which did
    /// not work because of `why`, and that the details say so.
    pub(super) async fn assert_put_off(&mut self, why: &str) {
        self.assert_nothing_happens().await;
        let put_off = self.put_off().await;
        let begin = format!("{BY_LABEL}, but Nook could not drop the task yet, and tries again: ");
        assert!(put_off.starts_with(&begin), "{put_off}");
        assert!(put_off.contains(why), "{put_off}");
    }

    /// Asks GitHub, and checks that task 1 is left to a person because of `why`, once.
    async fn assert_left_to_a_person(&mut self, why: &str) {
        self.round().await;
        assert_eq!(self.problems(), ["was closed without a merge"]);
        let details = self.details().await;
        let rules = details.closing_rules.iter();
        let rules: Vec<_> = rules.map(ToString::to_string).collect();
        assert_eq!(rules, [format!("not dropped: {why}")]);
        // Another person can still close the issue, or set the label.
        assert_eq!(refused(&details), [false, false]);
        assert!(details.worktree.exists());
        self.assert_nothing_happens().await;
    }

    #[track_caller]
    pub(super) fn assert_dropped(&self, number: u64, why: &str) {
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
            comment: None,
        };
        let scheduler = self.scheduler.clone();
        let dropped = spawn_blocking(move || scheduler.follow_rule(&project(), id(1), rule));
        dropped.await.unwrap();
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
        self.until_over(1).await;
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
    assert_eq!(fixture.details().await.drop_rules, []);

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
        event_as: Some("COMPLETED"),
        ..NOT_PLANNED
    };
    let duplicate = LabeledIssue {
        closed_as: "DUPLICATE",
        event_as: Some("DUPLICATE"),
        ..NOT_PLANNED
    };
    // It says nothing about not planned, whatever it was before.
    let changed = LabeledIssue {
        closed_as: "DUPLICATE",
        event_as: None,
        ..NOT_PLANNED
    };
    let moved = LabeledIssue {
        repository: "yournook/other",
        ..NOT_PLANNED
    };
    let mut fixture = Fixture::closed_with(LabeledIssue::new(7)).await;
    fixture.assert_nothing_happens().await;
    for issue in [completed, duplicate, changed, moved] {
        fixture.github.set_labeled_issues(&[issue]);
        fixture.assert_nothing_happens().await;
    }
    assert_eq!(fixture.put_off().await, "");
    // It was deleted, and the label still counts.
    fixture.github.set_labeled_issues(&[]);
    fixture.assert_nothing_happens().await;
    let says = "Nook could not read how issue #7 was closed, and asks again: ";
    let put_off = fixture.put_off().await;
    assert!(put_off.starts_with(says), "{put_off}");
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

/// Anybody could have changed it, and GitHub names only who closed the issue.
#[tokio::test]
async fn a_reason_that_the_closing_of_the_issue_does_not_have_leaves_the_task_to_a_person() {
    for (event_as, closed_as, why) in [
        (
            Some("COMPLETED"),
            "NOT_PLANNED",
            ", but it was closed as completed at first, and GitHub does not say who changed that",
        ),
        (
            None,
            "NOT_PLANNED",
            ", but GitHub does not say whether that was the reason at first",
        ),
        (
            Some("NOT_PLANNED"),
            "DUPLICATE",
            " by noor, but GitHub says now that it was closed as duplicate",
        ),
    ] {
        let issue = LabeledIssue {
            event_as,
            closed_as,
            ..NOT_PLANNED
        };
        let mut fixture = Fixture::closed_with(issue).await;
        fixture
            .assert_left_to_a_person(&format!("{BY_ISSUE}{why}"))
            .await;

        fixture.github.set_labeled_issues(&[NOT_PLANNED]);
        fixture.round().await;
        fixture.assert_dropped(1, &format!("{BY_ISSUE} by noor"));
    }
}

/// GitHub names the same person for the same rule then.
#[tokio::test]
async fn an_author_who_has_rights_by_now_can_close_the_issue_again() {
    let by_the_author = LabeledIssue {
        closed_by: Some(("User", "mika")),
        ..OF_A_STRANGER
    };
    let mut fixture = Fixture::closed_with(by_the_author).await;
    let why = "but mika wrote the issue and has no rights in the repository";
    fixture
        .assert_left_to_a_person(&format!("{BY_ISSUE} by mika, {why}"))
        .await;

    let with_rights = LabeledIssue {
        closed_by: Some(("User", "mika")),
        ..NOT_PLANNED
    };
    fixture.github.set_labeled_issues(&[with_rights]);
    fixture.round().await;
    fixture.assert_dropped(1, &format!("dropped by a rule: {BY_ISSUE} by mika"));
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
async fn two_tasks_from_one_issue_need_one_request_and_are_dropped_one_after_the_other() {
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

    // One about both, and one about the task that is dropped. The teardown of the other one
    // could take long too, and nothing is followed meanwhile.
    assert_eq!(fixture.github.requests().len(), requests + 2);
    fixture.assert_dropped(1, "PR #1 was closed, and issue #7");
    let other = fixture.store().task(id(2)).unwrap();
    assert!(other.waits_for_a_rule());

    fixture.round().await;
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
    let unreachable = |fixture: &Fixture| {
        let unreachable = fixture.task().pull_request_unreachable;
        unreachable.map(|unreachable| unreachable.detail)
    };
    // The whole part, and something inside of what it says about this pull request: the list of
    // the labels looks empty then.
    for (breaks_all, why) in [(true, "No access"), (false, "A part is missing")] {
        fixture.github.break_closed(breaks_all);
        fixture
            .github
            .break_pull_request((!breaks_all).then_some(1));
        fixture.round().await;
        assert_eq!(unreachable(&fixture).as_deref(), Some(why));
        fixture.assert_nothing_happens().await;

        fixture.github.break_closed(false);
        fixture.github.break_pull_request(None);
        fixture.round().await;
        assert_eq!(unreachable(&fixture), None);
        assert!(fixture.task().waits_for_a_rule());
        fixture.assert_nothing_happens().await;
    }
    fixture.label();
    fixture.github.break_pull_request(Some(1));
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Passed);

    fixture.github.break_pull_request(None);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn what_is_wrong_with_a_closed_pull_request_never_affects_an_open_one() {
    let mut fixture = Fixture::closed().await;
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.round().await;
    let checks = |fixture: &Fixture| {
        let status = fixture.store().task(id(2)).unwrap().pull_request_status;
        status.unwrap().checks.len()
    };
    let checked = [("build", Some("SUCCESS")), ("lint", Some("SUCCESS"))];
    for (at, breaks_all) in [(1, false), (2, true)] {
        fixture.github.break_closed(breaks_all);
        fixture
            .github
            .break_pull_request((!breaks_all).then_some(1));
        fixture.github.set_checks(2, &checked[..at]);

        fixture.round().await;

        assert_eq!(checks(&fixture), at);
        let open = fixture.store().task(id(2)).unwrap();
        assert_eq!(open.pull_request_unreachable, None);
        assert!(fixture.task().pull_request_unreachable.is_some());
        let pace = &fixture.memory.as_ref().unwrap().paces[&project()];
        assert_eq!((pace.failures, pace.pause), (0, 0));
    }

    // What is wrong with the open one is no reason to know nothing of the closed one either.
    fixture.github.break_closed(false);
    fixture.github.break_pull_request(Some(2));
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn github_is_asked_less_often_if_it_answers_nothing_about_closed_pull_requests() {
    let mut fixture = Fixture::closed().await;
    // An earlier daemon heard it, and this one hears it again.
    fixture.make_earlier("pull_request_observed", LONG * 60);
    let before = SystemTime::now();
    fixture.assert_nothing_happens().await;
    fixture.github.fail(Some("no network"));

    fixture.round().await;

    let unreachable = fixture.task().pull_request_unreachable.unwrap();
    assert_eq!(unreachable.detail, "no network");
    assert!(unreachable.last_answer >= before);
    let pace = &fixture.memory.as_ref().unwrap().paces[&project()];
    assert_eq!((pace.failures, pace.pause), (1, 1));
}

/// A drop that began with an answer which is not true anymore.
#[tokio::test]
async fn a_drop_acts_only_on_what_github_says_right_before_it() {
    let fixture = Fixture::closed_with(LabeledIssue::new(7)).await;
    fixture.label();
    fixture.github.reopen(1);
    let events = fixture.events();
    fixture.drop_by_the_label().await;
    assert_eq!(fixture.events(), events);

    // Somebody took the label away, and the author closed the issue, which is for a person.
    fixture.github.close(1);
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.drop_by_the_label().await;
    let by_the_author = LabeledIssue {
        closed_by: Some(("User", "mika")),
        ..OF_A_STRANGER
    };
    fixture.github.set_labeled_issues(&[by_the_author]);
    fixture.drop_by_the_label().await;
    assert_eq!(fixture.events(), events);
    assert_eq!(fixture.put_off().await, "");

    // GitHub does not say what it needs, so it is tried again.
    fixture.github.break_issue_of_task(Some(7));
    fixture.drop_by_the_label().await;
    assert_eq!(fixture.events(), events);
    let put_off = fixture.put_off().await;
    assert!(put_off.contains("A part is missing"), "{put_off}");
    fixture.github.break_issue_of_task(None);

    // Another person set it.
    let labels = &[(WONTFIX, Some("noor"))];
    fixture.github.set_pull_request_labels(1, labels);
    fixture.drop_by_the_label().await;
    let why = "PR #1 was closed, and it has the label \"nook: wontfix\" from noor";
    fixture.assert_dropped(1, why);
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
            comment: None,
        },
        why: "nobody knows".to_owned(),
        refused: false,
        about_close: false,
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
    fixture.until_over(1).await;
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn an_issue_that_github_does_not_show_keeps_no_label_from_counting() {
    let mut fixture = Fixture::closed_with(NOT_PLANNED).await;
    // Also if it looks as if somebody had closed it: GitHub did not say all of it.
    fixture.github.break_issue_of_task(Some(7));
    fixture.assert_nothing_happens().await;
    assert_eq!(
        fixture.put_off().await,
        "Nook could not read how issue #7 was closed, and asks again: GitHub did not answer as \
         expected: A part is missing"
    );
    // A login that must not read issues. If it could, the task would be dropped.
    fixture.github.break_issue_of_task(None);
    fixture.github.forbid_issues();
    fixture.assert_nothing_happens().await;
    assert_eq!(
        fixture.put_off().await,
        "Nook could not read how issue #7 was closed, and asks again: GitHub did not answer as \
         expected: GitHub could not read it and does not say why"
    );
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.until_over(2).await;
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
        let begin = async || {
            let fixture = Self::new();
            let settings = fixture.repo.git(&["show", "main:nook.toml"]);
            let settings = format!("{settings}\n[worktree]\ncopy = [\".env\"]\n");
            fixture.repo.write_nook_toml(&settings);
            fixture.repo.commit("copy a file");
            fixture.repo.write(".env", "TOKEN=1\n");
            fixture.passes_from(read(&LabeledIssue::new(7)), 1).await;
            fixture
        };
        let mut fixture = Self::copied(&["with_a_copy"], begin).await;
        fixture.github.set_labeled_issues(&[LabeledIssue::new(7)]);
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

    // A person was told, so they decide, also if it would work now, and whoever sets the label
    // again.
    assert_eq!(refused(&fixture.details().await), [true, false]);
    assert_eq!(fixture.put_off().await, "");
    fs::write(&copy, "TOKEN=1\n").unwrap();
    fixture.assert_nothing_happens().await;
    let labels = &[(WONTFIX, Some("noor"))];
    fixture.github.set_pull_request_labels(1, labels);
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
    fixture.assert_put_off("the task is being pushed").await;
    drop(pushing);

    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_mistake_in_the_settings_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    fixture.label();
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(&settings, "max_parallel = \"many\"\n").unwrap();
    fixture.assert_put_off("max_parallel").await;

    fs::remove_file(&settings).unwrap();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_lock_of_git_that_somebody_holds_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    fixture.label();
    // Only Git finds this, when the commit is made.
    fs::write(fixture.task().worktree.join("left"), "not committed\n").unwrap();
    let lock = fixture.repo.path().join(".git/refs/heads/nook/1.lock");
    fs::write(&lock, "").unwrap();
    fixture.assert_put_off("1.lock").await;

    fs::remove_file(&lock).unwrap();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

/// Nobody can tell whether it was edited, and it was not. The other task keeps its turn.
#[tokio::test]
async fn a_copy_that_cannot_be_read_only_puts_the_drop_off_and_others_go_first() {
    let (mut fixture, copy) = Fixture::closed_with_an_edited_copy().await;
    fs::write(&copy, "TOKEN=1\n").unwrap();
    let allow = |mode| fs::set_permissions(&copy, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    fixture.label();
    fixture.assert_put_off("cannot be read").await;
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.until_over(2).await;
    fixture.github.close(2);
    fixture.assert_put_off("cannot be read").await;

    let labels = &[(WONTFIX, Some("mika"))];
    fixture.github.set_pull_request_labels(2, labels);
    // It has failed twice, so it is left out in one round.
    fixture.round().await;
    fixture.assert_dropped(2, "PR #2 was closed, and it has the label");
    let failed = fixture.put_off().await;
    assert!(failed.contains("cannot be read"), "{failed}");

    allow(0o600);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_task_that_failed_to_be_dropped_lets_the_next_one_go_first() {
    let mut fixture = Fixture::new();
    for number in [1, 2] {
        fixture
            .passes_from(read(&LabeledIssue::new(7)), number)
            .await;
    }
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.github.close(2);
    fixture.close_on_github().await;
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.assert_nothing_happens().await;
    let other = fixture.store().task(id(2)).unwrap();
    assert_eq!(other.state, TaskState::Passed);

    fixture.assert_nothing_happens().await;
    fixture.assert_dropped(2, "PR #2 was closed, and issue #7");
    drop(pushing);
    fixture.round().await;
    fixture.assert_dropped(1, BY_ISSUE);
}

#[tokio::test]
async fn why_a_drop_was_put_off_is_forgotten_when_it_is_not_wanted_anymore() {
    let mut fixture = Fixture::closed().await;
    let settings = fixture.home.nook_dir().join("nook.toml");
    let other: ProjectName = "other".parse().unwrap();
    let elsewhere = (other.clone(), id(1));
    fixture.scheduler.change_put_offs(&other, |known| {
        let put_off = known.about(&other, id(1));
        put_off.fail(sample_label(), "the disk is full");
    });

    fixture.label();
    fs::write(&settings, "max_parallel = \"many\"\n").unwrap();
    fixture.assert_put_off("max_parallel").await;
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.assert_nothing_happens().await;
    assert_eq!(fixture.put_off().await, "");

    fixture.label();
    fixture.assert_put_off("max_parallel").await;
    fs::remove_file(&settings).unwrap();
    fixture.do_it_again().await;
    assert_eq!(fixture.put_off().await, "");
    // The next one that is closed begins anew, also of a task with the same number.
    fixture.round().await;
    let known = fixture.scheduler.put_offs().borrow().known();
    assert_eq!(known, [elsewhere]);
}

/// What kept the drop for the label from working says nothing about that for the issue.
#[tokio::test]
async fn another_rule_begins_anew_after_the_drop_for_the_first_one_was_put_off() {
    let mut fixture = Fixture::closed_with(LabeledIssue::new(7)).await;
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(&settings, "max_parallel = \"many\"\n").unwrap();
    fixture.label();
    // After the second failure, one round is left out.
    for _ in 0..2 {
        fixture.assert_put_off("max_parallel").await;
    }
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fs::remove_file(&settings).unwrap();

    fixture.round().await;

    fixture.assert_dropped(1, BY_ISSUE);
}

#[tokio::test]
async fn a_project_that_is_removed_meanwhile_is_no_problem_of_the_task() {
    let fixture = Fixture::closed().await;
    let events = fixture.events();
    unregister(&NookDir::new(fixture.home.nook_dir()), &project()).unwrap();
    fixture.drop_by_the_label().await;
    assert_eq!(fixture.events(), events);
}
