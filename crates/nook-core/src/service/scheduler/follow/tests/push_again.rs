//! Tests of a push that Nook does again by itself, because there was no connection.

use nook_protocol::cause::CauseKind;
use nook_protocol::event::PushFailed;
use nook_test_support::git;
use tokio::runtime::Builder;

use super::no_answer::until;
use super::*;

const OFFLINE: &str = "echo 'ssh: connect to host github.com port 22: Connection refused' >&2
exit 255";

/// The push arrives, and what GitHub says about it is lost. Before that, Git is told the refs.
const LOSES_THE_ANSWER: &str = "refs=$(git receive-pack --advertise-refs \"$app\" | wc -c)
git receive-pack \"$app\" | dd bs=1 count=\"$((refs))\" 2> /dev/null
exit 255";

impl Fixture {
    /// Lets `script` be the connection to GitHub for Git.
    pub(super) fn connect_with(&self, script: &str) {
        let ssh = self.home.path().join("github/bin/ssh");
        let app = self.github.repository();
        let app = app.display();
        write_executable(&ssh, &format!("#!/bin/sh\napp='{app}'\n{script}\n"));
    }

    fn connect(&self) {
        drop(FakeGitHub::at(self.home.path()));
    }

    /// Pushes task 1 as Nook does by itself, and returns why that failed.
    async fn fail_to_push(&self) -> PushFailed {
        let push = |this: &Scheduler| this.push_unasked(&project(), id(1));
        self.scheduler.blocking(push).await;
        self.task().push_failed.expect("the push should fail")
    }

    /// Asks GitHub once, and waits until task 1 has the only pull request.
    async fn is_pushed_after_a_round(&mut self) {
        self.round().await;
        let store = self.store();
        until(move || store.task(id(1)).unwrap().pull_request.is_some()).await;
        assert_eq!(self.task().push_failed, None);
        assert_eq!(self.github.pull_requests().len(), 1);
        assert_eq!(self.github.branch("nook/1"), self.task().commit);
    }
}

#[tokio::test]
async fn a_push_without_a_connection_is_done_again_by_the_next_daemon_once_github_answers() {
    let mut fixture = Fixture::with_first().await;
    fixture.connect_with(OFFLINE);

    let failed = fixture.fail_to_push().await;

    assert!(
        failed.told().starts_with("nook tries again: "),
        "{failed:?}"
    );
    assert!(failed.detail.contains("Connection refused"), "{failed:?}");
    assert_eq!(fixture.task().causes(), []);
    // Only an answer of GitHub is a reason to try again, or nook would do nothing else.
    let to_push = fixture.scheduler.tasks_to_push_of(&project()).unwrap();
    assert_eq!(to_push, []);
    fixture.connect();
    let home = NookDir::new(fixture.home.nook_dir());
    let environment = environment(fixture.home.path());
    fixture.scheduler = Scheduler::new(home, Arc::new(Supervisor::new()), environment);
    fixture.is_pushed_after_a_round().await;
}

/// It would fail for another reason than the connection then, which leaves it to the user for good.
#[test]
fn a_push_is_not_done_again_while_github_only_fails() {
    // With one thread, what a round has begun is over before anything else begins.
    let mut runtime = Builder::new_current_thread();
    let runtime = runtime.enable_all().max_blocking_threads(1).build();
    runtime.unwrap().block_on(async {
        let mut fixture = Fixture::with_first().await;
        fixture.connect_with(OFFLINE);
        let failed = fixture.fail_to_push().await;
        fixture.connect();
        fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));

        fixture.round().await;

        spawn_blocking(|| ()).await.unwrap();
        assert_eq!(fixture.task().push_failed, Some(failed));
        fixture.github.fail(None);
        fixture.memory = Some(Memory::default());
        fixture.is_pushed_after_a_round().await;
    });
}

#[tokio::test]
async fn a_push_that_arrived_although_its_answer_was_lost_leads_to_one_pull_request() {
    let mut fixture = Fixture::with_first().await;
    fixture.connect_with(LOSES_THE_ANSWER);

    let failed = fixture.fail_to_push().await;

    assert!(failed.tries_again, "{failed:?}");
    assert_eq!(fixture.github.branch("nook/1"), fixture.task().commit);
    fixture.connect();
    fixture.is_pushed_after_a_round().await;
}

/// Whoever closed it did not want one, also if nook never heard that it was there.
#[tokio::test]
async fn another_pull_request_is_not_opened_if_the_answer_was_lost_and_a_person_closed_it() {
    let mut fixture = Fixture::with_first().await;
    fixture.connect_with(LOSES_THE_ANSWER);
    assert!(fixture.fail_to_push().await.tries_again);
    fixture.connect();
    let number = fixture.github.open("nook/1");
    fixture.github.close(number);

    fixture.round().await;

    let store = fixture.store();
    let is_left = |failed: PushFailed| !failed.tries_again;
    until(move || store.task(id(1)).unwrap().push_failed.is_some_and(is_left)).await;
    let failed = fixture.task().push_failed.unwrap();
    assert_eq!(
        failed.detail,
        "pull request #1 is not open anymore, so nothing was pushed"
    );
    assert_eq!(fixture.github.pull_requests().len(), 1);
}

/// On another machine, nook counts the tasks from 1 too, so one of those can have had a branch with
/// the same name.
#[tokio::test]
async fn a_closed_pull_request_with_another_commit_does_not_keep_nook_from_opening_one() {
    let fixture = Fixture::with_first().await;
    let app = fixture.github.repository();
    git(&app, &["branch", "nook/1", "main"]);
    let number = fixture.github.open("nook/1");
    fixture.github.close(number);
    git(&app, &["branch", "-D", "nook/1"]);

    let push = |this: &Scheduler| this.push_unasked(&project(), id(1));
    fixture.scheduler.blocking(push).await;

    let task = fixture.task();
    assert_eq!(task.push_failed, None);
    assert_eq!(task.pull_request.map(|it| it.number), Some(number + 1));
}

/// What the hooks say about a connection is about one of their own.
#[tokio::test]
async fn a_push_that_was_refused_is_left_to_the_user() {
    for hook in [
        "github/app.git/hooks/pre-receive",
        "repo/.git/hooks/pre-push",
    ] {
        let mut fixture = Fixture::with_first().await;
        let hook = fixture.home.path().join(hook);
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        let refuses = "#!/bin/sh\necho 'fatal: Could not resolve host: lfs' >&2\nexit 1\n";
        write_executable(&hook, refuses);

        let failed = fixture.fail_to_push().await;

        assert!(!failed.tries_again, "{failed:?}");
        let causes = fixture.task().causes();
        let causes: Vec<_> = causes.iter().map(|it| it.kind).collect();
        assert_eq!(causes, [CauseKind::PushFailed]);
        // Nothing waits for GitHub, so nobody asks it.
        fixture.round().await;
        assert_eq!(fixture.questions(), 0);
    }
}

#[tokio::test]
async fn a_task_that_was_dropped_meanwhile_is_not_pushed_again() {
    let mut fixture = Fixture::with_first().await;
    fixture.connect_with(OFFLINE);
    assert!(fixture.fail_to_push().await.tries_again);
    fixture.connect();
    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
    dropped.unwrap();

    fixture.round().await;

    assert_eq!(fixture.questions(), 0);
    let push = |this: &Scheduler| this.push_unasked(&project(), id(1));
    fixture.scheduler.blocking(push).await;
    assert_eq!(fixture.github.branch("nook/1"), None);
}
