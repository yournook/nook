//! Tests of reading the issues with a label, by what the database has of them after a round.

use std::os::unix::fs::OpenOptionsExt as _;
use std::process::Command;

use nook_test_support::LabeledIssue;
use rustix::fs::OFlags;

use super::*;
use crate::records::issue::known::{IssueRef, IssueSync, KnownIssue, KnownIssueState};
use crate::service::scheduler::fixture::leaves_alone;

pub(super) const SYNC: &str = "[github.issues]\nsync = true\n";

impl Fixture {
    /// With `settings` for every project.
    pub(super) fn with_settings(settings: &str) -> Self {
        let fixture = Self::new();
        fixture.set(settings);
        fixture
    }

    pub(super) fn set(&self, settings: &str) {
        fs::write(self.home.nook_dir().join("nook.toml"), settings).unwrap();
    }

    /// The issues of the database, as `#7 open Fix it` and what else there is to say.
    fn issues(&self) -> Vec<String> {
        self.store().issues().unwrap().iter().map(shown).collect()
    }

    #[track_caller]
    fn issue(&self, number: u64) -> KnownIssue {
        let mut issues = self.store().issues().unwrap().into_iter();
        issues.find(|issue| issue.number == number).unwrap()
    }

    #[track_caller]
    pub(super) fn sync(&self) -> IssueSync {
        let sync = self.store().issue_sync().unwrap();
        sync.expect("the issues are read")
    }

    pub(super) fn questions(&self) -> usize {
        let requests = self.github.requests().into_iter();
        { requests.filter(|request| request.contains("graphql")) }.count()
    }
}

fn shown(issue: &KnownIssue) -> String {
    let state = match issue.state {
        KnownIssueState::Open => "open",
        KnownIssueState::Closed => "closed",
        KnownIssueState::NotPlanned => "not planned",
        KnownIssueState::Gone => "gone",
    };
    let mut shown = vec![format!("#{} {state} {}", issue.number, issue.title)];
    if issue.labels != ["nook"] {
        shown.push(format!("{:?}", issue.labels));
    }
    if !issue.blocked_by.is_empty() {
        shown.push(format!("blocked by {}", names(&issue.blocked_by)));
    }
    match &issue.text {
        None => shown.push("(no text)".to_owned()),
        Some(text) if !text.depends_on.is_empty() => {
            shown.push(format!("depends on {}", names(&text.depends_on)));
        }
        Some(_) => {}
    }
    if issue.is_missing {
        shown.push("(missing)".to_owned());
    }
    shown.join(" ")
}

fn names(issues: &[IssueRef]) -> String {
    let name = |issue: &IssueRef| {
        let repository = issue.repository.as_deref().unwrap_or_default();
        format!("{repository}#{}", issue.number)
    };
    issues.iter().map(name).collect::<Vec<_>>().join(", ")
}

/// An issue that gets no task on its own, so that only the reading is seen.
const fn of_a_stranger(number: u64) -> LabeledIssue {
    LabeledIssue {
        role: "NONE",
        ..LabeledIssue::new(number)
    }
}

const LOGIN: LabeledIssue = LabeledIssue {
    title: "Fix the \u{1b}[31mlogin",
    body: "Now.\r\n\r\n**Depends on:** #5, yournook/other#6\r\n",
    blocked_by: &[("yournook/app", 4), ("yournook/other", 9)],
    ..of_a_stranger(7)
};

