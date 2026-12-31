//! Tests of the tasks that the label of an issue makes and drops. The agent runs the text
//! of the issue as a shell script, so what it did says which text it got.

use nook_protocol::dependency;
use nook_protocol::event::{IssueChange, TaskCreated};
use nook_test_support::LabeledIssue;
use tokio::time::timeout;

use super::issues::SYNC;
use super::*;
use crate::records::issue::Issue;
use crate::records::queue::Reschedule;
use crate::records::store::fixture::{change, created};

mod agreement;
mod own_prompt;

/// Waits for [`Fixture::free`], or until the test is gone, with the script that
/// [`Fixture::holding`] writes.
pub(super) const HOLD: &str = r#". "$home/hold""#;

/// The prompt of the task that has the slot in [`Fixture::with_a_full_queue`].
const HOLDS: &str = "has the only slot";

/// Its agent says which text it got, once it may go on. Others can say theirs at the same time, so
/// nobody may read a half of it.
pub(super) const OLD: LabeledIssue = LabeledIssue {
    title: "true Fix it",
    body: r#". "$home/hold"
echo old > code
cp code "$home/said.$$" && mv "$home/said.$$" "$home/said""#,
    ..LabeledIssue::new(7)
};

/// [`OLD`] after somebody changed its text.
const NEW: LabeledIssue = LabeledIssue {
    body: r#"echo new > code
cp code "$home/said.$$" && mv "$home/said.$$" "$home/said""#,
    changed: 1,
    ..OLD
};

const UNLABELED: LabeledIssue = LabeledIssue {
    labels: &["bug"],
    changed: 2,
    ..OLD
};

/// `issue` by an author who is no member of the repository.
const fn of_a_stranger(issue: LabeledIssue) -> LabeledIssue {
    LabeledIssue {
        role: "CONTRIBUTOR",
        ..issue
    }
}

/// `issue` as a person sees it.
pub(super) fn read(issue: &LabeledIssue) -> Issue {
    Issue {
        number: issue.number,
        url: format!("https://github.com/yournook/app/issues/{}", issue.number),
        title: issue.title.to_owned(),
        body: issue.body.to_owned(),
    }
}

impl Fixture {
    /// With `settings` for every project, and the script that [`HOLD`] runs.
    pub(super) fn holding(settings: &str) -> Self {
        let fixture = Self::with_settings(settings);
        fixture.write_hold();
        fixture
    }

    /// Writes the script that [`HOLD`] runs, which waits only as long as this test is there.
    pub(super) fn write_hold(&self) {
        let waits = wait_until_exists("\"$home/go\"");
        fs::write(self.home.path().join("hold"), waits).unwrap();
    }

    /// Like [`Fixture::holding`], with one slot.
    pub(super) fn with_one_slot(settings: &str) -> Self {
        let fixture = Self::holding(settings);
        let config = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
        let config = config.replace("max_parallel = 10", "max_parallel = 1");
        fixture.repo.write("nook.toml", &config);
        fixture.repo.commit("one slot");
        fixture
    }

    /// With one slot, which task 1 has until [`Fixture::free`], so that no other task
    /// starts. Only the store has its run, so this can begin with a copy.
    pub(super) async fn with_a_full_queue(settings: &str) -> Self {
        let begins = ["with_a_full_queue", settings];
        let settings = settings.to_owned();
        let begin = async move || {
            let fixture = Self::with_one_slot(&settings);
            let mut store = fixture.store();
            let holds = |_| TaskCreated {
                worktree: fixture.home.path().join("no-worktree"),
                prompt: Some(HOLDS.to_owned()),
                ..created("nook/1")
            };
            assert_eq!(store.create_task(holds).unwrap().id, id(1));
            let runs = change(TaskState::Preparing, TaskState::Running, "it runs");
            store.change_state(id(1), runs).unwrap();
            fixture
        };
        let fixture = Self::copied(&begins, begin).await;
        fixture.write_hold();
        fixture
    }

