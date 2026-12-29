//! Tests of a pull request that was merged with what a person had pushed to it.

use super::*;
use crate::Error;
use crate::cause::{ActionKind, CauseKind};

/// Waits while there is a file `hold` in the home, and fails if the task has a file `broken`.
const GATE: &str = "{ while [ -e \"$HOME/hold\" ]; do sleep 0.02; done; [ ! -e broken ]; }";

impl Fixture {
    /// Task 1 is in pull request 1, and its gates run on what a person has pushed since: a commit
    /// with `file`. Returns that too.
    async fn checks_a_push(file: &str) -> (Self, String) {
        let fixture = Self::with_gate(GATE);
        let task = fixture.run("echo ours > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fixture.push(id(1)).await;
        let commit = fixture.commit_by_hand(file);
        fixture.push_by_hand(&[]);
        fs::write(fixture.home.path().join("hold"), "").unwrap();
        fixture.look_for_commits().await;
        let task = fixture.task();
        assert_eq!((task.state, task.runs), (TaskState::Verifying, 2));
        (fixture, commit)
    }

    /// Lets the gates go on, and returns the task once they are over.
    async fn gates_end(&self) -> Task {
        fs::remove_file(self.home.path().join("hold")).unwrap();
        self.scheduler.wait(&project(), id(1)).await.unwrap()
    }

    /// The task has passed and a person has pushed it. Nook does not know their pull request 1.
    async fn opened_by_a_person(self) -> Self {
        let task = self.run("echo ours > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.push_by_hand(&[]);
        assert_eq!(self.github.open("nook/1"), 1);
        self
    }

    /// Lets each fetch fail until the returned function is called.
    fn without_login(&self) -> impl FnOnce() + use<> {
        let ssh = self.home.path().join("github/bin/ssh");
        let aside = ssh.with_extension("aside");
        fs::rename(&ssh, &aside).unwrap();
        move || fs::rename(aside, ssh).unwrap()
    }

    /// Why `p` opens no pull request for task 1.
    async fn p_refuses(&self) -> String {
        let plan = self.scheduler.plan_pull_request(project(), id(1));
        plan.await.unwrap_err().to_string()
    }

    /// What the second try says that failed to close the merged task 1, which stays as it is, and
    /// what helps.
    async fn stays_open(&mut self) -> (String, Vec<ActionKind>) {
        self.round().await;
        self.next_try().await;
        let task = self.task();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert!(task.worktree.exists());
        let needs = self.needs().await.expect("it needs a person");
        assert_eq!(needs.causes[0].kind, CauseKind::NotClosed);
        let why = needs.causes[0].detail.clone().unwrap();
        (why, needs.actions.iter().map(|it| it.kind).collect())
    }

    /// Takes `commit` out of the branch of task 1, on which it is the last one.
    fn take_out(&self, commit: &str) {
        let worktree = self.task().worktree;
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), commit);
        git(&worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    }
}

const HAS_IT: &str = "pull request #1 was merged with the last commit of task 1 already, so there is \
                      nothing to push";

/// The pull request has the commit, but nothing records that.
#[tokio::test]
async fn a_merged_task_with_something_in_the_way_offers_no_drop() {
    let (mut fixture, commit) = Fixture::checks_a_push("added").await;
    fixture.github.merge(1, Merge::Squash);
    fixture.lock_worktree("lock");
    fixture.gates_end().await;
    let (why, helps) = fixture.stays_open().await;
    assert!(why.contains("lock"), "{why}");
    assert_ne!(fixture.task().pull_request.unwrap().commit, commit);
    assert_eq!(helps, [ActionKind::Clean]);
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    dropped.await.unwrap_err();
}

/// `p` would open another pull request, which shows what was merged once more.
#[tokio::test]
async fn while_nook_cannot_tell_whether_the_commit_was_merged_p_is_refused_and_a_drop_works() {
    let (mut fixture, _) = Fixture::checks_a_push("added").await;
    fixture.commit_to_the_pull_request();
    // Nook closes the task whatever the base branch is, so `p` asks for this one in any case.
    fixture.github.set_base(1, "staging");
    fixture.github.merge(1, Merge::Squash);
    fixture.gates_end().await;
    let log_in = fixture.without_login();
    let (why, helps) = fixture.stays_open().await;
    assert!(why.starts_with("Nook cannot tell whether"), "{why}");
    assert_eq!(helps, [ActionKind::Clean, ActionKind::Drop]);
    let refused = fixture.p_refuses().await;
    assert!(refused.contains("Nook cannot tell whether"), "{refused}");
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    assert_eq!(dropped.await.unwrap().task.state, TaskState::Dropped);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    log_in();
}

/// Nook does not know the pull request, and somebody has pushed more to it before the merge.
#[tokio::test]
async fn no_second_pull_request_is_opened_for_what_was_merged_with_more_on_top() {
    for by_itself in [false, true] {
        let mut fixture = Fixture::without_auto().opened_by_a_person().await;
        fixture.commit_to_the_pull_request();
        fixture.github.merge(1, Merge::Squash);
        let log_in = fixture.without_login();
        let refused = fixture.p_refuses().await;
        assert!(refused.contains("Nook cannot tell whether"), "{refused}");
        assert_eq!(fixture.task().pull_request, None);

        log_in();
        if by_itself {
            let scheduler = fixture.scheduler.clone();
            spawn_blocking(move || scheduler.push_unasked(&project(), id(1)))
                .await
                .unwrap();
            assert_eq!(fixture.task().push_failed, None);
        } else {
            assert_eq!(fixture.p_refuses().await, HAS_IT);
        }
        assert_eq!(fixture.github.pull_requests().len(), 1);
        fixture.round().await;
        assert_eq!(fixture.task().state, TaskState::Merged);
    }
}

#[tokio::test]
async fn p_opens_another_pull_request_for_what_no_merge_brought_into_the_base_branch() {
    // Into another branch, by a person of whom Nook does not know.
    let fixture = Fixture::without_auto().opened_by_a_person().await;
    fixture.github.set_base(1, "staging");
    fixture.github.merge(1, Merge::Squash);
    let plan = fixture.scheduler.plan_pull_request(project(), id(1));
    assert_eq!(plan.await.unwrap().target.pull_request, None);

    // Merged before the person went on.
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let commit = fixture.commit_by_hand("added");
    fixture.look_for_commits().await;
    let taken = { &fixture.scheduler }.recheck_seen(project(), id(1), Vec::new(), Some(commit));
    fixture.github.merge(1, Merge::Squash);
    taken.await.unwrap();
    fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Passed);
    let plan = fixture.scheduler.plan_pull_request(project(), id(1));
    assert_eq!(plan.await.unwrap().target.pull_request, None);
}

