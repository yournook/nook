//! A task that keeps in step with the earlier one whose changes it started from. These tests
//! protect `docs/task-model.md#when-an-earlier-task-changes` and
//! `docs/task-model.md#the-pull-request-of-a-later-task`.

use std::iter::empty;
use std::os::unix::process::CommandExt as _;
use std::process::Stdio;

use nook_protocol::event::{Event, ProcessGroupStarted};
use nook_test_support::{kill_process_group, run_until_stopped};
use tokio::time::timeout;

use super::start::{EVERY_WAY, changed, start};
use super::*;
use crate::records::prompt::LONGEST_TEXT;
use crate::run::fix::{Fault, with_added};
use crate::run::recovery::event::Leader;
use crate::service::cause::ActionKind;
use crate::service::scheduler::old_git::tests::{TOO_OLD, put_old_git};
use crate::system::boot::boot_id;
use crate::system::left::group;
use crate::system::room::tests::Fake;
use crate::system::spawn;

const MORE: &str = "echo more > added";

impl Fixture {
    /// Returns the commits of task 1 before and after.
    pub(super) async fn change_the_first(&self, line: &str) -> (String, String) {
        let before = self.task().commit.unwrap();
        self.talk().await;
        let task = self.say(line).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let after = task.commit.unwrap();
        assert_ne!(before, after);
        (before, after)
    }

    /// Task 1 gets another commit with `line` while the agent of task 2 runs `script`. Returns what
    /// `change_the_first` does.
    async fn change_while_the_second_runs(&self, script: &str, line: &str) -> (String, String) {
        let go = self.home.path().join("go");
        let started = self.home.path().join("started");
        let wait = wait_until_exists(&format!("'{}'", go.display()));
        let script = format!("touch '{}'; {wait}; {script}", started.display());
        self.request_after(&[1], &script).await;
        self.until(move |_| started.exists()).await;
        let commits = self.change_the_first(line).await;
        fs::write(go, "").unwrap();
        self.scheduler.wait(&project(), id(2)).await.unwrap();
        commits
    }

    async fn until(&self, is_so: impl Fn(&Task) -> bool + Send + 'static) -> Task {
        let store = self.store();
        let found = spawn_blocking(move || {
            wait_until(LONG, || {
                let task = store.task(id(2)).unwrap();
                if is_so(&task) {
                    Ok(task)
                } else {
                    Err(Box::new(task))
                }
            })
        });
        found.await.unwrap()
    }

    fn second(&self) -> Task {
        self.store().task(id(2)).unwrap()
    }

    /// Returns task 2 once its checks have ended.
    async fn update(&self) -> Task {
        let updated = self.scheduler.update(project(), id(2)).await.unwrap();
        assert_eq!(updated.state, TaskState::Verifying);
        let task = self.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        task
    }

    async fn update_error(&self, number: u64) -> String {
        let refused = self.scheduler.update(project(), id(number)).await;
        refused.unwrap_err().to_string()
    }

    async fn early(&self) -> Option<String> {
        let plan = self.scheduler.plan_pull_request(project(), id(2));
        plan.await.unwrap().target.early
    }

    fn is_pushed_next(&self) -> bool {
        let next = self.scheduler.tasks_to_push_of(&project()).unwrap();
        next.contains(&id(2))
    }

    fn shown_on_github(&self) -> String {
        let diff = ["diff", "--name-only", "main...nook/2"];
        nook_test_support::git(&self.github.repository(), &diff)
    }

    /// Nook pushes the tasks that pass as long as the result lives.
    fn push_unasked(&self) -> JoinSet<()> {
        let mut pushes = JoinSet::new();
        pushes.spawn(self.scheduler.clone().push_passed_tasks());
        pushes
    }
}

const WAITS: Option<&str> = Some("it waits for the merge of task 1");

fn change((before, after): &(String, String)) -> String {
    format!(
        "task 1 has commit {} now, and this one has its commit {}",
        &after[..8],
        &before[..8]
    )
}

