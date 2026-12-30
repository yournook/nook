//! Tests of a task whose pull request was merged and that cannot be closed, because Git does not
//! remove a worktree that somebody locked. When the next try is due and what is told then is in
//! `follow/not_closed/tests.rs`.

use std::time::Instant;

use tokio::time::timeout;

use super::*;
use crate::Error;
use crate::run::worktree::Outcome;
use crate::service::cause::{ActionKind, CauseKind, NeedsYou};
use crate::service::protocol::Response;
use crate::service::subscription::LiveTasks;

impl Fixture {
    /// Lets the time until the next try to close task 1 pass, and asks GitHub once.
    pub(super) async fn next_try(&mut self) {
        self.scheduler.close_soon(&project(), id(1));
        self.round().await;
    }

    /// Task 1, whose pull request was merged, with a worktree that Git does not remove. Nook has not
    /// heard of the merge.
    async fn merged_and_locked() -> Self {
        let fixture = Self::with_pull_request("echo mine > code").await;
        fixture.lock_worktree("lock");
        fixture.github.merge(1, Merge::Squash);
        fixture
    }

    /// Lets Git `lock` or `unlock` the worktree of task 1.
    pub(super) fn lock_worktree(&self, how: &str) {
        let worktree = self.task().worktree;
        self.repo
            .git(&["worktree", how, worktree.to_str().unwrap()]);
    }

    /// How many tries to close it failed.
    fn tries(&self) -> u32 {
        self.scheduler.unclosed().borrow().tries(&project(), id(1))
    }

    /// Why task 1 needs a person, which the list has to say like the details.
    pub(super) async fn needs(&self) -> Option<NeedsYou> {
        let of_details = self.details().await.task.needs_you;
        let listed = self.scheduler.tasks(&project()).await.unwrap();
        let listed = listed.into_iter().find(|task| task.id == id(1)).unwrap();
        assert_eq!(listed.needs_you, of_details);
        of_details.map(|needs| *needs)
    }

    #[track_caller]
    fn assert_closed(&self) {
        let task = self.task();
        let found = (task.state, &*task.reason);
        assert_eq!(found, (TaskState::Merged, "PR #1"));
        assert!(!task.worktree.exists());
    }

    /// The task is open with all that it has.
    #[track_caller]
    fn assert_open(&self) {
        let task = self.task();
        assert_eq!(task.state, TaskState::Passed);
        let code = fs::read_to_string(task.worktree.join("code")).unwrap();
        assert_eq!(code, "mine\n");
        let head = self.repo.git(&["rev-parse", "nook/1"]);
        assert_eq!(Some(head), task.commit);
    }
}

#[track_caller]
fn assert_says_why(needs: Option<NeedsYou>) {
    let needs = needs.expect("it needs a person");
    let [cause] = needs.causes.as_slice() else {
        panic!("{needs:?}");
    };
    assert_eq!(cause.kind, CauseKind::NotClosed);
    assert!(cause.text.ends_with("tries again"), "{cause:?}");
    let why = cause.detail.as_deref().unwrap();
    assert!(why.contains("lock"), "{why}");
    let first = &needs.actions[0];
    assert_eq!(first.kind, ActionKind::Clean);
    assert_eq!(first.command.as_deref(), Some("nook task clean 1"));
}

#[tokio::test]
async fn the_second_try_that_fails_says_why_until_the_obstacle_is_gone_and_the_task_is_closed() {
    let mut fixture = Fixture::merged_and_locked().await;

    // This can pass by itself.
    fixture.round().await;
    fixture.assert_open();
    assert_eq!(fixture.tries(), 1);
    assert_eq!(fixture.needs().await, None);
    // The next try has its time.
    fixture.round().await;
    assert_eq!(fixture.tries(), 1);

    fixture.next_try().await;
    fixture.assert_open();
    assert_eq!(fixture.tries(), 2);
    assert_says_why(fixture.needs().await);

    fixture.lock_worktree("unlock");
    fixture.next_try().await;
    fixture.assert_closed();
    assert_eq!(fixture.needs().await, None);
    // What was known about the tries goes with the next round.
    fixture.round().await;
    assert_eq!(fixture.scheduler.unclosed().borrow().of(&project()), []);
}