/// Nook never forces a push, so the pull request still has what the person took out.
#[tokio::test]
async fn a_task_from_which_a_person_took_a_merged_commit_away_stays_open() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let first = fixture.task().commit.unwrap();
    let second = fixture.commit_by_hand("added");
    fixture.push_by_hand(&[]);
    fixture.gates_run(2).await;
    fixture.follow_opened().await;
    assert_eq!(fixture.task().pull_request.unwrap().commit, second);
    fixture.take_out(&second);
    fixture.look_for_commits().await;
    let seen = Some(first.clone());
    let taken = { &fixture.scheduler }.recheck_seen(project(), id(1), Vec::new(), seen);
    taken.await.unwrap();
    let passed = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(
        (passed.state, passed.commit),
        (TaskState::Passed, Some(first))
    );

    fixture.github.merge(1, Merge::Squash);
    let (why, helps) = fixture.stays_open().await;
    let says = format!(
        "pull request #1 was merged with commit {}, which the task does not have anymore; look at \
         what was merged, and then close the task",
        &second[..12]
    );
    assert_eq!(why, says);
    assert_eq!(helps, [ActionKind::Clean, ActionKind::Drop]);
    // Also once it is recorded that the pull request has what is left of the task.
    assert_eq!(fixture.p_refuses().await, HAS_IT);
    assert_eq!(fixture.stays_open().await.0, says);

    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
}

/// The commit of the task is known to be in the pull request, but not what somebody pushed on top.
#[tokio::test]
async fn what_was_taken_out_is_looked_for_below_what_somebody_else_pushed() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let taken_out = fixture.commit_by_hand("added");
    fixture.look_for_commits().await;
    fixture.push_by_hand(&[]);
    fixture.take_out(&taken_out);
    fixture.commit_to_the_pull_request();
    fixture.github.merge(1, Merge::Squash);
    let log_in = fixture.without_login();
    let (why, _) = fixture.stays_open().await;
    assert!(why.starts_with("Nook cannot tell whether"), "{why}");
    log_in();
    let (why, _) = fixture.stays_open().await;
    assert!(why.contains(&taken_out[..12]), "{why}");
}

