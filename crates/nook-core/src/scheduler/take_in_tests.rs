//! Tests of a run that takes the base branch in and is cut off while it does that, also because the
//! daemon is killed. They protect `docs/task-model.md#the-base-branch-before-the-gates` and
//! `docs/resume.md#after-the-daemon-stopped-unexpectedly`.

use std::cell::RefCell;
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::process::Command;

use nook_test_support::{FakeGitHub, TempHome, git, is_live_process, wait_while_exists};
use rustix::fs::OFlags;
use tokio::time::{advance, pause, resume};

use super::fixture::{App, until};
use super::restarted_checks_tests::{app_in, kill_for_good, restart};
use crate::event::{Event, SignalKind};
use crate::status::TaskDetails;
use crate::task::{Task, TaskId, TaskState};
use crate::task_run::move_branch;
use crate::task_run::take_in::LIMIT;

/// The number of the only task.
fn one() -> TaskId {
    TaskId::new(1).unwrap()
}

/// The attributes that a person has set for the files of [`failed`].
const ATTRIBUTES: &str = "code merge=slow\nsame filter=slow\n";

/// A project on GitHub with the files `code`, `gone` and `same`. The agent of its task runs the
/// script `agent` in the home, and Git runs the script `clean` there when it reads the file `same`,
/// and the script `driver` when it merges two changes of `code`. The only gate needs the file `new`,
/// which the first run cannot have.
async fn failed(agent: &str) -> (App, Task) {
    let home = TempHome::new();
    let names = ["agent", "clean", "smudge", "driver"];
    let [script, clean, smudge, driver] = names.map(|name| home.path().join(name));
    fs::write(&script, agent).unwrap();
    fs::write(&clean, "cat").unwrap();
    fs::write(&smudge, "cat").unwrap();
    fs::write(&driver, "exit 1").unwrap();
    let toml = format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"{}\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"test -e new\"\n\
         [pull_request]\nauto = false\n",
        script.display()
    );
    let github = FakeGitHub::new(home.path());
    let app = app_in(home, &toml);
    app.repo.write("code", "base\n").write("gone", "base\n");
    app.repo.write("same", "base\n").commit("files");
    // Nook would see that a file in the repository changes.
    let attributes = app.home.path().join("attributes");
    fs::write(&attributes, ATTRIBUTES).unwrap();
    github.be_origin_of(&app.repo);
    let ssh = app.home.path().join("github/bin/ssh");
    let clean = format!("/bin/sh '{}'", clean.display());
    let filter = format!("/bin/sh '{}' %f", smudge.display());
    let driver = format!("/bin/sh '{}'", driver.display());
    for (name, value) in [
        ("core.attributesFile", attributes.to_str().unwrap()),
        ("merge.slow.driver", &*driver),
        ("core.sshCommand", ssh.to_str().unwrap()),
        ("ssh.variant", "simple"),
        ("filter.slow.clean", &clean),
        ("filter.slow.smudge", &filter),
    ] {
        app.repo.git(&["config", name, value]);
    }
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
        self.repo.delete("gone");
        self.push_main()
    }

    /// Commits what was written to `main`, also on GitHub.
    fn push_main(&self) -> String {
        let commit = self.repo.commit("what others did");
        let remote = self.home.path().join("github/app.git");
        let push = ["push", "-q", remote.to_str().unwrap(), "main"];
        self.repo.git(&push);
        commit
    }

    /// Lets Git do this when it writes `file` in the second run, before it does.
    ///
    /// Nook takes no merge in whose files have a filter. So they get it only once Git reads the
    /// worktree in the step that moves the branch, after Nook has looked for one.
    fn when_written(&self, file: &str, script: &str) {
        let script = format!("test \"$1\" = {file} || exec cat\n{script}\ncat");
        fs::write(self.home.path().join("smudge"), script).unwrap();
        let step = self.nook.during(&self.project, one(), 2);
        let step = step.with_extension("merge");
        let attributes = self.home.path().join("attributes");
        let clean = format!(
            "test ! -d '{}' || printf '{ATTRIBUTES}{file} filter=slow\\n' > '{}'\ncat",
            step.display(),
            attributes.display()
        );
        fs::write(self.home.path().join("clean"), clean).unwrap();
    }

    /// Ends what [`Self::when_written`] began.
    fn filters_nothing(&self) {
        fs::write(self.home.path().join("clean"), "cat").unwrap();
        fs::write(self.home.path().join("attributes"), ATTRIBUTES).unwrap();
    }

    /// What says its process in the file `pid` of the home, and then hangs. It goes on once that file
    /// is gone.
    fn hangs(&self) -> String {
        let [part, pid] = ["part", "pid"].map(|name| self.home.path().join(name));
        let (from, to) = (part.display(), pid.display());
        let wait = wait_while_exists(&format!("'{to}'"));
        format!("echo $$ > '{from}'; mv '{from}' '{to}'; {wait}")
    }

    /// The process that [hangs](Self::hangs), once it does.
    async fn hanging(&self) -> u32 {
        let pid = self.home.path().join("pid");
        until("it hangs", || pid.exists()).await;
        fs::read_to_string(pid).unwrap().trim().parse().unwrap()
    }

    /// Begins the second run of the task, and waits until Git is in the middle of the move to the
    /// merge. Returns the process that Git waits for.
    async fn moving(&self, task: &Task) -> u32 {
        self.when_written("new", &self.hangs());
        self.retry_it().await;
        let pid = self.hanging().await;
        let [_, code, gone, new] = files_in(task);
        assert_eq!((code.as_deref(), gone, new), (Some("theirs\n"), None, None));
        pid
    }

    /// Lets the task run again after the files of [`Self::moving`] were given up, as its error says.
    async fn passes_after_a_reset(&self, task: &Task) {
        let own = task.commit.clone().unwrap();
        self.filters_nothing();
        git(&task.worktree, &["reset", "-q", "--hard"]);
        has(task, OWN);
        self.retry_it().await;
        let task = self.end(one()).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let main = self.repo.git(&["rev-parse", "main"]);
        assert_eq!(self.parents(&task.commit.unwrap()), format!("{own} {main}"));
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

/// The text of the files `added`, `code`, `gone`, and `new` in the worktree of `task`.
fn files_in(task: &Task) -> [Option<String>; 4] {
    let read = |file| fs::read_to_string(task.worktree.join(file)).ok();
    ["added", "code", "gone", "new"].map(read)
}

/// Checks the text of each file of `task`.
#[track_caller]
fn has(task: &Task, files: [Option<&str>; 4]) {
    assert_eq!(files_in(task), files.map(|text| text.map(str::to_owned)));
}

/// It takes moments, and a merge that ends in the middle needs a person.
#[tokio::test]
async fn a_stop_and_the_end_of_the_daemon_wait_until_the_branch_has_the_merge() {
    for by_user in [true, false] {
        let (mut app, first) = failed("echo mine > added").await;
        let own = first.commit.clone().unwrap();
        let main = app.move_main();
        let filter = app.moving(&first).await;
        let go_on = || {
            assert!(is_live_process(filter));
            fs::remove_file(app.home.path().join("pid")).unwrap();
        };

        if by_user {
            let go_on = async {
                let id = (app.project.clone(), one());
                let is_asked = || {
                    let running = app.scheduler.running();
                    running.as_ref().unwrap().controls[&id]
                        .interruption
                        .is_requested()
                };
                until("the run is to stop", is_asked).await;
                go_on();
            };
            let stop = app.scheduler.stop(&app.project, one());
            let (stopped, ()) = tokio::join!(stop, go_on);
            stopped.unwrap();
        } else {
            let supervisor = app.scheduler.supervisor();
            let shutdown = supervisor.shutdown();
            let go_on = async {
                // The other one was polled first, so it waits.
                assert!(supervisor.is_stopping());
                go_on();
            };
            let (ended, ()) = tokio::join!(biased; shutdown, go_on);
            ended.unwrap();
        }

        let task = app.end(one()).await;
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = if by_user { "by the user" } else { "the daemon" };
        assert!(task.reason.contains(says), "{}", task.reason);
        has(&task, IN_MERGE);
        assert_eq!(app.parents(&app.head()), format!("{own} {main}"));
        assert_eq!(git(&task.worktree, &["status", "--porcelain"]), "");

        // Nobody has to do anything about it.
        app.filters_nothing();
        restart(&mut app).await;
        app.retry_it().await;
        let task = app.end(one()).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    }
}

/// Git reads every file before that, also those that need a filter and that the merge does not change.
#[tokio::test]
async fn a_stop_a_limit_and_the_end_of_the_daemon_end_what_comes_before_the_move() {
    for ends in ["stop", "limit", "daemon"] {
        let (app, first) = failed("echo mine > added").await;
        app.move_main();
        let step = app.nook.during(&app.project, one(), 2);
        let step = step.with_extension("merge");
        let hangs = format!(
            "test ! -d '{}' || {{ {}; }}\ncat",
            step.display(),
            app.hangs()
        );
        fs::write(app.home.path().join("clean"), hangs).unwrap();
        app.retry_it().await;
        let filter = app.hanging().await;

        let (state, says) = match ends {
            "stop" => {
                app.scheduler.stop(&app.project, one()).await.unwrap();
                (TaskState::Error, "by the user")
            }
            "limit" => {
                pause();
                advance(move_branch::LIMIT).await;
                resume();
                // The gate needs what only the merge has.
                (TaskState::Failed, "test")
            }
            _ => {
                app.scheduler.supervisor().shutdown().await.unwrap();
                (TaskState::Error, "the daemon")
            }
        };

        let task = app.end(one()).await;
        assert!(!is_live_process(filter), "{ends}");
        has(&task, OWN);
        assert_eq!(Some(app.head()), first.commit);
        assert_eq!(task.state, state, "{}", task.reason);
        assert!(task.reason.contains(says), "{}", task.reason);
    }
}

/// Otherwise the slot would be taken for ever, and the daemon could not end.
#[tokio::test]
async fn a_move_that_hangs_ends_at_a_limit_and_a_person_decides_about_the_files() {
    let (app, first) = failed("echo mine > added").await;
    app.move_main();
    let filter = app.moving(&first).await;

    pause();
    advance(move_branch::LIMIT).await;
    resume();

    let task = app.end(one()).await;
    assert!(!is_live_process(filter));
    is_interrupted(&task);
    let why = "because of this: Git did not write the files of the merge in time";
    assert!(task.reason.contains(why), "{}", task.reason);
    has(&task, [Some("mine\n"), Some("theirs\n"), None, None]);
    assert_eq!(Some(app.head()), first.commit);
    assert_eq!(task.commit, first.commit);
    app.passes_after_a_reset(&task).await;
}

/// Nothing has moved then, and nobody asked for the merge.
#[tokio::test]
async fn a_step_of_the_move_that_does_not_begin_costs_only_the_merge() {
    // The one that reads the files comes right after the update is recorded, and the move after it.
    let last = "(SELECT group_concat(kind) FROM
                 (SELECT kind FROM events ORDER BY seq DESC LIMIT";
    for (events, limit) in [
        ("update_prepared", 1),
        ("process_group_started,update_prepared", 2),
    ] {
        let (app, first) = failed("echo mine > added").await;
        app.move_main();
        let refuses = format!(
            "CREATE TRIGGER refusal BEFORE INSERT ON events
             WHEN NEW.kind = 'process_group_started' AND {last} {limit})) = '{events}'
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END"
        );
        app.open_store().conn().execute_batch(&refuses).unwrap();

        app.retry_it().await;

        // The gate needs what only the merge has.
        let task = app.end(one()).await;
        assert_eq!(task.state, TaskState::Failed, "{events}: {}", task.reason);
        assert!(task.reason.contains("test"), "{}", task.reason);
        has(&task, OWN);
        assert_eq!(Some(app.head()), first.commit);
        let log = app.open_store().events(one()).unwrap();
        let prepared = { log.iter() }.filter(|it| matches!(it.event, Event::UpdatePrepared(_)));
        assert_eq!(prepared.count(), 1);
    }
}

