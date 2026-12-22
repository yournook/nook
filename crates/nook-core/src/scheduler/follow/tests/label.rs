//! Tests of the tasks that the label of an issue makes and drops. The agent runs the text
//! of the issue as a shell script, so what it did says which text it got.

use nook_test_support::LabeledIssue;
use tokio::time::timeout;

use super::issues::SYNC;
use super::*;
use crate::issue::Issue;

/// Waits for [`Fixture::free`], or until the test is gone, with the script that
/// [`Fixture::holding`] writes.
const HOLD: &str = r#". "$home/hold""#;

/// Its agent says which text it got, once it may go on.
const OLD: LabeledIssue = LabeledIssue {
    title: "true Fix it",
    body: r#". "$home/hold"
echo old | tee "$home/said" > code"#,
    ..LabeledIssue::new(7)
};

/// [`OLD`] after somebody changed its text.
const NEW: LabeledIssue = LabeledIssue {
    body: r#"echo new | tee "$home/said" > code"#,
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
fn read(issue: &LabeledIssue) -> Issue {
    Issue {
        number: issue.number,
        url: format!("https://github.com/yournook/app/issues/{}", issue.number),
        title: issue.title.to_owned(),
        body: issue.body.to_owned(),
    }
}

impl Fixture {
    /// With `settings` for every project, and the script that [`HOLD`] runs.
    fn holding(settings: &str) -> Self {
        let fixture = Self::with_settings(settings);
        let waits = wait_while("[ ! -e \"$home/go\" ]");
        fs::write(fixture.home.path().join("hold"), waits).unwrap();
        fixture
    }

    /// With one slot, which task 1 has until [`Fixture::free`], so that no other task
    /// starts.
    async fn with_a_full_queue(settings: &str) -> Self {
        let fixture = Self::holding(settings);
        let config = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
        let config = config.replace("max_parallel = 10", "max_parallel = 1");
        fixture.repo.write("nook.toml", &config);
        fixture.repo.commit("one slot");
        let holds = NewTask::new(project(), Work::Prompt(HOLD.to_owned()));
        fixture.scheduler.request(holds).await.unwrap();
        fixture
    }

    fn free(&self) {
        fs::write(self.home.path().join("go"), "").unwrap();
    }

    /// Reads `issues` until nothing about them is new. An issue needs one round for the
    /// list, and one for its text or for what became of it.
    async fn follow(&mut self, issues: &[LabeledIssue]) {
        self.github.set_labeled_issues(issues);
        self.round().await;
        self.round().await;
    }

    /// The tasks from issues that wait or were dropped, such as `2 queued` or `2 dropped:`
    /// and the reason.
    fn tasks(&self) -> Vec<String> {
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

    /// Lets the agents go on, and waits until task `number` has passed.
    async fn finish(&self, number: u64) -> Task {
        self.free();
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
             read it, and start it with `nook run --issue {number}`"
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
async fn the_new_text_of_an_author_who_is_no_member_any_more_reaches_no_agent() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[OLD]).await;
    fixture.follow(&[of_a_stranger(NEW)]).await;

    let dropped = "2 dropped: the text of issue #7 changed, and its author is no member of the \
                   repository any more";
    assert_eq!(fixture.tasks(), [dropped]);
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
    fixture.follow(&[mine, OLD]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);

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
    let unclear = "#7 it depends on #5, and GitHub does not say whether that is a closed issue";
    for (blockers, says) in [
        (
            vec![blocker(4, app, true), blocker(6, other, true)],
            "#7 it is blocked by #4, yournook/other#6",
        ),
        (
            vec![blocker(4, app, false), blocker(6, other, true)],
            "#7 it is blocked by yournook/other#6",
        ),
        (
            vec![blocker(4, app, false), blocker(6, other, false)],
            unclear,
        ),
    ] {
        fixture.follow(&[&blockers[..], &[waits]].concat()).await;
        assert_eq!(fixture.left_out(), [says]);
        assert_eq!(fixture.tasks(), Vec::<String>::new());
    }

    let closed = [
        blocker(4, app, false),
        blocker(5, app, false),
        blocker(6, other, false),
    ];
    fixture.follow(&[&closed[..], &[waits]].concat()).await;
    assert_eq!(fixture.left_out(), Vec::<String>::new());
    assert_eq!(fixture.tasks(), ["2 queued"]);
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
    let left_out = ["#7 it is blocked by #8", "#10 it is blocked by #9"];
    assert_eq!(fixture.left_out(), left_out);
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);

    fixture.github.break_issue(None);
    let closed = LabeledIssue {
        is_open: false,
        ..first
    };
    fixture.follow(&[closed, waits, stays]).await;
    // An issue that is gone may be open where it was moved to.
    let unclear = "#10 it depends on #9, and GitHub does not say whether that is a closed issue";
    assert_eq!(fixture.left_out(), [unclear]);
    let tasks = [
        "2 dropped: issue #8 was closed",
        "3 dropped: issue #9 was deleted or moved",
        "4 queued",
    ];
    assert_eq!(fixture.tasks(), tasks);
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
    // One round for the list, and three for the texts, 50 at a time. The list has two pages.
    assert_eq!(fixture.questions(), 4 * 2);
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
    // of the list lacks it again. So no round settles it.
    issues[101].is_listed = false;
    fixture.github.set_labeled_issues(&issues);
    let questions = fixture.questions();
    let synced = timeout(LONG, fixture.scheduler.sync_issues(project())).await;
    let (sync, _) = synced.expect("the command should end").unwrap();
    assert_eq!(sync.problem, None);
    // Three rounds, and one more for each whole 50 of the 101 issues in the list.
    assert_eq!(fixture.questions() - questions, 5 * 2);
}