/// As Cleaned, the tasks that need it would wait for ever, and nobody has told the person yet.
#[tokio::test]
async fn a_clean_says_first_that_more_was_merged_than_the_task_has() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let taken_out = fixture.commit_by_hand("added");
    fixture.look_for_commits().await;
    fixture.push_by_hand(&[]);
    fixture.take_out(&taken_out);
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let refused = fixture.scheduler.clean(project(), id(1)).await.unwrap_err();
    assert!(
        matches!(&refused, Error::MergedWithMore { commit, .. } if *commit == taken_out),
        "{refused:?}"
    );
    assert_eq!(fixture.task().state, TaskState::Passed);

    // The clean lets Nook try again at once, and then it is told everywhere.
    fixture.round().await;
    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
}

/// The person tidied up after the merge. Their commit waited for `c`, and is in what was merged.
#[tokio::test]
async fn a_merged_task_whose_branch_a_person_deleted_is_closed() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    fixture.commit_by_hand("added");
    fixture.look_for_commits().await;
    fixture.push_by_hand(&[]);
    fixture.github.merge(1, Merge::Squash);
    let worktree = fixture.task().worktree;
    let worktree = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "remove", worktree]);
    fixture.repo.git(&["branch", "-q", "-D", "nook/1"]);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged, "{}", task.reason);
}

/// That is in the way of a drop too.
#[tokio::test]
async fn a_merged_task_whose_branch_cannot_be_read_offers_no_drop() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    fixture.github.merge(1, Merge::Squash);
    // It names an object that is not there.
    let branch = fixture.repo.path().join(".git/refs/heads/nook/1");
    fs::write(&branch, format!("{}\n", "1".repeat(40))).unwrap();
    let (_, helps) = fixture.stays_open().await;
    assert_eq!(helps, [ActionKind::Clean]);
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    dropped.await.unwrap_err();
}

/// The gates have not seen it, but nobody took it out.
#[tokio::test]
async fn a_task_is_closed_if_its_branch_has_the_new_commit_that_was_merged() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    fixture.commit_by_hand("added");
    fixture.look_for_commits().await;
    fixture.push_by_hand(&[]);
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
}

/// The gates say nothing anymore about whether it is merged.
#[tokio::test]
async fn a_task_that_was_merged_with_the_pushed_commit_is_closed_whatever_its_gates_say() {
    for (file, verdict) in [("added", TaskState::Passed), ("broken", TaskState::Failed)] {
        let (mut fixture, commit) = Fixture::checks_a_push(file).await;
        fixture.github.merge(1, Merge::Squash);
        fixture.round().await;
        assert_eq!(fixture.task().state, TaskState::Verifying);
        assert_eq!(fixture.status().commit, commit);

        let ended = fixture.gates_end().await;
        assert_eq!(ended.state, verdict, "{}", ended.reason);
        // Nook has never recorded that the pull request has it.
        assert_ne!(ended.pull_request.unwrap().commit, commit);
        fixture.round().await;
        let task = fixture.task();
        assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
        assert!(!task.worktree.exists());
    }
}

#[tokio::test]
async fn a_merged_task_whose_gates_were_stopped_is_left_to_the_user() {
    for has_more in [false, true] {
        let (mut fixture, commit) = Fixture::checks_a_push("added").await;
        let theirs = has_more.then(|| fixture.commit_to_the_pull_request());
        fixture.github.merge(1, Merge::Squash);
        let stopped = fixture.scheduler.stop(&project(), id(1)).await.unwrap();
        assert_eq!(stopped.state, TaskState::Error);
        assert_eq!(stopped.commit, Some(commit));
        fixture.round().await;
        assert_eq!(fixture.status().state, PullRequestState::Merged);
        fixture.round().await;
        let open = fixture.task();
        assert_eq!(open.state, TaskState::Error);
        assert!(stopped.worktree.exists());
        // Nook has nothing to try, so it does not get what somebody else pushed either.
        assert_eq!(fixture.scheduler.why_not_closed(&project(), &open), None);
        let repo = fixture.repo.path().join(".git");
        let has = |commit: String| crate::bases::has_commit(&repo, &commit).unwrap();
        assert!(!theirs.is_some_and(has));
    }
}

