//! Tests of where a task starts that needs the changes of others.

use tokio::sync::watch;

use super::*;
use crate::dependency::{Blocker, BlockerStatus};
use crate::event::{Event, Verdict};
use crate::fix::Fault;
use crate::issue::event::BlockersChanged;
use crate::issue::known::IssueRef;
use crate::scheduler::Controls;
use crate::{changes, terminal};

pub(super) const EVERY_WAY: [Merge; 3] = [Merge::Commit, Merge::Squash, Merge::Rebase];

impl Fixture {
    /// Requests a task that needs those in `after`, and whose agent runs `script`.
    pub(super) async fn request_after(&self, after: &[u64], script: &str) -> TaskId {
        let new = NewTask {
            after: after.iter().copied().map(id).collect(),
            ..NewTask::new(project(), Work::Prompt(script.to_owned()))
        };
        self.scheduler.request(new).await.unwrap().id
    }

    /// Runs such a task, which passes. Returns its details.
    pub(super) async fn pass_after(&self, after: &[u64], script: &str) -> TaskDetails {
        let id = self.request_after(after, script).await;
        let task = self.scheduler.wait(&project(), id).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.details_of(id.get()).await
    }

    pub(super) async fn details_of(&self, number: u64) -> TaskDetails {
        let project = project();
        let details = self.scheduler.task_details(&project, id(number));
        details.await.unwrap()
    }

    /// Task 1, which changed the protected file and was approved.
    async fn with_a_guarded_change() -> Self {
        let fixture = Self::new();
        let task = fixture.run("echo mine > code; echo mine > guarded").await;
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        fixture.approve(1).await;
        fixture
    }

    pub(super) async fn approve(&self, number: u64) {
        let verdict = Verdict::Approved { reason: None };
        let decided = self.scheduler.decide(project(), id(number), None, verdict);
        decided.await.unwrap();
    }

    /// Merges pull request `number`, and lets Nook hear of it. Returns the commit of `main`
    /// on GitHub.
    pub(super) async fn merge_and_ask(&mut self, number: u64, how: Merge) -> String {
        self.github.merge(number, how);
        self.round().await;
        let task = self.store().task(id(number)).unwrap();
        assert_eq!(task.state, TaskState::Merged, "{how:?}");
        self.github.branch("main").unwrap()
    }

    /// Waits until the task cannot start because of a conflict. Returns the reason.
    async fn conflict_of(&self, number: u64) -> String {
        let store = self.store();
        let found = spawn_blocking(move || {
            wait_until(LONG, || {
                let task = store.task(id(number)).unwrap();
                match task.open_conflict() {
                    Some(conflict) => Ok(conflict.to_string()),
                    None => Err((task.state, task.reason)),
                }
            })
        });
        found.await.unwrap()
    }

    /// Every ref under `prefix`, with its commit.
    fn refs(&self, prefix: &str) -> String {
        let format = "--format=%(refname:short) %(objectname)";
        self.repo.git(&["for-each-ref", format, prefix])
    }

    /// The parents of `commit`.
    pub(super) fn parents(&self, commit: &str) -> String {
        self.repo.git(&["log", "-1", "--format=%P", commit])
    }

    pub(super) fn file_at(&self, commit: &str, path: &str) -> String {
        self.repo.git(&["show", &format!("{commit}:{path}")])
    }
}

/// The files that the task changed itself.
pub(super) fn changed(details: &TaskDetails) -> Vec<&str> {
    let files = &details.diff.as_ref().unwrap().files;
    files.iter().map(|file| file.path.as_str()).collect()
}

/// The commit that the task started at, and the tasks whose changes that has.
pub(super) fn start(details: &TaskDetails) -> (&str, Vec<u64>) {
    let start = details.start.as_ref().unwrap();
    let contains = start.contains.iter().map(|id| id.get()).collect();
    (&start.commit, contains)
}

