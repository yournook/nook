//! Which build output goes and when, and what makes it again, see
//! `docs/security-model.md#what-nook-protects`, "Build output can go before the worktree."

use std::fs;

use nook_protocol::event::{StateChanged, Verdict};
use nook_test_support::run_until_stopped;
use rustix::process::{Signal, kill_process, test_kill_process};
use tokio::time::timeout;

use super::super::fixture::{App, DEADLINE, leaves_alone, that_leaves, until_ended};
use super::*;
use crate::records::task_log;
use crate::records::transition::Trigger;
use crate::run::worktree::reclaim::tests::{IN_THE_WAY, once_out_is_gone};

#[test]
fn nothing_is_removed_for_a_project_whose_disk_is_away() {
    let app = App::that_builds();
    drop(app.open_store());
    leaves_alone(&app.nook, &app.project, || {
        assert!(app.scheduler.idle_tasks().is_empty());
    });
}

/// The setup makes `deps/`, without which the gate fails, and the gate makes `out/`. The agent
/// changes a file, and what it is asked for says how the task ends.
const NOOK_TOML: &str = r#"
[[agent]]
name = "fake"
command = "/bin/sh"
args = ["-c", '''
echo x >> code
case "$0" in *case-review*) echo x >> guarded ;; *case-fail*) echo x > broken ;; esac
''', "{prompt}"]

[[gate]]
name = "test"
command = "mkdir -p out && echo x > out/built && test -f deps/made && test ! -e broken"

[[protect]]
paths = ["guarded"]
reason = "a person looks at it"

[worktree]
setup = '''
echo of the worktree
if test -e "$NOOK_WORKTREE/../no-setup"; then
    BLOCKED
fi
mkdir -p deps && echo x > deps/made && echo x >> "$NOOK_WORKTREE/../setups"
'''
reclaim = ["out", "deps", "src"]
"#;

/// What the setup does while there is a file `no-setup`: it leaves something that Git does not
/// ignore, and fails.
const FAILS: &str = "echo x > half; exit 1";

/// [`NOOK_TOML`] with `lines` in place of its setup.
fn with_setup(lines: &str) -> String {
    let (before, rest) = NOOK_TOML.split_once("setup = ").unwrap();
    let (_, after) = rest.split_once("\n'''\n").unwrap();
    format!("{before}{lines}\n{after}")
}

impl App {
    fn that_builds() -> Self {
        Self::that_builds_with(&NOOK_TOML.replace("BLOCKED", FAILS))
    }

    fn that_builds_with(nook_toml: &str) -> Self {
        let app = Self::new(nook_toml);
        app.repo.write(".gitignore", "out/\ndeps/\n");
        app.repo.write("src/file", "x\n");
        app.repo.commit("ignore the output");
        app
    }

    async fn reclaim_at(&self, now: SystemTime) {
        let reclaim = move |this: &Scheduler| this.reclaim_unused_at(now);
        self.scheduler.blocking(reclaim).await;
    }

    async fn retry(&self, id: TaskId) -> Task {
        let retry = self.scheduler.retry(self.project.clone(), id, None, None);
        retry.await.unwrap();
        self.end(id).await
    }

    async fn recheck(&self, id: TaskId) -> Task {
        let project = self.project.clone();
        let recheck = self.scheduler.recheck(project, id, Vec::new());
        recheck.await.unwrap();
        self.end(id).await
    }

    /// Removes the output of every task, however long ago it ended.
    async fn reclaim_all(&self) {
        self.reclaim_at(SystemTime::now() + AFTER_OTHERS).await;
    }

    /// Commits `nook_toml` to the default branch, for the tasks from now on.
    fn configure(&self, nook_toml: &str) {
        self.repo.write_nook_toml(nook_toml);
        self.repo.commit("change the settings");
    }

    /// A file next to the worktrees, which a setup looks for or writes.
    fn beside(&self, name: &str) -> PathBuf {
        self.nook.worktrees(&self.project).join(name)
    }

    fn commit_of(&self, task: &Task) -> String {
        self.repo.git(&["rev-parse", &task.branch])
    }