#[tokio::test]
async fn a_change_before_the_start_is_in_the_start() {
    let fixture = Fixture::with_first().await;
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let two = format!("{wait}; echo two > two");
    fixture.request_after(&[], &two).await;
    let third = fixture.request_after(&[1, 2], MORE).await;

    let (_, now) = fixture.change_the_first("echo better > code").await;
    fs::write(go, "").unwrap();
    let task = fixture.scheduler.wait(&project(), third).await.unwrap();

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let third = fixture.details_of(3).await;
    assert_eq!(fixture.file_at(start(&third).0, "code"), "better");
    assert!(fixture.parents(start(&third).0).starts_with(&now));
    assert_eq!(changed(&third), ["added"]);
}

#[tokio::test]
async fn a_change_while_the_later_one_runs_is_a_signal_until_it_is_brought_in() {
    let fixture = Fixture::with_first().await;

    let commits = fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;

    let second = fixture.details_of(2).await;
    assert_eq!(second.task.state, TaskState::NeedsReview);
    let signals = |details: &TaskDetails| -> Vec<_> {
        let signals = details.signals.iter();
        signals
            .map(|signal| (signal.kind, signal.detail.clone()))
            .collect()
    };
    let expected = [(SignalKind::EarlierTaskChanged, change(&commits))];
    assert_eq!(signals(&second), expected);
    assert_eq!(second.task.about_earlier, None);
    let old = second.commit.unwrap();

    let task = fixture.update().await;

    let second = fixture.details_of(2).await;
    assert_eq!(signals(&second), []);
    assert_eq!(start(&second).0, commits.1);
    assert_eq!(changed(&second), ["added"]);
    let patch = fixture.diff();
    assert!(!patch.contains("better"), "{patch}");
    let commit = second.commit.unwrap();
    assert_eq!(
        fixture.parents(&commit),
        format!("{old} {}", commits.1),
        "nothing is rewritten"
    );
    assert_eq!(fixture.file_at(&commit, "code"), "better");
    assert_eq!(fixture.file_at("nook/2", "added"), "more");
    assert_eq!(
        fs::read_to_string(task.worktree.join("code")).unwrap(),
        "better\n"
    );
    assert!(!fixture.second().is_behind());
}

