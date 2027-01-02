use nook_test_support::wait_while_exists;

use super::*;
use crate::Error;
use crate::records::task::Seen;
use crate::service::cause::{ActionKind, CauseKind};

fn gate() -> String {
    let waits = wait_while_exists("\"$HOME/hold\"");
    format!("{{ {waits}; [ ! -e broken ]; }}")
}

impl Fixture {
    /// The gates of task 1 run on a commit with `file` that a person has pushed since. Returns that
    /// commit too.
    async fn checks_a_push(file: &str) -> (Self, String) {
        let fixture = Self::with_gate(&gate());
        let task = fixture.run("echo ours > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fixture.push(id(1)).await;
        let commit = fixture.commit_by_hand(file);
        fixture.push_by_hand(&[]);
        fs::write(fixture.home.path().join("hold"), "").unwrap();
        fixture.recheck().await;
        let task = fixture.task();
        assert_eq!((task.state, task.runs), (TaskState::Verifying, 2));
        (fixture, commit)
    }

    async fn gates_end(&self) -> Task {
        fs::remove_file(self.home.path().join("hold")).unwrap();
        self.scheduler.wait(&project(), id(1)).await.unwrap()
    }

    /// Nook does not know the pull request 1 of the person.
    async fn opened_by_a_person(self) -> Self {
        let task = self.run("echo ours > code").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.push_by_hand(&[]);
        assert_eq!(self.github.open("nook/1"), 1);
        self
    }

    fn without_login(&self) -> impl FnOnce() + use<> {
        let ssh = self.home.path().join("github/bin/ssh");
        let aside = ssh.with_extension("aside");
        fs::rename(&ssh, &aside).unwrap();
        move || fs::rename(aside, ssh).unwrap()
    }

    async fn p_refuses(&self) -> String {
        let plan = self.scheduler.plan_pull_request(project(), id(1));
        plan.await.unwrap_err().to_string()
    }

    /// What the second try says that failed to close the merged task 1, and what helps.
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

    fn take_out(&self, commit: &str) {
        let worktree = self.task().worktree;
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), commit);
        git(&worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    }

    /// A person has pushed a commit to pull request 1 since, and Nook knows that. Returns that
    /// commit too.
    async fn has_a_push() -> (Self, String) {
        let fixture = Self::with_pull_request("echo ours > code").await;
        let commit = fixture.commit_by_hand("added");
        fixture.push_by_hand(&[]);
        fixture.passes_with_it().await;
        fixture.push(id(1)).await;
        assert_eq!(fixture.task().pull_request.unwrap().commit, commit);
        (fixture, commit)
    }

    /// The person moved the branch back to before their commit, and let the gates run on that with
    /// `c`. The pull request still has the commit.
    async fn moved_back() -> (Self, String) {
        let (fixture, commit) = Self::has_a_push().await;
        fixture.take_out(&commit);
        fixture.passes_with_it().await;
        (fixture, commit)
    }

    /// People move a branch like this after a merge.
    fn reset_to_base(&self) {
        let worktree = self.task().worktree;
        let ssh = self.home.path().join("github/bin/ssh");
        let ssh = format!("core.sshCommand={}", ssh.display());
        let fetch = ["-c", &ssh, "-c", "ssh.variant=simple", "fetch", "--quiet"];
        git(&worktree, &[&fetch[..], &["origin"]].concat());
        git(&worktree, &["reset", "--quiet", "--hard", "origin/main"]);
    }
}

async fn is_woken(loop_: &tokio::sync::Notify) -> bool {
    tokio::select! {
        biased;
        () = loop_.notified() => true,
        () = std::future::ready(()) => false,
    }
}

const HAS_IT: &str = "pull request #1 was merged with the last commit of task 1 already, so there is \
                      nothing to push";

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

