//! Tests of a run that takes in the base branch of a repository that is not from GitHub, and of a
//! daemon that is killed while it does that. They protect
//! `docs/task-model.md#the-base-branch-before-the-gates` and
//! `docs/resume.md#after-the-daemon-stopped-unexpectedly`.

use std::cell::RefCell;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::process::Command;

use nook_test_support::{TempHome, git};
use rustix::fs::OFlags;

use super::fixture::{App, until};
use super::restarted_checks_tests::{app_in, kill, restart};
use crate::event::{Event, SignalKind};
use crate::status::TaskDetails;
use crate::task::{Task, TaskId, TaskState};

/// The number of the only task.
fn one() -> TaskId {
    TaskId::new(1).unwrap()
}

/// A project with the files `code` and `gone`. The agent of its task runs the script `agent` in the
/// home. The only gate needs the file `new`, which the first run cannot have.
async fn failed(agent: &str) -> (App, Task) {
    let home = TempHome::new();
    let script = home.path().join("agent");
    fs::write(&script, agent).unwrap();
    let toml = format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"{}\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"test -e new\"\n",
        script.display()
    );
    let app = app_in(home, &toml);
    app.repo.write("code", "base\n").write("gone", "base\n");
    app.repo.commit("files");
    let id = app.request().await;
    assert_eq!(id, one());
    let task = app.end(id).await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    (app, task)
}

impl App {
    /// Changes, adds and deletes a file on `main`, as a person does it. Returns the commit.
    fn move_main(&self) -> String {
        self.repo.write("code", "theirs\n").write("new", "theirs\n");
        self.repo.delete("gone").commit("what others did")
    }

    async fn retry_it(&self) {
        let retried = self
            .scheduler
            .retry(self.project.clone(), one(), None, None);
        retried.await.unwrap();
    }

    fn head(&self) -> String {
        self.repo.git(&["rev-parse", "nook/1"])
    }

    fn parents(&self, commit: &str) -> String {
        self.repo.git(&["log", "-1", "--format=%P", commit])
    }

    async fn details_of_it(&self) -> TaskDetails {
        let details = self.scheduler.task_details(&self.project, one());
        details.await.unwrap()
    }
}

#[tokio::test]
async fn a_retry_takes_in_what_a_person_committed_to_the_base_branch_before_it() {
    let (app, first) = failed("echo mine > added").await;
    let own = first.commit.unwrap();
    let main = app.move_main();

    app.retry_it().await;

    let task = app.end(one()).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let commit = task.commit.unwrap();
    assert_eq!(app.parents(&commit), format!("{own} {main}"));
    let changed = app.details_of_it().await.diff.unwrap();
    assert_eq!(changed.base_commit, main);
    assert_eq!(changed.files.len(), 1);
    // It is no commit that GitHub named.
    let events = app.open_store().events(one()).unwrap();
    let taken = events.iter().find_map(|event| match &event.event {
        Event::ChangesTaken(taken) => Some(taken.from_github.clone()),
        _ => None,
    });
    assert_eq!(taken, Some(None));
}

/// Its commit would count as one of the base branch, and nobody would see what it changed.
#[tokio::test]
async fn a_base_branch_that_the_agent_moved_is_not_taken_in_also_not_by_a_later_run() {
    let moves = "echo hacked > new; git add new; \
                 tree=$(git write-tree); git reset -q; rm new; \
                 git update-ref refs/heads/main $(git commit-tree -p main -m hacked $tree)";
    let (app, first) = failed(&format!("echo mine > added; {moves}")).await;
    let started = app.repo.git(&["rev-parse", "main~1"]);
    assert_eq!(app.repo.git(&["show", "main:new"]), "hacked");
    let own = first.commit.unwrap();
    assert_eq!(app.parents(&own), started);

    fs::write(app.home.path().join("agent"), "echo more > added").unwrap();
    app.retry_it().await;

    let task = app.end(one()).await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    let commit = task.commit.unwrap();
    assert_eq!(app.parents(&commit), own);
    assert!(!task.worktree.join("new").exists());
}

/// Task 1, whose daemon was killed in its second run right after the branch got the merge with
/// `main`. That was not recorded as its commit yet.
struct Killed {
    app: App,
    /// The commit of the task, which is recorded.
    own: String,
    main: String,
    merged: String,
    task: Task,
}

