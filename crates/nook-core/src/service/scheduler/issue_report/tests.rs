//! Tests of what the issues of the tasks say after a round, with a GitHub that is a directory.
//! No agent runs: the tests record what became of the tasks.

use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, slice};

use nook_protocol::event::{
    PullRequest, PushFailed, Signal, SignalKind, SignalsFound, StateChanged, Subject, TaskCreated,
};
use nook_test_support::{FakeGitHub, TempHome, TestRepo, wait_until};
use tokio::task::{JoinSet, spawn_blocking};

use super::{Memory, Names, Pace, without_reasons};
use crate::records::activity::Session;
use crate::records::issue::Issue;
use crate::records::issue::report::{IssueReport, Label};
use crate::records::store::EventStore;
use crate::records::store::fixture::{change, created, note};
use crate::records::task::TaskState::{
    Dropped, Error, Failed, Merged, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
};
use crate::records::task::event::samples::sample_limit;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::changes;
use crate::repository::github::GitHub;
use crate::repository::project::ProjectName;
use crate::run::interruption::Interruption;
use crate::run::terminal;
use crate::service::scheduler::fixture::{leaves_alone, while_disk_is_away};
use crate::service::scheduler::{Controls, Scheduler};
use crate::system::paths;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;

mod left;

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
        EventStore::create(&NookDir::new(self.home.nook_dir()), &project()).unwrap()
    }

    /// The next task, which is Preparing and was made from the issue `number`.
    fn create(&self, number: u64) -> TaskId {
        create_in(&mut self.store(), number)
    }

    /// Another project whose repository is a clone of the same one on GitHub.
    fn clone_project(&self) -> (TestRepo, EventStore) {
        let clone = TestRepo::init(self.home.path().join("clone"));
        clone.write_nook_toml("");
        clone.commit("initial commit");
        self.home.register_project("clone", clone.path());
        let nook = NookDir::new(self.home.nook_dir());
        let store = EventStore::create(&nook, &"clone".parse().unwrap()).unwrap();
        (clone, store)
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

/// Protects `docs/security-model.md#what-nook-protects`,
/// "What Nook writes to an issue is in its own words."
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
    let (_clone, mut store) = fixture.clone_project();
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

const RUNNING: [&str; 1] = ["nook: running"];

fn none() -> Vec<String> {
    Vec::new()
}

#[tokio::test]
async fn no_label_is_removed_while_a_project_that_may_need_it_cannot_be_read() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    let (clone, mut store) = fixture.clone_project();
    let other = create_in(&mut store, 7);
    fixture.round().await;

    clone.write_nook_toml("[").commit("break it");
    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    // The rest is written.
    assert!(fixture.comments(7).contains(&says(1, "passed")));
    let requests = fixture.requests();
    fixture.round().await;
    assert_eq!(fixture.requests(), requests);
    assert_eq!(fixture.github.issue_labels(7), RUNNING);

    let dropped = change(Preparing, Dropped, "it is over");
    store.change_state(other, dropped).unwrap();
    clone.write_nook_toml("").commit("repair it");
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
}

#[tokio::test]
async fn a_project_without_readable_settings_keeps_only_the_labels_of_the_issues_it_shares() {
    let mut fixture = Fixture::new(LABELS);
    let [alone, shared] = [7, 8].map(|number| fixture.create(number));
    let (clone, mut store) = fixture.clone_project();
    create_in(&mut store, 8);
    fixture.round().await;

    clone.write_nook_toml("[").commit("break it");
    for id in [alone, shared] {
        fixture.go(id, &[Running, Verifying, Passed]);
    }
    fixture.round().await;

    assert_eq!(fixture.github.issue_labels(7), none());
    assert_eq!(fixture.github.issue_labels(8), RUNNING);
}

#[tokio::test]
async fn a_project_without_readable_settings_shares_an_issue_also_by_a_newer_name() {
    let mut fixture = Fixture::new(LABELS);
    let (clone, mut store) = fixture.clone_project();
    let old = create_in(&mut store, 7);
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    for (from, to) in [(Preparing, Running), (Running, Verifying)] {
        let change = change(from, to, "it went on");
        store.change_state(old, change).unwrap();
    }
    let new = create_renamed(&mut fixture.store());
    fixture.round().await;

    clone.write_nook_toml("[").commit("break it");
    fixture.go(new, &[Running, Verifying, Passed]);
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.github.issue_labels(7), RUNNING);
    }
}