    /// How often the setup of any task has run.
    fn setups(&self) -> usize {
        let setups = fs::read_to_string(self.beside("setups"));
        setups.unwrap().lines().count()
    }
}

#[tokio::test]
async fn output_of_an_approved_task_goes_after_an_hour_and_its_commits_stay() {
    let app = App::that_builds();
    let waits = app.run("case-review").await;
    assert_eq!(waits.state, TaskState::NeedsReview, "{}", waits.reason);
    let (id, ended) = (waits.id, waits.state_since);
    let approve = Verdict::Approved { reason: None };
    let decided = app.scheduler.decide(app.project.clone(), id, None, approve);
    let task = decided.await.unwrap().0;
    assert_eq!(task.state, TaskState::Passed);
    // The approval came later, but it is no step.
    assert_eq!(idle_since(&app.open_store(), &task).unwrap(), ended);
    let commit = app.commit_of(&task);
    let has = |dir: &str| task.worktree.join(dir).exists();

    app.reclaim_at(ended + AFTER_PASSED - Duration::from_millis(1))
        .await;
    assert!(has("out/built") && has("deps/made"));
    app.reclaim_at(ended + AFTER_PASSED).await;

    assert!(!has("out") && !has("deps"));
    assert!(has("src/file") && has("code"), "Git has these");
    assert_eq!(app.commit_of(&task), commit);
    let temporary = app.nook.task_tmp(&app.project, id);
    let left = fs::read_dir(&temporary).unwrap().flatten();
    let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
    assert_eq!(
        left,
        [".nook-task"],
        "the output is deleted and not only moved"
    );
}

#[tokio::test]
async fn a_retry_and_a_recheck_make_the_output_again_and_run_the_setup_only_if_it_is_gone() {
    let app = App::that_builds();
    let failed = app.run("case-fail").await;
    let waits = app.run("case-review").await;
    let gone = |task: &Task| {
        let dirs = ["out", "deps"].map(|dir| task.worktree.join(dir).exists());
        dirs == [false, false]
    };
    let there = |task: &Task| {
        let files = ["out/built", "deps/made"].map(|file| task.worktree.join(file).exists());
        files == [true, true]
    };
    app.reclaim_at(waits.state_since + AFTER_OTHERS).await;
    assert!(gone(&failed) && gone(&waits));
    assert_eq!(app.setups(), 2);

    let again = app.retry(failed.id).await;
    assert_eq!(again.state, TaskState::Failed, "{}", again.reason);
    assert!(there(&failed));
    assert_eq!(app.setups(), 3);

    for setups in [4, 4] {
        // The second one finds everything, so it does not need the setup.
        let again = app.recheck(waits.id).await;
        // Without the setup, the gate would fail.
        assert_eq!(again.state, TaskState::NeedsReview, "{}", again.reason);
        assert!(there(&waits));
        assert_eq!(app.setups(), setups);
    }
}

#[tokio::test]
async fn a_worktree_that_was_ready_stays_ready_if_its_setup_fails_when_it_runs_again() {
    let app = App::that_builds();
    let task = app.run("case-fail").await;
    app.reclaim_at(task.state_since + AFTER_OTHERS).await;
    fs::write(app.beside("no-setup"), "").unwrap();

    let failed = app.retry(task.id).await;
    assert_eq!(failed.state, TaskState::Error, "{}", failed.reason);
    assert!(app.open_store().history(task.id).unwrap().is_ready());
    fs::remove_file(app.beside("no-setup")).unwrap();
    let again = app.retry(task.id).await;

    assert_eq!(again.state, TaskState::Failed, "{}", again.reason);
    assert!(task.worktree.join("deps/made").exists());
    assert_eq!(app.setups(), 2);
}