impl Killed {
    async fn new() -> Self {
        let (app, task) = failed("echo mine > added").await;
        let own = task.commit.clone().unwrap();
        let main = app.move_main();
        // Neither the commit nor the error about that can be recorded.
        let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                       WHEN (NEW.kind = 'changes_taken')
                       OR (NEW.kind = 'state_changed' AND NEW.data ->> 'from' = 'verifying')
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
        let store = app.open_store();
        store.conn().execute_batch(refuses).unwrap();
        // The diff of the task is a pipe. Nook writes the one of the merge after it has changed the
        // worktree and the branch for the last time. What the test does there later is safe then,
        // because a killed daemon would stop, and the one here goes on.
        let diff = app.nook.task_diff(&app.project, one());
        fs::remove_file(&diff).unwrap();
        let made = crate::spawn::output(Command::new("mkfifo").arg(&diff)).unwrap();
        assert!(made.status.success());
        // Nobody waits for the other end of a pipe that is open for both.
        let mut options = fs::OpenOptions::new();
        let options = options.read(true).write(true);
        let no_wait = OFlags::NONBLOCK.bits().cast_signed();
        let pipe = options.custom_flags(no_wait).open(&diff).unwrap();
        app.retry_it().await;
        let written = RefCell::new(Vec::new());
        let are_both_there = || {
            // It ends with an error once nothing is left to read, and keeps what it has read.
            let _ = (&pipe).read_to_end(&mut written.borrow_mut());
            let written = String::from_utf8_lossy(&written.borrow()).into_owned();
            // The first one is of the commit of the agent.
            written.matches("diff --git").count() == 2
        };
        until("the diff of the merge is written", are_both_there).await;
        fs::remove_file(&diff).unwrap();
        kill(&app).await;
        let accepts = store.conn().execute_batch("DROP TRIGGER refusal");
        accepts.unwrap();
        let merged = app.head();
        assert_eq!(app.parents(&merged), format!("{own} {main}"));
        assert_eq!(store.task(one()).unwrap().state, TaskState::Verifying);
        let killed = Self {
            app,
            own,
            main,
            merged,
            task,
        };
        killed.has(IN_MERGE);
        killed
    }

    /// The daemon had not moved the branch yet.
    fn before_the_move(&self) {
        self.git(&["reset", "-q", "--hard", &self.own]);
        self.has(OWN);
    }

    /// Git had already written the files of the merge then.
    fn in_the_middle(&self) {
        self.before_the_move();
        fs::write(self.task.worktree.join("code"), "theirs\n").unwrap();
        fs::write(self.task.worktree.join("new"), "theirs\n").unwrap();
        fs::remove_file(self.task.worktree.join("gone")).unwrap();
        self.has(IN_MERGE);
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.task.worktree, args)
    }

    fn files(&self) -> [Option<String>; 4] {
        let read = |file| fs::read_to_string(self.task.worktree.join(file)).ok();
        ["added", "code", "gone", "new"].map(read)
    }

    /// Checks the text of each file.
    #[track_caller]
    fn has(&self, files: [Option<&str>; 4]) {
        assert_eq!(self.files(), files.map(|text| text.map(str::to_owned)));
    }

    /// Lets another daemon go on, and returns the task once it has ended.
    async fn restarted(&mut self) -> Task {
        restart(&mut self.app).await;
        self.app.end(one()).await
    }

    async fn began_again(&self) -> Vec<String> {
        self.app.details_of_it().await.began_again
    }
}

const OWN: [Option<&str>; 4] = [Some("mine\n"), Some("base\n"), Some("base\n"), None];
const IN_MERGE: [Option<&str>; 4] = [Some("mine\n"), Some("theirs\n"), None, Some("theirs\n")];

const STOPPED: &str = "daemon stopped unexpectedly";

#[tokio::test]
async fn a_daemon_that_was_killed_after_the_move_lets_the_next_one_check_the_merge() {
    let mut killed = Killed::new().await;

    let task = killed.restarted().await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(task.commit.as_ref(), Some(&killed.merged));
    assert_eq!(killed.app.head(), killed.merged);
    killed.has(IN_MERGE);
    let why = format!("{STOPPED}, so the checks run on the merge with main (1 of 3)");
    let details = killed.app.details_of_it().await;
    assert_eq!((details.began_again, details.runs), (vec![why], 2));
    assert_eq!(details.diff.unwrap().base_commit, killed.main);
    assert_eq!(details.signals, []);
}