#[tokio::test]
async fn the_issues_are_kept_with_their_blockers_and_follow_what_changes() {
    let mut fixture = Fixture::with_settings(SYNC);
    let other = LabeledIssue {
        labels: &["bug"],
        ..of_a_stranger(3)
    };
    let github = &fixture.github;
    github.set_labeled_issues(&[other, LOGIN, of_a_stranger(8)]);

    fixture.round().await;
    let login = "#7 open Fix the login blocked by #4, yournook/other#9";
    let without_text = [
        format!("{login} (no text)"),
        "#8 open Fix it (no text)".to_owned(),
    ];
    assert_eq!(fixture.issues(), without_text);
    fixture.round().await;
    let login = format!("{login} depends on #5, yournook/other#6");
    assert_eq!(fixture.issues(), [login, "#8 open Fix it".to_owned()]);
    let issue = fixture.issue(7);
    assert_eq!((&*issue.author, &*issue.author_role), ("mika", "NONE"));
    assert_eq!(issue.url, "https://github.com/yournook/app/issues/7");
    assert_eq!(issue.changed_at.to_string(), "2026-01-01T00:00:00Z");
    let text = issue.text.unwrap().body;
    assert_eq!(text, "Now.\n\n**Depends on:** #5, yournook/other#6\n");

    // A blocker does not change the issue, so GitHub may not say that it changed.
    let unblocked = LabeledIssue {
        blocked_by: &[("yournook/app", 8)],
        ..LOGIN
    };
    fixture
        .github
        .set_labeled_issues(&[unblocked, of_a_stranger(8)]);
    fixture.round().await;
    let depends = "depends on #5, yournook/other#6";
    let login = format!("#7 open Fix the login blocked by #8 {depends}");
    assert_eq!(fixture.issues()[0], login);

    let changed = LabeledIssue {
        title: "Fix the logout",
        body: "Depends on #8",
        labels: &["nook", "bug"],
        changed: 1,
        ..LOGIN
    };
    fixture
        .github
        .set_labeled_issues(&[changed, of_a_stranger(8)]);
    fixture.round().await;
    let logout = r#"#7 open Fix the logout ["nook", "bug"] blocked by #4, yournook/other#9"#;
    // The old text is all that is known until the next round.
    assert_eq!(fixture.issues()[0], format!("{logout} {depends}"));
    fixture.round().await;
    assert_eq!(fixture.issues()[0], format!("{logout} depends on #8"));

    // A text is asked for once for each change.
    for _ in 0..3 {
        fixture.round().await;
    }
    assert_eq!(fixture.github.named_issues(), [7, 8, 7]);
    assert_eq!(fixture.store().tasks().unwrap(), []);
}

#[tokio::test]
async fn without_the_setting_nothing_is_asked_and_what_was_read_is_forgotten() {
    let mut fixture = Fixture::new();
    fixture.github.set_labeled_issues(&[LOGIN]);
    let database = NookDir::new(fixture.home.nook_dir()).database(&project());
    fixture.round().await;
    assert_eq!(fixture.github.requests(), Vec::<String>::new());
    assert!(!database.exists());

    fixture.set(SYNC);
    fixture.round().await;
    assert_eq!(fixture.issues().len(), 1);

    fixture.set("[github.issues]\nsync = false\n");
    let requests = fixture.github.requests();
    fixture.round().await;
    assert_eq!(fixture.github.requests(), requests);
    assert_eq!(fixture.issues(), Vec::<String>::new());
    assert_eq!(fixture.store().issue_sync().unwrap(), None);
}

/// The issues are a reason to make a database, but only if there is none for certain.
#[tokio::test]
async fn no_issue_is_read_for_a_project_whose_disk_is_away() {
    let fixture = Fixture::with_settings(SYNC);
    fixture.github.set_labeled_issues(&[LOGIN]);
    drop(fixture.store());
    let nook = NookDir::new(fixture.home.nook_dir());
    let look = move |scheduler: &Scheduler| {
        leaves_alone(&nook, &project(), || {
            scheduler.ask_about_project(&project(), &mut Memory::default());
        });
    };
    fixture.scheduler.blocking(look).await;
    // Only the round after the disk was back has asked.
    assert_eq!(fixture.issues().len(), 1);
}