#[tokio::test]
async fn a_task_starts_at_the_commit_of_one_that_is_not_merged() {
    let fixture = Fixture::with_a_guarded_change().await;
    let main = fixture.repo.head();

    let second = fixture.pass_after(&[1], "echo more > added").await;

    let first = fixture.task().commit.unwrap();
    assert_eq!(start(&second), (&*first, vec![1]));
    assert_eq!(changed(&second), ["added"]);
    assert_eq!(second.signals, []);
    let patch = fixture.diff();
    assert!(!patch.contains("guarded"), "{patch}");
    let commit = second.commit.unwrap();
    assert_eq!(fixture.file_at(&commit, "code"), "mine");
    assert_eq!(fixture.repo.head(), main);
}

#[tokio::test]
async fn a_task_has_a_merged_change_that_the_branch_here_does_not_have() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_a_guarded_change().await;
        let main = fixture.repo.head();
        fixture.push(id(1)).await;
        let on_github = fixture.merge_and_ask(1, how).await;

        let second = fixture.pass_after(&[1], "echo more > added").await;

        assert_eq!(start(&second), (&*on_github, vec![1]), "{how:?}");
        assert_eq!(changed(&second), ["added"], "{how:?}");
        assert_eq!(second.signals, [], "{how:?}");
        let commit = second.commit.unwrap();
        assert_eq!(fixture.file_at(&commit, "guarded"), "mine", "{how:?}");
        let expected = format!("main {main}\nnook/2 {commit}");
        assert_eq!(fixture.refs("refs/heads"), expected, "{how:?}");
    }
}

#[tokio::test]
async fn a_task_starts_at_the_branch_here_if_that_has_the_merged_change() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.merge_and_ask(1, how).await;
        let remote = fixture.github.repository();
        let pull = ["pull", "-q", "--ff-only", remote.to_str().unwrap(), "main"];
        fixture.repo.git(&pull);
        fixture.repo.write("local", "x\n");
        let main = fixture.repo.commit("not on GitHub yet");

        let second = fixture.pass_after(&[1], "echo more > added").await;

        assert_eq!(start(&second), (&*main, vec![1]), "{how:?}");
        assert_eq!(changed(&second), ["added"], "{how:?}");
    }
}

#[tokio::test]
async fn a_change_that_was_merged_into_another_branch_comes_from_its_task() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.merge_and_ask(1, Merge::Squash).await;
    let first = fixture.task();
    let elsewhere = PullRequestStatus {
        base: "release".to_owned(),
        ..first.pull_request_status.unwrap()
    };
    let observed = Event::PullRequestObserved(Box::new(elsewhere));
    fixture.store().record(id(1), observed).unwrap();

    let second = fixture.pass_after(&[1], "echo more > added").await;

    assert_eq!(start(&second), (&*first.commit.unwrap(), vec![1]));
}

/// What a user sees on GitHub if they push the second task while the first is open, and
/// merge that one then: the files in the diff of the second, before and after, and whether
/// it has a conflict.
#[tokio::test]
async fn how_the_first_is_merged_decides_what_the_pull_request_of_the_second_shows() {
    let both = "added\ncode\nguarded";
    for (how, shown, conflicts) in [
        (Merge::Commit, "added\ncode", false),
        (Merge::Squash, both, true),
        (Merge::Rebase, both, true),
    ] {
        let mut fixture = Fixture::with_a_guarded_change().await;
        fixture.push(id(1)).await;
        let script = "echo more > added; echo ours > code";
        fixture.pass_after(&[1], script).await;
        fixture.push(id(2)).await;
        let on_github = fixture.github.repository();
        let files = || {
            let diff = ["diff", "--name-only", "main...nook/2"];
            nook_test_support::git(&on_github, &diff)
        };
        assert_eq!(files(), both, "{how:?}");

        let main = fixture.merge_and_ask(1, how).await;

        assert_eq!(files(), shown, "{how:?}");
        let second = fixture.store().task(id(2)).unwrap();
        let problems = second.pull_request_problems();
        assert_eq!(!problems.is_empty(), conflicts, "{how:?}: {problems:?}");
        if !conflicts {
            continue;
        }

        // The fix merges the base branch. The change of the first task that is in there still
        // does not count as one of the second.
        let merge = format!("git merge -q {main} || true; echo ours > code; git commit -qam Merge");
        let scheduler = &fixture.scheduler;
        let faults: Vec<Fault> = scheduler.plan_fix(project(), id(2)).await.unwrap().faults();
        let fix = scheduler.fix(project(), id(2), faults, merge, None);
        fix.await.unwrap();
        let task = scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{how:?}: {}", task.reason);
        let second = fixture.details_of(2).await;
        assert_eq!(second.diff.as_ref().unwrap().base_commit, main, "{how:?}");
        assert_eq!(changed(&second), ["added", "code"], "{how:?}");
        fixture.push(id(2)).await;
        assert_eq!(files(), "added\ncode", "{how:?}");
    }
}

