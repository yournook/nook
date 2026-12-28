//! Tests of what the rules decide about a closed pull request, from what GitHub answers and what the
//! task knows. GitHub is a directory here, and there is no project, no store, and no scheduler.
//! What the scheduler does with a decision is in `scheduler/follow/tests/closing.rs`.
//! They protect `docs/terminal-ui/closed-pull-requests.md#who-may-close-the-issue`,
//! `docs/terminal-ui/closed-pull-requests.md#when-nook-does-not-drop-the-task`, and
//! `docs/terminal-ui/closed-pull-requests.md#do-the-task-again-with-a-comment`.

use nook_test_support::{FakeGitHub, LabeledIssue, SaidLater, TempHome, system_path};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::*;
use crate::environment::Environment;
use crate::github::GitHub;
use crate::pull_request::WONTFIX;
use crate::pull_request::closing::{Asked, Heard, Unread, Verdict, ask, read};

/// The issue 52 by `mika`, which `noor` closed as not planned.
const NOT_PLANNED: LabeledIssue = LabeledIssue {
    is_open: false,
    closed_as: "NOT_PLANNED",
    event_as: Some("NOT_PLANNED"),
    ..LabeledIssue::new(52)
};

/// [`NOT_PLANNED`] by an author without rights in the repository.
const OF_A_STRANGER: LabeledIssue = LabeledIssue {
    role: "CONTRIBUTOR",
    ..NOT_PLANNED
};

const BY_LABEL: &str = "PR #40 was closed, and it has the label \"nook: wontfix\" from mika";
const BY_ISSUE: &str = "PR #40 was closed, and issue #52 was closed as not planned";

/// What `noor` wrote after the close, unless a test says otherwise.
const COMMENT: SaidLater<'_> = SaidLater::new("/nook retry Use a table");
const SAYS: &str = "PR #40 was closed, and noor wrote \"/nook retry Use a table\"";

/// A task that passed and whose pull request 40 was closed, and what GitHub says about that.
struct Closed {
    home: TempHome,
    github: FakeGitHub,
    task: Task,
}

impl Closed {
    /// `noor` closed the pull request.
    fn new() -> Self {
        let fixture = Self::before_the_close();
        fixture.github.close(40);
        fixture
    }

    /// The same for a task from the issue 52, which GitHub gives as `issue`.
    fn with(issue: LabeledIssue) -> Self {
        let mut fixture = Self::new();
        fixture.task = from_issue(&fixture.task, "yournook/app");
        fixture.github.set_labeled_issues(&[issue]);
        fixture
    }

    /// Nobody has closed the pull request on GitHub yet, although the task says so.
    fn before_the_close() -> Self {
        let home = TempHome::new();
        Self {
            github: FakeGitHub::new(home.path()),
            home,
            task: closed(TaskState::Passed),
        }
    }

    /// Lets `mika` set the label that drops the task.
    fn label(&self) {
        let labels = &[(WONTFIX, Some("mika"))];
        self.github.set_pull_request_labels(40, labels);
    }

    /// What the rules say about each of `tasks`, asked for in one request.
    fn heard_about(&self, tasks: &[&Task]) -> Vec<Vec<Result<Verdict, Unread>>> {
        let bin = self.home.path().join("github/bin");
        let path = format!("{}:{}", bin.display(), system_path());
        let environment = Environment::from_iter([("PATH", path)]);
        let asked: Vec<Asked> = tasks.iter().map(|task| Asked::of(task).unwrap()).collect();
        let work = move || {
            let github = GitHub {
                environment: &environment,
                repository: "yournook/app",
            };
            read(&mut github.ask(&[ask(&asked)]).unwrap(), &asked).unwrap()
        };
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let heard = runtime.block_on(async { spawn_blocking(work).await });
        let heard = heard.unwrap().into_iter();
        heard
            .map(|heard| match heard.unwrap() {
                Heard::Closed(verdicts) => verdicts,
                Heard::Changed => panic!("it is still closed"),
            })
            .collect()
    }

    fn heard(&self) -> Vec<Result<Verdict, Unread>> {
        self.heard_about(&[&self.task]).remove(0)
    }