/// The settings are a pipe, so that the round waits in the middle of reading them.
#[tokio::test]
async fn without_the_setting_a_first_task_during_a_round_is_not_asked_about_in_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let nook = NookDir::new(fixture.home.nook_dir());
    let database = nook.database(&project());
    let away = fixture.home.path().join("away");
    fs::rename(&database, &away).unwrap();
    let settings = nook.config_file();
    fs::remove_file(&settings).unwrap();
    let made = crate::system::spawn::output(Command::new("mkfifo").arg(&settings)).unwrap();
    assert!(made.status.success());
    let requests = fixture.github.requests();

    let appears = spawn_blocking(move || {
        let pipe = wait_until(LONG, || {
            // Without a reader, this fails instead of waiting for one.
            let nonblocking = OFlags::NONBLOCK.bits().cast_signed();
            let mut options = fs::OpenOptions::new();
            options
                .write(true)
                .custom_flags(nonblocking)
                .open(&settings)
        });
        fs::rename(&away, &database).unwrap();
        fs::remove_file(&settings).unwrap();
        drop(pipe);
    });
    fixture.round().await;
    appears.await.unwrap();
    assert_eq!(fixture.github.requests(), requests);

    fixture.round().await;
    assert_eq!(fixture.github.requests().len(), requests.len() + 1);
}

#[tokio::test]
async fn a_failed_answer_loses_nothing_also_over_a_restart() {
    let mut fixture = Fixture::with_settings(SYNC);
    fixture.github.set_labeled_issues(&[LOGIN]);
    fixture.round().await;
    fixture.round().await;
    let (issues, before) = (fixture.issues(), fixture.sync());
    assert!(before.last_read.is_some());
    assert_eq!(before.problem, None);

    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.github.set_labeled_issues(&[]);
    fixture.round().await;
    let failed = IssueSync {
        problem: Some("Bad Gateway (HTTP 502)".to_owned()),
        ..before
    };
    assert_eq!((fixture.issues(), fixture.sync()), (issues.clone(), failed));

    // Another daemon begins without a memory.
    fixture.memory = Some(Memory::default());
    fixture.github.fail(None);
    fixture.github.set_labeled_issues(&[LOGIN]);
    fixture.round().await;
    assert_eq!((fixture.issues(), fixture.sync().problem), (issues, None));
    assert_eq!(fixture.github.named_issues(), [7]);
}

/// The rounds are called one after the other, so no time passes.
#[tokio::test]
async fn github_is_asked_less_often_while_it_does_not_answer_all() {
    let fails: fn(&FakeGitHub, bool) =
        |github, fails| github.fail(fails.then_some("gh: Bad Gateway (HTTP 502)"));
    let lacks_issues: fn(&FakeGitHub, bool) =
        |github, lacks| github.break_issue_page(lacks.then_some(1));
    for (case, set) in [("no answer", fails), ("only a part", lacks_issues)] {
        let mut fixture = Fixture::with_settings(SYNC);
        set(&fixture.github, true);
        for _ in 0..30 {
            fixture.round().await;
        }
        // After 1, 3, 7, and then 9 rounds without a question.
        assert_eq!(fixture.questions(), 5, "{case}");

        // It is one more when it is asked next, and then one in each round.
        set(&fixture.github, false);
        for _ in 0..10 {
            fixture.round().await;
        }
        assert_eq!(fixture.questions(), 11, "{case}");
    }
}

#[tokio::test]
async fn more_issues_than_fit_into_one_answer_are_all_read() {
    let mut fixture = Fixture::with_settings(SYNC);
    let all: Vec<LabeledIssue> = (1..=201).map(of_a_stranger).collect();
    fixture.github.set_labeled_issues(&all);

    // The pages before the one that failed stay, and nothing is known of the others.
    fixture.github.break_issue_page(Some(3));
    fixture.round().await;
    assert_eq!(fixture.issues().len(), 200);
    assert_eq!(fixture.sync().problem.as_deref(), Some("No access"));
    assert_eq!(fixture.sync().last_read, None);

    fixture.github.break_issue_page(None);
    fixture.memory = Some(Memory::default());
    let questions = fixture.questions();
    fixture.round().await;
    // The first of the three pages comes with 50 texts, and the other 151 need four requests.
    assert_eq!(fixture.questions() - questions, 3 + 4);
    assert_eq!(fixture.issues().len(), 201);
    assert!(fixture.sync().last_read.is_some());
    assert_eq!(fixture.github.named_issues(), (1..=201).collect::<Vec<_>>());

    // A part of a list says nothing about the issues that it lacks.
    let issues = fixture.issues();
    for page in 1..=3 {
        fixture.memory = Some(Memory::default());
        fixture.github.break_issue_page(Some(page));
        fixture.round().await;
        assert_eq!(fixture.issues(), issues, "{page}");
    }
}