#[tokio::test]
async fn a_task_starts_at_a_merge_of_the_changes_that_it_needs() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_pull_request("echo one > one").await;
        let one = fixture.task().commit.unwrap();
        let two = fixture.pass_after(&[], "echo two > two").await;
        let two = two.commit.unwrap();

        // The order of the numbers counts, not that of the user.
        let third = fixture.pass_after(&[2, 1], "echo three > three").await;
        let (commit, contains) = start(&third);
        assert_eq!(contains, [1, 2]);
        assert_eq!(fixture.parents(commit), format!("{one} {two}"));
        assert_eq!(changed(&third), ["three"]);

        // One of them is merged.
        let main = fixture.merge_and_ask(1, how).await;
        let fourth = fixture.pass_after(&[1, 2], "echo four > four").await;
        let (commit, _) = start(&fourth);
        assert_eq!(fixture.parents(commit), format!("{main} {two}"), "{how:?}");
        assert_eq!(changed(&fourth), ["four"], "{how:?}");
        assert_eq!(fixture.file_at(commit, "one"), "one", "{how:?}");
    }
}

#[tokio::test]
async fn a_merged_task_does_not_conflict_with_one_that_was_made_on_top_of_it() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        let second = fixture.pass_after(&[1], "echo ours > code").await;
        fixture.merge_and_ask(1, how).await;

        let third = fixture.pass_after(&[1, 2], "echo more > added").await;

        let second = second.commit.unwrap();
        assert_eq!(start(&third), (&*second, vec![1, 2]), "{how:?}");
    }
}