    /// What is to be done about the task now.
    fn next(&self) -> Option<Verdict> {
        self.task.next_rule(&self.heard())
    }

    /// Checks that no rule applies, and that each could be read.
    #[track_caller]
    fn assert_no_rule_applies(&self, case: &str) {
        let heard = self.heard();
        assert!(heard.is_empty(), "{case}: {heard:?}");
    }

    /// Checks that the task is dropped because of `why`, and returns the rule.
    #[track_caller]
    fn assert_drops(&self, why: &str) -> CloseRule {
        let Some(Verdict::Drop(rule)) = self.next() else {
            panic!("{why}: {:?}", self.next());
        };
        assert_eq!(rule.to_string(), why);
        rule.rule
    }

    /// Checks that a person has to decide because of `why`, and that nothing is left to do once
    /// that is recorded.
    #[track_caller]
    fn assert_left_to_a_person(&mut self, why: &str) {
        let Some(Verdict::Ask(left)) = self.next() else {
            panic!("{why}: {:?}", self.next());
        };
        assert_eq!(left.to_string(), why);
        assert!(!left.refused, "{why}");
        self.record(left);
        assert_eq!(self.next(), None, "{why}");
    }

    /// Lets the task know what Nook left to a person, as the store gives it back.
    fn record(&mut self, left: NotDropped) {
        let stored = serde_json::to_string(&Event::NotDropped(left)).unwrap();
        self.task = after(&self.task, serde_json::from_str(&stored).unwrap());
    }

    /// Lets the drop that is to be done now be refused, as one of a locked worktree is.
    fn refuse_the_drop(&mut self) {
        let Some(Verdict::Drop(rule)) = self.next() else {
            panic!("no rule asks for a drop: {:?}", self.next());
        };
        self.record(NotDropped {
            rule,
            why: "it is locked".to_owned(),
            refused: true,
            about_close: false,
        });
    }

    /// Whether each rule that is looked for was refused already.
    fn refused(&self) -> Vec<bool> {
        let rules = self.task.drop_rules().into_iter();
        rules.map(|rule| rule.refused).collect()
    }
}

#[test]
fn only_that_label_counts_in_any_case_and_also_if_nobody_is_named() {
    let fixture = Closed::new();
    let labels = &[("wontfix", Some("mika")), ("nook: running", Some("mika"))];
    fixture.github.set_pull_request_labels(40, labels);
    fixture.assert_no_rule_applies("other labels");

    // Who set another label later is not named.
    let labels = &[("Nook: WontFix", None), ("bug", Some("noor"))];
    fixture.github.set_pull_request_labels(40, labels);
    let why = "PR #40 was closed, and it has the label \"nook: wontfix\"";
    assert_eq!(fixture.assert_drops(why), CloseRule::Label);
}

#[test]
fn a_label_drops_only_the_task_of_its_pull_request() {
    let fixture = Closed::new();
    fixture.github.close(41);
    fixture.label();
    let recorded = PullRequest {
        number: 41,
        ..sample_pull_request()
    };
    let open = after(
        &task(TaskState::Passed),
        Event::PullRequestRecorded(recorded),
    );
    let other = told(&open, PullRequestState::Closed);

    let heard = fixture.heard_about(&[&fixture.task, &other]);

    let label = Verdict::Drop(sample_label());
    assert_eq!(fixture.task.next_rule(&heard[0]), Some(label));
    assert!(heard[1].is_empty(), "{heard:?}");
}

#[test]
fn an_issue_that_somebody_with_rights_closed_as_not_planned_drops_the_task() {
    let of_a_member = LabeledIssue {
        closed_by: Some(("User", "mika")),
        ..NOT_PLANNED
    };
    // The last one was closed by its author, who has rights.
    for (issue, by) in [
        (NOT_PLANNED, "noor"),
        (OF_A_STRANGER, "noor"),
        (of_a_member, "mika"),
    ] {
        let rule = Closed::with(issue).assert_drops(&format!("{BY_ISSUE} by {by}"));
        assert_eq!(rule, CloseRule::IssueNotPlanned { issue: 52 });
    }
}

