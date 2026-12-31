//! Tests of what goes on while GitHub does not answer one question, and of when Nook asks again.

use nook_test_support::LabeledIssue;
use tokio::time::timeout;

use super::issues::SYNC;
use super::*;

const DAY: Duration = Duration::from_hours(24);
const FAILED: &[(&str, Option<&str>)] = &[("test", Some("FAILURE"))];

fn store_of(fixture: &Fixture, project: &str) -> EventStore {
    let nook = NookDir::new(fixture.home.nook_dir());
    EventStore::create(&nook, &project.parse().unwrap()).unwrap()
}

/// Waits until it is `done`, on a thread that keeps a clock that was paused from moving on.
pub(super) async fn until(done: impl Fn() -> bool + Send + 'static) {
    let wait = move || wait_until(LONG, || done().then_some(()).ok_or("not yet"));
    spawn_blocking(wait).await.unwrap();
}

/// How often GitHub was asked for the log of a job.
fn logs(fixture: &Fixture) -> usize {
    let requests = fixture.github.requests().into_iter();
    { requests.filter(|request| request.contains("/logs")) }.count()
}

/// Each of the two projects can be the one that asks first.
#[tokio::test]
async fn a_project_without_an_answer_holds_up_no_other_one() {
    let fixture = Fixture::with_settings(SYNC);
    fixture.home.register_project("other", fixture.repo.path());
    let issue = LabeledIssue {
        role: "NONE",
        ..LabeledIssue::new(7)
    };
    fixture.github.set_labeled_issues(&[issue]);
    fixture.github.hold_next_answer("first");

    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(DAY));

    let held = fixture.github.held("first");
    let stores = ["app", "other"].map(|name| store_of(&fixture, name));
    let has_read = |store: &EventStore| !store.issues().unwrap().is_empty();
    until(move || held.exists() && stores.iter().any(has_read)).await;
    let read = |name: &&str| has_read(&store_of(&fixture, name));
    let answered: Vec<_> = ["app", "other"].into_iter().filter(read).collect();
    assert_eq!(answered.len(), 1, "{answered:?}");
    let sync = fixture.scheduler.sync_issues(answered[0].parse().unwrap());
    let (sync, _) = timeout(LONG, sync).await.expect("it waits").unwrap();
    assert_eq!(sync.problem, None);
    fixture.github.hand_out("first");
}

#[tokio::test]
async fn a_project_that_is_added_is_followed_too() {
    let fixture = Fixture::with_settings(SYNC);
    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(DAY));
    let app = store_of(&fixture, "app");
    until(move || app.issue_sync().unwrap().is_some()).await;

    fixture.home.register_project("other", fixture.repo.path());
    fixture.scheduler.0.pushed.notify_one();

    let other = store_of(&fixture, "other");
    until(move || other.issue_sync().unwrap().is_some()).await;
}

#[tokio::test]
async fn a_merge_is_noticed_while_the_log_of_another_task_is_on_its_way() {
    let mut fixture = Fixture::with_two().await;
    fixture.push(id(1)).await;
    fixture.push(id(2)).await;
    fixture.github.set_checks(1, FAILED);
    fixture.github.set_job_log(100, "it broke\n");
    fixture.github.merge(2, Merge::Commit);
    // The first answer is about the pull requests, and is held until the log can be too.
    fixture.github.hold_next_answer("statuses");
    let scheduler = fixture.scheduler.clone();
    let round = move || scheduler.ask_about_project(&project(), &mut Memory::default());
    let round = spawn_blocking(round);
    let held = fixture.github.held("statuses");
    until(move || held.exists()).await;
    fixture.github.hold_next_answer("log");
    fixture.github.hand_out("statuses");
    let held = fixture.github.held("log");
    until(move || held.exists()).await;

    assert_eq!(fixture.problems(), ["CI failed: test"]);
    let other = fixture.store().task(id(2)).unwrap();
    assert_eq!(other.state, TaskState::Merged);

    fixture.github.hand_out("log");
    round.await.unwrap();
    let log = fixture.status().checks[0].log.clone().unwrap();
    assert_eq!(fs::read_to_string(log).unwrap(), "it broke\n");
    // That is all that there is to know.
    let events = fixture.events();
    fixture.round().await;
    assert_eq!(fixture.events(), events);
}

