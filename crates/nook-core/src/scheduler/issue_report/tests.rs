//! Tests of what the issues of the tasks say after a round, with a GitHub that is a directory.
//! No agent runs: the tests record what became of the tasks.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use nook_test_support::{FakeGitHub, TempHome, TestRepo, wait_until};
use tokio::task::{JoinSet, spawn_blocking};

use super::Memory;
use crate::event::{
    PullRequest, PushFailed, Signal, SignalKind, SignalsFound, Subject, TaskCreated,
};
use crate::issue::Issue;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::scheduler::Scheduler;
use crate::store::EventStore;
use crate::store::fixture::{change, created, note};
use crate::supervisor::Supervisor;
use crate::task::TaskState::{
    Dropped, Error, Failed, Merged, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
};
use crate::task::{Task, TaskId, TaskState};

const LONG: Duration = Duration::from_secs(60);

const WRITE: &str = "[github.issues]\nwrite = true\n";
const LABELS: &str = "[github.issues]\nwrite = true\nwrite_labels = true\n";

struct Fixture {
    home: TempHome,
    github: FakeGitHub,
    scheduler: Scheduler,
    memory: Option<Memory>,
}

impl Fixture {
    /// With `settings` for every project, and the issues 7 and 8.
    fn new(settings: &str) -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        github.set_issues(&[(8, "Other", "", &[]), (7, "Fix it", "", &[])]);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml("");
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let path = home.path().join("github/bin").display().to_string();
        let path = format!("{path}:{}", std::env::var("PATH").unwrap());
        let own_home = home.path().display().to_string();
        let scheduler = Scheduler::new(
            NookDir::new(home.nook_dir()),
            Arc::new(Supervisor::new()),
            [("PATH", path), ("HOME", own_home)].into_iter().collect(),
        );
        let fixture = Self {
            home,
            github,
            scheduler,
            memory: Some(Memory::default()),
        };
        fixture.set(settings);
        fixture
    }

    fn set(&self, settings: &str) {
        fs::write(self.home.nook_dir().join("nook.toml"), settings).unwrap();
    }

    fn store(&self) -> EventStore {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project()).unwrap()
    }

    /// The next task, which is Preparing and was made from the issue `number`.
    fn create(&self, number: u64) -> TaskId {
        create_in(&mut self.store(), number)
    }

    fn task(&self, id: TaskId) -> Task {
        self.store().task(id).unwrap()
    }

    /// Brings the task into each of these states.
    fn go(&self, id: TaskId, states: &[TaskState]) {
        for &to in states {
            let from = self.task(id).state;
            self.store()
                .change_state(id, change(from, to, "it went on"))
                .unwrap();
        }
    }

    fn find(&self, id: TaskId, kind: SignalKind) {
        let signals = vec![Signal {
            kind,
            subject: None,
            detail: "look".to_owned(),
        }];
        let found = SignalsFound { signals };
        self.store().record_signals(id, found).unwrap();
    }

    async fn round(&mut self) {
        let memory = self.memory.take().unwrap();
        self.memory = Some(self.scheduler.report_once(memory).await);
    }

    /// As if the daemon had been started again.
    fn restart(&mut self) {
        self.memory = Some(Memory::default());
    }

    /// The texts of the comments on the issue `number`, without the marker of Nook.
    fn comments(&self, number: u64) -> Vec<String> {
        let comments = self.github.issue_comments(number).into_values();
        comments
            .map(|body| match body.split_once(" -->\n") {
                Some((_, text)) => text.to_owned(),
                None => body,
            })
            .collect()
    }

    /// How often `gh` ran.
    fn requests(&self) -> usize {
        self.github.requests().len()
    }

    /// Why the details of the task say that its issue could not be written to.
    async fn problem(&self, id: TaskId) -> Option<String> {
        let project = project();
        let details = self.scheduler.task_details(&project, id);
        details.await.unwrap().issue_write_failed
    }
}

fn create_in(store: &mut EventStore, number: u64) -> TaskId {
    let new = TaskCreated {
        prompt: Some("Fix it".to_owned()),
        ..created(&format!("nook/{}", store.tasks().unwrap().len() + 1))
    };
    let new = new.with_issue(Some(issue(number)));
    store.create_task(|_| new).unwrap().id
}