/// The task of the unreadable project has not heard of the newer name.
#[tokio::test]
async fn a_project_without_readable_settings_keeps_the_label_of_an_issue_that_was_renamed() {
    let mut fixture = Fixture::new(LABELS);
    let (clone, mut store) = fixture.clone_project();
    create_in(&mut store, 7);
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    let new = create_renamed(&mut fixture.store());
    fixture.round().await;

    clone.write_nook_toml("[").commit("break it");
    fixture.go(new, &[Running, Verifying, Passed]);
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.github.issue_labels(7), RUNNING);
    }
}

#[tokio::test]
async fn a_change_that_removes_no_label_asks_github_only_once() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.round().await;
    let before = fixture.requests();

    fixture.go(id, &[Running, Verifying]);
    fixture.round().await;

    let checked = says(1, "the changes are being checked");
    assert_eq!(fixture.comments(7), [checked]);
    assert_eq!(fixture.requests() - before, 1);
}

#[test]
fn only_an_event_that_cannot_be_read_leaves_a_task_without_its_reasons() {
    let id = TaskId::new(1).unwrap();
    let unreadable = crate::Error::other("an unknown event");
    assert_eq!(without_reasons(id, unreadable).unwrap(), []);
    let busy = crate::Error::EventStore {
        what: "could not read".to_owned(),
        source: "the database is locked".into(),
    };
    assert!(without_reasons(id, busy).is_err());
}

#[tokio::test]
async fn no_label_is_removed_while_the_database_of_a_project_cannot_be_read() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    let (_clone, mut store) = fixture.clone_project();
    create_in(&mut store, 8);
    fixture.round().await;
    drop(store);
    let nook = NookDir::new(fixture.home.nook_dir());
    let database = nook.database(&"clone".parse().unwrap());
    let whole = fs::read(&database).unwrap();

    fs::write(&database, "no database").unwrap();
    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "passed")]);
    assert_eq!(fixture.github.issue_labels(7), RUNNING);

    fs::write(&database, whole).unwrap();
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
}

#[tokio::test]
async fn a_label_that_has_to_wait_for_another_project_is_not_removed_sooner_after_a_failure() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    let (clone, mut store) = fixture.clone_project();
    let other = create_in(&mut store, 7);
    fixture.round().await;
    fixture.go(id, &[Running, Verifying, Passed]);
    let dropped = change(Preparing, Dropped, "it is over");
    store.change_state(other, dropped).unwrap();
    fixture.github.refuse_labels(Some("No"));

    let mut tried = Vec::new();
    for round in 1..=5 {
        let settings = if round == 2 { "[" } else { "" };
        let settings = format!("# {round}\n{settings}");
        clone.write_nook_toml(&settings).commit("change it");
        let requests = fixture.requests();
        fixture.round().await;
        if fixture.requests() > requests {
            tried.push(round);
        }
    }

    assert_eq!(tried, [1, 4]);
}

#[tokio::test]
async fn a_label_that_was_removed_for_another_task_comes_back_when_it_is_needed_again() {
    let mut fixture = Fixture::new(LABELS);
    let [one, two] = [7, 7].map(|number| fixture.create(number));
    fixture.round().await;
    fixture.go(one, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), RUNNING);

    // The label is removed for the first task, while the second one gets no further than its
    // comment.
    fixture.set(WRITE);
    fixture.go(two, &[Running, Verifying]);
    fixture.github.refuse_comments(Some("This issue is locked"));
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
    assert!(fixture.problem(two).await.is_some());

    fixture.github.refuse_comments(None);
    fixture.set(LABELS);
    fixture.restart();
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
}

#[tokio::test]
async fn a_label_comes_back_in_a_project_that_did_not_write_when_it_was_removed() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    let (clone, mut store) = fixture.clone_project();
    create_in(&mut store, 7);
    fixture.round().await;

    let off = "[github.issues]\nwrite = false\n";
    clone.write_nook_toml(off).commit("turn it off");
    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());

    clone.write_nook_toml("").commit("turn it on");
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
}

#[tokio::test]
async fn a_label_whose_removal_got_no_answer_is_set_again_when_the_task_needs_it() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.github.lose_answers(true);
    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
    assert!(fixture.problem(id).await.is_some());

    fixture.github.lose_answers(false);
    fixture.restart();
    fixture.go(id, &[Verifying]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
}