/// The branch of an old task can lack what a later setup needs.
#[tokio::test]
async fn the_setup_of_the_worktree_runs_again_also_if_the_project_has_another_one_or_none() {
    let app = App::that_builds();
    let failed = app.run("case-fail").await;
    let waits = app.run("case-review").await;
    for (now, setups) in [("setup = \"exit 9\"", 4), ("", 6)] {
        app.configure(&with_setup(now));
        app.reclaim_all().await;

        let again = app.retry(failed.id).await;
        assert_eq!(again.state, TaskState::Failed, "{}", again.reason);
        let again = app.recheck(waits.id).await;
        assert_eq!(again.state, TaskState::NeedsReview, "{}", again.reason);
        assert_eq!(app.setups(), setups);
    }
}

#[tokio::test]
async fn the_setup_of_a_new_task_runs_if_that_of_the_worktree_fails_and_the_log_has_both() {
    let app = App::that_builds();
    let failed = app.run("case-fail").await;
    let waits = app.run("case-review").await;
    app.reclaim_all().await;
    fs::write(app.beside("no-setup"), "").unwrap();

    app.configure(&with_setup(&format!(
        "setup = \"echo of now; exec {}\"\nsetup_timeout = \"1s\"",
        run_until_stopped()
    )));
    let again = app.retry(failed.id).await;
    assert_eq!(again.state, TaskState::Error);
    assert_eq!(
        again.reason,
        "neither setup succeeded: with the one that prepared the worktree, setup exited with \
         code 1; with the one that a new task gets now, setup timed out after 1s"
    );
    let logs = app.nook.task_logs(&app.project, failed.id);
    let log = |stream: &str| {
        let file = task_log::run_dir(&logs, again.runs).join(format!("setup.{stream}"));
        fs::read_to_string(file).unwrap()
    };
    let line = "\n[nook: setup exited with code 1; what follows is the setup that a new task \
                gets now]\n";
    assert_eq!(log("stdout"), format!("of the worktree\n{line}of now\n"));
    assert_eq!(log("stderr"), line);

    // What the worktree got when it was prepared stays, so the file to copy is not looked for.
    let corrected = "mkdir -p deps && echo now > deps/made && echo x > other-half";
    app.configure(&with_setup(&format!(
        "setup = \"{corrected}\"\ncopy = [\"missing\"]"
    )));
    // An agent can write these, and nobody has committed them to the default branch.
    let of_the_agent = with_setup("setup = \"exit 9\"");
    app.repo.write_nook_toml(&of_the_agent);
    fs::write(failed.worktree.join("nook.toml"), &of_the_agent).unwrap();
    let again = app.retry(failed.id).await;
    assert_eq!(again.state, TaskState::Failed, "{}", again.reason);
    // What either setup left is no change of the task, or else the gate would not run.
    let again = app.recheck(waits.id).await;
    assert_eq!(again.state, TaskState::NeedsReview, "{}", again.reason);

    for task in [failed, waits] {
        let made = fs::read_to_string(task.worktree.join("deps/made"));
        assert_eq!(made.unwrap(), "now\n");
        assert!(task.worktree.join("half").exists());
    }
}

/// Otherwise the recheck would refuse the worktree, and a retry would commit the change.
#[tokio::test]
async fn a_task_ends_if_a_setup_that_failed_changed_a_tracked_file_until_that_is_put_back() {
    const CHANGED: &str = "setup exited with code 1; files that Git tracks changed while it ran, \
                           so put them back by hand before you retry or drop the task: src/file";
    let changes = "echo y > src/file; exit 1";
    let of_both = format!(
        "neither setup succeeded: with the one that prepared the worktree, setup exited with code \
         1; with the one that a new task gets now, {CHANGED}"
    );
    for (first, now, reason) in [(changes, "exit 9", CHANGED), (FAILS, changes, &of_both)] {
        let app = App::that_builds_with(&NOOK_TOML.replace("BLOCKED", first));
        let waits = app.run("case-review").await;
        app.reclaim_all().await;
        fs::write(app.beside("no-setup"), "").unwrap();
        app.configure(&with_setup(&format!("setup = '''\n{now}\n'''")));

        let again = app.recheck(waits.id).await;

        assert_eq!(again.state, TaskState::Error);
        assert_eq!(again.reason, reason);
        let file = waits.worktree.join("src/file");
        assert_eq!(fs::read_to_string(&file).unwrap(), "y\n");

        fs::write(&file, "x\n").unwrap();
        fs::remove_file(app.beside("no-setup")).unwrap();
        let again = app.recheck(waits.id).await;
        assert_eq!(again.state, TaskState::NeedsReview, "{}", again.reason);
    }
}