fn project() -> ProjectName {
    "app".parse().unwrap()
}

fn issue(number: u64) -> Issue {
    Issue {
        number,
        url: format!("https://github.com/yournook/app/issues/{number}"),
        title: "Fix it".to_owned(),
        body: String::new(),
    }
}

fn pull_request(title: &str) -> PullRequest {
    PullRequest {
        number: 3,
        url: "https://github.com/yournook/app/pull/3".to_owned(),
        title: title.to_owned(),
        commit: "c0ffee".to_owned(),
    }
}

fn says(id: u64, state: &str) -> String {
    format!("**Nook, task {id}:** {state}")
}

fn waits(id: u64, state: &str, need: &str) -> String {
    let state = says(id, state);
    format!("{state}\n\nIt waits for a person:\n- {need}")
}

#[tokio::test]
async fn one_comment_changes_with_the_state_of_the_task() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.round().await;
    let first = fixture.github.issue_comments(7);
    assert_eq!(fixture.comments(7), [says(1, "an agent works on it")]);

    // Nothing is sent as long as the comment would say the same.
    let before = fixture.requests();
    fixture.go(id, &[Running]);
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.requests(), before);

    let with_link =
        |text: String| text + "\n\nPull request: https://github.com/yournook/app/pull/3";
    fixture.go(id, &[Verifying]);
    fixture.round().await;
    assert_eq!(
        fixture.comments(7),
        [says(1, "the changes are being checked")]
    );
    fixture.find(id, SignalKind::NoteLeft);
    fixture.go(id, &[NeedsReview]);
    fixture.round().await;
    let note = waits(1, "needs review", "the agent left a note");
    assert_eq!(fixture.comments(7), std::slice::from_ref(&note));
    fixture.round().await;
    fixture.go(id, &[Verifying]);
    fixture.find(id, SignalKind::NoGate);
    fixture.go(id, &[NeedsReview]);
    fixture.round().await;
    let no_gate = waits(1, "needs review", "there is no gate");
    assert_eq!(fixture.comments(7), [no_gate]);
    fixture.go(id, &[Passed]);
    let open = pull_request("Fix it");
    fixture.store().record_pull_request(id, open).unwrap();
    fixture.round().await;
    assert_eq!(fixture.comments(7), [with_link(says(1, "passed"))]);
    fixture.go(id, &[Merged]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [with_link(says(1, "merged"))]);

    let last = fixture.github.issue_comments(7);
    assert!(last.keys().eq(first.keys()), "{last:?}");
    assert_eq!(fixture.github.issue_labels(7), Vec::<String>::new());
}

#[tokio::test]
async fn nothing_is_sent_unless_a_setting_turns_it_on() {
    for settings in [
        "",
        "[github.issues]\nwrite = false\n",
        "[github.issues]\nwrite_labels = true\n",
    ] {
        let mut fixture = Fixture::new(settings);
        let id = fixture.create(7);
        fixture.round().await;
        fixture.go(id, &[Running, Verifying, NeedsReview]);
        fixture.round().await;
        assert_eq!(fixture.requests(), 0, "{settings:?}");
    }
}

#[tokio::test]
async fn the_issues_of_tasks_that_were_closed_before_it_was_turned_on_stay_as_they_are() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.go(id, &[Dropped]);
    fixture.round().await;
    assert_eq!(fixture.requests(), 0);

    // It may run again.
    fixture.go(id, &[Queued]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "waits for its turn")]);
    fixture.go(id, &[Dropped]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "given up")]);
}

