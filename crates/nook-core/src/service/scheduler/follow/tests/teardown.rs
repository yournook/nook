use nook_protocol::timeline::What;
use nook_test_support::{stay_after, wait_until_written};
use rustix::process::{Pid, Signal, kill_process};

use super::*;
use crate::service::scheduler::fixture::{LeftTeardown, until, was_woken};

impl Fixture {
    /// `HOME` in `teardown` is the directory of the test. The variable `DATABASE` names the task.
    pub(super) fn set_teardown(&self, teardown: &str) {
        let teardown = teardown.replace("HOME", self.home.path().to_str().unwrap());
        let settings = self.repo.git(&["show", "main:nook.toml"]);
        self.repo.write_nook_toml(&format!(
            "{settings}\n[env]\nDATABASE = \"db-$NOOK_TASK_ID-$NOOK_PROJECT\"\n\
             [worktree]\nteardown = '''{teardown}'''\n"
        ));
        self.repo.commit("add a teardown");
    }

    pub(super) async fn leave_teardown(&self, number: u64) -> LeftTeardown {
        LeftTeardown::of(&mut self.store(), id(number)).await
    }

    fn torn_down(&self) -> String {
        fs::read_to_string(self.home.path().join("dropped")).unwrap_or_default()
    }

    async fn why_open(&self) -> String {
        let needs = self.needs().await.expect("it needs a person");
        needs.causes[0].detail.clone().expect("there is a reason")
    }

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

#[tokio::test]
async fn a_merged_task_is_closed_by_itself_only_once_an_earlier_teardown_is_over() {
    for by_person in [false, true] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.set_teardown(DROPS);
        let mut left = Some(fixture.leave_teardown(1).await);

        let merged = fixture.merge_first().await;
        assert_eq!(merged.state, TaskState::Passed);
        fixture.next_try().await;
        assert_eq!(fixture.task().state, TaskState::Passed);
        assert_eq!(fixture.torn_down(), "");
        let why = fixture.why_open().await;
        assert!(why.starts_with("its last teardown may still run"), "{why}");
        assert!(why.ends_with("`nook task clean 1`"), "{why}");

        if by_person {
            fixture.scheduler.clean(project(), id(1)).await.unwrap();
        } else {
            left = None;
            fixture.next_try().await;
        }
        assert_eq!(fixture.task().state, TaskState::Merged, "{by_person}");
        assert_eq!(fixture.torn_down(), "db-1-app\n");
        drop(left);
    }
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
    let server = stay_after("setsid in / pid \"$TMPDIR/pid\"");
    // Not a copy of a home, because the server is of this test.
    let mut fixture = Fixture::new();
    let task = fixture
        .run(&format!(
            "{server} &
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

/// For example because nobody could stop it, so that it still runs when the person goes on.
#[tokio::test]
async fn a_worktree_that_stays_after_the_teardown_says_that_the_teardown_failed() {
    let fixture = Fixture::new();
    fixture.set_teardown(&format!("git worktree lock .; {FAILS}"));
    let worktree = fixture.run("echo mine > code").await.worktree;

    let refused = fixture.scheduler.clean(project(), id(1)).await;

    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("the teardown has"), "{refused}");
    assert!(refused.contains(FAILURE), "{refused}");
    assert!(worktree.exists());
}

/// Only macOS has a file that its owner cannot delete.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_merged_task_with_a_file_that_cannot_be_deleted_loses_its_branch_too() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let file = fixture.task().worktree.join("code");
    let _locked = nook_test_support::Locked::new(&fixture.home.nook_dir().join("tmp"), &file);

    let reason = merged_while_another_runs(&mut fixture).await;

    let start = "PR #1 (nook could not delete ";
    assert!(reason.starts_with(start), "{reason}");
}

/// The branch of task 1 is gone then, and the other task must not take that for a change of its
/// agent.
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

/// docs/task-model.md#what-changes-while-a-task-is-closed
#[tokio::test]
async fn a_merged_task_closes_by_itself_and_its_history_says_what_the_teardown_changed() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.set_teardown("echo late > code");

