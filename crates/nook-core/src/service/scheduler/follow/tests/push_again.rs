//! Tests of a push that Nook does again by itself, because there was no connection.

use nook_protocol::cause::CauseKind;
use nook_protocol::event::PushFailed;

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
    fn connect_with(&self, script: &str) {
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
    fixture.connect();
    let home = NookDir::new(fixture.home.nook_dir());
    let environment = environment(fixture.home.path());
    fixture.scheduler = Scheduler::new(home, Arc::new(Supervisor::new()), environment);
    fixture.is_pushed_after_a_round().await;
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

/// Whoever closed it did not want one, also if Nook never heard that it was there.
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