#[test]
fn an_issue_that_was_closed_in_another_way_or_is_another_one_changes_nothing() {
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
    let fixture = Closed::with(LabeledIssue::new(52));
    fixture.assert_no_rule_applies("open");
    for issue in [completed, duplicate, changed, moved] {
        fixture.github.set_labeled_issues(&[issue]);
        fixture.assert_no_rule_applies(&format!("{issue:?}"));
    }

    // It was deleted, and the label still counts.
    fixture.github.set_labeled_issues(&[]);
    let heard = fixture.heard();
    let [Err(unread)] = &heard[..] else {
        panic!("{heard:?}");
    };
    let says = "Nook could not read how issue #52 was closed, and asks again: ";
    assert!(unread.describe().starts_with(says), "{unread:?}");
    assert_eq!(fixture.next(), None);
    fixture.label();
    fixture.assert_drops(BY_LABEL);
}

#[test]
fn an_issue_of_another_repository_is_not_taken_for_one_with_the_same_number() {
    let mut fixture = Closed::with(NOT_PLANNED);
    fixture.assert_drops(&format!("{BY_ISSUE} by noor"));
    fixture.task = from_issue(&fixture.task, "yournook/other");
    fixture.assert_no_rule_applies("of another repository");
}

#[test]
fn the_author_without_rights_an_app_and_nobody_leave_the_task_to_a_person() {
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
        let mut fixture = Closed::with(LabeledIssue {
            closed_by,
            ..OF_A_STRANGER
        });
        fixture.assert_left_to_a_person(&format!("not dropped: {BY_ISSUE}{why}"));
        // Another person can still close the issue, or set the label.
        assert_eq!(fixture.refused(), [false, false]);

        fixture.github.set_labeled_issues(&[OF_A_STRANGER]);
        fixture.assert_drops(&format!("{BY_ISSUE} by noor"));
    }
}

/// Anybody could have changed it, and GitHub names only who closed the issue.
#[test]
fn a_reason_that_the_closing_of_the_issue_does_not_have_leaves_the_task_to_a_person() {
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
        let mut fixture = Closed::with(LabeledIssue {
            event_as,
            closed_as,
            ..NOT_PLANNED
        });
        fixture.assert_left_to_a_person(&format!("not dropped: {BY_ISSUE}{why}"));
        assert_eq!(fixture.refused(), [false, false]);

        fixture.github.set_labeled_issues(&[NOT_PLANNED]);
        fixture.assert_drops(&format!("{BY_ISSUE} by noor"));
    }
}

#[test]
fn the_label_wins_over_an_issue_that_nobody_with_rights_closed() {
    let fixture = Closed::with(LabeledIssue {
        closed_by: None,
        ..NOT_PLANNED
    });
    fixture.label();
    fixture.assert_drops(BY_LABEL);
}

#[test]
fn the_issue_still_counts_after_the_drop_for_the_label_was_refused() {
    let mut fixture = Closed::with(LabeledIssue::new(52));
    fixture.label();
    fixture.refuse_the_drop();
    assert_eq!(fixture.next(), None);
    assert_eq!(fixture.refused(), [true, false]);

    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.assert_drops(&format!("{BY_ISSUE} by noor"));
}

#[test]
fn a_task_that_was_done_again_for_a_comment_is_left_to_a_person_the_next_time() {
    let mut fixture = Closed::new();
    fixture.github.say(40, &COMMENT);
    let Some(Verdict::Again(rule)) = fixture.next() else {
        panic!("{:?}", fixture.next());
    };
    assert_eq!(rule.to_string(), SAYS);
    let again = StateChanged::new(TaskState::Passed, Trigger::Fix, "why".to_owned());
    let mut again = again.unwrap().with_retry(retry(false));
    again.rule = Some(Box::new(rule));
    let again = after(&fixture.task, Event::StateChanged(again));
    let ends = [
        Trigger::PreparationSucceeded,
        Trigger::AgentSucceeded,
        Trigger::ChecksPassed,
    ];
    let passed = ends
        .into_iter()
        .fold(again, |task, trigger| changed(&task, trigger, None));

    // The result is in a new pull request, which is closed too.
    let recorded = Event::PullRequestRecorded(PullRequest {
        number: 41,
        ..sample_pull_request()
    });
    let open = told(&after(&passed, recorded), PullRequestState::Open);
    fixture.task = told(&open, PullRequestState::Closed);
    fixture.github.close(41);
    assert!(!fixture.task.takes_a_comment());
    let other = SaidLater {
        id: "IC_2",
        ..SaidLater::new("/nook retry")
    };
    fixture.github.say(41, &other);
    fixture.assert_left_to_a_person(
        "not done again: PR #41 was closed, and noor wrote \"/nook retry\", but a comment had the \
         task done again before, and that works only once",
    );
}