#[tokio::test]
async fn a_failure_changes_no_task_and_is_tried_again_after_longer_and_longer_pauses() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.go(id, &[Running, Verifying, Passed]);
    let (before, events) = (fixture.task(id), fixture.store().last_seq().unwrap());
    fixture.github.refuse_comments(Some("This issue is locked"));

    let mut tried = Vec::new();
    for round in 1..=36 {
        let requests = fixture.requests();
        fixture.round().await;
        if fixture.requests() > requests {
            tried.push(round);
        }
    }

    assert_eq!(tried, [1, 3, 7, 15, 25, 35]);
    assert_eq!(fixture.task(id), before);
    assert_eq!(fixture.store().last_seq().unwrap(), events);
    let why = "This issue is locked (HTTP 403)";
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

    // Another task does not wait for this one.
    fixture.github.refuse_comments(None);
    fixture.create(8);
    fixture.round().await;
    assert_eq!(fixture.comments(8), [says(2, "an agent works on it")]);
    assert_eq!(fixture.comments(7), Vec::<String>::new());
    for _ in 0..8 {
        fixture.round().await;
    }
    assert_eq!(fixture.comments(7), [says(1, "passed")]);
    assert_eq!(fixture.problem(id).await, None);

    // The next failure begins with a short pause again.
    fixture.github.refuse_comments(Some("This issue is locked"));
    fixture.go(id, &[Failed]);
    fixture.round().await;
    fixture.github.refuse_comments(None);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "passed")]);
    fixture.round().await;
    assert_eq!(
        fixture.comments(7),
        [waits(1, "failed", "a check did not pass")]
    );
}

#[tokio::test]
async fn a_problem_is_over_once_nothing_is_to_be_written_any_more() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    let fail = |fixture: &Fixture| {
        fixture.github.refuse_comments(Some("No"));
        fixture.go(id, &[Failed]);
    };
    fail(&fixture);
    fixture.round().await;
    assert!(fixture.problem(id).await.is_some());

    fixture.go(id, &[Passed]);
    fixture.round().await;
    assert_eq!(fixture.problem(id).await, None);

    fail(&fixture);
    fixture.restart();
    fixture.round().await;
    assert!(fixture.problem(id).await.is_some());
    fixture.set("");
    let requests = fixture.requests();
    fixture.round().await;
    assert_eq!(fixture.problem(id).await, None);
    assert_eq!(fixture.requests(), requests);
}

#[tokio::test]
async fn after_a_restart_nook_finds_the_comment_whose_answer_was_lost_among_those_of_others() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    for comment in 1..=3 {
        fixture.github.add_foreign_comment(7, comment, "Me too");
    }
    fixture.github.lose_answers(true);
    fixture.round().await;
    let (ours, sent) = fixture.github.issue_comments(7).pop_last().unwrap();
    assert!(ours > 3);
    let lost = fixture.problem(id).await;
    assert_eq!(lost.as_deref(), Some("connection reset by peer"));

    // Somebody copies all of it, and it comes first.
    fixture.github.add_foreign_comment(7, 4, &sent);
    fixture.github.lose_answers(false);
    fixture.go(id, &[Running, Verifying]);
    fixture.restart();
    fixture.round().await;

    let mut now = fixture.github.issue_comments(7);
    let of_nook = now.remove(&ours).unwrap();
    assert!(of_nook.ends_with(&says(1, "the changes are being checked")));
    let others = [(1, "Me too"), (2, "Me too"), (3, "Me too"), (4, &*sent)];
    let others = others.map(|(id, text)| (id, text.to_owned()));
    assert_eq!(now, others.into());
    assert_eq!(fixture.problem(id).await, None);

    fixture.restart();
    fixture.go(id, &[Passed]);
    fixture.round().await;
    let now = fixture.github.issue_comments(7);
    assert_eq!(now.len(), 5);
    assert!(now[&ours].ends_with(&says(1, "passed")));
}

#[tokio::test]
async fn a_deleted_comment_is_written_again_with_the_next_state() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.round().await;
    let (&first, _) = fixture.github.issue_comments(7).first_key_value().unwrap();
    fixture.github.delete_comment(7, first);
    fixture.restart();
    fixture.round().await;
    assert_eq!(fixture.comments(7), Vec::<String>::new());

    fixture.go(id, &[Running, Verifying]);
    fixture.round().await;
    fixture.go(id, &[Passed]);
    fixture.round().await;

    assert_eq!(fixture.comments(7), [says(1, "passed")]);
    assert_eq!(fixture.problem(id).await, None);
}

#[tokio::test]
async fn nothing_more_is_written_once_the_issue_was_deleted_or_moved() {
    for is_moved in [true, false] {
        let mut fixture = Fixture::new(LABELS);
        let id = fixture.create(7);
        if is_moved {
            let page = "https://github.com/yournook/other/issues/7";
            fixture.github.move_issue(7, page, 7);
        } else {
            fixture.github.delete_issue(7);
        }
        fixture.round().await;
        let asked = fixture.requests();
        assert_eq!(asked, 1);
        fixture.go(id, &[Running, Verifying]);
        fixture.round().await;

        assert_eq!(fixture.requests(), asked);
        assert_eq!(fixture.comments(7), Vec::<String>::new());
        assert_eq!(fixture.problem(id).await, None);
    }
}