    /// Lets the agents go on that wait with [`HOLD`], and ends the run of
    /// [`Fixture::with_a_full_queue`].
    async fn free(&self) {
        fs::write(self.home.path().join("go"), "").unwrap();
        let mut store = self.store();
        let holds = store.task(id(1)).is_ok_and(|task| {
            task.state == TaskState::Running && task.prompt.as_deref() == Some(HOLDS)
        });
        if holds {
            let ends = change(TaskState::Running, TaskState::Error, "it is over");
            store.change_state(id(1), ends).unwrap();
            let scheduler = self.scheduler.clone();
            let start = move || scheduler.start_queued_of_now(&project());
            spawn_blocking(start).await.unwrap();
        }
    }

    /// Reads `issues` until nothing about them is new. An issue needs one round for the
    /// list, and one for its text or for what became of it.
    pub(super) async fn follow(&mut self, issues: &[LabeledIssue]) {
        self.github.set_labeled_issues(issues);
        self.round().await;
        self.round().await;
    }

    /// The tasks from issues that wait or were dropped, such as `2 queued` or `2 dropped:`
    /// and the reason.
    pub(super) fn tasks(&self) -> Vec<String> {
        let tasks = self.store().tasks().unwrap().into_iter();
        { tasks.filter(|task| task.issue.is_some()) }
            .map(|task| match task.state {
                TaskState::Dropped => format!("{} dropped: {}", task.id, task.reason),
                state => format!("{} {state}", task.id),
            })
            .collect()
    }

    /// The issues without a task, such as `#7 it is blocked by #4`.
    fn left_out(&self) -> Vec<String> {
        { self.sync().left_out.into_iter() }
            .map(|issue| format!("#{} {}", issue.number, issue.reason))
            .collect()
    }

    /// What task `number` waits for.
    fn waits(&self, number: u64) -> String {
        let task = self.store().task(id(number)).unwrap();
        dependency::describe(&task.held_back_by, &task.blocked_by)
    }

    /// Lets the agents go on, and waits until task `number` has passed.
    pub(super) async fn finish(&self, number: u64) -> Task {
        self.free().await;
        let task = self.scheduler.wait(&project(), id(number)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        task
    }

    /// The text that the agent of an issue got last.
    fn said(&self) -> String {
        fs::read_to_string(self.home.path().join("said")).unwrap()
    }
}

#[tokio::test]
async fn the_label_makes_the_task_that_nook_run_makes_and_only_one() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[OLD]).await;
    let by_label = fixture.store().task(id(2)).unwrap();
    assert_eq!(by_label.issue, Some(read(&OLD)));
    assert_eq!(by_label.branch, "true-fix-it");

    fixture.follow(&[OLD]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);
    let by_hand = NewTask {
        issue: Some(read(&OLD)),
        ..NewTask::new(project(), Work::Prompt(read(&OLD).text()))
    };
    let by_hand = fixture.scheduler.request(by_hand).await.unwrap();
    assert_eq!(by_hand.prompt, by_label.prompt);
    assert_eq!(by_hand.title(), by_label.title());
    assert_eq!(by_hand.branch, "true-fix-it-2");

    fixture.finish(2).await;
    assert_eq!(fixture.said(), "old\n");
    // The issue is still open, and has had its task.
    fixture.follow(&[OLD]).await;
    assert_eq!(fixture.store().tasks().unwrap().len(), 3);
}

#[tokio::test]
async fn an_old_git_is_named_once_and_the_issues_get_their_tasks_with_a_newer_one() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let bin = fixture.home.path().join("github/bin");
    let old = "#!/bin/sh\necho 'git version 2.42.4'\n";
    write_executable(&bin.join("git"), old);
    let other = LabeledIssue { number: 8, ..OLD };
    fixture.follow(&[OLD, other]).await;

    let no_tasks = fixture.sync().no_tasks.unwrap();
    let expected = "Git 2.42.4 is too old for nook, which needs 2.43 or later";
    assert!(no_tasks.starts_with(expected), "{no_tasks}");
    assert_eq!(fixture.sync().problem, None, "the issues were read");
    assert_eq!(fixture.left_out(), Vec::<String>::new());
    assert_eq!(fixture.tasks(), Vec::<String>::new());

    // Without an issue that waits for a task, there is nothing to say.
    fixture.follow(&[]).await;
    assert_eq!(fixture.sync().no_tasks, None);

    fixture.follow(&[OLD, other]).await;
    assert!(fixture.sync().no_tasks.is_some());
    fs::remove_file(bin.join("git")).unwrap();
    fixture.follow(&[OLD, other]).await;
    assert_eq!(fixture.sync().no_tasks, None);
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
}