#[tokio::test]
async fn a_label_that_the_repository_has_in_capitals_is_removed() {
    let mut fixture = Fixture::new(LABELS);
    fixture.github.have_label("Nook: Running");
    let id = fixture.create(7);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["Nook: Running"]);

    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;

    assert_eq!(fixture.github.issue_labels(7), none());
    assert_eq!(fixture.problem(id).await, None);
}

#[tokio::test]
async fn an_issue_that_is_deleted_after_nook_wrote_to_it_is_given_up() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.github.delete_issue(7);
    fixture.go(id, &[Running, Verifying]);
    fixture.round().await;
    assert_eq!(fixture.problem(id).await, None);

    let requests = fixture.requests();
    fixture.go(id, &[Passed]);
    fixture.round().await;
    assert_eq!(fixture.requests(), requests);
}

#[tokio::test]
async fn after_a_rename_of_the_repository_nook_goes_on_with_the_same_comment() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.round().await;
    let first = fixture.github.issue_comments(7);

    fixture.github.rename("yournook/renamed");
    fixture.go(id, &[Running, Verifying, NeedsReview]);
    fixture.round().await;
    let need = "somebody has to look at the changes";
    assert_eq!(fixture.comments(7), [waits(1, "needs review", need)]);
    // Another task may know the issue by the new name and need the label.
    let both = ["nook: needs review", "nook: running"];
    assert_eq!(fixture.github.issue_labels(7), both);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), ["nook: needs review"]);
    assert_eq!(fixture.problem(id).await, None);

    // The new name is known from now on.
    fixture.restart();
    let before = fixture.requests();
    fixture.go(id, &[Passed]);
    fixture.round().await;
    let requests = fixture.github.requests().split_off(before);
    let is_old = |request: &String| request.contains(" repos/yournook/app/");
    assert!(!requests.iter().any(is_old), "{requests:?}");
    assert_eq!(fixture.comments(7), [says(1, "passed")]);
    assert_eq!(fixture.github.issue_labels(7), none());
    let last = fixture.github.issue_comments(7);
    assert!(last.keys().eq(first.keys()), "{last:?}");

    // A task that begins now has an address with either name.
    fixture.create(7);
    fixture.round().await;
    let second = says(2, "an agent works on it");
    assert_eq!(fixture.comments(7), [says(1, "passed"), second]);
}

#[tokio::test]
async fn a_label_is_set_after_a_rename_also_if_the_comment_stays_as_it_is() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    fixture.set(LABELS);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
    assert_eq!(fixture.problem(id).await, None);
}

/// A task whose issue has the address that it got with the new name of the repository.
fn create_renamed(store: &mut EventStore) -> TaskId {
    let issue = Issue {
        url: "https://github.com/yournook/renamed/issues/7".to_owned(),
        ..issue(7)
    };
    let branch = format!("nook/{}", store.tasks().unwrap().len() + 1);
    let new = created(&branch).with_issue(Some(issue));
    store.create_task(|_| new).unwrap().id
}

#[tokio::test]
async fn a_label_stays_after_a_rename_while_a_task_that_did_not_hear_of_it_needs_it() {
    let mut fixture = Fixture::new(LABELS);
    let [one, two] = [7, 7].map(|number| fixture.create(number));
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    fixture.go(one, &[Running, Verifying, Passed]);
    for _ in 0..3 {
        fixture.round().await;
        assert_eq!(fixture.github.issue_labels(7), RUNNING);
    }

    fixture.go(two, &[Running, Verifying, Passed]);
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
}

#[tokio::test]
async fn tasks_from_before_and_after_a_rename_share_the_labels() {
    let mut fixture = Fixture::new(LABELS);
    let old = fixture.create(7);
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    let new = create_renamed(&mut fixture.store());
    fixture.round().await;
    fixture.go(old, &[Running, Verifying, Passed]);
    for _ in 0..3 {
        fixture.round().await;
        assert_eq!(fixture.github.issue_labels(7), RUNNING);
    }

    fixture.go(new, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
}

#[tokio::test]
async fn a_label_that_a_newer_task_removed_after_a_rename_comes_back_once_the_older_one_hears() {
    let mut fixture = Fixture::new(LABELS);
    let old = fixture.create(7);
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    let new = create_renamed(&mut fixture.store());
    fixture.round().await;
    fixture.go(new, &[Running, Verifying, Passed]);
    fixture.round().await;
    // Nothing told Nook yet that the older task has the same issue.
    assert_eq!(fixture.github.issue_labels(7), none());

    fixture.go(old, &[Running, Verifying]);
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.github.issue_labels(7), RUNNING);
    }
}