    let merged = fixture.merge_first().await;

    assert_eq!(
        (merged.state, &*merged.reason),
        (TaskState::Merged, "PR #1")
    );
    assert!(!merged.worktree.exists());
    assert_eq!(fixture.repo.git(&["for-each-ref", "refs/heads/nook/1"]), "");
    let kept = fixture.repo.git(&["for-each-ref", "refs/nook/kept/1"]);
    let reference = kept.split('\t').nth(1).unwrap().trim();
    let code = fixture.repo.git(&["show", &format!("{reference}:code")]);
    assert_eq!(code.trim(), "late");
    let timeline = fixture.scheduler.timeline(&project(), id(1)).await;
    let timeline = timeline.unwrap();
    let [.., entry, last] = &*timeline.entries else {
        panic!("{timeline:?}")
    };
    assert_eq!((entry.what, last.what), (What::Kept, What::Merged));
    assert!(entry.reason.as_ref().unwrap().contains(reference));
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

const HIDES: &str = "echo '*.env' > .gitignore; echo mine > code";
const NEW_REPOSITORY: &str = "git init -q own; git -C own -c user.name=a -c \
                              user.email=a@example.com commit -q --allow-empty -m own";

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[tokio::test]
async fn what_git_ignored_before_the_first_teardown_is_in_no_commit_of_the_next_try() {
    for command in ["true", "git add --force own.env; rm own.env"] {
        let mut fixture = Fixture::with_pull_request(HIDES).await;
        fixture.set_teardown(&format!(
            "rm -f .gitignore; test -e HOME/once && exit; touch HOME/once; {NEW_REPOSITORY}; \
             {command}"
        ));
        let worktree = fixture.task().worktree;
        fs::write(worktree.join("own.env"), "TOKEN=1").unwrap();
        assert_eq!(fixture.merge_first().await.state, TaskState::Passed);
        fs::remove_dir_all(worktree.join("own")).unwrap();

        fixture.next_try().await;

        let task = fixture.task();
        assert_eq!(task.state, TaskState::Merged, "{command}");
        assert!(!worktree.exists());
        let files = ["log", "--all", "--name-status", "--format="];
        let files = fixture.repo.git(&files);
        assert!(files.contains("D\t.gitignore"), "{command}: {files}");
        assert!(!files.contains("own.env"), "{command}: {files}");
    }
}

/// Protects `docs/terminal-ui/pull-requests.md#a-merged-task-that-stays-open`.
#[tokio::test]
async fn a_merged_task_that_its_teardown_keeps_open_is_left_alone_until_a_person_acts() {
    for drops in [false, true] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.set_teardown(&format!("{DROPS}; {NEW_REPOSITORY}"));
        let worktree = fixture.task().worktree;
        // Otherwise nook refuses the next try before the teardown.
        let make_room = || drop(fs::remove_dir_all(worktree.join("own")));
        fixture.merge_first().await;
        for _ in 0..4 {
            make_room();
            fixture.next_try().await;
        }

        assert_eq!(fixture.tries(), 3);
        assert_eq!(fixture.torn_down().lines().count(), 3);
        let why = fixture.why_open().await;
        let way_out = format!("or delete the directory {} if", worktree.display());
        for says in [
            "change `teardown` of [worktree]",
            &way_out,
            "does not try again",
        ] {
            assert!(why.contains(says), "{why}");
        }

        make_room();
        let refused = if drops {
            let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
            dropped.unwrap_err()
        } else {
            let cleaned = fixture.scheduler.clean(project(), id(1)).await;
            cleaned.unwrap_err()
        };
        assert!(refused.to_string().contains(&way_out), "{refused}");
        let why = fixture.why_open().await;
        assert!(!why.contains("does not try again"), "{why}");
        fs::remove_dir_all(&worktree).unwrap();
        fixture.round().await;
        assert_eq!(fixture.task().state, TaskState::Merged, "{drops}");
    }
}