#[tokio::test]
async fn tasks_that_conflict_keep_another_from_starting_until_one_is_corrected() {
    let mut fixture = Fixture::with_pull_request("echo one > code").await;
    fixture.pass_after(&[], "echo two > code").await;
    fixture.pass_after(&[], "echo alone > alone").await;
    let refs = fixture.refs("refs");
    let worktrees = fixture.repo.git(&["worktree", "list"]);
    let script = "echo more > added";

    fixture.request_after(&[1, 2, 3], script).await;

    let says = "the changes of task 1 and task 2 conflict in code";
    assert_eq!(fixture.conflict_of(4).await, says);
    let task = fixture.store().task(id(4)).unwrap();
    assert_eq!((task.state, &*task.reason), (TaskState::Waiting, says));
    assert_eq!(fixture.refs("refs"), refs);
    assert_eq!(fixture.repo.git(&["worktree", "list"]), worktrees);
    assert!(!task.worktree.exists());

    // One that still has the same commit solves nothing.
    fixture.talk().await;
    fixture.say("true").await;
    assert_eq!(fixture.conflict_of(4).await, says);

    // After a merge it is another conflict, with the base branch.
    fixture.merge_and_ask(1, Merge::Squash).await;
    let store = fixture.store();
    let merged = "the changes of task 1 (merged) and task 2 conflict in code";
    let found = spawn_blocking(move || {
        wait_until(LONG, || {
            let reason = store.task(id(4)).unwrap().reason;
            (reason == merged).then_some(()).ok_or(reason)
        });
    });
    found.await.unwrap();

    let started = fixture.scheduler.start_conversation(project(), id(2));
    started.await.unwrap();
    let length = NonZeroU16::new(80).unwrap();
    let size = TerminalSize {
        rows: length,
        cols: length,
    };
    let attached = fixture.scheduler.attach(project(), id(2), size);
    let corrected = b"echo one > code; echo two > other\r".to_vec();
    attached.await.unwrap().keyboard.send(corrected).await;

    let task = fixture.scheduler.wait(&project(), id(4)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let fourth = fixture.details_of(4).await;
    assert_eq!(changed(&fourth), ["added"]);
    let commit = fourth.commit.unwrap();
    assert_eq!(fixture.file_at(&commit, "other"), "two");
    assert_eq!(fixture.file_at(&commit, "alone"), "alone");
}

#[tokio::test]
async fn a_conflict_does_not_name_a_task_that_has_no_part_in_it() {
    let fixture = Fixture::new();
    for script in ["echo alone > alone", "echo one > code", "echo two > code"] {
        fixture.pass_after(&[], script).await;
    }

    fixture.request_after(&[1, 2, 3], "true").await;

    let says = "the changes of task 2 and task 3 conflict in code";
    assert_eq!(fixture.conflict_of(4).await, says);
}

/// The run that finds a conflict is over a moment after it recorded that, and the task may
/// run again by then.
#[tokio::test]
async fn a_run_that_is_over_leaves_the_controls_of_a_later_one_alone() {
    let fixture = Fixture::new();
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let task = fixture.request_after(&[], &wait).await;
    let later = Controls {
        interrupt: watch::channel(false).0,
        terminal: terminal::channel().1,
        changes: changes::Shared::default(),
        takes_slot: true,
    };
    let insert = |controls| {
        let mut running = fixture.scheduler.running();
        let running = running.as_mut().unwrap();
        running.controls.insert((project(), task), controls)
    };
    let _of_this_run = insert(later).unwrap();
    let mut ended = fixture.scheduler.0.ended.subscribe();

    fs::write(go, "").unwrap();
    ended.changed().await.unwrap();

    assert!(!fixture.scheduler.is_over(&project(), task).unwrap());
}

#[tokio::test]
async fn the_settings_that_an_earlier_task_changes_apply_after_the_merge() {
    let fixture = Fixture::new();
    let script = r#"printf '[[gate]]\nname = "new"\ncommand = "false"\n' >> nook.toml"#;
    let task = fixture.run(script).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    fixture.approve(1).await;

    let second = fixture.pass_after(&[1], "echo more > added").await;

    let checks: Vec<_> = { second.checks.iter() }
        .map(|check| &*check.result.name)
        .collect();
    assert_eq!(checks, ["test"]);
    let commit = second.commit.unwrap();
    assert!(fixture.file_at(&commit, "nook.toml").contains("new"));
}

#[tokio::test]
async fn a_change_that_cannot_be_fetched_ends_in_an_error_and_a_retry_gets_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let on_github = fixture.merge_and_ask(1, Merge::Squash).await;
    let refs = fixture.refs("refs");
    let (repository, away) = (
        fixture.github.repository(),
        fixture.home.path().join("away"),
    );
    fs::rename(&repository, &away).unwrap();

    let second = fixture.request_after(&[1], "echo more > added").await;
    let task = fixture.scheduler.wait(&project(), second).await.unwrap();

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!(fixture.refs("refs"), refs);
    assert!(!task.worktree.exists());

    fs::rename(&away, &repository).unwrap();
    let retried = fixture.scheduler.retry(project(), second, None, None);
    retried.await.unwrap();
    let task = fixture.scheduler.wait(&project(), second).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*on_github, vec![1]));
}

impl Fixture {
    /// A task that needs those in `after`, as a daemon leaves it that is killed right after it
    /// made the worktree: nothing says where its branch started. Its agent makes the file
    /// `added` when it is retried. Returns where it started.
    async fn cut_short_after(&self, after: &[u64]) -> String {
        let go = self.home.path().join("go");
        let script = format!("test -e '{}' || exit 1; echo more > added", go.display());
        let task = self.request_after(after, &script).await;
        let ended = self.scheduler.wait(&project(), task).await.unwrap();
        assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
        let details = self.details_of(task.get()).await;
        let forget = format!(
            "DROP TRIGGER events_are_not_deleted;
             DELETE FROM events
                 WHERE task_id = {task} AND kind IN ('worktree_created', 'changes_taken');"
        );
        self.store().conn().execute_batch(&forget).unwrap();
        assert!(self.details_of(task.get()).await.start.is_none());
        fs::write(go, "").unwrap();
        start(&details).0.to_owned()
    }