#[tokio::test]
async fn a_rename_is_noticed_before_a_label_is_removed_although_the_comment_stays() {
    let mut fixture = Fixture::new(LABELS);
    let (clone, mut store) = fixture.clone_project();
    create_in(&mut store, 7);
    fixture.round().await;
    fixture.github.rename("yournook/renamed");
    create_renamed(&mut fixture.store());
    fixture.round().await;

    let off = "[github.issues]\nwrite_labels = false\n";
    clone.write_nook_toml(off).commit("turn the labels off");
    for _ in 0..3 {
        fixture.round().await;
        assert_eq!(fixture.github.issue_labels(7), RUNNING);
    }
}

#[test]
fn every_name_of_a_repository_that_was_renamed_twice_means_the_same() {
    let mut names = Names::default();
    names.join("o/first", "O/Second");
    names.join("o/first", "o/third");
    names.join("o/third", "o/first");
    names.join("o/other", "o/other");

    let [first, second, third, other] =
        ["O/first", "o/second", "o/third", "o/other"].map(|name| names.of(name));
    assert_eq!([&second, &third], [&first, &first]);
    assert_eq!(other, "o/other");
}

#[tokio::test]
async fn another_login_writes_a_comment_of_its_own_and_goes_on_with_that() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.github.switch_login();
    fixture.go(id, &[Running, Verifying]);

    // It has no right to write at all yet.
    fixture.github.refuse_comments(Some("Must have access"));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [says(1, "an agent works on it")]);
    let why = "Must have access (HTTP 403)";
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

    fixture.github.refuse_comments(None);
    fixture.restart();
    fixture.round().await;
    let old = says(1, "an agent works on it");
    let checked = says(1, "the changes are being checked");
    assert_eq!(fixture.comments(7), [old.clone(), checked]);
    assert_eq!(fixture.problem(id).await, None);
    fixture.go(id, &[Passed]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [old, says(1, "passed")]);
}

#[tokio::test]
async fn another_login_that_may_change_the_comment_goes_on_with_it_also_after_a_failure() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    for comment in 1..=3 {
        fixture.github.add_foreign_comment(7, comment, "Me too");
    }
    fixture.round().await;
    let before = fixture.github.issue_comments(7);
    let (&ours, _) = before.last_key_value().unwrap();
    fixture.github.switch_login();
    fixture.github.allow_foreign_changes();

    fixture.github.break_comment_changes(true);
    fixture.go(id, &[Running, Verifying]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_comments(7), before);
    let why = "Bad Gateway (HTTP 502)";
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

    fixture.github.break_comment_changes(false);
    fixture.restart();
    fixture.round().await;
    let others = ["Me too"; 3].map(str::to_owned);
    let with_others = |last: String| [&others[..], &[last]].concat();
    let checked = says(1, "the changes are being checked");
    assert_eq!(fixture.comments(7), with_others(checked));

    // It may change every comment, but only that of Nook is one for Nook to change.
    fixture.github.delete_comment(7, ours);
    fixture.go(id, &[Passed]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), with_others(says(1, "passed")));
    assert_eq!(fixture.problem(id).await, None);
}

#[tokio::test]
async fn a_comment_that_github_refuses_to_change_for_now_gets_no_second_one() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.go(id, &[Running, Verifying]);
    fixture
        .github
        .refuse_comments(Some("API rate limit exceeded"));
    let requests = fixture.requests();
    fixture.round().await;
    // The change, and the question whether the comment is still there.
    assert_eq!(fixture.requests(), requests + 2);
    let why = "API rate limit exceeded (HTTP 403)";
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

    fixture.github.refuse_comments(None);
    fixture.restart();
    fixture.round().await;
    let checked = says(1, "the changes are being checked");
    assert_eq!(fixture.comments(7), [checked]);
}