#[tokio::test]
async fn while_nook_cannot_tell_whether_the_commit_was_merged_p_is_refused_and_a_drop_works() {
    let (mut fixture, _) = Fixture::checks_a_push("added").await;
    fixture.commit_to_the_pull_request();
    fixture.github.set_base(1, "staging");
    fixture.github.merge(1, Merge::Squash);
    fixture.gates_end().await;
    let log_in = fixture.without_login();
    let (why, helps) = fixture.stays_open().await;
    assert!(why.starts_with("nook cannot tell whether"), "{why}");
    assert_eq!(helps, [ActionKind::Clean, ActionKind::Drop]);
    let refused = fixture.p_refuses().await;
    assert!(refused.contains("nook cannot tell whether"), "{refused}");
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    assert_eq!(dropped.await.unwrap().task.state, TaskState::Dropped);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    log_in();
}

#[tokio::test]
async fn no_second_pull_request_is_opened_for_what_was_merged_with_more_on_top() {
    for by_itself in [false, true] {
        let mut fixture = Fixture::without_auto().opened_by_a_person().await;
        fixture.commit_to_the_pull_request();
        fixture.github.merge(1, Merge::Squash);
        let log_in = fixture.without_login();
        let refused = fixture.p_refuses().await;
        assert!(refused.contains("nook cannot tell whether"), "{refused}");
        assert_eq!(fixture.task().pull_request, None);

        log_in();
        if by_itself {
            fixture.nook_pushes().await;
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
    let fixture = Fixture::without_auto().opened_by_a_person().await;
    fixture.github.set_base(1, "staging");
    fixture.github.merge(1, Merge::Squash);
    let plan = fixture.scheduler.plan_pull_request(project(), id(1));
    assert_eq!(plan.await.unwrap().target.pull_request, None);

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

#[tokio::test]
async fn a_task_from_which_a_person_took_a_merged_commit_away_stays_open() {
    for (by_itself, was_closed) in [(false, false), (true, false), (false, true)] {
        let (mut fixture, second) = Fixture::moved_back().await;
        if was_closed {
            fixture.github.close(1);
            fixture.round().await;
            assert_eq!(fixture.status().state, PullRequestState::Closed);
            fixture.github.reopen(1);
        }
        fixture.github.merge(1, Merge::Squash);
        if by_itself {
            fixture.nook_pushes().await;
            assert_eq!(fixture.task().push_failed, None);
        } else {
            assert_eq!(fixture.p_refuses().await, HAS_IT);
        }
        let (why, helps) = fixture.stays_open().await;
        let says = format!(
            "pull request #1 was merged, and it had commit {}, which the task does not have \
             anymore; look at what was merged, and then close the task",
            &second[..12]
        );
        assert_eq!(why, says);
        assert_eq!(helps, [ActionKind::Clean, ActionKind::Drop]);

        let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();
        assert_eq!(cleaned.task.state, TaskState::Cleaned);
    }
}

#[tokio::test]
async fn a_task_is_closed_if_its_branch_was_moved_back_and_pushed_with_force() {
    let (mut fixture, _) = Fixture::moved_back().await;
    fixture.push_by_hand(&["--force"]);
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
}

#[tokio::test]
async fn a_task_is_closed_if_git_has_pruned_what_was_taken_out() {
    let (mut fixture, taken_out) = Fixture::moved_back().await;
    fixture.push_by_hand(&["--force"]);
    let expire = ["reflog", "expire", "--expire=now", "--all"];
    fixture.repo.git(&expire);
    fixture.repo.git(&["prune", "--expire=now"]);
    let repo = fixture.repo.path().join(".git");
    assert!(!crate::repository::bases::has_commit(&repo, &taken_out).unwrap());
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
}

#[tokio::test]
async fn a_task_is_closed_if_its_branch_was_only_moved_back() {
    let (mut fixture, commit) = Fixture::has_a_push().await;
    fixture.take_out(&commit);
    fixture.look_for_commits().await;
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged, "{}", task.reason);
}

#[tokio::test]
async fn a_merged_task_is_closed_after_a_reset_to_the_base_branch() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let commit = fixture.commit_by_hand("added");
    fixture.look_for_commits().await;
    assert_eq!(fixture.task().by_hand.unwrap().commit, commit);
    fixture.push_by_hand(&[]);
    fixture.github.merge(1, Merge::Squash);
    fixture.reset_to_base();
    fixture.look_for_commits().await;
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged, "{}", task.reason);
}