    async fn retried(&self, number: u64) -> Task {
        let retried = self.scheduler.retry(project(), id(number), None, None);
        retried.await.unwrap();
        self.scheduler.wait(&project(), id(number)).await.unwrap()
    }

    /// The commit from GitHub that is recorded with the worktree of task 2.
    fn recorded_from_github(&self) -> Option<String> {
        let events = self.store().events(id(2)).unwrap().into_iter();
        let mut created = events.filter_map(|recorded| match recorded.event {
            Event::WorktreeCreated(created) => Some(created.from_github),
            _ => None,
        });
        created.next().expect("the worktree is recorded")
    }

    /// Brings `main` here to where it is on GitHub, and adds a commit.
    fn go_on_here(&self) {
        let remote = self.github.repository();
        let pull = ["pull", "-q", "--ff-only", remote.to_str().unwrap(), "main"];
        self.repo.git(&pull);
        self.repo.write("local", "x\n").commit("go on");
    }
}

/// The daemon was killed between making the worktree and recording where it started.
#[tokio::test]
async fn a_retry_finds_what_a_branch_has_whose_start_was_not_recorded() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    let started = fixture.cut_short_after(&[1]).await;
    fixture.go_on_here();

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*started, vec![1]));
    assert_eq!(changed(&second), ["added"]);
    let waits = "it waits for the merge of task 1";
    assert_eq!(task.too_early().as_deref(), Some(waits));
}

#[tokio::test]
async fn a_retry_finds_the_merge_that_a_branch_started_at_and_that_was_not_recorded() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.pass_after(&[], "echo two > two").await;
    let started = fixture.cut_short_after(&[1, 2]).await;
    // So that Nook makes another commit of the same merge.
    fixture.repo.git(&["config", "user.name", "Another"]);

    let task = fixture.retried(3).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let third = fixture.details_of(3).await;
    assert_eq!(start(&third), (&*started, vec![1, 2]));
    assert_eq!(changed(&third), ["added"]);
    let waits = "it waits for the merge of task 1 and task 2";
    assert_eq!(task.too_early().as_deref(), Some(waits));
}

#[tokio::test]
async fn a_retry_finds_a_start_that_was_not_recorded_also_if_the_first_was_merged_since() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        let started = fixture.cut_short_after(&[1]).await;
        fixture.merge_and_ask(1, how).await;

        let task = fixture.retried(2).await;

        assert_eq!(task.state, TaskState::Passed, "{how:?}: {}", task.reason);
        let second = fixture.details_of(2).await;
        assert_eq!(start(&second), (&*started, vec![1]), "{how:?}");
        assert_eq!(changed(&second), ["added"], "{how:?}");
        assert_eq!(task.too_early(), None, "{how:?}");
        // The branch does not have the merge.
        assert_eq!(fixture.recorded_from_github(), None, "{how:?}");
    }
}

#[tokio::test]
async fn a_retry_finds_a_merged_start_that_was_not_recorded_also_if_the_branch_here_goes_on() {
    for (how, goes_on) in [
        (Merge::Commit, false),
        (Merge::Commit, true),
        (Merge::Squash, true),
    ] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        let on_github = fixture.merge_and_ask(1, how).await;
        let started = fixture.cut_short_after(&[1]).await;
        assert_eq!(started, on_github);
        if goes_on {
            fixture.go_on_here();
        }

        let task = fixture.retried(2).await;

        assert_eq!(task.state, TaskState::Passed, "{how:?}: {}", task.reason);
        let second = fixture.details_of(2).await;
        assert_eq!(start(&second), (&*started, vec![1]), "{how:?}");
        assert_eq!(changed(&second), ["added"], "{how:?}");
        let expected = (!goes_on).then_some(on_github);
        assert_eq!(fixture.recorded_from_github(), expected, "{how:?}");
    }
}