#[tokio::test]
async fn a_change_of_the_comment_whose_answer_was_lost_is_no_problem_if_it_is_there() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.round().await;
    fixture.github.lose_answers(true);
    fixture.go(id, &[Running, Verifying]);
    fixture.round().await;

    let checked = says(1, "the changes are being checked");
    assert_eq!(fixture.comments(7), [checked]);
    assert_eq!(fixture.problem(id).await, None);
    let requests = fixture.requests();
    fixture.round().await;
    assert_eq!(fixture.requests(), requests);
}

#[tokio::test]
async fn a_comment_that_may_have_changed_is_corrected_when_the_task_goes_back() {
    for is_killed in [false, true] {
        let mut fixture = Fixture::new(WRITE);
        let id = fixture.create(7);
        fixture.go(id, &[Running, Verifying, Passed]);
        fixture.round().await;

        // GitHub changes the comment, but Nook does not hear of it, nor what it says now.
        fixture.github.lose_answers(true);
        fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
        fixture.go(id, &[Failed]);
        if is_killed {
            let jobs = fixture.scheduler.issues_to_write(&mut Memory::default());
            let mut job = jobs.into_iter().next().unwrap();
            let (scheduler, mut store) = (fixture.scheduler.clone(), fixture.store());
            let write = move || {
                let github = GitHub {
                    environment: &scheduler.0.environment,
                    repository: &job.place.repository,
                };
                let save = |report: &IssueReport| store.save_issue_report(id, report);
                let report = &mut job.report;
                report.write(&github, job.place.number, &job.change, save, |_| Ok(()))
            };
            // Nothing after this gets into the database.
            spawn_blocking(write).await.unwrap().unwrap_err();
        } else {
            fixture.round().await;
            assert!(fixture.problem(id).await.is_some());
        }
        let failed = waits(1, "failed", "a check did not pass");
        assert_eq!(fixture.comments(7), [failed]);

        fixture.github.lose_answers(false);
        fixture.github.fail(None);
        fixture.go(id, &[Passed]);
        fixture.restart();
        fixture.round().await;
        assert_eq!(fixture.comments(7), [says(1, "passed")]);
        assert_eq!(fixture.problem(id).await, None);
    }
}

#[tokio::test]
async fn an_event_that_cannot_be_read_does_not_hold_up_the_other_tasks_of_the_project() {
    let mut fixture = Fixture::new(LABELS);
    let [unreadable, other] = [7, 8].map(|number| fixture.create(number));
    fixture.go(unreadable, &[Running, Verifying, NeedsReview]);
    let database = NookDir::new(fixture.home.nook_dir()).database(&project());
    let sql = "INSERT INTO events (task_id, kind, data, recorded_at) \
               VALUES (?1, 'future_thing', '{}', 0)";
    let conn = rusqlite::Connection::open(database).unwrap();
    conn.execute(sql, [unreadable.get()]).unwrap();

    fixture.round().await;

    let need = "somebody has to look at the changes";
    assert_eq!(fixture.comments(7), [waits(1, "needs review", need)]);
    assert_eq!(fixture.github.issue_labels(7), ["nook: needs review"]);
    let running = says(other.get(), "an agent works on it");
    assert_eq!(fixture.comments(8), [running]);
}

#[tokio::test]
async fn a_conversation_in_which_the_agent_waits_is_said_on_the_issue() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    fixture.go(id, &[Running]);
    let (_host, terminal) = terminal::channel();
    terminal.watch.begin_session(false);
    // It has been quiet for long.
    let long_ago = |session: &mut Session, _| *session = Session::new(UNIX_EPOCH, false);
    terminal.watch.in_session(long_ago);
    let controls = Controls {
        interruption: Interruption::default(),
        terminal,
        changes: changes::Shared::default(),
        takes_slot: false,
        _work: fixture.scheduler.supervisor().room().work(),
    };
    {
        let mut running = fixture.scheduler.running();
        let running = running.as_mut().unwrap();
        running.controls.insert((project(), id), controls);
    }

    fixture.round().await;

    let need = "the agent waits for an answer";
    let waits = waits(1, "an agent works on it", need);
    assert_eq!(fixture.comments(7), [waits]);
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
}