/// The clock stands still while GitHub is asked.
#[tokio::test]
async fn after_a_log_that_does_not_come_in_time_the_next_one_waits_for_the_next_round() {
    let mut fixture = Fixture::with_two().await;
    for number in [1, 2] {
        fixture.push(id(number)).await;
        let job = 100 * number;
        let failed = [(job, "test", Some("FAILURE"))];
        fixture.github.set_checks_of_jobs(number, &failed);
        fixture.github.set_job_log(job, "it broke\n");
    }
    fixture.github.hold_next_answer("statuses");
    let held = fixture.github.held("statuses");
    let scheduler = fixture.scheduler.clone();
    let round = move || scheduler.ask_about_project(&project(), &mut Memory::default());
    let round = spawn_blocking(round);
    until(move || held.exists()).await;
    fixture.github.hold_next_answer("log");
    fixture.github.hand_out("statuses");
    let held = fixture.github.held("log");
    until(move || held.exists()).await;
    pause();
    advance(Duration::from_secs(61)).await;
    round.await.unwrap();
    assert_eq!(logs(&fixture), 1);

    fixture.round().await;

    assert_eq!(logs(&fixture), 3);
    let tasks = fixture.store().tasks().unwrap();
    let has_log = |task: &Task| {
        task.pull_request_status.as_ref().unwrap().checks[0]
            .log
            .is_some()
    };
    assert!(tasks.iter().all(has_log));
}

/// Each try can take minutes. What GitHub refuses can be about one of the conflicts alone.
#[tokio::test]
async fn without_a_connection_a_round_looks_into_one_conflict_only() {
    let mut fixture = Fixture::with_two().await;
    fixture.push(id(1)).await;
    fixture.push(id(2)).await;
    fixture.commit_on_github(|main| {
        main.write("code", "theirs\n");
        main.write("two", "theirs\n");
    });
    let asked = fixture.home.path().join("fetches");
    for (said, expected) in [
        (
            "ssh: connect to host github.com port 22: Connection refused",
            1,
        ),
        ("git@github.com: Permission denied (publickey).", 2),
    ] {
        fs::write(&asked, "").unwrap();
        fixture.connect_with(&format!(
            "echo one >> {asked:?}\necho '{said}' >&2\nexit 255"
        ));

        fixture.round().await;

        let fetches = fs::read_to_string(&asked).unwrap();
        assert_eq!(fetches.lines().count(), expected, "{said}");
    }
}

/// The pull requests of the tasks are in two repositories, so they need two questions.
#[tokio::test]
async fn without_a_connection_a_round_asks_once_and_the_next_one_comes_as_soon_as_ever() {
    let mut fixture = Fixture::with_two().await;
    fixture.push(id(1)).await;
    fixture.push(id(2)).await;
    let moved = "data = replace(data, 'yournook/app/pull/2', 'yournook/moved/pull/2')";
    update_events(&fixture.database(), moved);
    let before = fixture.questions();

    let offline = "error connecting to api.github.com\ncheck your internet connection";
    fixture.github.fail(Some(offline));
    for round in 1..=5 {
        fixture.round().await;
        assert_eq!(fixture.questions() - before, round);
    }
    for task in fixture.store().tasks().unwrap() {
        let unreachable = task.pull_request_unreachable.unwrap();
        assert!(unreachable.detail.starts_with("error connecting to"));
    }

    fixture.github.fail(None);
    fixture.github.merge(1, Merge::Commit);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
}

/// The clock moves on only when nothing else is left to do.
#[tokio::test]
async fn a_merge_is_noticed_a_minute_after_a_question_that_got_no_answer_in_time() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.hang(true);
    pause();
    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(INTERVAL));
    let hung = fixture.home.path().join("github/hanging");
    until(move || hung.exists()).await;
    advance(Duration::from_secs(61)).await;
    let store = fixture.store();
    until(move || {
        store
            .task(id(1))
            .unwrap()
            .pull_request_unreachable
            .is_some()
    })
    .await;
    fixture.github.hang(false);
    fixture.github.merge(1, Merge::Commit);

    sleep(INTERVAL + Duration::from_secs(1)).await;

    let store = fixture.store();
    until(move || store.task(id(1)).unwrap().state == TaskState::Merged).await;
}