#[test]
fn a_comment_without_rights_or_without_the_command_or_before_the_close_changes_nothing() {
    let fixture = Closed::before_the_close();
    // Then it was about an open pull request.
    fixture.github.say(40, &COMMENT);
    fixture.github.close(40);
    fixture.assert_no_rule_applies("before the close");
    let with_role = |id, role| SaidLater {
        id,
        role,
        ..COMMENT
    };
    let texts = ["Please write /nook retry", "> /nook retry", "Thanks"];
    let texts = texts.map(|body| SaidLater {
        id: "IC_2",
        ..SaidLater::new(body)
    });
    let strangers = [with_role("IC_3", "CONTRIBUTOR"), with_role("IC_4", "NONE")];
    for comment in texts.into_iter().chain(strangers) {
        fixture.github.say(40, &comment);
        fixture.assert_no_rule_applies(&format!("{comment:?}"));
    }
    assert!(fixture.task.takes_a_comment());

    // They have rights by now.
    fixture.github.say(40, &with_role("IC_4", "COLLABORATOR"));
    let Some(Verdict::Again(rule)) = fixture.next() else {
        panic!("{:?}", fixture.next());
    };
    assert_eq!(rule.to_string(), SAYS);
}

#[test]
fn a_close_by_somebody_without_rights_is_left_to_a_person() {
    let mut fixture = Closed::before_the_close();
    fixture.github.set_opener(40, "CONTRIBUTOR");
    fixture.github.close_as(40, Some(("User", "mika")));
    fixture.github.say(40, &COMMENT);
    fixture.assert_left_to_a_person(&format!(
        "not done again: {SAYS}, but mika closed the pull request and has no rights in the \
         repository"
    ));
    // No comment helps until somebody else closes it.
    assert!(!fixture.task.takes_a_comment());
}

#[test]
fn if_not_all_comments_since_the_close_were_read_a_person_decides() {
    let mut fixture = Closed::new();
    fixture.github.say(40, &COMMENT);
    fixture.github.say_much(40);
    fixture.assert_left_to_a_person(
        "not done again: PR #40 was closed, and somebody may have written \"/nook retry\", but \
         there are more than 100 comments since then, and Nook reads only the last",
    );
    assert!(!fixture.task.takes_a_comment());
}

#[test]
fn a_rule_that_drops_the_task_comes_before_the_comment() {
    let fixture = Closed::with(LabeledIssue::new(52));
    fixture.github.say(40, &COMMENT);
    fixture.label();
    fixture.assert_drops(BY_LABEL);

    let fixture = Closed::with(NOT_PLANNED);
    fixture.github.say(40, &COMMENT);
    fixture.assert_drops(&format!("{BY_ISSUE} by noor"));
}

#[test]
fn after_a_refused_drop_a_person_also_decides_about_the_comment() {
    let mut fixture = Closed::new();
    fixture.label();
    fixture.refuse_the_drop();
    assert!(!fixture.task.takes_a_comment());
    fixture.github.set_pull_request_labels(40, &[]);
    fixture.github.say(40, &COMMENT);
    fixture.assert_left_to_a_person(&format!(
        "not done again: {SAYS}, but a rule that drops the task applies too"
    ));
}

#[test]
fn comments_that_cannot_be_read_keep_no_label_from_counting() {
    let fixture = Closed::new();
    fixture.github.say(40, &COMMENT);
    fixture.github.break_said(Some(40));
    let heard = fixture.heard();
    assert!(
        matches!(&heard[..], [Err(Unread { issue: None, .. })]),
        "{heard:?}"
    );
    assert_eq!(fixture.next(), None);
    fixture.label();
    fixture.assert_drops(BY_LABEL);
}
