//! Tests of the teardown in each way in which a task can end.

use nook_test_support::wait_until_written;
use rustix::process::{Pid, Signal, kill_process};
use tokio::time::timeout;

use super::*;
use crate::scheduler::fixture::{until, was_woken};

impl Fixture {
    /// Commits a `nook.toml` that also has `teardown`, in which `HOME` is the directory of the
    /// test, and a variable `DATABASE` that names the task.
    pub(super) fn set_teardown(&self, teardown: &str) {
        let teardown = teardown.replace("HOME", self.home.path().to_str().unwrap());
        let settings = self.repo.git(&["show", "main:nook.toml"]);
        self.repo.write_nook_toml(&format!(
            "{settings}\n[env]\nDATABASE = \"db-$NOOK_TASK_ID-$NOOK_PROJECT\"\n\
             [worktree]\nteardown = '''{teardown}'''\n"
        ));
        self.repo.commit("add a teardown");
    }

    /// The databases that the teardown dropped.
    fn torn_down(&self) -> String {
        fs::read_to_string(self.home.path().join("dropped")).unwrap_or_default()
    }

    /// Lets GitHub merge pull request 1, and closes the task.
    async fn merge_first(&mut self) -> Task {
        self.github.merge(1, Merge::Squash);
        self.round().await;
        self.task()
    }
}

const DROPS: &str = "echo $DATABASE >> HOME/dropped";
const FAILS: &str = "exit 3";
const FAILURE: &str = "the teardown exited with code 3, see its log";

#[tokio::test]
async fn the_teardown_runs_when_a_task_is_merged_dropped_or_cleaned() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set_teardown(DROPS);
    fixture.run("echo x > added").await;
    fixture.run("echo x > added").await;
    assert_eq!(fixture.torn_down(), "");

    let merged = fixture.merge_first().await;
    assert_eq!(
        (merged.state, &*merged.reason),
        (TaskState::Merged, "PR #1")
    );
    assert_eq!(fixture.torn_down(), "db-1-app\n");

    let dropped = fixture.scheduler.drop_task(project(), id(2), None).await;
    let dropped = dropped.unwrap();
    assert_eq!(dropped.task.reason, "dropped by the user");
    assert_eq!(dropped.teardown_failure, None);
    assert_eq!(fixture.torn_down(), "db-1-app\ndb-2-app\n");

    let cleaned = fixture.scheduler.clean(project(), id(3)).await.unwrap();
    assert_eq!(cleaned.teardown_failure, None);
    assert_eq!(fixture.torn_down(), "db-1-app\ndb-2-app\ndb-3-app\n");
}

/// The teardown removed the output, so the number from before is wrong.
#[tokio::test]
async fn a_merged_task_that_cannot_close_after_its_teardown_is_measured_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set_teardown("echo x > \"$(git rev-parse --absolute-git-dir)/HEAD\"");
    let (scheduler, project) = (fixture.scheduler.clone(), project());
    let measure = async || {
        let mut measuring = JoinSet::new();
        measuring.spawn(scheduler.clone().measure_worktrees(LONG));
        let measured = async {
            loop {
                let details = scheduler.task_details(&project, id(1)).await;
                if let Some(disk) = details.unwrap().disk {
                    return disk;
                }
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(LONG, measured).await.expect("it is measured")
    };
    let before = measure().await;

    let task = fixture.merge_first().await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.details().await.disk, None);
    assert!(measure().await.measured_at > before.measured_at);
}

#[tokio::test]
async fn a_dropped_task_says_where_its_changes_are_and_that_the_teardown_failed() {
    let fixture = Fixture::new();
    fixture.set_teardown(FAILS);
    let worktree = fixture.run("echo mine > code").await.worktree;
    fs::write(worktree.join("left"), "").unwrap();

    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;

    let dropped = dropped.unwrap();
    assert_eq!(dropped.teardown_failure.as_deref(), Some(FAILURE));
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    let expected = format!(
        "dropped by the user (uncommitted changes are in commit {}; {FAILURE})",
        &head[..12]
    );
    assert_eq!(dropped.task.reason, expected);
    assert!(!worktree.exists());
}

/// Only the teardown can delete the database.
#[tokio::test]
async fn the_teardown_runs_also_if_the_temporary_files_of_the_task_have_no_place() {
    let fixture = Fixture::new();
    let tmpdir = "echo ${TMPDIR-none} >> HOME/dropped";
    fixture.set_teardown(&format!(
        "{DROPS}; {tmpdir}; test $NOOK_TASK_ID = 1 || {FAILS}"
    ));
    let no_place = "the teardown got the TMPDIR of the project: could not prepare ";
    for (number, expected) in [
        (1, no_place.to_owned()),
        (2, format!("{FAILURE}; {no_place}")),
    ] {
        let worktree = fixture.run("echo mine > code").await.worktree;
        let temporary = NookDir::new(fixture.home.nook_dir()).task_tmp(&project(), id(number));
        fs::remove_dir_all(&temporary).unwrap();
        fs::write(&temporary, "").unwrap();

        let scheduler = &fixture.scheduler;
        let dropped = scheduler.drop_task(project(), id(number), None);

        let failure = dropped.await.unwrap().teardown_failure.unwrap();
        assert!(failure.starts_with(&expected), "{failure}");
        assert!(!worktree.exists());
    }
    assert_eq!(fixture.torn_down(), "db-1-app\nnone\ndb-2-app\nnone\n");
}