#[tokio::test]
async fn only_members_of_the_repository_start_a_task_with_a_label() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let roles = [
        "OWNER",
        "MEMBER",
        "COLLABORATOR",
        "CONTRIBUTOR",
        "FIRST_TIME_CONTRIBUTOR",
        "NONE",
    ];
    let issues: Vec<_> = (1..)
        .zip(roles)
        .map(|(number, role)| LabeledIssue {
            number,
            role,
            ..OLD
        })
        .collect();
    fixture.follow(&issues).await;

    assert_eq!(fixture.tasks(), ["2 queued", "3 queued", "4 queued"]);
    let left_out = [4, 5, 6].map(|number| {
        format!(
            "#{number} mika, who wrote it, is no member of the repository; \
             read it and agree to it with `nook issue agree {number}`"
        )
    });
    assert_eq!(fixture.left_out(), left_out);
}

#[tokio::test]
async fn a_task_that_has_not_started_is_dropped_with_its_issue() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let [closed, gone] = [8, 9].map(|number| LabeledIssue { number, ..OLD });
    fixture.follow(&[OLD, closed, gone]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued", "4 queued"]);

    let closed = LabeledIssue {
        is_open: false,
        ..closed
    };
    fixture.github.set_labeled_issues(&[UNLABELED, closed]);
    fixture.round().await;
    // The list lacks them, and GitHub was not asked for each of them yet.
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued", "4 queued"]);
    fixture.round().await;
    let dropped = [
        "2 dropped: issue #7 lost the label \"nook\"",
        "3 dropped: issue #8 was closed",
        "4 dropped: issue #9 was deleted or moved",
    ];
    assert_eq!(fixture.tasks(), dropped);
    // The reason says it already.
    let details = fixture.scheduler.task_details(&project(), id(2)).await;
    assert_eq!(details.unwrap().about_issue(), None);

    // Only the label that was removed and added again makes another task.
    let opened = LabeledIssue { number: 8, ..OLD };
    fixture.follow(&[OLD, opened]).await;
    assert_eq!(fixture.tasks()[..3], dropped);
    assert_eq!(fixture.tasks()[3..], ["5 queued"]);
    let task = fixture.store().task(id(5)).unwrap();
    assert_eq!(task.issue.unwrap().number, 7);
}

#[tokio::test]
async fn a_task_that_has_started_goes_on_with_the_old_text_and_shows_the_change() {
    let mut fixture = Fixture::holding(SYNC);
    let [closed, gone, changed] = [8, 9, 10].map(|number| LabeledIssue { number, ..OLD });
    fixture.follow(&[OLD, closed, gone, changed]).await;
    assert_eq!(fixture.tasks().len(), 4);

    let closed = LabeledIssue {
        is_open: false,
        ..closed
    };
    let changed = LabeledIssue { number: 10, ..NEW };
    fixture.follow(&[UNLABELED, closed, changed]).await;
    let shown = [
        "it lost the label",
        "it was closed",
        "it was deleted or moved",
        "its title or text changed, and the task goes on with the old one",
    ];
    for (number, shown) in (1..).zip(shown) {
        let details = fixture.scheduler.task_details(&project(), id(number)).await;
        let details = details.unwrap();
        assert!(!details.task.state.is_closed(), "{:?}", details.task);
        assert_eq!(details.about_issue().as_deref(), Some(shown));
    }

    // The label that comes back makes a second task, also beside one that goes on.
    fixture.follow(&[OLD, changed]).await;
    assert_eq!(fixture.tasks().len(), 5);
    for number in 1..=5 {
        fixture.finish(number).await;
        assert_eq!(fixture.said(), "old\n");
    }
}

#[tokio::test]
async fn a_task_that_has_not_started_gets_the_new_text_of_a_member() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[OLD]).await;
    fixture.follow(&[NEW]).await;

    assert_eq!(fixture.tasks(), ["2 queued"]);
    let task = fixture.finish(2).await;
    assert_eq!(fixture.said(), "new\n");
    assert_eq!(task.issue, Some(read(&NEW)));
    let details = fixture.scheduler.task_details(&project(), id(2)).await;
    let details = details.unwrap();
    assert_eq!(details.about_issue(), None);
    assert_eq!(details.prompt, Some(read(&NEW).text()));
}