/// The setup fails only the first time, so the end of the task shows whether it ran twice.
#[tokio::test]
async fn a_setup_that_is_still_the_same_runs_twice_only_if_it_has_more_time_now() {
    let nook_toml = |timeout: &str| {
        let fails_once = "rm \"$NOOK_WORKTREE/../no-setup\"; exit 1";
        let timeout = format!("setup_timeout = \"{timeout}\"\nreclaim = ");
        let nook_toml = NOOK_TOML.replace("BLOCKED", fails_once);
        nook_toml.replace("reclaim = ", &timeout)
    };
    let app = App::that_builds_with(&nook_toml("5m"));
    let task = app.run("case-fail").await;
    app.reclaim_all().await;
    for (now, state) in [
        (with_setup("setup_timeout = \"6m\""), TaskState::Error),
        (nook_toml("4m"), TaskState::Error),
        (nook_toml("5m"), TaskState::Error),
        (nook_toml("6m"), TaskState::Failed),
    ] {
        app.configure(&now);
        fs::write(app.beside("no-setup"), "").unwrap();

        let again = app.retry(task.id).await;

        assert_eq!(again.state, state, "{}", again.reason);
        if state == TaskState::Error {
            assert_eq!(again.reason, "setup exited with code 1");
        }
    }
}

#[tokio::test]
async fn whoever_interrupts_one_of_the_setups_interrupts_the_task() {
    let waits = format!(
        "echo x > \"$NOOK_WORKTREE/../waits\"; exec {}",
        run_until_stopped()
    );
    for (of_the_worktree, now) in [
        (&*waits, "echo x > \"$NOOK_WORKTREE/../other\""),
        ("exit 1", &*waits),
    ] {
        let app = App::that_builds_with(&NOOK_TOML.replace("BLOCKED", of_the_worktree));
        let task = app.run("case-fail").await;
        app.reclaim_all().await;
        fs::write(app.beside("no-setup"), "").unwrap();
        app.configure(&with_setup(&format!("setup = '''\n{now}\n'''")));

        let interrupt = async {
            while !app.beside("waits").exists() {
                sleep(Duration::from_millis(10)).await;
            }
            app.scheduler.stop(&app.project, task.id).await.unwrap()
        };
        let (again, stopped) = tokio::join!(app.retry(task.id), timeout(DEADLINE, interrupt));

        stopped.expect("a setup waits");
        assert_eq!(again.reason, "setup was interrupted by the user");
        assert!(!app.beside("other").exists());
    }
}

#[tokio::test]
async fn output_that_was_moved_out_but_not_deleted_goes_the_next_time() {
    let nook_toml = NOOK_TOML.replace("BLOCKED", FAILS);
    let app = App::that_builds_with(&nook_toml.replace(", \"src\"", ""));
    let task = app.run("pass").await;
    for dir in ["out", "deps"] {
        fs::remove_dir_all(task.worktree.join(dir)).unwrap();
    }
    // As a daemon leaves it that was killed right after it had moved the output.
    let temporary = app.nook.task_tmp(&app.project, task.id);
    let moved = temporary.join(".nook-reclaimed-0/0.cleared");
    fs::create_dir_all(&moved).unwrap();
    fs::write(moved.join("built"), "x").unwrap();
    fs::write(temporary.join("other"), "x").unwrap();

    app.reclaim_at(task.state_since + AFTER_PASSED).await;

    assert!(!moved.exists());
    assert!(temporary.join("other").exists());

    // The same after a person removed the worktree.
    fs::create_dir_all(&moved).unwrap();
    fs::remove_dir_all(&task.worktree).unwrap();
    app.reclaim_at(task.state_since + AFTER_PASSED).await;
    assert!(!moved.exists());
    assert!(!Trash::is_left(&temporary));
}