/// What failed can be the disk or the network, which a person has to know before they try again.
#[tokio::test]
async fn who_reads_that_a_merge_was_interrupted_reads_why() {
    let (app, first) = failed("echo mine > added").await;
    app.move_main();
    app.repo.git(&["config", "filter.slow.required", "true"]);
    app.when_written("new", "echo 'no space left' >&2; exit 1");

    app.retry_it().await;

    let task = app.end(one()).await;
    is_interrupted(&task);
    let (_, why) = {
        task.reason
            .split_once("\nThe merge was interrupted because of this: ")
    }
    .unwrap_or_else(|| panic!("{}", task.reason));
    assert!(why.contains("no space left"), "{why}");
    assert_eq!(Some(app.head()), first.commit);
    app.passes_after_a_reset(&task).await;
}

/// To say what a failed move left, Git reads the files, which runs filters too.
#[tokio::test]
async fn the_look_at_what_a_failed_move_left_ends_at_a_limit_and_with_the_daemon() {
    for by_limit in [true, false] {
        let (mut app, first) = failed("echo mine > added").await;
        app.move_main();
        app.repo.git(&["config", "filter.slow.required", "true"]);
        // The process group of the move, which reads files too.
        let moved_in = app.home.path().join("moved-in");
        let moved_in = moved_in.display();
        let group = "ps -o pgid= -p $$";
        app.when_written("new", &format!("{group} > '{moved_in}'; exit 1"));
        let clean = app.home.path().join("clean");
        let before = fs::read_to_string(&clean).unwrap();
        let hangs = format!(
            "test ! -e '{moved_in}' || test \"$({group})\" = \"$(cat '{moved_in}')\" || {{ {}; }}\n\
             {before}",
            app.hangs()
        );
        fs::write(&clean, hangs).unwrap();
        app.retry_it().await;
        let filter = app.hanging().await;

        if by_limit {
            pause();
            advance(move_branch::LOOK_LIMIT).await;
            resume();
        } else {
            app.scheduler.supervisor().shutdown().await.unwrap();
        }

        let task = app.end(one()).await;
        assert!(!is_live_process(filter), "{by_limit}");
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = if by_limit {
            "Git could not read the files of the worktree in time"
        } else {
            "the daemon"
        };
        assert!(task.reason.contains(says), "{}", task.reason);
        let has_cause = task
            .reason
            .contains("\nThe merge was interrupted because of this: ");
        assert_eq!(has_cause, by_limit, "{}", task.reason);
        assert_eq!(Some(app.head()), first.commit);

        // Nothing is forgotten.
        app.filters_nothing();
        if !by_limit {
            restart(&mut app).await;
        }
        let retried = app.scheduler.retry(app.project.clone(), one(), None, None);
        let refused = retried.await.unwrap_err().to_string();
        assert!(refused.contains("was interrupted while"), "{refused}");
        app.passes_after_a_reset(&task).await;
    }
}