#[tokio::test]
async fn a_new_text_that_is_too_long_for_an_agent_drops_the_task_until_it_is_shorter() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[OLD]).await;
    let long = LabeledIssue {
        body: String::leak("x".repeat(crate::records::prompt::LONGEST_TEXT)),
        ..NEW
    };
    fixture.follow(&[long]).await;

    let why = "the text is too long: it has 121 KiB, and an agent can get 120 KiB; put it in a \
               file of the repository and name that";
    let dropped = format!("2 dropped: the text of issue #7 changed: {why}");
    assert_eq!(fixture.tasks().join("\n"), dropped);
    let left_out = format!("#7 its task could not be created: {why}");
    assert_eq!(fixture.left_out(), [left_out]);
    assert!(!fixture.sync().left_out[0].needs_agreement);

    fixture.follow(&[LabeledIssue { changed: 2, ..NEW }]).await;
    assert_eq!(fixture.tasks(), [dropped, "3 queued".to_owned()]);
    assert_eq!(fixture.left_out(), Vec::<String>::new());
}

#[tokio::test]
async fn the_new_text_of_an_author_who_is_no_member_any_more_reaches_no_agent() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[OLD]).await;
    fixture.follow(&[of_a_stranger(NEW)]).await;

    let dropped = "2 dropped: the text of issue #7 changed, and nobody has agreed to the new one";
    assert_eq!(fixture.tasks(), [dropped]);
    assert!(fixture.sync().left_out[0].needs_agreement);
}

#[tokio::test]
async fn an_answer_that_fails_or_has_only_a_part_changes_no_task() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let other = LabeledIssue { number: 8, ..OLD };
    fixture.follow(&[OLD]).await;

    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.follow(&[other]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);

    fixture.github.fail(None);
    for (page, issue) in [(Some(1), None), (None, Some(7))] {
        fixture.github.break_issue_page(page);
        fixture.github.break_issue(issue);
        for _ in 0..3 {
            fixture.memory = Some(Memory::default());
            fixture.round().await;
        }
        assert!(fixture.sync().problem.is_some());
        assert_eq!(fixture.tasks(), ["2 queued"], "{page:?} {issue:?}");
    }

    fixture.github.break_issue(None);
    fixture.memory = Some(Memory::default());
    fixture.follow(&[other]).await;
    let dropped = "2 dropped: issue #7 was deleted or moved";
    assert_eq!(fixture.tasks(), [dropped, "3 queued"]);
}

#[tokio::test]
async fn what_a_person_did_with_the_tasks_of_an_issue_stays() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    // A person made the task of issue 8, so closing the issue does not drop it.
    let mine = LabeledIssue { number: 8, ..OLD };
    let by_hand = NewTask {
        issue: Some(read(&mine)),
        ..NewTask::new(project(), Work::Prompt(read(&mine).text()))
    };
    fixture.scheduler.request(by_hand).await.unwrap();
    // It does not wait for what blocks the issue either, and that is not shown.
    let mine = LabeledIssue {
        blocked_by: &[("yournook/app", 4)],
        ..mine
    };
    fixture.follow(&[mine, OLD]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
    let by_hand = fixture.store().task(id(2)).unwrap();
    assert_eq!(by_hand.issue_change, IssueChange::default());

    let reason = Some("not now".to_owned());
    let dropped = fixture.scheduler.drop_task(project(), id(3), reason);
    dropped.await.unwrap();
    let mine = LabeledIssue {
        is_open: false,
        ..mine
    };
    fixture.follow(&[mine, NEW]).await;
    let tasks = ["2 queued", "3 dropped: not now"];
    assert_eq!(fixture.tasks(), tasks);

    fixture.follow(&[UNLABELED]).await;
    assert_eq!(fixture.tasks(), tasks);
    fixture.follow(&[OLD]).await;
    assert_eq!(fixture.tasks()[..2], tasks);
    assert_eq!(fixture.tasks()[2..], ["4 queued"]);
}