/// The daemon was killed before it knew whether somebody needs what it had moved out.
#[tokio::test]
async fn output_that_nobody_decided_about_stays_and_the_task_says_where() {
    let app = App::that_builds();
    let task = app.run("pass").await;
    let temporary = app.nook.task_tmp(&app.project, task.id);
    let repository = "0/tool/.git/objects";
    fs::create_dir_all(temporary.join(".nook-reclaimed-0").join(repository)).unwrap();

    app.reclaim_at(task.state_since + AFTER_PASSED).await;

    assert!(!task.worktree.join("out").exists(), "the rest goes");
    let details = app.scheduler.task_details(&app.project, task.id);
    let [place] = &details.await.unwrap().kept_output[..] else {
        panic!("one was kept");
    };
    assert!(place.join("tool/.git/objects").exists());
    app.scheduler
        .clean(app.project.clone(), task.id)
        .await
        .unwrap();
    assert!(!temporary.exists());
    assert!(place.join("tool/.git/objects").exists());
}

/// Git sees a difference, so nobody can say that it is not needed, and its place is taken.
#[tokio::test]
async fn output_that_cannot_get_back_stays_and_the_task_says_where() {
    let app = App::that_builds();
    let task = app.run("pass").await;
    once_out_is_gone(&task.worktree, "src/file", IN_THE_WAY);

    app.reclaim_all().await;

    let details = app.scheduler.task_details(&app.project, task.id);
    let [place] = &details.await.unwrap().kept_output[..] else {
        panic!("it was kept");
    };
    assert!(place.join("built").exists());
    assert!(!task.worktree.join("out/built").exists());
}

/// The daemon makes a worktree and then records that, so it can be killed in between.
#[tokio::test]
async fn output_goes_also_if_the_daemon_was_killed_before_it_recorded_the_worktree() {
    let app = App::that_builds();
    let task = app.run("case-fail").await;
    let output = task.worktree.join("out");
    let forget = "DROP TRIGGER events_are_not_deleted;
                  DELETE FROM events WHERE kind = 'worktree_created';";
    app.open_store().conn().execute_batch(forget).unwrap();
    app.reclaim_all().await;
    assert!(output.exists(), "nothing says that it is of the task");

    app.retry(task.id).await;
    app.reclaim_all().await;
    assert!(!output.exists());

    // The same with the worktree that a dropped task gets again, whose setup then fails.
    let dropped = app.scheduler.drop_task(app.project.clone(), task.id, None);
    dropped.await.unwrap();
    let worktree = task.worktree.to_str().unwrap();
    app.repo.git(&["worktree", "add", worktree, &task.branch]);
    fs::write(app.beside("no-setup"), "").unwrap();
    let ended = app.retry(task.id).await;
    assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
    fs::create_dir(&output).unwrap();
    fs::write(output.join("built"), "x").unwrap();
    app.reclaim_all().await;
    assert!(!output.exists());
}

/// The agent can write the file that says which repository the worktree is of.
#[tokio::test]
async fn nothing_goes_from_a_worktree_that_became_one_of_another_repository() {
    let app = App::that_builds();
    let task = app.run("pass").await;
    let moved = app.nook.task_tmp(&app.project, task.id);
    let moved = moved.join(".nook-reclaimed-0/0.cleared");
    fs::create_dir_all(&moved).unwrap();
    let pointer = task.worktree.join(".git");
    fs::remove_file(&pointer).unwrap();
    let init = ["init", "--quiet", task.worktree.to_str().unwrap()];
    app.repo.git(&init);
    fs::write(pointer.join("info/exclude"), "out/\n").unwrap();

    app.reclaim_all().await;

    assert!(task.worktree.join("out").exists());
    assert!(!moved.exists(), "this was out of the worktree before");
}