#[tokio::test]
async fn a_commit_of_the_base_branch_keeps_no_merged_task_open() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    let of_base = fixture.commit_on_github(|clone| {
        clone.write("other", "by others\n");
    });
    let commit = fixture.commit_by_hand("guarded");
    fixture.push_by_hand(&[]);
    fixture.recheck().await;
    let checked = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(checked.state, TaskState::NeedsReview, "{}", checked.reason);

    fixture.reset_to_base();
    fixture.look_for_commits().await;
    assert_eq!(fixture.task().by_hand.unwrap().commit, of_base);
    let verdict = Verdict::Rejected {
        reason: "wrong".to_owned(),
    };
    let rejected = fixture
        .scheduler
        .decide(project(), id(1), Some(2), verdict)
        .await;
    assert_eq!(rejected.unwrap().0.state, TaskState::Failed);
    let back = ["reset", "--quiet", "--hard", &commit];
    git(&fixture.task().worktree, &back);

    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    let clone = TestRepo::init(fixture.home.path().join("updated"));
    clone.set_user();
    clone.git(&["pull", "-q", remote, "nook/1"]);
    clone.git(&["pull", "-q", "--no-rebase", "--no-edit", remote, "main"]);
    clone.git(&["push", "-q", remote, "HEAD:nook/1"]);
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged, "{}", task.reason);
}

#[tokio::test]
async fn p_does_not_let_nook_forget_the_merge_before_a_clean() {
    let (mut fixture, _) = Fixture::checks_a_push("added").await;
    fixture.github.merge(1, Merge::Squash);
    fixture.lock_worktree("lock");
    fixture.gates_end().await;
    fixture.round().await;
    assert_eq!(fixture.status().state, PullRequestState::Merged);
    let events = fixture.events();
    assert_eq!(fixture.p_refuses().await, HAS_IT);
    assert_eq!(fixture.events(), events, "nothing is recorded");
    fixture.lock_worktree("unlock");
    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(cleaned.task.state, TaskState::Merged);
}

#[tokio::test]
async fn whoever_finds_the_merge_lets_nook_ask_about_it_at_once_and_does_not_look_again() {
    for by_itself in [false, true] {
        for is_followed in [false, true] {
            let fixture = if is_followed {
                let (fixture, _) = Fixture::checks_a_push("added").await;
                fixture.gates_end().await;
                fixture
            } else {
                Fixture::new().opened_by_a_person().await
            };
            fixture.github.merge(1, Merge::Squash);
            let shared = &fixture.scheduler.0;
            is_woken(&shared.pushed).await;
            is_woken(&shared.to_push).await;
            if by_itself {
                fixture.nook_pushes().await;
            } else {
                fixture.p_refuses().await;
            }
            // By itself, Nook asks about one that it follows only in the next round. Otherwise the two
            // loops would wake each other without end if the merge cannot be recorded.
            let asks_at_once = !(by_itself && is_followed);
            assert_eq!(is_woken(&shared.pushed).await, asks_at_once);
            assert!(!is_woken(&shared.to_push).await);
        }
    }
}

#[tokio::test]
async fn p_lets_nook_follow_a_closed_pull_request_that_was_opened_again_and_merged() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    fixture.github.close(1);
    fixture.round().await;
    let plan = fixture.scheduler.plan_fix(project(), id(1), 0).await;
    let faults = plan.unwrap().faults.into_iter().map(|it| it.fault);
    let again = "echo more > code".to_owned();
    let fix = { &fixture.scheduler }.fix(project(), id(1), faults.collect(), again, 0, None);
    fix.await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.github.reopen(1);
    fixture.push_by_hand(&[]);
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    assert_eq!(fixture.status().state, PullRequestState::Closed);

    assert_eq!(fixture.p_refuses().await, HAS_IT);
    fixture.round().await;
    let task = fixture.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