#[tokio::test]
async fn a_task_is_closed_if_somebody_pushed_more_before_the_merge() {
    let (mut fixture, commit) = Fixture::checks_a_push("added").await;
    let theirs = fixture.commit_to_the_pull_request();
    fixture.github.merge(1, Merge::Squash);
    assert_eq!(fixture.gates_end().await.commit, Some(commit));

    // Only their commit says that it has the one of the task, and it cannot be fetched for now.
    let ssh = fixture.home.path().join("github/bin/ssh");
    let aside = ssh.with_extension("aside");
    fs::rename(&ssh, &aside).unwrap();
    fixture.round().await;
    assert_eq!(fixture.status().commit, theirs);
    let open = fixture.task();
    assert_eq!(open.state, TaskState::Passed);
    let why = fixture.scheduler.why_not_closed(&project(), &open);
    assert!(why.is_some(), "Nook tries again");
    // As Cleaned, the tasks that need it would wait for ever.
    fixture.scheduler.clean(project(), id(1)).await.unwrap_err();
    assert_eq!(fixture.task().state, TaskState::Passed);

    fs::rename(&aside, &ssh).unwrap();
    fixture.scheduler.close_soon(&project(), id(1));
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged);
    assert!(task.reason.contains("kept the branch"), "{}", task.reason);
}

/// The first question of a round keeps them waiting for the merge, but no later try does.
#[tokio::test]
async fn other_tasks_start_while_nook_gets_what_was_merged() {
    let (mut fixture, _) = Fixture::checks_a_push("added").await;
    fixture.commit_to_the_pull_request();
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    fixture.gates_end().await;

    let home = fixture.home.path();
    let (asked, answer) = (home.join("asked-ssh"), home.join("answer"));
    let ssh = home.join("github/bin/ssh");
    let answers = fs::read_to_string(home.join("github/bin/ssh.body")).unwrap();
    let waits = wait_until_exists(answer.to_str().unwrap());
    let asks = asked.display();
    write_executable(
        &ssh,
        &format!("#!/bin/sh\n: > '{asks}'\n{waits}\n{answers}"),
    );
    let scheduler = fixture.scheduler.clone();
    let cleaned = tokio::spawn(async move { scheduler.clean(project(), id(1)).await });
    let is_asked = move || asked.exists().then_some(()).ok_or("nothing is fetched");
    spawn_blocking(move || wait_until(LONG, is_asked))
        .await
        .unwrap();

    let other = tokio::time::timeout(LONG, fixture.run("echo x > other")).await;
    assert_eq!(other.unwrap().state, TaskState::Passed);
    assert!(!cleaned.is_finished());
    fs::write(answer, "").unwrap();
    assert_eq!(
        cleaned.await.unwrap().unwrap().task.state,
        TaskState::Merged
    );
}

#[tokio::test]
async fn what_somebody_pushed_on_top_is_not_fetched_if_the_commit_is_known_to_be_there() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let theirs = fixture.commit_to_the_pull_request();
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
    let repo = fixture.repo.path().join(".git");
    assert!(!crate::bases::has_commit(&repo, &theirs).unwrap());
}

/// GitHub is asked rarely for a pull request that is not known, so it can be over by then.
#[tokio::test]
async fn a_pull_request_that_was_opened_and_merged_between_two_questions_is_found() {
    let mut fixture = Fixture::without_auto();
    let task = fixture.run("echo ours > code").await;
    fixture.push_by_hand(&[]);
    fixture.follow_opened().await;
    assert_eq!(fixture.github.open("nook/1"), 1);
    fixture.github.merge(1, Merge::Squash);
    let asked = fixture.asks();
    pause();
    advance(INTERVAL).await;
    fixture.follow_opened().await;
    assert_eq!(fixture.asks(), asked + 1, "one question is for both");
    let found = fixture.task().pull_request.unwrap();
    assert_eq!((found.number, Some(found.commit)), (1, task.commit));

    tokio::time::resume();
    fixture.round().await;
    let closed = fixture.task();
    assert_eq!(
        (closed.state, &*closed.reason),
        (TaskState::Merged, "PR #1")
    );
    assert!(!closed.worktree.exists());
}