#[tokio::test]
async fn an_issue_waits_until_everything_that_blocks_it_is_closed() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let waits = LabeledIssue {
        body: "Depends on #5, yournook/other#6",
        blocked_by: &[("yournook/app", 4)],
        ..OLD
    };
    let blocker = |number, repository, is_open| LabeledIssue {
        repository,
        is_open,
        labels: &[],
        ..LabeledIssue::new(number)
    };
    let (app, other) = ("yournook/app", "yournook/other");
    let not_planned = |closed_as| LabeledIssue {
        closed_as,
        ..blocker(5, app, false)
    };
    let done = [blocker(4, app, false), blocker(6, other, false)];
    for (blockers, says, needs_a_person) in [
        (
            vec![blocker(4, app, true), blocker(6, other, true)],
            "waits for #4 (open), #5 (GitHub does not show it), yournook/other#6 (open)",
            false,
        ),
        (
            vec![blocker(4, app, false), blocker(6, other, true)],
            "waits for #5 (GitHub does not show it), yournook/other#6 (open)",
            false,
        ),
        (
            [&done[..], &[not_planned("NOT_PLANNED")]].concat(),
            "waits for #5 (closed as not planned)",
            true,
        ),
        (
            [&done[..], &[blocker(5, app, true)]].concat(),
            "waits for #5 (open)",
            false,
        ),
        (
            [&done[..], &[not_planned("DUPLICATE")]].concat(),
            "waits for #5 (closed as not planned)",
            true,
        ),
    ] {
        fixture.follow(&[&blockers[..], &[waits]].concat()).await;
        assert_eq!(fixture.tasks(), ["2 waiting"]);
        assert_eq!(fixture.waits(2), says);
        let task = fixture.store().task(id(2)).unwrap();
        assert_eq!(task.waits_for_not_planned(), needs_a_person, "{says}");
        assert_eq!(fixture.left_out(), Vec::<String>::new());
    }

    let closed = [&done[..], &[blocker(5, app, false)], &[waits]].concat();
    fixture.follow(&closed).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);
}

#[tokio::test]
async fn a_task_says_why_a_repository_that_blocks_it_cannot_be_read() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let waits = LabeledIssue {
        blocked_by: &[("yournook/hidden", 6)],
        ..OLD
    };
    fixture.follow(&[waits]).await;
    assert_eq!(fixture.tasks(), ["2 waiting"]);
    let task = fixture.store().task(id(2)).unwrap();
    assert_eq!(task.reason, "its issue is blocked");
    assert_eq!(
        fixture.waits(2),
        "waits for yournook/hidden#6 (GitHub has no repository yournook/hidden that your login \
         can see; `gh auth status` shows the login)"
    );
}

#[tokio::test]
async fn issues_in_a_row_are_worked_off_in_order() {
    let mut fixture = Fixture::holding(SYNC);
    // The one to start with has the highest number, so that its task is made last.
    let issue = |number, body, blocked_by| LabeledIssue {
        number,
        title: "true",
        body,
        blocked_by,
        ..OLD
    };
    let issues = [
        issue(
            7,
            r#"cat 9 8 > 7; echo 7 >> "$home/order""#,
            &[("yournook/app", 8)],
        ),
        issue(
            8,
            r#"cat 9 > 8; echo 8 >> "$home/order""#,
            &[("yournook/app", 9)],
        ),
        issue(
            9,
            ". \"$home/hold\"\necho 9 > 9; echo 9 >> \"$home/order\"",
            &[],
        ),
    ];
    fixture.follow(&issues).await;
    let waits = ["1 waiting", "2 waiting"];
    assert_eq!(fixture.tasks()[..2], waits);
    assert!(fixture.waits(1).ends_with("(waiting, #8 on GitHub)"));

    for number in [3, 2, 1] {
        fixture.finish(number).await;
    }
    let order = fs::read_to_string(fixture.home.path().join("order")).unwrap();
    assert_eq!(order, "9\n8\n7\n");
}