/// Checks that `task` ended because of files that Git has written for a merge.
#[track_caller]
fn is_interrupted(task: &Task) {
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let says = "was interrupted while Git wrote its files";
    assert_eq!(task.reason.matches(says).count(), 1, "{}", task.reason);
    assert!(task.reason.contains("\n M code\n"), "{}", task.reason);
}

/// The agent would take them for the work of the task, and Nook would commit them as that. Nobody can
/// tell them from what a person has changed since, so Nook does not touch them.
#[tokio::test]
async fn nothing_runs_beside_the_files_of_a_daemon_that_was_killed_in_the_middle_of_the_move() {
    let mut killed = Killed::new().await;
    killed.in_the_middle();
    fs::write(killed.task.worktree.join("added"), "somebody\n").unwrap();
    let files = killed.files();
    let ran = killed.app.home.path().join("ran");
    let agent = format!("touch '{}'", ran.display());
    fs::write(killed.app.home.path().join("agent"), agent).unwrap();

    let task = killed.restarted().await;
    is_interrupted(&task);
    for by_retry in [true, false] {
        let (scheduler, project) = (&killed.app.scheduler, killed.app.project.clone());
        let again = if by_retry {
            scheduler.retry(project, one(), None, None).await
        } else {
            scheduler
                .recheck_seen(project, one(), Vec::new(), None)
                .await
        };
        let refused = again.unwrap_err().to_string();
        assert!(refused.contains("was interrupted while"), "{refused}");
        assert!(!ran.exists());
        assert_eq!(killed.files(), files);
        assert_eq!(killed.app.head(), killed.own);
    }

    // Given up, as the error says.
    let line = "to give all of it up: git reset --hard && rm -f -- './new'";
    assert!(task.reason.contains(line), "{}", task.reason);
    fs::remove_file(killed.task.worktree.join("new")).unwrap();
    killed.app.passes_after_a_reset(&task).await;
    assert!(ran.exists());
}

