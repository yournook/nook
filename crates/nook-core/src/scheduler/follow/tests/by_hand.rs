//! Tests of a pull request that a person opened by hand, and of a branch that they pushed to it.

use nook_test_support::git;

use super::*;
use crate::pull_request::PullRequestCheckOutcome::Passed;
use crate::scheduler::by_hand::Round;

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
        let registry = crate::project::Registry::load(&NookDir::new(self.home.nook_dir()));
        let registered = registry.unwrap().find_by_name(&project()).unwrap();
        let look = move || drop(scheduler.look_after(&registered, &Round::default()));
        spawn_blocking(look).await.unwrap();
    }

    /// The run that comes of such a round, the last one of `runs`.
    async fn gates_run(&self, runs: u32) -> Task {
        self.look_for_commits().await;
        let task = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.runs, runs, "{}", task.reason);
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let is_over = { self.scheduler.clone() };
        let is_over = move || {
            let is_over = is_over.is_over(&project(), id(1)).unwrap();
            is_over.then_some(()).ok_or("the run is not over")
        };
        spawn_blocking(move || wait_until(LONG, is_over))
            .await
            .unwrap();
        task
    }

    /// What the daemon does after a run has ended, once.
    async fn follow_opened(&self) {
        let scheduler = self.scheduler.clone();
        let follow = move || {
            for (project, id) in scheduler.tasks_to_follow(&[]) {
                scheduler.follow_opened(&project, id);
            }
        };
        spawn_blocking(follow).await.unwrap();
    }

    fn asks(&self) -> usize {
        self.github.requests().len()
    }
}