/// The task ended because the directory was there.
#[tokio::test]
async fn the_output_of_a_person_stays_where_a_task_would_have_had_its_worktree() {
    let app = App::that_builds();
    let person = app.beside("login");
    let make = |branch: &str| {
        let made = ["worktree", "add", "-b", branch, person.to_str().unwrap()];
        app.repo.git(&made);
        fs::create_dir(person.join("out")).unwrap();
    };
    make("of-a-person");

    let mut new = app.new_task();
    new.branch = Some("login".to_owned());
    let id = app.scheduler.request(new).await.unwrap().id;
    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Error);
    assert_eq!(ended.worktree, person, "{}", ended.reason);
    app.reclaim_all().await;
    assert!(person.join("out").exists());

    // The same once the task had a worktree that was removed.
    let removed = app
        .repo
        .git(&["worktree", "remove", "--force", person.to_str().unwrap()]);
    assert_eq!(removed, "");
    let ran = app.retry(id).await;
    assert_eq!(ran.state, TaskState::Passed, "{}", ran.reason);
    let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
    dropped.await.unwrap();
    make("of-a-person-again");
    let ended = app.retry(id).await;
    assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
    app.reclaim_all().await;
    assert!(person.join("out").exists());
}

#[tokio::test]
async fn a_full_disk_takes_what_passed_first_then_what_failed_and_the_oldest_of_each() {
    let app = App::that_builds();
    let mut tasks = Vec::new();
    for (prompt, state) in [
        ("case-review", TaskState::NeedsReview),
        ("case-fail", TaskState::Failed),
        ("pass", TaskState::Passed),
        ("pass", TaskState::Passed),
        ("case-fail", TaskState::Failed),
    ] {
        let task = app.run(prompt).await;
        assert_eq!(task.state, state, "{}", task.reason);
        tasks.push(task);
    }
    // Somebody goes on with the last one, which has to keep its output.
    let queued = tasks.last().unwrap();
    let mut store = app.open_store();
    let reason = "the user retries it".to_owned();
    let change = StateChanged::new(queued.state, Trigger::Retry, reason).unwrap();
    store.change_state(queued.id, change).unwrap();
    let kept = { app.scheduler.reclaim(&app.project, queued.id) }.unwrap();
    assert_eq!(kept, Vec::<PathBuf>::new());

    let outputs: Vec<PathBuf> = tasks.iter().map(|task| task.worktree.join("out")).collect();
    let reclaim = move |this: &Scheduler| {
        let there = || {
            let there = outputs.iter().map(|out| u8::from(out.exists()));
            there.collect::<Vec<_>>()
        };
        let mut seen = Vec::new();
        this.reclaim_until(|| {
            seen.push(there());
            false
        });
        seen.push(there());
        seen
    };
    let seen = app.scheduler.blocking(reclaim).await;

    let expected = [
        [1, 1, 1, 1, 1],
        [1, 1, 0, 1, 1],
        [1, 1, 0, 0, 1],
        [1, 0, 0, 0, 1],
        [0, 0, 0, 0, 1],
    ];
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn nothing_more_goes_once_there_is_enough_room() {
    let app = App::that_builds();
    let task = app.run("pass").await;
    let reclaim = |this: &Scheduler| this.reclaim_until(|| true);
    app.scheduler.blocking(reclaim).await;
    assert!(task.worktree.join("out").exists());
}

/// The task is dropped at once, and its worktree is deleted later.
#[tokio::test]
async fn no_output_goes_for_space_that_a_dropped_task_is_about_to_free() {
    let app = App::that_builds();
    let (dropped, other) = (app.run("pass").await, app.run("pass").await);
    let drop = app
        .scheduler
        .drop_task(app.project.clone(), dropped.id, None);
    drop.await.unwrap();
    let gone = app.nook.tmp().join(format!("app/{}.gone", dropped.id));
    assert!(gone.exists());

    let reclaim = move |this: &Scheduler| this.reclaim_until(|| !gone.exists());
    app.scheduler.blocking(reclaim).await;

    assert!(other.worktree.join("out").exists());
}

#[tokio::test]
async fn the_daemon_looks_for_unused_output_by_itself() {
    let app = App::that_builds();
    let task = app.run("pass").await;
    let output = task.worktree.join("out");
    assert!(output.exists(), "{}", task.reason);
    let in_an_hour = || SystemTime::now() + AFTER_PASSED;

    let looks = { app.scheduler.clone() }.reclaim_unused(DEADLINE * 60, in_an_hour);
    let gone = async {
        while output.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        () = looks => unreachable!("it goes on"),
        gone = timeout(DEADLINE, gone) => gone.expect("the output goes"),
    }
}

#[test]
fn what_failed_or_waits_for_a_person_stays_for_a_day() {
    let idle = |state| Idle {
        group: group(state).unwrap(),
        since: SystemTime::UNIX_EPOCH + AFTER_OTHERS,
        project: "app".parse().unwrap(),
        id: TaskId::new(1).unwrap(),
    };
    for (state, limit) in [
        (TaskState::Passed, Duration::from_hours(1)),
        (TaskState::Failed, Duration::from_hours(24)),
        (TaskState::Error, Duration::from_hours(24)),
        (TaskState::NeedsReview, Duration::from_hours(24)),
    ] {
        let idle = idle(state);
        assert!(idle.is_unused(idle.since + limit), "{state}");
        let before = idle.since + limit - Duration::from_millis(1);
        assert!(!idle.is_unused(before), "{state}");
        assert!(!idle.is_unused(SystemTime::UNIX_EPOCH), "{state}");
    }
}

/// Such as the server of sccache. Later builds go through it, also those of the user, and it
/// needs the `TMPDIR` that it was started with.
#[tokio::test]
async fn a_server_that_goes_on_keeps_the_temporary_files_of_its_task_with_their_mark() {
    for is_dropped in [true, false] {
        let (app, task, server) = that_leaves("in /").await;
        let note = app.nook.setup_again(&app.project, task.id);
        fs::write(&note, "x").unwrap();

        let (project, id) = (app.project.clone(), task.id);
        if is_dropped {
            let dropped = app.scheduler.drop_task(project, id, None).await;
            dropped.unwrap();
        } else {
            app.scheduler.clean(project, id).await.unwrap();
        }

        test_kill_process(server).expect("it goes on");
        let temporary = app.nook.task_tmp(&app.project, id);
        assert!(temporary.join("pid").exists());
        assert!(!task.worktree.exists() && !note.exists());
        // Once it has ended, the mark still says that this can go.
        kill_process(server, Signal::KILL).unwrap();
        let removed = task_dir::remove(&app.nook, &app.project, id);
        assert!(removed.is_some());
        assert!(!temporary.exists());
    }
}

/// Closes a task that left something with `close`, and checks that only its branch and its logs
/// are there after it.
async fn nothing_is_left_after(close: impl AsyncFnOnce(&App, TaskId)) {
    let (app, task, pid) = that_leaves("").await;
    let temporary = app.nook.task_tmp(&app.project, task.id);
    let note = app.nook.setup_again(&app.project, task.id);
    fs::write(&note, "x").unwrap();
    // It is not of this task, and nothing says whose it is.
    let unmarked = app.nook.task_tmp(&app.project, TaskId::new(99).unwrap());
    fs::create_dir(&unmarked).unwrap();
    let of_git = app.nook.git_config_of_agent(&app.project, task.id);
    assert!(of_git.exists());

    close(&app, task.id).await;

    assert!(!of_git.exists());
    assert!(!task.worktree.exists());
    assert!(!temporary.exists());
    assert!(!note.exists());
    until_ended(pid).await;
    assert!(unmarked.exists());
    assert!(app.nook.task_logs(&app.project, task.id).exists());
    app.commit_of(&task);
}

#[tokio::test]
async fn nothing_of_a_dropped_task_is_left() {
    nothing_is_left_after(async |app, id| {
        let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
        dropped.await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn nothing_of_a_cleaned_task_is_left() {
    nothing_is_left_after(async |app, id| {
        app.scheduler.clean(app.project.clone(), id).await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn nothing_is_left_either_if_the_worktree_was_gone_before() {
    nothing_is_left_after(async |app, id| {
        let worktree = app.open_store().task(id).unwrap().worktree;
        let worktree = worktree.to_str().unwrap();
        app.repo.git(&["worktree", "remove", "--force", worktree]);
        let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
        dropped.await.unwrap();
    })
    .await;
}