#[tokio::test]
async fn only_an_open_pull_request_or_one_that_was_merged_with_the_commit_is_taken() {
    type Happens = fn(&Fixture);
    let closed: Happens = |fixture| fixture.github.close(1);
    let with_another: Happens = |fixture| {
        fixture.commit_to_the_pull_request();
        fixture.github.merge(1, Merge::Squash);
    };
    let merged: Happens = |fixture| fixture.github.merge(1, Merge::Squash);
    // The changes are not in `main` with that.
    let into_another: Happens = |fixture| {
        fixture.github.set_base(1, "staging");
        fixture.github.merge(1, Merge::Squash);
    };
    let opened_again: Happens = |fixture| {
        fixture.github.merge(1, Merge::Squash);
        assert_eq!(fixture.github.open("nook/1"), 2);
    };
    for (happens, taken) in [
        (closed, None),
        (with_another, None),
        (into_another, None),
        (merged, Some(1)),
        (opened_again, Some(2)),
    ] {
        let fixture = Fixture::without_auto().opened_by_a_person().await;
        happens(&fixture);
        fixture.follow_opened().await;
        let number = fixture.task().pull_request.map(|it| it.number);
        assert_eq!(number, taken);
    }
}

/// Only the settings say which branch it had to be merged into.
#[tokio::test]
async fn while_the_settings_cannot_be_read_an_open_pull_request_is_found_and_a_merged_one_later() {
    for is_merged in [false, true] {
        let fixture = Fixture::without_auto().opened_by_a_person().await;
        if is_merged {
            fixture.github.merge(1, Merge::Squash);
        }
        let settings = fixture.home.nook_dir().join("nook.toml");
        let text = fs::read_to_string(&settings).unwrap();
        fs::write(&settings, "not = [valid").unwrap();
        fixture.follow_opened().await;
        assert_eq!(fixture.task().pull_request.is_some(), !is_merged);

        fs::write(&settings, text).unwrap();
        pause();
        advance(INTERVAL).await;
        fixture.follow_opened().await;
        assert_eq!(fixture.task().pull_request.unwrap().number, 1);
        tokio::time::resume();
    }
}

/// Otherwise another pull request would show the same changes again.
#[tokio::test]
async fn nook_opens_no_pull_request_for_what_a_person_had_merged_already() {
    let mut fixture = Fixture::new().opened_by_a_person().await;
    fixture.github.merge(1, Merge::Squash);
    let pushes = fixture.github.pushes().len();
    let scheduler = fixture.scheduler.clone();
    spawn_blocking(move || scheduler.push_unasked(&project(), id(1)))
        .await
        .unwrap();
    let task = fixture.task();
    assert_eq!(task.push_failed, None);
    assert_eq!(task.pull_request.map(|it| it.commit), task.commit);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    assert_eq!(fixture.github.pushes().len(), pushes);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
}

/// Git can have removed the remote branch after the merge, and then nothing but this answer tells Nook
/// that a person has pushed the commit.
#[tokio::test]
async fn p_says_that_it_is_merged_already_and_lets_nook_follow_that() {
    let mut fixture = Fixture::without_auto().opened_by_a_person().await;
    fixture.github.merge(1, Merge::Squash);
    let on_remote = "refs/remotes/origin/nook/1";
    fixture.repo.git(&["update-ref", "-d", on_remote]);
    fixture.follow_opened().await;
    assert_eq!(fixture.task().pull_request, None);

    let plan = fixture.scheduler.plan_pull_request(project(), id(1));
    let refused = plan.await.unwrap_err().to_string();
    let expected = "pull request #1 was merged with the last commit of task 1 already, so there is \
                    nothing to push";
    assert_eq!(refused, expected);
    assert_eq!(fixture.task().pull_request.unwrap().number, 1);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
}

/// Nook does not look by itself for another one than the closed one that it knows.
#[tokio::test]
async fn p_finds_the_merged_pull_request_that_a_person_opened_after_a_closed_one() {
    let mut fixture = Fixture::without_auto().opened_by_a_person().await;
    fixture.follow_opened().await;
    fixture.github.close(1);
    fixture.round().await;
    assert_eq!(fixture.status().state, PullRequestState::Closed);
    assert_eq!(fixture.github.open("nook/1"), 2);
    fixture.github.merge(2, Merge::Squash);

    let plan = fixture.scheduler.plan_pull_request(project(), id(1));
    plan.await.unwrap_err();
    fixture.round().await;
    let task = fixture.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #2"));
}