/// Or else the changes of the first would count as its own for good.
#[tokio::test]
async fn a_task_ends_if_nobody_can_tell_what_its_branch_started_with() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.cut_short_after(&[1]).await;
    fixture.commit_on_github(|clone| {
        clone.write("others", "x\n");
    });
    fixture.merge_and_ask(1, Merge::Squash).await;

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let says = "the daemon was killed before it recorded where the branch \"nook/2\" started, and \
                Nook cannot find out which changes of task 1 and the branch \"main\" it has, which \
                would count as changes of this task; request a new task instead";
    assert!(task.reason.contains(says), "{}", task.reason);
    assert!(fixture.details_of(2).await.start.is_none());
}

impl Fixture {
    /// Records that these issues block that of task `number`: one that was closed without a task
    /// for each of `closed`, commits of the base branch that have its changes.
    fn record_closed_blockers(&self, number: u64, closed: &[&str]) {
        let blocked_by = closed.iter().map(|commit| Blocker {
            issue: IssueRef {
                repository: None,
                number: 5,
            },
            status: BlockerStatus::Completed {
                base_commit: Some((*commit).to_owned()),
            },
        });
        let changed = Event::BlockersChanged(BlockersChanged {
            blocked_by: blocked_by.collect(),
        });
        self.store().record(id(number), changed).unwrap();
    }

    /// Task 2, which was cut short and needs task 1. Its branch starts at a merge of that and of a
    /// commit on GitHub. Returns both.
    async fn cut_short_after_a_merge(&self) -> (String, String) {
        let closed = self.commit_on_github(|clone| {
            clone.write("others", "x\n");
        });
        let first = self.pass_after(&[], "echo mine > code").await;
        self.cut_short_after(&[1]).await;
        let first = first.commit.unwrap();
        let remote = self.github.repository();
        let fetch = ["fetch", "-q", remote.to_str().unwrap(), "main"];
        self.repo.git(&fetch);
        let worktree = self.store().task(id(2)).unwrap().worktree;
        let merge = ["merge", "-q", "--no-edit", &closed];
        nook_test_support::git(&worktree, &merge);
        (closed, first)
    }
}

/// Each of the two commits lacks what the other one has.
#[tokio::test]
async fn a_task_ends_if_its_branch_started_at_a_merge_with_a_base_that_moved_on() {
    let fixture = Fixture::new();
    let (closed, _) = fixture.cut_short_after_a_merge().await;
    fixture.record_closed_blockers(2, &[&closed]);
    fixture.go_on_here();

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("cannot find out"), "{}", task.reason);
    assert!(fixture.details_of(2).await.start.is_none());
}

/// It would start at the commit of the first task now, without anything of the base branch.
#[tokio::test]
async fn a_task_ends_if_its_branch_has_more_of_the_base_than_it_needs_now() {
    let fixture = Fixture::new();
    fixture.cut_short_after_a_merge().await;
    fixture.go_on_here();

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("cannot find out"), "{}", task.reason);
}

#[tokio::test]
async fn a_task_ends_if_its_branch_lacks_what_a_closed_issue_changed() {
    let fixture = Fixture::new();
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.cut_short_after(&[1]).await;
    let closed = fixture.commit_on_github(|clone| {
        clone.write("others", "x\n");
    });
    fixture.record_closed_blockers(2, &[&closed]);

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("cannot find out"), "{}", task.reason);
}

/// The base branch is the same, so Nook makes the same merge, but in another commit.
#[tokio::test]
async fn a_retry_finds_a_merge_with_the_change_of_a_closed_issue() {
    let fixture = Fixture::new();
    let (closed, first) = fixture.cut_short_after_a_merge().await;
    fixture.record_closed_blockers(2, &[&closed]);
    let started = fixture.repo.git(&["rev-parse", "nook/2"]);
    assert_eq!(fixture.parents(&started), format!("{first} {closed}"));

    let task = fixture.retried(2).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = fixture.details_of(2).await;
    assert_eq!(start(&second), (&*started, vec![1]));
    assert_eq!(changed(&second), ["added"]);
    assert_eq!(fixture.recorded_from_github(), Some(closed));
}