/// Such as the server of sccache, which later builds of the user go through too.
#[tokio::test]
async fn a_merged_task_keeps_the_tmpdir_of_a_server_that_goes_on() {
    let written = wait_until_written("\"$TMPDIR/pid\"");
    let test = std::process::id();
    // Not a copy of a home, because the server is of this test.
    let mut fixture = Fixture::new();
    let task = fixture
        .run(&format!(
            "perl -e 'use POSIX; setsid(); chdir q(/); open(F, q(>), $ENV{{TMPDIR}}.q(/pid));
             print F $$; close F; sleep 1 while kill 0, {test}' &
         {written}
         echo mine > code"
        ))
        .await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.push(task.id).await;
    let temporary = NookDir::new(fixture.home.nook_dir()).task_tmp(&project(), id(1));

    let merged = fixture.merge_first().await;

    assert_eq!(merged.state, TaskState::Merged);
    assert!(!merged.worktree.exists());
    let pid = fs::read_to_string(temporary.join("pid")).unwrap();
    let pid = Pid::from_raw(pid.parse().unwrap()).unwrap();
    kill_process(pid, Signal::KILL).expect("it still runs");
    assert!(temporary.join(".nook-task").exists());
}

/// Go makes each module read-only that it downloads.
#[tokio::test]
async fn a_worktree_with_a_read_only_directory_goes_with_and_without_a_teardown() {
    let fixture = Fixture::new();
    let makes = "mkdir -p made/inner && echo x > made/inner/file && chmod 500 made/inner made";
    let without = fixture.run(makes).await.worktree;
    let with = fixture.run(makes).await.worktree;

    fixture.scheduler.clean(project(), id(1)).await.unwrap();
    fixture.set_teardown(DROPS);
    let dropped = fixture.scheduler.drop_task(project(), id(2), None).await;

    assert_eq!(dropped.unwrap().teardown_failure, None);
    assert!(!without.exists() && !with.exists());
    let listed = fixture.repo.git(&["worktree", "list"]);
    assert_eq!(listed.lines().count(), 1, "{listed}");
}

#[tokio::test]
async fn a_merged_task_whose_teardown_failed_still_loses_its_branch_without_a_signal() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set_teardown(FAILS);

    let reason = merged_while_another_runs(&mut fixture).await;

    assert_eq!(reason, format!("PR #1 ({FAILURE})"));
}

/// Only macOS has a file that its owner cannot delete.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_merged_task_with_a_file_that_cannot_be_deleted_loses_its_branch_too() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let file = fixture.task().worktree.join("code");
    let _locked = nook_test_support::Locked::new(&fixture.home.nook_dir().join("tmp"), &file);

    let reason = merged_while_another_runs(&mut fixture).await;

    let start = "PR #1 (Nook could not delete ";
    assert!(reason.starts_with(start), "{reason}");
}

/// Merges task 1 while another task runs, and returns its reason. The branch is gone, and the
/// other task must not take that for a change of its agent.
async fn merged_while_another_runs(fixture: &mut Fixture) -> String {
    let go = fixture.home.path().join("go");
    let started = fixture.home.path().join("started");
    let script = format!(
        "touch '{}'; {}; echo x > added",
        started.display(),
        wait_until_exists(&format!("'{}'", go.display()))
    );
    let requested = NewTask::new(project(), Work::Prompt(script));
    let other = fixture.scheduler.request(requested).await.unwrap().id;
    let runs = move || wait_until(LONG, || started.exists().then_some(()).ok_or(()));
    spawn_blocking(runs).await.unwrap();

    let merged = fixture.merge_first().await;

    assert_eq!(merged.state, TaskState::Merged);
    let branch = ["for-each-ref", "refs/heads/nook/1"];
    assert_eq!(fixture.repo.git(&branch), "");
    fs::write(go, "").unwrap();
    let other = fixture.scheduler.wait(&project(), other).await.unwrap();
    assert_eq!(other.state, TaskState::Passed, "{}", other.reason);
    merged.reason
}

#[tokio::test]
async fn a_merged_task_names_the_teardown_after_what_became_of_its_branch() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set_teardown(FAILS);
    fs::write(fixture.task().worktree.join("left"), "").unwrap();

    let reason = fixture.merge_first().await.reason;

    let first = "PR #1 (uncommitted changes are in commit ";
    assert!(reason.starts_with(first), "{reason}");
    let last = format!("was merged; {FAILURE})");
    assert!(reason.ends_with(&last), "{reason}");
}