/// It can need the network too, for the files that a partial clone lacks.
#[tokio::test]
async fn a_stop_and_the_limit_cut_the_merge_off() {
    for is_stopped in [true, false] {
        let (app, _) = failed("echo mine > added").await;
        app.move_main();
        fs::write(app.home.path().join("agent"), "echo mine > code").unwrap();
        fs::write(app.home.path().join("driver"), app.hangs()).unwrap();
        app.retry_it().await;
        let driver = app.hanging().await;

        if is_stopped {
            app.scheduler.stop(&app.project, one()).await.unwrap();
        } else {
            pause();
            advance(LIMIT).await;
            resume();
        }

        let task = app.end(one()).await;
        assert!(!is_live_process(driver), "{is_stopped}");
        has(
            &task,
            [Some("mine\n"), Some("mine\n"), Some("base\n"), None],
        );
        assert_eq!(task.commit, Some(app.head()));
        assert_eq!(task.update_conflict, None);
        // The gate needs what only the merge has.
        let state = if is_stopped {
            TaskState::Error
        } else {
            TaskState::Failed
        };
        assert_eq!(task.state, state, "{}", task.reason);
    }
}

/// Nothing tells Git to stop then, and it would go on beside the next daemon.
#[tokio::test]
async fn the_next_daemon_stops_the_move_before_it_looks_at_the_worktree() {
    let (mut app, first) = failed("echo mine > added").await;
    app.move_main();
    let filter = app.moving(&first).await;
    // Its processes go on.
    app.scheduler.close().shutdown().await;
    assert!(is_live_process(filter));

    restart(&mut app).await;

    assert!(!is_live_process(filter));
    let task = app.end(one()).await;
    is_interrupted(&task);
    has(&task, [Some("mine\n"), Some("theirs\n"), None, None]);
    assert_eq!(app.details_of_it().await.left_running, []);
    app.passes_after_a_reset(&task).await;
}