#[tokio::test]
async fn no_text_of_an_agent_no_path_and_no_secret_gets_into_the_comment() {
    const SECRET: &str = "ghp_secret in /Users/mika/app/.env";

    let mut fixture = Fixture::new(LABELS);
    let new = TaskCreated {
        prompt: Some(SECRET.to_owned()),
        title: Some(SECRET.parse().unwrap()),
        reason: SECRET.to_owned(),
        ..created("nook/ghp_secret")
    };
    let new = new.with_issue(Some(Issue {
        title: SECRET.to_owned(),
        body: SECRET.to_owned(),
        ..issue(7)
    }));
    let id = fixture.store().create_task(|_| new).unwrap().id;
    let mut shown = Vec::new();
    let go = |fixture: &Fixture, to| {
        let from = fixture.task(id).state;
        let change = change(from, to, SECRET);
        fixture.store().change_state(id, change).unwrap();
    };
    for state in [
        Preparing,
        Running,
        Verifying,
        NeedsReview,
        Passed,
        Failed,
        Error,
        Merged,
    ] {
        match state {
            Preparing => {}
            Verifying => {
                go(&fixture, state);
                fixture.store().record_note(id, note(SECRET)).unwrap();
                let signals = [SignalKind::GateNotPassed, SignalKind::NoteLeft];
                let signals = signals.map(|kind| Signal {
                    kind,
                    subject: Some(Subject::Check {
                        name: SECRET.to_owned(),
                    }),
                    detail: SECRET.to_owned(),
                });
                let found = SignalsFound {
                    signals: signals.to_vec(),
                };
                fixture.store().record_signals(id, found).unwrap();
            }
            Passed => {
                go(&fixture, state);
                let open = pull_request(SECRET);
                fixture.store().record_pull_request(id, open).unwrap();
                let failed = PushFailed {
                    commit: "c0ffee".to_owned(),
                    detail: SECRET.to_owned(),
                    in_update: false,
                };
                fixture.store().record_push_failed(id, failed).unwrap();
            }
            _ => go(&fixture, state),
        }
        fixture.round().await;
        let comments = fixture.github.issue_comments(7).into_values();
        shown.extend(comments.chain(fixture.github.issue_labels(7)));
    }

    // Each state left a comment, and those that run or need a person a label.
    assert!(shown.len() >= 14, "{shown:?}");
    for text in shown {
        for part in ["ghp_", "secret", "Users", "mika", ".env"] {
            assert!(!text.contains(part), "{part:?} is in {text:?}");
        }
    }
}

#[tokio::test]
async fn labels_follow_the_state_and_only_those_of_nook_are_removed() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["nook: running"]);

    fixture.go(id, &[Running, Verifying, NeedsReview]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["nook: needs review"]);

    // A daemon that ended before it heard that a label was set still removes it.
    fixture.github.lose_answers(true);
    fixture.go(id, &[Verifying]);
    fixture.round().await;
    let both = ["nook: needs review", "nook: running"];
    assert_eq!(fixture.github.issue_labels(7), both);
    assert!(fixture.problem(id).await.is_some());
    fixture.github.lose_answers(false);
    fixture.restart();
    fixture.go(id, &[Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), Vec::<String>::new());
    assert_eq!(fixture.problem(id).await, None);
}

#[tokio::test]
async fn a_label_that_github_refuses_does_not_keep_the_comment_from_being_written() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture
        .github
        .refuse_labels(Some("Must have triage rights"));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "an agent works on it")]);
    let why = "Must have triage rights (HTTP 403)";
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

    fixture.github.refuse_labels(None);
    fixture.restart();
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["nook: running"]);
    assert_eq!(fixture.problem(id).await, None);
    assert_eq!(fixture.github.issue_comments(7).len(), 1);

    // Without the labels, the one that is there goes, and the comment stays.
    fixture.set(WRITE);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), Vec::<String>::new());
    let requests = fixture.requests();
    fixture.round().await;
    assert_eq!(fixture.requests(), requests);
}