#[tokio::test]
async fn a_change_after_the_later_one_passed_keeps_it_from_a_pull_request() {
    let mut fixture = Fixture::pushed_here("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;

    let commits = fixture.change_the_first("echo better > code").await;

    let says = Some(change(&commits));
    let task = fixture.second();
    assert_eq!(task.state, TaskState::Passed);
    assert!(task.is_behind());
    assert_eq!(fixture.details_of(2).await.task.about_earlier, says);
    assert_eq!(fixture.early().await, says);
    fixture.push(id(1)).await;
    fixture.merge_and_ask(1, Merge::Commit).await;
    assert_eq!(fixture.second().about_earlier(), says);
    assert!(!fixture.is_pushed_next());

    fixture.update().await;

    let second = fixture.details_of(2).await;
    assert_eq!(second.task.about_earlier, None);
    assert_eq!(second.signals.len(), 0);
    assert_eq!(changed(&second), ["added"]);
    let nothing = "task 2 already has the last changes of the tasks that it needs";
    assert_eq!(fixture.update_error(2).await, nothing);
    assert!(fixture.is_pushed_next());
    fixture.push(id(2)).await;
    assert_eq!(fixture.shown_on_github(), "added");
}

#[tokio::test]
async fn an_update_waits_until_the_earlier_task_is_done_again() {
    let fixture = Fixture::with_first().await;
    fixture.pass_after(&[1], MORE).await;
    fixture.change_the_first("echo better > code").await;
    let first = async || {
        let needs = fixture.details_of(2).await.task.needs_you.unwrap();
        needs.actions[0].kind
    };
    assert_eq!(first().await, ActionKind::Update);

    fixture.talk().await;
    assert_eq!(first().await, ActionKind::CorrectOther);
    let refused = "task 1 is running by now, and its changes are needed";
    assert_eq!(fixture.update_error(2).await, refused);

    fixture.say("echo best > code").await;
    assert_eq!(first().await, ActionKind::Update);
    fixture.update().await;
}

#[tokio::test]
async fn an_approval_settles_a_change_until_the_next_one() {
    let fixture = Fixture::with_first().await;
    fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;

    fixture.approve(2).await;

    assert_eq!(fixture.second().about_earlier().as_deref(), WAITS);
    assert!(!fixture.second().is_behind());
    let commits = fixture.change_the_first("echo best > code").await;
    assert_eq!(fixture.second().about_earlier(), Some(change(&commits)));
}

#[tokio::test]
async fn the_pull_request_opens_after_the_merge_with_only_its_own_changes() {
    for how in EVERY_WAY {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.pass_after(&[1], MORE).await;
        let about = fixture.second().about_earlier();
        assert_eq!(about.as_deref(), WAITS, "{how:?}");
        assert_eq!(fixture.early().await.as_deref(), WAITS, "{how:?}");
        assert!(!fixture.is_pushed_next(), "{how:?}");
        let _pushes = fixture.push_unasked();

        fixture.merge_and_ask(1, how).await;

        let task = fixture.until(|task| task.pull_request.is_some()).await;
        assert_eq!(task.state, TaskState::Passed, "{how:?}");
        assert_eq!(fixture.shown_on_github(), "added", "{how:?}");
        let second = fixture.details_of(2).await;
        assert_eq!(changed(&second), ["added"], "{how:?}");
        let runs = if how == Merge::Commit { 1 } else { 2 };
        assert_eq!(second.runs, runs, "{how:?}");
        fixture.round().await;
        let problems = fixture.second().pull_request_problems().len();
        assert_eq!(problems, 0, "{how:?}");
    }
}

#[tokio::test]
async fn an_old_git_does_not_keep_nook_from_the_update_before_a_push() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    put_old_git(&fixture.home.path().join("github/bin"));
    let refused = fixture.update_error(2).await;
    assert!(refused.starts_with(TOO_OLD), "{refused}");
    let _pushes = fixture.push_unasked();

    fixture.merge_and_ask(1, Merge::Squash).await;

    let task = fixture.until(|task| task.pull_request.is_some()).await;
    assert_eq!(task.runs, 2);
}

#[tokio::test]
async fn a_user_who_opens_it_after_a_squash_is_told_to_update_first() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    fixture.merge_and_ask(1, Merge::Squash).await;

    let early = fixture.early().await.unwrap();
    assert!(early.contains("`nook task update 2`"), "{early}");
    fixture.update().await;

    assert_eq!(fixture.early().await, None);
}

/// Git finds the branch by the name that GitHub has, which is not the one that is written
/// out.
#[tokio::test]
async fn a_merged_change_is_found_in_a_base_branch_whose_name_is_written_otherwise() {
    const BASE: &str = "main\u{2028}x";
    let mut fixture = Fixture::new();
    fixture.repo.git(&["branch", "-m", BASE]);
    fixture.repo.git(&["config", "init.defaultBranch", BASE]);
    let remote = fixture.github.repository();
    nook_test_support::git(&remote, &["branch", BASE, "main"]);
    fixture.github.set_base(1, BASE);
    fixture.pass_after(&[], "echo mine > code").await;
    fixture.push(id(1)).await;
    fixture.pass_after(&[1], MORE).await;
    let on_github = fixture.merge_and_ask(1, Merge::Squash).await;
    let base = fixture.status().base;
    assert_eq!((base.as_git(), &*base.to_string()), (BASE, "main x"));

    let early = fixture.early().await.unwrap();
    assert!(early.contains("`nook task update 2`"), "{early}");
    let third = fixture.pass_after(&[1], "echo x > other").await;
    assert_eq!(start(&third), (&*on_github, vec![1]));
}