#[tokio::test]
async fn a_pull_request_that_a_person_opened_is_followed_with_auto_off() {
    let mut fixture = Fixture::without_auto();
    let first = fixture.run("echo ours > code").await;
    assert_eq!(first.state, TaskState::Passed, "{}", first.reason);
    // Nothing of it is on GitHub, so nobody is asked.
    fixture.follow_opened().await;
    assert_eq!(fixture.asks(), 0);

    let commit = fixture.commit_by_hand("added");
    fixture.push_by_hand(&[]);
    let number = fixture.github.open("nook/1");
    let task = fixture.gates_run(2).await;
    assert_eq!(task.pull_request, None);
    fixture.follow_opened().await;
    let followed = fixture.task().pull_request.unwrap();
    assert_eq!((followed.number, &followed.commit), (number, &commit));
    // Nook pushed and opened nothing.
    assert_eq!(fixture.github.pull_requests().len(), 1);
    assert_eq!(fixture.github.pushes().len(), 1);

    fixture.github.set_checks(number, &[("test", None)]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ checks run");
    let green = [("test", Some("SUCCESS"))];
    fixture.github.set_checks(number, &green);
    fixture.round().await;
    assert_eq!(fixture.status().checks[0].outcome, Passed);
    assert_eq!(fixture.problems(), [""; 0]);

    // Nook knows it now, so another push needs no question.
    let more = fixture.commit_by_hand("more");
    fixture.push_by_hand(&[]);
    fixture.gates_run(3).await;
    let before = fixture.asks();
    fixture.follow_opened().await;
    assert_eq!(fixture.asks(), before);
    assert_eq!(fixture.task().pull_request.unwrap().commit, more);
    assert_eq!(fixture.status().commit, more);
    // What was said about the older commit is not said about this one.
    assert_eq!(fixture.status().checks, []);
    let events = fixture.events();
    fixture.follow_opened().await;
    assert_eq!(fixture.events(), events, "it is recorded once");
}

/// GitHub can name the commit before the gates are over. Then what it says about the commit stays.
#[tokio::test]
async fn what_github_said_about_a_commit_before_it_passed_still_counts() {
    for by_the_push_of_nook in [false, true] {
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
        fixture.gates_run(2).await;

        if by_the_push_of_nook {
            fixture.push(id(1)).await;
        } else {
            fixture.follow_opened().await;
        }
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
}

/// Otherwise the loop would find the same task again at once, without end.
#[tokio::test]
async fn the_loop_waits_after_it_has_looked_for_a_pull_request() {
    let fixture = Fixture::without_auto();
    fixture.run("echo ours > code").await;
    fixture.push_by_hand(&[]);
    // Nothing else wakes the loop of this one.
    let scheduler = Scheduler::new(
        NookDir::new(fixture.home.nook_dir()),
        Arc::new(Supervisor::new()),
        environment(fixture.home.path()),
    );
    let looks = scheduler.clone();
    spawn_blocking(move || looks.follow_opened(&project(), id(1)))
        .await
        .unwrap();
    assert!(fixture.asks() > 0);
    let is_woken = tokio::select! {
        biased;
        () = scheduler.0.to_push.notified() => true,
        () = std::future::ready(()) => false,
    };
    assert!(!is_woken);
}

#[tokio::test]
async fn a_pull_request_that_is_opened_later_is_found_and_until_then_github_is_asked_rarely() {
    let fixture = Fixture::without_auto();
    fixture.run("echo ours > code").await;
    fixture.push_by_hand(&[]);
    fixture.follow_opened().await;
    let asked = fixture.asks();
    assert!(asked > 0);
    fixture.follow_opened().await;
    assert_eq!(fixture.asks(), asked);
    assert_eq!(fixture.task().pull_request, None);

    let number = fixture.github.open("nook/1");
    pause();
    advance(INTERVAL).await;
    fixture.follow_opened().await;
    assert_eq!(fixture.task().pull_request.unwrap().number, number);
}

/// What worked before: the push of Nook finds the pull request, and has nothing to push.
#[tokio::test]
async fn a_pull_request_that_a_person_opened_is_followed_with_auto_on() {
    let fixture = Fixture::new();
    fixture.run("echo ours > code").await;
    let commit = fixture.commit_by_hand("added");
    fixture.push_by_hand(&[]);
    let number = fixture.github.open("nook/1");
    fixture.gates_run(2).await;
    let left = [(project(), id(1))];
    assert_eq!(fixture.scheduler.tasks_to_follow(&left), []);

    let scheduler = fixture.scheduler.clone();
    spawn_blocking(move || scheduler.push_unasked(&project(), id(1)))
        .await
        .unwrap();
    let followed = fixture.task().pull_request.unwrap();
    assert_eq!((followed.number, followed.commit), (number, commit));
    assert_eq!(fixture.github.pull_requests().len(), 1);
}

#[tokio::test]
async fn the_daemon_follows_it_by_itself() {
    let fixture = Fixture::without_auto();
    fixture.run("echo ours > code").await;
    fixture.push_by_hand(&[]);
    let number = fixture.github.open("nook/1");
    let mut loops = JoinSet::new();
    loops.spawn(fixture.scheduler.clone().push_passed_tasks());
    let store = fixture.store();
    let followed = spawn_blocking(move || {
        wait_until(LONG, || {
            let task = store.task(id(1)).unwrap();
            task.pull_request.ok_or("it is not followed")
        })
    });
    assert_eq!(followed.await.unwrap().number, number);
}

#[tokio::test]
async fn a_push_from_another_clone_is_heard_of_from_github() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let commit = fixture.commit_by_hand("added");
    fixture.push_by_hand(&[]);
    // As if this clone knew nothing of the push.
    let old = fixture.task().commit.unwrap();
    let tracking = ["update-ref", "refs/remotes/origin/nook/1", &old];
    fixture.repo.git(&tracking);
    fixture.round().await;
    assert_eq!(fixture.status().commit, commit);
    assert_eq!(fixture.gates_run(2).await.commit, Some(commit));
}

#[tokio::test]
async fn what_somebody_else_pushed_is_not_taken_over() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let theirs = fixture.commit_to_the_pull_request();
    fixture.round().await;
    fixture.gates_run(1).await;
    assert_eq!(fixture.status().commit, theirs);
    assert!(fixture.readiness().starts_with("has other commits"));
    // Not either together with what a person has in the worktree.
    fixture.commit_by_hand("added");
    fixture.gates_run(1).await;
}

#[tokio::test]
async fn a_branch_that_a_person_pushed_with_force_is_followed_after_c() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let worktree = fixture.task().worktree;
    let amend = ["commit", "--quiet", "--amend", "-m", "another text"];
    git(&worktree, &amend);
    fixture.push_by_hand(&["--force"]);
    fixture.round().await;
    let waits = fixture.gates_run(1).await;
    let seen = waits.by_hand.unwrap().commit;
    let taken = fixture
        .scheduler
        .recheck_seen(project(), id(1), Vec::new(), Some(seen.clone()));
    taken.await.unwrap();
    fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    fixture.follow_opened().await;
    assert_eq!(fixture.task().pull_request.unwrap().commit, seen);
}

#[tokio::test]
async fn while_github_cannot_be_asked_nothing_is_recorded_and_it_is_asked_again() {
    let fixture = Fixture::without_auto();
    fixture.run("echo ours > code").await;
    fixture.push_by_hand(&[]);
    let number = fixture.github.open("nook/1");
    fixture.github.log_out(true);
    let events = fixture.events();
    fixture.follow_opened().await;
    assert_eq!(fixture.events(), events);
    fixture.github.log_out(false);
    pause();
    advance(INTERVAL).await;
    fixture.follow_opened().await;
    assert_eq!(fixture.task().pull_request.unwrap().number, number);
}
