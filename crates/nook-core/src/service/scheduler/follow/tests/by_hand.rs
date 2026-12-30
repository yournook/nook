//! Tests of a pull request that a person opened by hand, and of a branch that they pushed to it.

use nook_test_support::git;

use super::*;
use crate::service::scheduler::by_hand::Round;

mod merged;

impl Fixture {
    /// With `auto_pull_request` off.
    fn without_auto() -> Self {
        let fixture = Self::new();
        let settings = fixture.home.nook_dir().join("nook.toml");
        let text = fs::read_to_string(&settings).unwrap();
        fs::write(settings, format!("{text}[pull_request]\nauto = false\n")).unwrap();
        fixture
    }

    /// Commits `file` in the worktree of task 1. Returns the commit.
    fn commit_by_hand(&self, file: &str) -> String {
        let worktree = self.task().worktree;
        fs::write(worktree.join(file), "by hand\n").unwrap();
        git(&worktree, &["add", "--all"]);
        git(&worktree, &["commit", "--quiet", "-m", "by hand"]);
        git(&worktree, &["rev-parse", "HEAD"])
    }

    /// Pushes what the worktree of task 1 has, as a person does.
    fn push_by_hand(&self, args: &[&str]) {
        let ssh = self.home.path().join("github/bin/ssh");
        let ssh = format!("core.sshCommand={}", ssh.display());
        let push = ["-c", &ssh, "-c", "ssh.variant=simple", "push", "--quiet"];
        let to = ["origin", "HEAD"];
        git(&self.task().worktree, &[&push, args, &to].concat());
    }

    /// One round that looks for new commits.
    async fn look_for_commits(&self) {
        let scheduler = self.scheduler.clone();
        let registry =
            crate::repository::project::Registry::load(&NookDir::new(self.home.nook_dir()));
        let registered = registry.unwrap().find_by_name(&project()).unwrap();
        let look = move || drop(scheduler.look_after(&registered, &Round::default()));
        spawn_blocking(look).await.unwrap();
    }

    /// Asks for the gates on what the branch of task 1 has now, as a person does who looked at it.
    async fn recheck(&self) {
        self.look_for_commits().await;
        let seen = Some(self.task().by_hand.unwrap().commit);
        let taken = { &self.scheduler }.recheck_seen(project(), id(1), Vec::new(), seen);
        taken.await.unwrap();
    }

    /// The same, and returns the task once it has passed.
    async fn passes_with_it(&self) -> Task {
        self.recheck().await;
        let task = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.until_over(1).await;
        task
    }

    /// What the daemon does after a run has passed, once.
    async fn nook_pushes(&self) {
        let scheduler = self.scheduler.clone();
        spawn_blocking(move || scheduler.push_unasked(&project(), id(1)))
            .await
            .unwrap();
    }
}

/// So does a second try, if the first one ended before Nook knew the pull request that it opened.
#[tokio::test]
async fn a_pull_request_that_is_open_since_the_user_confirmed_is_taken() {
    let fixture = Fixture::without_auto();
    fixture.run("echo ours > code").await;
    fixture.push_by_hand(&[]);
    let plan = fixture.scheduler.plan_pull_request(project(), id(1));
    let plan = plan.await.unwrap();
    assert_eq!(plan.target.pull_request, None);
    let number = fixture.github.open("nook/1");

    let opened =
        { &fixture.scheduler }.open_pull_request(project(), id(1), plan.target, plan.title, false);

    assert_eq!(opened.await.unwrap().1.number, number);
}

/// The push of Nook finds the pull request, and has nothing to push.
#[tokio::test]
async fn a_pull_request_that_a_person_opened_is_followed_once_nook_pushes() {
    for has_auto in [false, true] {
        let fixture = if has_auto {
            Fixture::new()
        } else {
            Fixture::without_auto()
        };
        fixture.run("echo ours > code").await;
        let commit = fixture.commit_by_hand("added");
        fixture.push_by_hand(&[]);
        let number = fixture.github.open("nook/1");
        fixture.passes_with_it().await;
        assert_eq!(fixture.task().pull_request, None);
        if has_auto {
            fixture.nook_pushes().await;
        } else {
            fixture.push(id(1)).await;
        }
        let followed = fixture.task().pull_request.unwrap();
        assert_eq!((followed.number, followed.commit), (number, commit));
        assert_eq!(fixture.github.pull_requests().len(), 1);
        assert_eq!(fixture.github.pushes().len(), 1);
    }
}

/// GitHub can name the commit before the gates are over. Then what it says about the commit stays.
#[tokio::test]
async fn what_github_said_about_a_commit_before_it_passed_still_counts() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let before = ("R1", "mika", "CHANGES_REQUESTED");
    fixture.github.set_reviews(1, &[before]);
    fixture.round().await;
    let commit = fixture.commit_by_hand("added");
    fixture.push_by_hand(&[]);
    let after = ("R2", "kim", "CHANGES_REQUESTED");
    fixture.github.set_reviews(1, &[before, after]);
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    fixture.round().await;
    fixture.passes_with_it().await;

    fixture.push(id(1)).await;

    assert_eq!(fixture.task().pull_request.unwrap().commit, commit);
    assert_eq!(fixture.problems(), ["changes requested", "CI failed: test"]);
    let reviews = fixture.status().reviews;
    let answered = reviews
        .iter()
        .map(|it| (it.author.as_str(), it.is_answered));
    // The person knew the first one when they pushed.
    assert_eq!(
        answered.collect::<Vec<_>>(),
        [("mika", true), ("kim", false)]
    );
}

#[tokio::test]
async fn a_branch_that_a_person_pushed_with_force_is_followed_after_c_and_p() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let worktree = fixture.task().worktree;
    let amend = ["commit", "--quiet", "--amend", "-m", "another text"];
    git(&worktree, &amend);
    fixture.push_by_hand(&["--force"]);
    fixture.round().await;
    let seen = fixture.passes_with_it().await.commit.unwrap();
    fixture.push(id(1)).await;
    assert_eq!(fixture.task().pull_request.unwrap().commit, seen);
}

/// The pull request can have what a person did not mean to hand in yet, or what others pushed.
#[tokio::test]
async fn no_gate_starts_by_itself_for_what_was_pushed_by_hand() {
    for is_ours in [true, false] {
        let mut fixture = Fixture::with_pull_request("echo ours > code").await;
        let pushed = if is_ours {
            let commit = fixture.commit_by_hand("added");
            fixture.push_by_hand(&[]);
            commit
        } else {
            fixture.commit_to_the_pull_request()
        };
        fixture.round().await;
        fixture.look_for_commits().await;
        let task = fixture.task();
        assert_eq!((task.state, task.runs), (TaskState::Passed, 1));
        assert_eq!(task.by_hand.is_some(), is_ours);
        assert_eq!(fixture.status().commit, pushed);
        assert!(fixture.readiness().starts_with("has other commits"));
    }
}