#[tokio::test]
async fn a_merge_into_another_branch_asks_for_no_update() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    fixture.merge_and_ask(1, Merge::Squash).await;
    let elsewhere = PullRequestStatus {
        base: "release".into(),
        ..fixture.status()
    };
    let observed = Event::PullRequestObserved(Box::new(elsewhere));
    fixture.store().record(id(1), observed).unwrap();

    assert_eq!(fixture.early().await, None);
}

#[tokio::test]
async fn an_update_that_conflicts_is_solved_by_the_agent() {
    for is_over in [true, false] {
        let fixture = Fixture::with_first().await;
        let (ours, better) = ("echo ours > code", "echo better > code");
        if is_over {
            fixture.pass_after(&[1], ours).await;
            fixture.change_the_first(better).await;
        } else {
            fixture.change_while_the_second_runs(ours, better).await;
        }
        let before = fixture.second();
        assert!(!before.can_be_fixed());

        let refused = fixture.update_error(2).await;

        let says = "the last changes of task 1 conflict with those of task 2 in code; a fix, in \
                    the terminal UI or with `nook task fix 2`, lets its agent solve that";
        assert_eq!(refused, says);
        let task = fixture.second();
        assert_eq!(
            (task.state, &task.commit, task.runs),
            (before.state, &before.commit, before.runs)
        );
        assert!(task.can_be_fixed());
        let plan = fixture
            .scheduler
            .plan_fix(project(), id(2), 0)
            .await
            .unwrap();
        let faults = plan.faults();
        let tasks = "task 1".to_owned();
        assert_eq!(faults, [Fault::EarlierConflict { tasks }]);
        assert_eq!(plan.faults[0].details, ["code"]);
        assert_eq!(plan.pull_request, None);
        let start = task.update_conflict.unwrap().built_on.start;
        let evidence = format!("run `git merge {start}`");
        assert!(plan.prompt.contains(&evidence), "{}", plan.prompt);

        let merge = format!("git merge -q {start} || true; {ours}; git commit -qam Merge");
        let fix = |script| {
            let faults = faults.clone();
            fixture
                .scheduler
                .fix(project(), id(2), faults, script, 0, None)
        };
        if is_over {
            fix(merge).await.unwrap();
        } else {
            fix("exit 3".to_owned()).await.unwrap();
            let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
            assert_eq!(task.state, TaskState::Error, "{}", task.reason);
            let retried = fixture.scheduler.retry(project(), id(2), Some(merge), None);
            retried.await.unwrap();
        }
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();

        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let second = fixture.details_of(2).await;
        assert_eq!((second.signals.len(), changed(&second)), (0, vec!["code"]));
        assert!(!fixture.second().is_behind());
    }
}

#[tokio::test]
async fn a_fix_says_how_to_merge_also_if_many_files_conflict_and_the_texts_are_long() {
    let writes = |what: &str| {
        format!("for i in $(seq 60); do echo {what} > code-of-a-file-with-a-long-name-$i; done")
    };
    let fixture = Fixture::new();
    fixture.pass_after(&[], &writes("mine")).await;
    fixture
        .change_while_the_second_runs(&writes("ours"), &writes("better"))
        .await;
    fixture.update_error(2).await;

    let adds = LONGEST_TEXT - fixture.second().prompt.unwrap().len();
    let plan = fixture.scheduler.plan_fix(project(), id(2), adds).await;

    let plan = plan.unwrap();
    let start = fixture.second().update_conflict.unwrap().built_on.start;
    let evidence =
        format!(" more, for which there is no room here\n\nTo solve it, run `git merge {start}`");
    assert!(plan.prompt.contains(&evidence), "{}", plan.prompt);
    assert_eq!(plan.faults[0].details.len(), 60);
    with_added(&plan.prompt_with(&"y".repeat(adds)), empty()).unwrap();
}