/// A person removed what was in the way, or finds with this whether it is gone.
#[tokio::test]
async fn a_clean_that_fails_lets_nook_try_again_at_once() {
    let mut fixture = Fixture::merged_and_locked().await;
    fixture.round().await;
    let refused = fixture.scheduler.clean(project(), id(1)).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("lock"), "{refused}");
    fixture.assert_open();

    fixture.lock_worktree("unlock");
    fixture.round().await;
    fixture.assert_closed();
}

/// As Merged, or the tasks that need it would wait for ever.
#[tokio::test]
async fn a_clean_closes_the_merged_task_as_nook_does_by_itself() {
    let mut fixture = Fixture::merged_and_locked().await;
    fixture.round().await;
    fixture.lock_worktree("unlock");

    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();

    let deleted = Outcome::Merged {
        branch_deleted: true,
    };
    assert_eq!(cleaned.outcome, deleted);
    assert_eq!(cleaned.task.state, TaskState::Merged);
    fixture.assert_closed();
}

/// It has a commit that the pull request does not have, so Nook does not say that it was merged.
#[tokio::test]
async fn a_clean_of_a_task_that_went_on_after_the_merge_is_no_merge() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.talk().await;
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    let task = fixture.say("echo more > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();

    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    assert_eq!(Some(head), task.commit);
}

/// Nook does not know whose work is in it then, so it neither removes it nor holds on to the task.
#[tokio::test]
async fn a_clean_closes_a_merged_task_whose_worktree_is_on_another_branch_and_leaves_that() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let worktree = fixture.task().worktree;
    let place = worktree.to_str().unwrap();
    fixture.repo.git(&["-C", place, "switch", "-c", "other"]);
    fs::write(worktree.join("code"), "not committed").unwrap();
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    assert_eq!(fixture.tries(), 1);

    let cleaned = fixture.scheduler.clean(project(), id(1)).await.unwrap();

    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    let code = fs::read_to_string(worktree.join("code")).unwrap();
    assert_eq!(code, "not committed");
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    assert_eq!(Some(head), fixture.task().commit);
}

/// The tasks that need it would wait for ever for one that is cleaned.
#[tokio::test]
async fn a_problem_that_passes_does_not_make_a_merged_task_a_cleaned_one() {
    let mut fixture = Fixture::merged_and_locked().await;
    fixture.round().await;
    fixture.lock_worktree("unlock");
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                   WHEN NEW.kind = 'state_changed' AND NEW.data LIKE '%\"to\":\"merged\"%'
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    fixture.store().conn().execute_batch(refuses).unwrap();
    // The first one has removed the worktree, so the second one finds none.
    for _ in 0..2 {
        let cleaned = fixture.scheduler.clean(project(), id(1)).await;
        let error = cleaned.unwrap_err();
        assert!(matches!(error, Error::EventStore { .. }), "{error}");
        assert_eq!(fixture.task().state, TaskState::Passed);
        assert!(!fixture.task().worktree.exists());
    }

    let accepts = "DROP TRIGGER refusal";
    fixture.store().conn().execute_batch(accepts).unwrap();
    fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Merged);
}

/// Git has no branch for the worktree until the rebase is over.
#[tokio::test]
async fn a_clean_in_the_middle_of_a_rebase_does_not_make_a_merged_task_a_cleaned_one() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let worktree = fixture.task().worktree;
    let place = worktree.to_str().unwrap();
    let stops = "sequence.editor=echo break >>";
    let rebase = ["-C", place, "-c", stops, "rebase", "-q", "-i", "HEAD~1"];
    fixture.repo.git(&rebase);
    let status = fixture.repo.git(&["-C", place, "status"]);
    assert!(status.contains("rebase in progress"), "{status}");
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;

    let refused = fixture.scheduler.clean(project(), id(1)).await;
    refused.unwrap_err();
    fixture.assert_open();

    fixture.repo.git(&["-C", place, "rebase", "--abort"]);
    fixture.scheduler.clean(project(), id(1)).await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Merged);
}