#[tokio::test]
async fn an_issue_that_the_list_lacks_is_asked_for_by_its_number() {
    let mut fixture = Fixture::with_settings(SYNC);
    let all = [1, 2, 3, 4, 5, 6].map(of_a_stranger);
    fixture.github.set_labeled_issues(&all);
    fixture.round().await;
    fixture.round().await;

    let [
        listed,
        mut unlisted,
        mut closed,
        mut unlabeled,
        mut moved,
        _deleted,
    ] = all;
    unlisted.is_listed = false;
    closed.is_open = false;
    unlabeled.labels = &["bug"];
    moved.is_listed = false;
    moved.repository = "yournook/other";
    let changed = [listed, unlisted, closed, unlabeled, moved];
    fixture.github.set_labeled_issues(&changed);
    fixture.round().await;
    let missing = [2, 3, 4, 5, 6].map(|number| format!("#{number} open Fix it (missing)"));
    assert_eq!(fixture.issues()[0], "#1 open Fix it");
    assert_eq!(fixture.issues()[1..], missing);

    fixture.round().await;
    let mut known = [
        "#1 open Fix it",
        // The list still lacks it, but it was open a moment ago.
        "#2 open Fix it",
        "#3 closed Fix it",
        r#"#4 open Fix it ["bug"]"#,
        "#5 gone Fix it",
        "#6 gone Fix it",
    ];
    assert_eq!(fixture.issues(), known);
    // Nothing more is asked about those that do not belong to the list any more.
    let asked = fixture.github.named_issues().len();
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.github.named_issues()[asked..], [2]);

    // An issue that was opened again is in the list again.
    fixture.github.set_labeled_issues(&all);
    fixture.round().await;
    (known[2], known[3]) = ("#3 open Fix it", "#4 open Fix it");
    (known[4], known[5]) = ("#5 open Fix it", "#6 open Fix it");
    assert_eq!(fixture.issues(), known);
}

#[tokio::test]
async fn an_issue_that_github_cannot_read_is_not_gone() {
    let mut fixture = Fixture::with_settings(SYNC);
    fixture.github.set_labeled_issues(&[of_a_stranger(7)]);
    fixture.round().await;
    fixture.round().await;
    fixture.github.set_labeled_issues(&[]);
    fixture.round().await;

    fixture.github.break_issue(Some(7));
    fixture.round().await;
    assert_eq!(fixture.issues(), ["#7 open Fix it (missing)"]);
    assert_eq!(fixture.sync().problem.as_deref(), Some("No access"));

    // Now GitHub says that it does not have it.
    fixture.github.break_issue(None);
    fixture.memory = Some(Memory::default());
    fixture.round().await;
    assert_eq!(fixture.issues(), ["#7 gone Fix it"]);
    assert_eq!(fixture.sync().problem, None);
}

#[tokio::test]
async fn issues_are_not_read_from_the_repository_of_an_older_pull_request() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set(SYNC);
    fixture.github.set_labeled_issues(&[LOGIN]);
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    let set_url = ["remote", "set-url", "origin"];
    let other = "https://github.com/yournook/other.git";
    fixture.repo.git(&[&set_url[..], &[other]].concat());

    fixture.round().await;
    // The pull request is still followed where it was opened.
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    assert_eq!(fixture.issues(), Vec::<String>::new());
    let sync = fixture.sync();
    assert_eq!(sync.repository.as_deref(), Some("yournook/other"));
    assert!(sync.last_read.is_some());
    assert_eq!(sync.problem, None);

    let app = "https://github.com/yournook/app.git";
    fixture.repo.git(&[&set_url[..], &[app]].concat());
    fixture.round().await;
    assert_eq!(fixture.issues().len(), 1);
}