#[tokio::test]
async fn a_conflict_of_a_task_that_the_user_rejected_is_not_fixed() {
    let fixture = Fixture::with_first().await;
    fixture
        .change_while_the_second_runs("echo ours > code", "echo better > code")
        .await;
    fixture.update_error(2).await;
    fixture
        .scheduler
        .plan_fix(project(), id(2), 0)
        .await
        .unwrap();

    let reason = "Not like this.".to_owned();
    let rejected = Verdict::Rejected { reason };
    let decided = fixture.scheduler.decide(project(), id(2), None, rejected);
    let (task, ..) = decided.await.unwrap();

    assert_eq!(task.state, TaskState::Failed);
    assert!(fixture.second().update_conflict.is_some());
    assert!(!fixture.second().can_be_fixed());
    let refused = fixture.scheduler.plan_fix(project(), id(2), 0).await;
    let says = "there is nothing left to fix about task 2, so no agent was started";
    assert_eq!(refused.unwrap_err().to_string(), says);
}

#[tokio::test]
async fn an_update_after_the_merge_that_conflicts_is_left_to_the_user() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], "echo ours > code").await;
    fixture.github.merge(1, Merge::Squash);
    fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    let _pushes = fixture.push_unasked();
    fixture.round().await;

    let task = fixture.until(|task| task.push_failed.is_some()).await;

    assert_eq!(
        (task.state, task.pull_request.as_ref(), task.runs),
        (TaskState::Passed, None, 1)
    );
    let failed = task.push_failed.as_ref().unwrap();
    assert!(failed.in_update);
    let says = "a fix, in the terminal UI";
    assert!(failed.detail.contains(says), "{}", failed.detail);
    assert!(task.can_be_fixed());
    assert!(!fixture.is_pushed_next());
}

/// As after a clean that was cut short because its daemon was killed, on a system that was too slow
/// to say what runs when the next one started.
#[tokio::test]
async fn an_update_after_the_merge_does_not_start_beside_what_an_earlier_daemon_left() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    let mut teardown = std::process::Command::new("sh");
    teardown.args(["-c", &format!("exec {}", run_until_stopped())]);
    teardown.process_group(0).stdin(Stdio::null());
    let mut teardown = spawn::spawn_blocking(&mut teardown).unwrap();
    let pgid = teardown.id();
    let leader = Leader {
        pgid,
        started: group::started(pgid).await,
        mark: None,
    };
    let started = ProcessGroupStarted::new(leader, boot_id().unwrap());
    fixture
        .store()
        .record_process_group(id(2), started)
        .unwrap();
    let _pushes = fixture.push_unasked();

    fixture.merge_and_ask(1, Merge::Squash).await;

    let over = fixture.until(|task| task.push_failed.is_some() || task.runs > 1);
    let task = over.await;
    kill_process_group(pgid);
    teardown.wait().unwrap();
    assert_eq!((task.state, task.runs), (TaskState::Passed, 1));
    let failed = task.push_failed.as_ref().unwrap();
    assert!(failed.in_update);
    let says = format!("its process group {pgid} may still run");
    assert!(failed.detail.contains(&says), "{}", failed.detail);
    fixture.update().await;
}

#[tokio::test]
async fn an_update_waits_for_a_slot_only_if_nook_wants_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    for _ in 0..10 {
        fixture.request_after(&[], &wait).await;
    }
    fixture.merge_and_ask(1, Merge::Squash).await;
    // Says why if one of them has ended, which happened once in CI.
    let tasks = fixture.store().tasks().unwrap().into_iter();
    let ended = tasks.filter(|task| task.id > id(2) && !task.state.is_active());
    let ended: Vec<_> = ended
        .map(|task| (task.id, task.state, task.reason))
        .collect();
    assert_eq!(ended, []);
    let refused = fixture.update_error(2).await;
    assert!(refused.starts_with("all 10 slots"), "{refused}");

    // Asking this takes the wake-up away.
    let looks_again = async || {
        let woken = fixture.scheduler.0.to_push.notified();
        timeout(Duration::ZERO, woken).await.is_ok()
    };
    assert!(looks_again().await);
    // Nook has tried it once this returns.
    let (scheduler, name) = (fixture.scheduler.clone(), project());
    let pushed = spawn_blocking(move || scheduler.push_unasked(&name, id(2)));
    pushed.await.unwrap();

    assert!(!looks_again().await);
    let task = fixture.second();
    assert_eq!((task.push_failed, task.runs), (None, 1));
    assert!(fixture.is_pushed_next());
    let _pushes = fixture.push_unasked();
    fs::write(go, "").unwrap();
    fixture.until(|task| task.pull_request.is_some()).await;
    assert_eq!(fixture.shown_on_github(), "added");
}