/// Git says the same of a worktree in the middle of a rebase, so Nook does not take it for one that
/// nobody needs. The person has to hear what to do, because no command closes the task.
#[tokio::test]
async fn a_merged_task_whose_worktree_has_no_branch_says_what_to_do_until_it_has_its_own_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let worktree = fixture.task().worktree;
    let place = worktree.to_str().unwrap();
    fixture.repo.git(&["-C", place, "checkout", "--detach"]);
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;

    let refused = fixture.scheduler.clean(project(), id(1)).await;
    let refused = refused.unwrap_err();
    assert!(matches!(refused, Error::Refused { .. }), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        "the worktree is on a detached HEAD, not on the task's branch \"nook/1\"; finish or abort \
         what is in progress there, such as a rebase, or switch the worktree back to that branch, \
         and then run `nook task clean 1` again"
    );
    fixture.assert_open();

    fixture.next_try().await;
    let needs = fixture.needs().await.expect("it needs a person");
    assert_eq!(needs.causes[0].kind, CauseKind::NotClosed);
    assert_eq!(needs.causes[0].detail, Some(refused.to_string()));

    fixture.repo.git(&["-C", place, "switch", "nook/1"]);
    fixture.scheduler.clean(project(), id(1)).await.unwrap();
    fixture.assert_closed();
}

/// What is in the way can be work that only a person can judge.
#[tokio::test]
async fn a_clean_of_a_merged_task_removes_no_edited_copy() {
    let mut fixture = Fixture::new();
    let settings = fixture.repo.git(&["show", "main:nook.toml"]);
    let settings = format!("{settings}\n[worktree]\ncopy = [\".env\"]\n");
    fixture.repo.write_nook_toml(&settings);
    fixture.repo.commit("copy a file");
    fixture.repo.write(".env", "TOKEN=1\n");
    let task = fixture.run("echo mine > code").await;
    fixture.push(task.id).await;
    let copy = fixture.task().worktree.join(".env");
    fs::write(&copy, "TOKEN=2\n").unwrap();
    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    assert_eq!(fixture.tries(), 1);

    let refused = fixture.scheduler.clean(project(), id(1)).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains(".env"), "{refused}");
    assert_eq!(fs::read_to_string(&copy).unwrap(), "TOKEN=2\n");
    fixture.assert_open();
}

/// Nook and a person can close it at the same time. Neither sees the other as what is in the way.
#[tokio::test]
async fn whoever_closes_the_task_second_waits_for_the_first() {
    let mut fixture = Fixture::merged_and_locked().await;
    fixture.lock_worktree("unlock");
    let scheduler = fixture.scheduler.clone();
    let first = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.round().await;
    assert_eq!(fixture.tries(), 0);
    fixture.assert_open();
    // It is closed soon, so nobody has to do anything about it.
    assert_eq!(fixture.needs().await, None);

    // The person waits for a while before the answer is that it goes on.
    let asked = Instant::now();
    let refused = fixture.scheduler.clean(project(), id(1)).await;
    let error = refused.unwrap_err();
    assert!(matches!(error, Error::PushInProgress { .. }), "{error}");
    assert!(asked.elapsed() >= Duration::from_secs(3));

    drop(first);
    fixture.round().await;
    fixture.assert_closed();
}

/// Whatever refused it, also before Nook looked at the worktree.
#[tokio::test]
async fn a_clean_that_the_settings_refuse_lets_nook_try_again_at_once() {
    let mut fixture = Fixture::merged_and_locked().await;
    fixture.round().await;
    fixture.lock_worktree("unlock");
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(&settings, "[").unwrap();
    fixture.scheduler.clean(project(), id(1)).await.unwrap_err();
    fs::remove_file(settings).unwrap();
    fixture.assert_open();

    fixture.round().await;
    fixture.assert_closed();
}