#[tokio::test]
async fn a_blocker_is_followed_until_the_start_and_only_shown_after_it() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let other = LabeledIssue {
        number: 8,
        body: "echo other > other",
        ..OLD
    };
    let blocked = LabeledIssue {
        blocked_by: &[("yournook/app", 8)],
        ..OLD
    };
    fixture.follow(&[OLD, other]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
    fixture.follow(&[blocked, other]).await;
    assert_eq!(fixture.tasks(), ["2 waiting", "3 queued"]);
    assert_eq!(fixture.waits(2), "waits for task 3 (queued, #8 on GitHub)");
    fixture.follow(&[OLD, other]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);

    fixture.follow(&[blocked, other]).await;
    fixture.finish(2).await;
    let before = fixture.store().task(id(2)).unwrap();
    assert_eq!(before.issue_change, IssueChange::default());
    let later = LabeledIssue {
        blocked_by: &[("yournook/app", 4)],
        ..OLD
    };
    fixture.follow(&[later, other]).await;
    let details = fixture.scheduler.task_details(&project(), id(2)).await;
    let shown = details.unwrap().about_issue().unwrap();
    assert!(
        shown.contains("it is blocked by #4 now, and the task does not wait for that"),
        "{shown}"
    );
    assert!(
        shown.contains("it is not blocked by #8 any more"),
        "{shown}"
    );
    let after = fixture.store().task(id(2)).unwrap();
    assert_eq!(after.state, TaskState::Passed);
    assert_eq!(after.blocked_by, before.blocked_by);
}

#[tokio::test]
async fn a_task_starts_at_once_when_nothing_blocks_its_issue_any_more() {
    let mut fixture = Fixture::holding(SYNC);
    let open = LabeledIssue {
        labels: &[],
        ..LabeledIssue::new(4)
    };
    let blocked = LabeledIssue {
        blocked_by: &[("yournook/app", 4)],
        ..OLD
    };
    fixture.follow(&[blocked, open]).await;
    assert_eq!(fixture.tasks(), ["1 waiting"]);
    fixture.github.set_labeled_issues(&[OLD, open]);
    while fixture.tasks() == ["1 waiting"] {
        fixture.round().await;
    }
    // In the same round, not only in the next one.
    let task = fixture.store().task(id(1)).unwrap();
    assert!(task.state.is_active(), "{task:?}");
}

#[tokio::test]
async fn an_open_blocker_whose_task_was_dropped_needs_a_person_unless_it_lost_the_label() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let blocked = LabeledIssue {
        blocked_by: &[("yournook/app", 8), ("yournook/app", 9)],
        ..OLD
    };
    let [given_up, unlabeled] = [8, 9].map(|number| LabeledIssue { number, ..OLD });
    fixture.follow(&[given_up, unlabeled]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
    let dropped = fixture.scheduler.drop_task(project(), id(2), None);
    dropped.await.unwrap();
    let unlabeled = LabeledIssue {
        number: 9,
        ..UNLABELED
    };
    fixture.follow(&[given_up, unlabeled, blocked]).await;
    assert_eq!(
        fixture.waits(4),
        "waits for task 2 (dropped, #8 on GitHub), #9 (open)"
    );
}

#[tokio::test]
async fn a_circle_on_github_changes_nothing_and_is_shown() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let issue = |number, blocked_by| LabeledIssue {
        number,
        blocked_by,
        ..OLD
    };
    let last = issue(9, &[("yournook/app", 7)]);
    fixture.follow(&[OLD, last]).await;
    let tasks = ["2 queued", "3 waiting"];
    assert_eq!(fixture.tasks(), tasks);

    let around = issue(7, &[("yournook/app", 9)]);
    let itself = issue(10, &[("yournook/app", 10)]);
    fixture.follow(&[around, last, itself]).await;
    assert_eq!(fixture.tasks(), tasks);
    assert_eq!(fixture.waits(3), "waits for task 2 (queued, #7 on GitHub)");
    let circles = ["#10 needs #10", "#7 needs #9 needs #7"];
    assert_eq!(fixture.sync().circles, circles);
    let left_out = "#10 it would wait for itself: #10 needs #10";
    assert_eq!(fixture.left_out(), [left_out]);
    assert!(!fixture.sync().left_out[0].needs_agreement);

    // The other way around there is none.
    fixture.follow(&[around, issue(9, &[])]).await;
    assert_eq!(fixture.tasks(), ["2 waiting", "3 queued"]);
    assert_eq!(fixture.sync().circles, Vec::<String>::new());
}