#[tokio::test]
async fn nook_makes_room_for_an_update_that_the_full_disk_held_back() {
    let fixture = Fixture::with_one_on_another().await;
    fixture.change_the_first("echo better > code").await;
    let fake = Fake::new();
    fake.says().free = 1_000_000_000;
    let scheduler = &fixture.scheduler;
    scheduler.supervisor().room().measure_with(fake.clone());

    // What makes room waits for this. The end of a task before may take it back at once.
    let held = scheduler.held();
    let refused = fixture.update_error(2).await;
    assert!(refused.contains("has 1 GB free"), "{refused}");
    assert!(held.has_changed().unwrap());

    fake.says().free = 5_000_000_000;
    fixture.update().await;
}

#[tokio::test]
async fn an_update_on_a_full_disk_names_what_else_holds_it_back_first() {
    let fixture = Fixture::with_one_on_another().await;
    fixture.change_the_first("echo better > code").await;
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    for _ in 0..10 {
        fixture.request_after(&[], &wait).await;
    }
    let fake = Fake::new();
    fake.says().free = 1_000_000_000;
    let scheduler = &fixture.scheduler;
    scheduler.supervisor().room().measure_with(fake);

    let held = scheduler.held();
    let refused = fixture.update_error(2).await;
    assert!(refused.starts_with("all 10 slots"), "{refused}");
    let stop = scheduler.stop_project(project(), None, false);
    stop.await.unwrap();
    let refused = scheduler.update(project(), id(2)).await.unwrap_err();
    assert!(
        matches!(refused, crate::Error::ProjectStopped { .. }),
        "{refused}"
    );
    assert!(!held.has_changed().unwrap(), "{:?}", held.borrow());
    fs::write(go, "").unwrap();
}

#[tokio::test]
async fn an_update_that_nook_wants_makes_no_commit_and_no_try_until_the_disk_has_room() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    let fake = Fake::new();
    let scheduler = fixture.scheduler.clone();
    scheduler.supervisor().room().measure_with(fake.clone());
    fixture.merge_and_ask(1, Merge::Squash).await;
    fake.says().free = 1_000_000_000;

    // Also those that no branch has. What is merged on GitHub is fetched, and is none.
    let merges = || {
        let format = "--batch-check=%(objecttype) %(objectname)";
        let every = fixture
            .repo
            .git(&["cat-file", "--batch-all-objects", format]);
        let commits = every.lines().filter_map(|it| it.strip_prefix("commit "));
        let mut args = vec!["rev-list", "--no-walk", "--merges"];
        args.extend(commits);
        fixture.repo.git(&args)
    };
    let before = merges();
    let (pushing, name) = (scheduler.clone(), project());
    let pushed = spawn_blocking(move || pushing.push_unasked(&name, id(2)));
    pushed.await.unwrap();
    assert_eq!(merges(), before);
    let task = fixture.second();
    assert_eq!((task.push_failed, task.runs), (None, 1));

    // Asking this takes the wake-ups from before away.
    let woken = async || {
        let woken = scheduler.0.to_push.notified();
        timeout(Duration::ZERO, woken).await.is_ok()
    };
    woken().await;
    let mut looks = JoinSet::new();
    looks.spawn(scheduler.clone().wait_for_room(Duration::from_millis(10)));
    let asked = fake.says().asked;
    let look = fake.clone();
    spawn_blocking(move || {
        wait_until(LONG, || {
            let more = look.says().asked - asked;
            (more > 30).then_some(()).ok_or(more)
        });
    })
    .await
    .unwrap();
    assert!(!woken().await);
    assert!(fixture.is_pushed_next());

    fake.says().free = 5_000_000_000;
    let _pushes = fixture.push_unasked();
    fixture.until(|task| task.pull_request.is_some()).await;
    assert_eq!(fixture.shown_on_github(), "added");
}