/// Then every answer of GitHub is the first one about the merge.
#[tokio::test]
async fn a_merge_that_cannot_be_recorded_does_not_make_nook_try_each_minute() {
    let mut fixture = Fixture::merged_and_locked().await;
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                   WHEN NEW.kind = 'pull_request_observed'
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    fixture.store().conn().execute_batch(refuses).unwrap();
    fixture.round().await;
    assert_eq!(fixture.tries(), 1);

    fixture.round().await;
    assert_eq!(fixture.tries(), 1);
    fixture.next_try().await;
    assert_eq!(fixture.tries(), 2);

    let accepts = "DROP TRIGGER refusal";
    fixture.store().conn().execute_batch(accepts).unwrap();
    fixture.round().await;
    assert_says_why(fixture.needs().await);
}

/// The times are only in the memory of the daemon that ended.
#[tokio::test]
async fn a_new_daemon_tries_at_once_and_does_not_hide_that_the_task_is_open() {
    let mut fixture = Fixture::merged_and_locked().await;
    fixture.round().await;
    fixture.next_try().await;
    assert_eq!(fixture.tries(), 2);

    let Fixture {
        home, scheduler, ..
    } = fixture;
    drop(scheduler);
    let mut fixture = Fixture::in_home(home);
    let kind = async |fixture: &Fixture| fixture.needs().await.map(|needs| needs.causes[0].kind);
    let merged = Some(CauseKind::PullRequestMerged);
    assert_eq!(kind(&fixture).await, merged);
    fixture.round().await;
    assert_eq!(fixture.tries(), 1);
    assert_eq!(kind(&fixture).await, merged);
    fixture.next_try().await;
    assert_says_why(fixture.needs().await);

    fixture.lock_worktree("unlock");
    fixture.next_try().await;
    fixture.assert_closed();
}

/// The first try takes away nothing that a person was told, and tells nothing that goes away again.
#[tokio::test]
async fn who_follows_the_project_never_sees_a_task_that_needs_a_person_for_a_moment() {
    let mut fixture = Fixture::merged_and_locked().await;
    let scheduler = fixture.scheduler.clone();
    let mut follows = scheduler.subscribe(project(), None).await.unwrap();
    let mut live = LiveTasks::default();
    // Whether the task needs a person after each message, until one of them is `last`.
    let mut heard = async |last: fn(&Response) -> bool| {
        let mut needs = Vec::new();
        loop {
            let messages = timeout(LONG, follows.next()).await;
            let messages = messages.expect("nothing is told").unwrap();
            let is_last = messages.iter().any(last);
            for message in messages {
                live.apply(message);
                needs.extend(
                    live.task(id(1))
                        .map(crate::records::task::Task::needs_person),
                );
            }
            if is_last {
                return needs;
            }
        }
    };
    let says_why = |message: &Response| {
        matches!(message, Response::TasksNotClosed { tasks }
            if tasks.iter().any(|task| task.why.is_some()))
    };
    let is_event = |message: &Response| matches!(message, Response::Event(_));

    let first = heard(|message| matches!(message, Response::Snapshot(_))).await;
    assert!(!first.contains(&true), "{first:?}");
    fixture.round().await;
    let after_one_try = heard(is_event).await;
    assert!(!after_one_try.contains(&true), "{after_one_try:?}");

    fixture.next_try().await;
    let after_two = heard(says_why).await;
    assert_eq!(after_two.last(), Some(&true));

    fixture.lock_worktree("unlock");
    fixture.next_try().await;
    fixture.assert_closed();
    let closed = heard(is_event).await;
    assert_eq!(closed.last(), Some(&false));
}

/// The clock stands still while Git works, and moves on when nothing else is left to do.
#[tokio::test]
async fn nook_waits_longer_from_try_to_try_and_at_most_an_hour() {
    let fixture = Fixture::merged_and_locked().await;
    pause();
    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(INTERVAL));

    // After 0, 1, 3, 7, 15, 31, 63, 123, and 183 minutes.
    let mut tries = Vec::new();
    for minutes in [2, 2, 26, 60, 60, 60] {
        sleep(Duration::from_mins(minutes)).await;
        tries.push(fixture.tries());
    }
    assert_eq!(tries, [2, 3, 5, 7, 8, 9]);
    assert_says_why(fixture.needs().await);
    fixture.assert_open();

    fixture.lock_worktree("unlock");
    sleep(Duration::from_mins(60)).await;
    fixture.assert_closed();
}