/// The retry made a new worktree, whose setup can have made the database again.
#[tokio::test]
async fn the_teardown_runs_again_if_a_dropped_task_is_retried_and_nothing_is_said() {
    let fixture = Fixture::new();
    fixture.set_teardown(&format!("{DROPS}; {FAILS}"));
    let work = Work::Conversation(Some("talk".to_owned()));
    let requested = fixture.scheduler.request(NewTask::new(project(), work));
    let worktree = requested.await.unwrap().worktree;
    fixture.told().await;
    fixture.say("echo mine > code").await;
    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
    dropped.unwrap();
    assert_eq!(fixture.torn_down(), "db-1-app\n");

    fs::remove_file(fixture.home.path().join("told")).unwrap();
    let retried = fixture.scheduler.retry(project(), id(1), None, None).await;
    retried.unwrap();
    fixture.told().await;
    assert!(worktree.exists());
    let task = fixture.say("").await;

    assert_eq!(task.state, TaskState::Dropped);
    assert_eq!(fixture.torn_down(), "db-1-app\ndb-1-app\n");
    assert!(
        task.reason.ends_with(&format!("({FAILURE})")),
        "{}",
        task.reason
    );
    assert!(!task.worktree.exists());
    let logs = fixture.details().await.logs;
    let teardowns = logs.iter().filter(|log| log.name == "teardown");
    let teardowns: Vec<_> = teardowns.map(|log| (&*log.step, log.ended)).collect();
    assert_eq!(teardowns, [("teardown", true), ("run-2/teardown", true)]);
}

/// Nook tries such a task again and again, and the look for what was left lists every process.
#[tokio::test]
async fn a_merged_task_wakes_the_look_for_what_was_left_only_once_it_is_closed() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let worktree = fixture.task().worktree;
    let worktree = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);
    fixture.github.merge(1, Merge::Squash);
    for _ in 0..2 {
        fixture.next_try().await;
        assert_eq!(fixture.task().state, TaskState::Passed);
        assert!(!was_woken(&fixture.scheduler).await, "closing it fails");
    }

    fixture.repo.git(&["worktree", "unlock", worktree]);
    fixture.next_try().await;
    assert_eq!(fixture.task().state, TaskState::Merged);
    assert!(was_woken(&fixture.scheduler).await);

    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.talk().await;
    fixture.say("echo more > added").await;
    fixture.github.merge(1, Merge::Squash);
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.task().state, TaskState::Passed);
        assert!(!was_woken(&fixture.scheduler).await, "it is for the user");
    }
}

#[tokio::test]
async fn a_retry_that_drops_the_task_again_wakes_the_look_for_what_was_left() {
    let fixture = Fixture::new();
    let work = Work::Conversation(Some("talk".to_owned()));
    let requested = fixture.scheduler.request(NewTask::new(project(), work));
    requested.await.unwrap();
    fixture.told().await;
    fixture.say("echo mine > code").await;
    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
    dropped.unwrap();
    assert!(was_woken(&fixture.scheduler).await);

    fs::remove_file(fixture.home.path().join("told")).unwrap();
    let retried = fixture.scheduler.retry(project(), id(1), None, None).await;
    retried.unwrap();
    fixture.told().await;
    assert!(!was_woken(&fixture.scheduler).await);
    let task = fixture.say("").await;

    assert_eq!(task.state, TaskState::Dropped);
    let is_over = || fixture.scheduler.active_tasks() == 0;
    until("the run is over", is_over).await;
    assert!(was_woken(&fixture.scheduler).await);
}

/// The run that drops the task again was started with the directory that is refused now.
#[tokio::test]
async fn a_task_that_is_dropped_again_gives_its_teardown_the_tmpdir_of_the_project_too() {
    let fixture = Fixture::new();
    fixture.set_teardown("echo ${TMPDIR-none} >> HOME/dropped");
    let work = Work::Conversation(Some("talk".to_owned()));
    let requested = fixture.scheduler.request(NewTask::new(project(), work));
    requested.await.unwrap();
    fixture.told().await;
    fixture.say("echo mine > code").await;
    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
    dropped.unwrap();
    let temporary = NookDir::new(fixture.home.nook_dir()).task_tmp(&project(), id(1));
    let first = format!("{}\n", temporary.display());
    assert_eq!(fixture.torn_down(), first);

    fs::remove_file(fixture.home.path().join("told")).unwrap();
    let retried = fixture.scheduler.retry(project(), id(1), None, None).await;
    retried.unwrap();
    fixture.told().await;
    fs::remove_dir_all(&temporary).unwrap();
    fs::write(&temporary, "").unwrap();
    let task = fixture.say("").await;

    assert_eq!(task.state, TaskState::Dropped);
    assert_eq!(fixture.torn_down(), format!("{first}none\n"));
    let why = "the teardown got the TMPDIR of the project: could not prepare ";
    assert!(task.reason.contains(why), "{}", task.reason);
    assert!(!task.worktree.exists());
}