#[tokio::test]
async fn an_update_that_nook_wants_waits_until_the_project_is_started_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.pass_after(&[1], MORE).await;
    let scheduler = fixture.scheduler.clone();
    let stopped = scheduler.stop_project(project(), Some("a test".to_owned()), false);
    stopped.await.unwrap();
    fixture.merge_and_ask(1, Merge::Squash).await;

    let (pushing, name) = (scheduler.clone(), project());
    let pushed = spawn_blocking(move || pushing.push_unasked(&name, id(2)));
    pushed.await.unwrap();

    let task = fixture.second();
    assert_eq!((task.push_failed, task.runs), (None, 1));
    let woken = async || {
        let woken = scheduler.0.to_push.notified();
        timeout(Duration::ZERO, woken).await.is_ok()
    };
    woken().await;
    assert!(!woken().await);
    scheduler.start_project(project()).await.unwrap();
    assert!(woken().await);
    let _pushes = fixture.push_unasked();
    fixture.until(|task| task.pull_request.is_some()).await;
    assert_eq!(fixture.shown_on_github(), "added");
}

#[tokio::test]
async fn an_update_that_git_refuses_says_why() {
    let fixture = Fixture::with_first().await;
    fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;
    let second = fixture.second();
    let git_dir = ["rev-parse", "--absolute-git-dir"];
    let git_dir = nook_test_support::git(&second.worktree, &git_dir);
    let begun = Path::new(&git_dir).join("MERGE_HEAD");
    fs::write(&begun, second.commit.unwrap() + "\n").unwrap();

    fixture.scheduler.update(project(), id(2)).await.unwrap();

    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("MERGE_HEAD"), "{}", task.reason);
    assert!(begun.exists());
}

#[tokio::test]
async fn a_commit_that_fails_says_so() {
    let fixture = Fixture::with_gate("true");
    let script = "echo x > added; lock=$(git rev-parse --git-common-dir)/refs/heads/nook/1.lock; \
                  touch \"$lock\"";
    let failed = fixture.request_after(&[], script).await;
    let task = fixture.scheduler.wait(&project(), failed).await.unwrap();
    assert_eq!(task.state, TaskState::Error);
    let says = "could not commit the changes: ";
    assert!(task.reason.starts_with(says), "{}", task.reason);
}

#[tokio::test]
async fn an_update_brings_in_no_more_of_the_base_branch_than_the_task_has() {
    let fixture = Fixture::with_first().await;
    fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;
    fixture.go_on_here();
    let main = fixture.repo.git(&["rev-parse", "main"]);

    let task = fixture.update().await;

    let commit = task.commit.unwrap();
    let common = fixture.repo.git(&["merge-base", &main, &commit]);
    assert_ne!(common, main);
    assert_eq!(fixture.repo.git(&["show", "nook/2:code"]), "better");
}

#[tokio::test]
async fn an_update_is_refused_if_there_is_nothing_to_bring_in_or_the_user_rejected_it() {
    let fixture = Fixture::with_first().await;
    let alone = "task 1 did not start from the changes of another task";
    assert_eq!(fixture.update_error(1).await, alone);
    fixture
        .change_while_the_second_runs(MORE, "echo better > code")
        .await;
    let reason = "wrong".to_owned();
    let rejected = Verdict::Rejected { reason };
    let scheduler = &fixture.scheduler;
    let decided = scheduler.decide(project(), id(2), None, rejected);
    decided.await.unwrap();

    let refused = fixture.update_error(2).await;

    assert_eq!(
        refused,
        "task 2 was rejected by the user, so it is not updated"
    );
    fixture
        .scheduler
        .drop_task(project(), id(2), None)
        .await
        .unwrap();
    let refused = fixture.update_error(2).await;
    assert!(refused.starts_with("task 2 is dropped"), "{refused}");
}