/// Otherwise the person would hear of a merge, and a merged task could be closed.
#[tokio::test]
async fn a_clean_says_first_that_a_merged_task_ran_again() {
    let (mut fixture, _) = Fixture::moved_back().await;
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.task();
    let run = Some(task.runs + 1);

    let seen = Seen { task: task.id, run };
    let error = fixture.scheduler.clean(project(), seen).await.unwrap_err();

    assert!(matches!(error, Error::TaskRanAgain { .. }), "{error}");
    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[tokio::test]
async fn a_clean_says_first_that_more_was_merged_than_the_task_has() {
    let (mut fixture, taken_out) = Fixture::moved_back().await;
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let refused = fixture.scheduler.clean(project(), id(1)).await.unwrap_err();
    assert!(
        matches!(&refused, Error::MergedWithMore { commit, .. } if *commit == taken_out),
        "{refused:?}"
    );
    assert_eq!(fixture.task().state, TaskState::Passed);

    fixture.round().await;
    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
}

#[tokio::test]
async fn a_merged_task_whose_branch_cannot_be_read_offers_no_drop() {
    let mut fixture = Fixture::with_pull_request("echo ours > code").await;
    fixture.github.merge(1, Merge::Squash);
    let branch = fixture.repo.path().join(".git/refs/heads/nook/1");
    fs::write(&branch, format!("{}\n", "1".repeat(40))).unwrap();
    let (_, helps) = fixture.stays_open().await;
    assert_eq!(helps, [ActionKind::Clean]);
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    dropped.await.unwrap_err();
}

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
        assert_eq!(fixture.scheduler.why_not_closed(&project(), &open), None);
        let repo = fixture.repo.path().join(".git");
        let has = |commit: String| crate::repository::bases::has_commit(&repo, &commit).unwrap();
        assert!(!theirs.is_some_and(has));
    }
}

#[tokio::test]
async fn a_task_is_closed_if_somebody_pushed_more_before_the_merge() {
    let (mut fixture, commit) = Fixture::checks_a_push("added").await;
    let theirs = fixture.commit_to_the_pull_request();
    fixture.github.merge(1, Merge::Squash);
    assert_eq!(fixture.gates_end().await.commit, Some(commit));

    let ssh = fixture.home.path().join("github/bin/ssh");
    let aside = ssh.with_extension("aside");
    fs::rename(&ssh, &aside).unwrap();
    fixture.round().await;
    assert_eq!(fixture.status().commit, theirs);
    let open = fixture.task();
    assert_eq!(open.state, TaskState::Passed);
    let why = fixture.scheduler.why_not_closed(&project(), &open);
    assert!(why.is_some(), "nook tries again");
    fixture.scheduler.clean(project(), id(1)).await.unwrap_err();
    assert_eq!(fixture.task().state, TaskState::Passed);

    fs::rename(&aside, &ssh).unwrap();
    fixture.scheduler.close_soon(&project(), id(1));
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged);
    assert!(task.reason.contains("kept the branch"), "{}", task.reason);
}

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
    assert!(!crate::repository::bases::has_commit(&repo, &theirs).unwrap());
}

#[tokio::test]
async fn nook_opens_no_pull_request_for_what_a_person_had_merged_already() {
    let mut fixture = Fixture::new().opened_by_a_person().await;
    fixture.github.merge(1, Merge::Squash);
    let pushes = fixture.github.pushes().len();
    fixture.nook_pushes().await;
    let task = fixture.task();
    assert_eq!(task.push_failed, None);
    assert_eq!(task.pull_request.map(|it| it.commit), task.commit);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    assert_eq!(fixture.github.pushes().len(), pushes);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
}

#[tokio::test]
async fn p_says_that_it_is_merged_already_and_lets_nook_follow_that() {
    let mut fixture = Fixture::without_auto().opened_by_a_person().await;
    fixture.github.merge(1, Merge::Squash);
    assert_eq!(fixture.p_refuses().await, HAS_IT);
    assert_eq!(fixture.task().pull_request.unwrap().number, 1);
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
}

#[tokio::test]
async fn p_finds_the_merged_pull_request_that_a_person_opened_after_a_closed_one() {
    let mut fixture = Fixture::without_auto().opened_by_a_person().await;
    fixture.push(id(1)).await;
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