#[tokio::test]
async fn what_a_person_lets_a_task_wait_for_stays() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let other = LabeledIssue { number: 8, ..OLD };
    fixture.follow(&[OLD, other]).await;
    let after = |after: &[u64], not_after: &[u64]| Reschedule {
        after: after.iter().copied().map(id).collect(),
        not_after: not_after.iter().copied().map(id).collect(),
        ..Reschedule::default()
    };
    let scheduler = fixture.scheduler.clone();
    let change = |number, change| scheduler.change_task(project(), id(number), change);
    change(3, after(&[2], &[])).await.unwrap();
    fixture.follow(&[OLD, other]).await;
    assert_eq!(fixture.waits(3), "waits for task 2 (queued)");

    // GitHub would close the circle.
    let blocked = LabeledIssue {
        blocked_by: &[("yournook/app", 8)],
        ..OLD
    };
    fixture.follow(&[blocked, other]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 waiting"]);
    assert_eq!(fixture.sync().circles, ["task 2 needs task 3 needs task 2"]);

    // What comes from GitHub ends only there.
    change(3, after(&[], &[2])).await.unwrap();
    fixture.follow(&[blocked, other]).await;
    assert_eq!(fixture.tasks(), ["2 waiting", "3 queued"]);
    let refused = change(2, after(&[], &[3])).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "task 2 waits for task 3 because #8 blocks its issue; remove that on GitHub"
    );
}

#[tokio::test]
async fn a_task_starts_with_the_change_that_closed_its_blocker_on_github() {
    let mut fixture = Fixture::holding(SYNC);
    fixture.free().await;
    let blocker = LabeledIssue {
        number: 4,
        labels: &[],
        ..OLD
    };
    let waits = LabeledIssue {
        blocked_by: &[("yournook/app", 4)],
        ..OLD
    };
    fixture.follow(&[blocker, waits]).await;
    assert_eq!(fixture.tasks(), ["1 waiting"]);

    fixture.repo.write("elsewhere", "x\n");
    let on_github = fixture.repo.commit("done by somebody else");
    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    fixture.repo.git(&["push", "-q", remote, "HEAD:main"]);
    fixture.repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let closed = LabeledIssue {
        is_open: false,
        ..blocker
    };
    fixture.follow(&[closed, waits]).await;
    fixture.finish(1).await;
    let details = fixture.details_of(1).await;
    assert_eq!(details.start.unwrap().commit, on_github);
}

#[tokio::test]
async fn an_issue_waits_for_one_with_the_label_until_github_says_that_it_is_closed() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let [first, second] = [8, 9].map(|number| LabeledIssue { number, ..OLD });
    let waits = LabeledIssue {
        blocked_by: &[("yournook/app", 8)],
        ..OLD
    };
    let stays = LabeledIssue {
        number: 10,
        blocked_by: &[("yournook/app", 9)],
        ..OLD
    };
    fixture.follow(&[first, second]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);

    // The list says that #8 is open, also while GitHub cannot show it by its number.
    fixture.github.break_issue(Some(8));
    fixture.follow(&[first, second, waits, stays]).await;
    let tasks = ["2 queued", "3 queued", "4 waiting", "5 waiting"];
    assert_eq!(fixture.tasks(), tasks);
    assert_eq!(fixture.waits(4), "waits for task 2 (queued, #8 on GitHub)");
    assert_eq!(fixture.waits(5), "waits for task 3 (queued, #9 on GitHub)");

    fixture.github.break_issue(None);
    let closed = LabeledIssue {
        is_open: false,
        ..first
    };
    fixture.follow(&[closed, waits, stays]).await;
    // An issue that is gone may be open where it was moved to.
    let unclear = "waits for #9 (GitHub does not show it)";
    assert_eq!(fixture.waits(5), unclear);
    let tasks = [
        "2 dropped: issue #8 was closed",
        "3 dropped: issue #9 was deleted or moved",
        "4 queued",
        "5 waiting",
    ];
    assert_eq!(fixture.tasks(), tasks);

    // One that waits has not started either.
    fixture.follow(&[closed, waits]).await;
    let dropped = "5 dropped: issue #10 was deleted or moved";
    assert_eq!(fixture.tasks()[3..], [dropped]);
    let task = fixture.store().task(id(4)).unwrap();
    assert_eq!(task.issue.unwrap().number, 7);
}