/// They asked for no commit, and it would be pushed.
#[tokio::test]
async fn what_somebody_changes_while_the_branch_moves_is_not_committed() {
    let (app, first) = failed("echo mine > added").await;
    let own = first.commit.clone().unwrap();
    let main = app.move_main();
    let other = first.worktree.join("other");
    app.when_written("new", &format!("echo somebody > '{}'", other.display()));

    app.retry_it().await;

    let task = app.end(one()).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let says = "could not check the merge with main: the worktree does not match the commit";
    assert!(task.reason.contains(says), "{}", task.reason);
    assert!(task.reason.contains("?? other"), "{}", task.reason);
    assert_eq!(app.parents(&app.head()), format!("{own} {main}"));
    assert_eq!(fs::read_to_string(other).unwrap(), "somebody\n");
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
        kill_for_good(&app).await;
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

    /// The daemon had only noted the move.
    fn before_the_move(&self) {
        self.git(&["reset", "-q", "--hard", &self.own]);
        self.has(OWN);
        let note = format!("{} {}\0\0\0new\n", self.own, self.merged);
        let git_dir = self.git(&["rev-parse", "--absolute-git-dir"]);
        fs::write(format!("{git_dir}/nook-index-is-from"), note).unwrap();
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
        files_in(&self.task)
    }

    #[track_caller]
    fn has(&self, files: [Option<&str>; 4]) {
        has(&self.task, files);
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
    let mut killed = Killed::new().await;
    killed.before_the_move();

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

#[tokio::test]
async fn a_file_that_somebody_changed_after_the_daemon_was_killed_stays_and_nothing_moves() {
    for (file, says) in [
        // Nobody knows whether Git has written it.
        ("added", "was interrupted while Git wrote its files"),
        // No commit has this one.
        ("other", "does not match the commit"),
    ] {
        let mut killed = Killed::new().await;
        killed.before_the_move();
        let file = killed.task.worktree.join(file);
        fs::write(&file, "somebody\n").unwrap();
        let files = killed.files();

        let task = killed.restarted().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert!(task.reason.contains(says), "{}", task.reason);
        assert_eq!(killed.files(), files);
        assert_eq!(fs::read_to_string(&file).unwrap(), "somebody\n");
        assert_eq!(killed.app.head(), killed.own);
    }
}

/// The branch has the merge already, but it is not recorded as the commit of the task yet.
#[tokio::test]
async fn a_file_that_somebody_changed_in_the_merge_after_the_daemon_was_killed_is_not_committed() {
    for file in ["added", "other"] {
        let mut killed = Killed::new().await;
        fs::write(killed.task.worktree.join(file), "somebody\n").unwrap();

        let task = killed.restarted().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert!(task.reason.contains(file), "{}", task.reason);
        let says = "commit or undo what changed in them; then let the gates run again";
        assert!(task.reason.contains(says), "{}", task.reason);
        assert_eq!(killed.app.head(), killed.merged);
        assert_eq!(task.commit.as_ref(), Some(&killed.own));

        // Both do what they say.
        if file == "other" {
            killed.git(&["add", file]);
            killed.git(&["commit", "-q", "-m", "by a person"]);
        } else {
            killed.git(&["checkout", "-q", file]);
        }
        let head = killed.app.head();
        let (scheduler, project) = (&killed.app.scheduler, killed.app.project.clone());
        let again = scheduler.recheck_seen(project, one(), Vec::new(), Some(head.clone()));
        again.await.unwrap();
        let task = killed.app.end(one()).await;
        assert_eq!(task.commit, Some(head), "{}", task.reason);
        let passed = [TaskState::Passed, TaskState::NeedsReview];
        assert!(passed.contains(&task.state), "{}", task.reason);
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
    app.push_main();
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
    kill_for_good(&app).await;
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