#[tokio::test]
async fn a_task_at_a_limit_still_says_so_after_a_conversation_in_which_nothing_happened() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    fixture.go(id, &[Running]);
    let stop = change(Running, Error, "usage limit").with_usage_limit(Some(sample_limit()));
    fixture.store().change_state(id, stop.clone()).unwrap();
    fixture.go(id, &[Running]);
    let back = StateChanged::back_to(stop);
    fixture.store().change_state(id, back).unwrap();
    fixture.round().await;
    let stopped = |need| [waits(1, "stopped before its end", need)];
    let limit = "the agent reached a limit of its plan";
    assert_eq!(fixture.comments(7), stopped(limit));

    // The setup of the next run fails, and another such conversation changes nothing about it.
    fixture.go(id, &[Preparing]);
    let stop = change(Preparing, Error, "the setup failed");
    fixture.store().change_state(id, stop.clone()).unwrap();
    fixture.go(id, &[Running]);
    let back = StateChanged::back_to(stop);
    fixture.store().change_state(id, back).unwrap();
    fixture.round().await;
    let other = "something went wrong while it ran";
    assert_eq!(fixture.comments(7), stopped(other));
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

#[test]
fn without_a_problem_nothing_is_recorded_about_an_issue() {
    let fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    let jobs = fixture.scheduler.issues_to_write(&mut Memory::default());
    let mut report = IssueReport::new(id, jobs[0].place.clone());

    fixture
        .scheduler
        .forget_problem(&(project(), id, 7), &mut report);

    let store = fixture.scheduler.open_store(&project()).unwrap();
    assert_eq!(store.issue_report(id, 7).unwrap(), None);
}

#[tokio::test]
async fn a_project_that_is_removed_during_a_round_is_not_made_again() {
    let fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    let mut jobs = fixture.scheduler.issues_to_write(&mut Memory::default());
    let mut report = IssueReport::new(id, jobs[0].place.clone());
    report.problem = Some("No".to_owned());
    let database = NookDir::new(fixture.home.nook_dir()).database(&project());
    fs::remove_dir_all(database.parent().unwrap()).unwrap();

    assert!(fixture.scheduler.write_issue(jobs.remove(0)));
    let key = (project(), id, 7);
    fixture.scheduler.forget_problem(&key, &mut report);

    assert!(!database.exists());
    assert_eq!(fixture.requests(), 0);
}

#[test]
fn nothing_is_written_for_a_project_whose_disk_is_away() {
    let fixture = Fixture::new(WRITE);
    let id = fixture.create(7);
    let nook = NookDir::new(fixture.home.nook_dir());
    let scheduler = &fixture.scheduler;
    leaves_alone(&nook, &project(), || {
        let jobs = scheduler.issues_to_write(&mut Memory::default());
        assert_eq!(
            jobs.is_empty(),
            paths::has_database(&nook, &project()).is_err()
        );
    });

    let key = (project(), id, 7);
    let mut jobs = scheduler.issues_to_write(&mut Memory::default());
    jobs.extend(scheduler.issues_to_write(&mut Memory::default()));
    while_disk_is_away(&nook, &project(), || {
        let mut memory = Memory::default();
        memory.paces.insert(key.clone(), Pace::default());
        assert!(scheduler.issues_to_write(&mut memory).is_empty());
        assert!(memory.paces.contains_key(&key), "its pauses begin again");
        // It went away after the round began. The next round has to try it again.
        assert!(!scheduler.write_issue(jobs.remove(0)));
        let doubted = scheduler.doubt_label(slice::from_ref(&key), Label::Running);
        assert!(doubted.is_err(), "the label would be lost");
    });
    assert_eq!(fixture.requests(), 0);
}

#[tokio::test]
async fn no_label_is_removed_while_the_disk_of_a_project_is_away_that_may_need_it() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.create(7);
    let (_clone, mut store) = fixture.clone_project();
    let other = create_in(&mut store, 7);
    fixture.round().await;
    let nook = NookDir::new(fixture.home.nook_dir());
    let directory = nook.project_dir(&"clone".parse().unwrap());
    let [aside, place] = ["aside", "place"].map(|name| nook.root().join(name));
    fs::rename(&directory, &aside).unwrap();
    fs::create_dir(&place).unwrap();
    symlink(&place, &directory).unwrap();

    fixture.go(id, &[Running, Verifying, Passed]);
    fixture.round().await;
    assert!(fixture.comments(7).contains(&says(1, "passed")));
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
    assert_eq!(fs::read_dir(&place).unwrap().count(), 0);

    fs::remove_file(&directory).unwrap();
    fs::rename(&aside, &directory).unwrap();
    let dropped = change(Preparing, Dropped, "it is over");
    store.change_state(other, dropped).unwrap();
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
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