#[tokio::test]
async fn pull_requests_and_issues_need_one_request_and_fail_on_their_own() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set(SYNC);
    fixture.github.set_labeled_issues(&[LOGIN]);
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);

    for round in 1..=3 {
        fixture.round().await;
        assert_eq!(fixture.questions(), round);
    }
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    assert_eq!(fixture.issues().len(), 1);
    assert_eq!(fixture.sync().repository.as_deref(), Some("yournook/app"));

    // GitHub cannot read a part of the issues.
    fixture.github.break_issue_page(Some(1));
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.round().await;
    assert_eq!(fixture.problems(), Vec::<String>::new());
    assert_eq!(fixture.task().pull_request_unreachable, None);
    assert_eq!(fixture.sync().problem.as_deref(), Some("No access"));
    assert_eq!(fixture.issues().len(), 1);

    // It answers about neither.
    fixture.github.break_issue_page(None);
    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.memory = Some(Memory::default());
    fixture.round().await;
    let detail = "Bad Gateway (HTTP 502)";
    let unreachable = fixture.task().pull_request_unreachable.unwrap();
    assert_eq!(unreachable.detail, detail);
    assert_eq!(fixture.sync().problem.as_deref(), Some(detail));

    // The merged one is not asked about any more, and the issues still are.
    fixture.github.fail(None);
    fixture.github.merge(1, Merge::Squash);
    fixture.memory = Some(Memory::default());
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
    let questions = fixture.questions();
    fixture.round().await;
    assert_eq!(fixture.questions(), questions + 1);
    assert_eq!(fixture.sync().problem, None);
}

#[tokio::test]
async fn another_label_or_repository_has_other_issues() {
    let mut fixture = Fixture::with_settings(SYNC);
    let other = LabeledIssue {
        labels: &["ready"],
        ..of_a_stranger(3)
    };
    fixture.github.set_labeled_issues(&[LOGIN, other]);
    fixture.round().await;

    fixture.set("[github.issues]\nsync = true\nlabel = \"ready\"\n");
    fixture.round().await;
    assert_eq!(fixture.issues(), [r#"#3 open Fix it ["ready"] (no text)"#]);
    assert_eq!(fixture.sync().label, "ready");

    // The same repository in another spelling.
    let url = ["remote", "set-url", "origin"];
    let spelled = "https://github.com/YourNook/App.git";
    fixture.repo.git(&[&url[..], &[spelled]].concat());
    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.round().await;
    assert_eq!(fixture.issues().len(), 1);

    let moved = "https://github.com/yournook/other.git";
    fixture.repo.git(&[&url[..], &[moved]].concat());
    fixture.memory = Some(Memory::default());
    fixture.round().await;
    assert_eq!(fixture.issues(), Vec::<String>::new());
    let sync = fixture.sync();
    assert_eq!(sync.repository.as_deref(), Some("yournook/other"));
    assert_eq!(sync.last_read, None);
}

#[tokio::test]
async fn what_keeps_nook_from_asking_is_named_and_the_issues_stay() {
    let mut fixture = Fixture::with_settings(SYNC);
    fixture.github.set_labeled_issues(&[LOGIN]);
    fixture.round().await;
    let issues = fixture.issues();
    let questions = fixture.questions();

    fixture.set("[github.issues]\nsync = 1\n");
    fixture.round().await;
    let problem = fixture.sync().problem.unwrap();
    assert!(problem.contains("github.issues.sync"), "{problem}");

    fixture.set(SYNC);
    let elsewhere = "https://example.com/yournook/app.git";
    fixture
        .repo
        .git(&["remote", "set-url", "origin", elsewhere]);
    fixture.round().await;
    let problem = fixture.sync().problem.unwrap();
    assert!(problem.contains("is not on github.com"), "{problem}");

    assert_eq!(fixture.issues(), issues);
    assert_eq!(fixture.questions(), questions);
}