#[tokio::test]
async fn two_tasks_of_one_issue_have_a_comment_each_and_share_the_labels() {
    let mut fixture = Fixture::new(LABELS);
    let [one, two] = [7, 7].map(|number| fixture.create(number));
    let other = fixture.create(8);
    fixture.round().await;
    let running = |id| says(id, "an agent works on it");
    assert_eq!(fixture.comments(7), [running(1), running(2)]);

    fixture.go(one, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "passed"), running(2)]);
    assert_eq!(fixture.github.issue_labels(7), ["nook: running"]);

    fixture.go(two, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), Vec::<String>::new());
    assert_eq!(fixture.github.issue_labels(8), ["nook: running"]);
    for id in [one, two, other] {
        assert_eq!(fixture.problem(id).await, None);
    }
}

#[tokio::test]
async fn a_label_stays_while_a_task_in_another_clone_of_the_repository_needs_it() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    let clone = TestRepo::init(fixture.home.path().join("clone"));
    clone.write_nook_toml("");
    clone.commit("initial commit");
    fixture.home.register_project("clone", clone.path());
    let nook = NookDir::new(fixture.home.nook_dir());
    let mut store = EventStore::open(&nook, &"clone".parse().unwrap()).unwrap();
    let other = create_in(&mut store, 7);
    fixture.round().await;
    assert_eq!(fixture.comments(7).len(), 2);

    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["nook: running"]);

    let dropped = change(Preparing, Dropped, "it is over");
    store.change_state(other, dropped).unwrap();
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), Vec::<String>::new());
}

#[tokio::test]
async fn an_issue_that_is_deleted_when_only_a_label_is_left_to_change_is_given_up() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.github.delete_issue(7);
    fixture.set(WRITE);
    fixture.round().await;
    assert_eq!(fixture.problem(id).await, None);

    let requests = fixture.requests();
    fixture.go(id, &[Running, Verifying]);
    fixture.round().await;
    assert_eq!(fixture.requests(), requests);
}

#[tokio::test]
async fn a_label_that_github_does_not_find_on_an_issue_that_is_there_is_a_problem() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.github.lose_labels(true);
    fixture.round().await;
    assert!(fixture.problem(id).await.is_some());

    fixture.github.lose_labels(false);
    fixture.restart();
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["nook: running"]);
    assert_eq!(fixture.problem(id).await, None);
}

#[tokio::test]
async fn a_round_without_readable_settings_does_not_shorten_the_pauses() {
    let mut fixture = Fixture::new(WRITE);
    fixture.create(7);
    fixture.github.refuse_comments(Some("This issue is locked"));
    let mut tried = Vec::new();
    for round in 1..=8 {
        fixture.set(if round == 2 { "[" } else { WRITE });
        let requests = fixture.requests();
        fixture.round().await;
        if fixture.requests() > requests {
            tried.push(round);
        }
    }
    assert_eq!(tried, [1, 4, 8]);
}

#[tokio::test]
async fn a_project_that_is_removed_during_a_round_is_not_made_again() {
    let fixture = Fixture::new(WRITE);
    fixture.create(7);
    let mut jobs = fixture.scheduler.issues_to_write(&mut Memory::default());
    let database = NookDir::new(fixture.home.nook_dir()).database(&project());
    fs::remove_dir_all(database.parent().unwrap()).unwrap();

    assert!(fixture.scheduler.write_issue(jobs.remove(0)));

    assert!(!database.exists());
    assert_eq!(fixture.requests(), 0);
}

#[tokio::test]
async fn the_loop_goes_on_after_the_first_round() {
    let fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    let mut writing = JoinSet::new();
    let interval = Duration::from_millis(10);
    writing.spawn(fixture.scheduler.clone().report_to_issues(interval));
    let fixture = Arc::new(fixture);
    let until = |text: String| {
        let fixture = Arc::clone(&fixture);
        let seen = move || {
            let now = fixture.comments(7);
            (now == std::slice::from_ref(&text))
                .then_some(())
                .ok_or(now)
        };
        spawn_blocking(move || wait_until(LONG, seen))
    };

    until(says(1, "an agent works on it")).await.unwrap();
    fixture.go(id, &[Running, Verifying]);
    until(says(1, "the changes are being checked"))
        .await
        .unwrap();
}