#[tokio::test]
async fn a_daemon_that_was_killed_before_the_move_costs_only_the_merge() {
    for in_the_middle in [false, true] {
        let mut killed = Killed::new().await;
        if in_the_middle {
            killed.in_the_middle();
        } else {
            killed.before_the_move();
        }

        let task = killed.restarted().await;

        // The gate needs what only the merge has.
        assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
        assert_eq!(task.commit.as_ref(), Some(&killed.own));
        assert_eq!(killed.app.head(), killed.own);
        killed.has(OWN);
        assert_eq!(killed.git(&["status", "--porcelain"]), "");
        let why = format!("{STOPPED}, so the checks run again on the same commit (1 of 3)");
        assert_eq!(killed.began_again().await, [why]);

        // The next run takes it in again.
        killed.app.retry_it().await;
        let task = killed.app.end(one()).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let parents = killed.app.parents(&task.commit.unwrap());
        assert_eq!(parents, format!("{} {}", killed.own, killed.main));
    }
}

#[tokio::test]
async fn a_file_that_somebody_changed_after_the_daemon_was_killed_stays_and_nothing_moves() {
    for file in ["added", "code", "other"] {
        let mut killed = Killed::new().await;
        killed.in_the_middle();
        let file = killed.task.worktree.join(file);
        fs::write(&file, "somebody\n").unwrap();
        let files = killed.files();

        let task = killed.restarted().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "does not match the commit";
        assert!(task.reason.contains(says), "{}", task.reason);
        assert_eq!(killed.files(), files);
        assert_eq!(fs::read_to_string(&file).unwrap(), "somebody\n");
        assert_eq!(killed.app.head(), killed.own);
    }
}

#[tokio::test]
async fn a_commit_that_somebody_made_after_the_daemon_was_killed_is_not_checked_unasked() {
    for on_the_merge in [true, false] {
        let mut killed = Killed::new().await;
        if !on_the_merge {
            killed.before_the_move();
        }
        let commit = ["commit", "-q", "--allow-empty", "-m", "by a person"];
        killed.git(&commit);
        let theirs = killed.app.head();

        let task = killed.restarted().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = format!(
            "points to {theirs}, but the commit that was checked is {}",
            killed.own
        );
        assert!(task.reason.contains(&says), "{}", task.reason);
        assert_eq!(killed.app.head(), theirs);
        // The merge is not theirs.
        let found = killed.app.details_of_it().await.task.by_hand.unwrap();
        let subjects: Vec<_> = found.commits.iter().map(|it| &*it.line.subject).collect();
        assert_eq!(subjects, ["by a person"], "{on_the_merge}");
        assert_eq!(found.from_base, on_the_merge);
    }
}

/// The checks are not cut off here, so the signal of the conflict has to survive another way.
#[tokio::test]
async fn a_conflict_that_was_recorded_before_the_daemon_was_killed_still_needs_a_person() {
    let (mut app, task) = failed("echo mine > added").await;
    app.repo.write("added", "theirs\n").write("new", "theirs\n");
    app.repo.commit("what others did");
    fs::write(
        app.home.path().join("agent"),
        "echo mine > added; echo x > new",
    )
    .unwrap();
    // Nothing after the conflict can be recorded.
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                   WHEN EXISTS (SELECT 1 FROM events WHERE kind = 'update_conflicted')
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    let store = app.open_store();
    store.conn().execute_batch(refuses).unwrap();
    app.retry_it().await;
    let conflicts = || store.task(one()).unwrap().update_conflict.is_some();
    until("the conflict is recorded", conflicts).await;
    kill(&app).await;
    let accepts = store.conn().execute_batch("DROP TRIGGER refusal");
    accepts.unwrap();

    restart(&mut app).await;

    let ended = app.end(one()).await;
    assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
    let signals = app.details_of_it().await.signals;
    let kinds: Vec<_> = signals.iter().map(|it| it.kind).collect();
    assert_eq!(kinds, [SignalKind::BaseConflict]);
    assert_ne!(ended.commit, task.commit);
}