#[tokio::test]
async fn an_open_issue_does_not_block_like_one_of_another_repository_with_its_number() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let open = LabeledIssue { number: 8, ..OLD };
    fixture.follow(&[open]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);

    let waits = LabeledIssue {
        blocked_by: &[("yournook/other", 8)],
        ..OLD
    };
    // The fake lists the open #8 of this repository. By its number it shows only the last #8
    // that it was given, which is this one.
    let closed = LabeledIssue {
        repository: "yournook/other",
        is_open: false,
        ..open
    };
    fixture.follow(&[open, closed, waits]).await;
    assert_eq!(fixture.left_out(), Vec::<String>::new());
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
}

#[tokio::test]
async fn without_the_setting_the_tasks_stay_and_only_the_command_reads() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[OLD]).await;
    fixture.set("");
    let other = LabeledIssue { number: 8, ..OLD };
    fixture.follow(&[UNLABELED, other]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);

    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    let (sync, tasks) = fixture.scheduler.sync_issues(project()).await.unwrap();
    assert_eq!(sync.problem.as_deref(), Some("Bad Gateway (HTTP 502)"));
    assert_eq!(tasks, []);

    fixture.github.fail(None);
    let (sync, tasks) = fixture.scheduler.sync_issues(project()).await.unwrap();
    assert_eq!(sync.problem, None);
    let changed: Vec<_> = tasks.iter().map(|task| task.id).collect();
    assert_eq!(changed, [id(2), id(3)]);
    let dropped = "2 dropped: issue #7 lost the label \"nook\"";
    assert_eq!(fixture.tasks(), [dropped, "3 queued"]);

    // Nothing is left to do.
    let (_, tasks) = fixture.scheduler.sync_issues(project()).await.unwrap();
    assert_eq!(tasks, []);
}

#[tokio::test]
async fn the_command_reads_the_texts_of_all_issues_at_once() {
    let fixture = Fixture::new();
    let issues: Vec<_> = (1..=120)
        .map(|number| LabeledIssue {
            number,
            ..of_a_stranger(OLD)
        })
        .collect();
    fixture.github.set_labeled_issues(&issues);

    let (sync, tasks) = fixture.scheduler.sync_issues(project()).await.unwrap();
    assert_eq!(sync.left_out.len(), 120);
    assert_eq!(tasks, []);
    // Two for the pages of the list, and three for the texts, 50 at a time.
    assert_eq!(fixture.questions(), 2 + 3);
}

#[tokio::test]
async fn the_command_keeps_the_texts_that_it_read_before_a_failure() {
    let fixture = Fixture::new();
    let issues: Vec<_> = (1..=120)
        .map(|number| LabeledIssue {
            number,
            ..of_a_stranger(OLD)
        })
        .collect();
    fixture.github.set_labeled_issues(&issues);

    fixture.github.break_issue(Some(60));
    let (sync, _) = fixture.scheduler.sync_issues(project()).await.unwrap();
    assert_eq!(sync.problem.as_deref(), Some("No access"));
    let waiting: Vec<_> = sync.left_out.iter().map(|issue| issue.number).collect();
    assert_eq!(waiting, (1..=50).collect::<Vec<_>>());

    fixture.github.break_issue(None);
    let asked = fixture.github.named_issues().len();
    let (sync, _) = fixture.scheduler.sync_issues(project()).await.unwrap();
    assert_eq!((sync.problem, sync.left_out.len()), (None, 120));
    let again = &fixture.github.named_issues()[asked..];
    assert_eq!(again, (51..=120).collect::<Vec<_>>());
}

#[tokio::test]
async fn the_command_ends_although_the_list_goes_on_lacking_an_open_issue() {
    let fixture = Fixture::new();
    let mut issues: Vec<_> = (1..=102)
        .map(|number| LabeledIssue {
            number,
            ..of_a_stranger(OLD)
        })
        .collect();
    fixture.github.set_labeled_issues(&issues);
    fixture.scheduler.sync_issues(project()).await.unwrap();

    // The first answer of a round says what became of the issue, and then the second page
    // of the list lacks it again.
    issues[101].is_listed = false;
    fixture.github.set_labeled_issues(&issues);
    let questions = fixture.questions();
    let synced = timeout(LONG, fixture.scheduler.sync_issues(project())).await;
    let (sync, _) = synced.expect("the command should end").unwrap();
    assert_eq!(sync.problem, None);
    // Two for the pages of the list, and one for that issue.
    assert_eq!(fixture.questions() - questions, 2 + 1);
}
