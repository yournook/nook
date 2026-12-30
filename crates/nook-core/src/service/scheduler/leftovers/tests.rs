//! What of a task goes later and what stays, see
//! `docs/security-model.md#what-nook-protects`, "What is left is looked for later."

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;

use nook_protocol::event::{LeftProcess, ProcessGroupStarted, ProcessesLeft, Retry, StateChanged};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use super::super::Controls;
use super::super::fixture::{
    App, DO_NOTHING, leaves_alone, that_leaves, until, until_ended, was_woken,
};
use super::*;
use crate::records::config::load_project;
use crate::records::store::EventStore;
use crate::records::store::fixture::created;
use crate::records::transition::Trigger;
use crate::repository::changes;
use crate::run::interruption::Interruption;
use crate::run::terminal;
use crate::system::boot::boot_id;
use crate::system::environment::Environment;
use crate::system::logging::logged;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;
use crate::system::task_dir::{self, MARK, Whose};

/// Looks once, and returns what the log says.
async fn look(app: &App) -> String {
    let look = |this: &Scheduler| logged(|| this.remove_left_behind()).1;
    app.scheduler.blocking(look).await
}

fn runs(pid: Pid) -> bool {
    test_kill_process(pid).is_ok()
}

/// A look at what a trial left takes the lock, which is beside the database.
#[tokio::test]
async fn nothing_is_looked_for_in_a_project_whose_disk_is_away() {
    let app = App::new(DO_NOTHING);
    drop(app.open_store());
    let (nook, project) = (app.nook.clone(), app.project.clone());
    let of_trial = task_dir::create(&nook, &project, Whose::Trial).unwrap();
    let look = move |this: &Scheduler| {
        leaves_alone(&nook, &project, || this.remove_left_behind());
    };
    app.scheduler.blocking(look).await;
    assert!(!of_trial.exists(), "it goes once the disk is back");
}

/// Such as the server of sccache, which ends by itself after a time without work.
#[tokio::test]
async fn the_files_of_a_closed_task_go_once_its_server_has_ended() {
    let (app, task, server) = that_leaves("chdir q(/)").await;
    let (project, id) = (app.project.clone(), task.id);
    app.scheduler.clean(project, id).await.unwrap();
    let temporary = app.nook.task_tmp(&app.project, id);
    // Nothing says that these are of Nook.
    let unmarked = app.nook.task_tmp(&app.project, TaskId::new(99).unwrap());
    fs::create_dir(&unmarked).unwrap();
    let of_nobody = app.nook.tmp().join("web/1");
    fs::create_dir_all(&of_nobody).unwrap();

    let log = look(&app).await;
    assert!(runs(server));
    assert!(temporary.join("pid").exists());
    let of_git = app.nook.git_config_of_agent(&app.project, id);
    assert!(of_git.exists(), "the server can still start Git");
    assert!(log.contains("kept the temporary files"), "{log}");
    assert!(!log.contains("removed"), "{log}");

    kill_process(server, Signal::KILL).unwrap();
    until_ended(server).await;
    let log = look(&app).await;
    assert!(!temporary.exists() && !of_git.exists());
    // The file, the mark, the directory, and the configuration for Git.
    assert!(log.contains("removed the temporary files"), "{log}");
    assert!(log.contains("files=4 freed=\""), "{log}");
    assert!(log.contains(&format!("whose=task {id}")), "{log}");

    assert!(unmarked.exists() && of_nobody.exists());
    let other = "web".parse().unwrap();
    assert!(!app.nook.database(&other).exists(), "a look makes none");
    let log = look(&app).await;
    assert!(!log.contains("temporary files"), "{log}");
}

#[tokio::test]
async fn what_a_task_left_goes_after_a_person_removed_its_worktree() {
    for by_git in [true, false] {
        let (app, task, process) = that_leaves("1").await;
        let commit = app.repo.git(&["rev-parse", &task.branch]);
        let temporary = app.nook.task_tmp(&app.project, task.id);
        look(&app).await;
        assert!(runs(process) && temporary.exists(), "the worktree is there");

        if by_git {
            let worktree = task.worktree.to_str().unwrap();
            app.repo.git(&["worktree", "remove", "--force", worktree]);
        } else {
            fs::remove_dir_all(&task.worktree).unwrap();
        }
        look(&app).await;

        until_ended(process).await;
        assert!(!temporary.exists());
        let store = app.open_store();
        assert_eq!(store.task(task.id).unwrap().state, TaskState::Passed);
        assert_eq!(app.repo.git(&["rev-parse", &task.branch]), commit);
    }
}

/// The server keeps the temporary files, so they go some time after the task was closed.
#[tokio::test]
async fn output_that_nook_does_not_delete_is_named_at_the_closing_and_stays_later_too() {
    let (app, task, server) = that_leaves("chdir q(/)").await;
    let temporary = app.nook.task_tmp(&app.project, task.id);
    let make = |trash: &str| {
        let repository = temporary.join(trash).join("0/tool/.git");
        fs::create_dir_all(repository).unwrap();
    };
    make(".nook-reclaimed-0");
    let cleaned = app.scheduler.clean(app.project.clone(), task.id);
    let cleaned = cleaned.await.unwrap();
    let kept = || task_dir::kept(&app.nook, &app.project, task.id.into());
    let [place] = &kept()[..] else {
        panic!("it was kept");
    };
    let left = cleaned.left.expect("it says what is left");
    let says = format!("Nook could not delete {}: it moved", place.display());
    assert!(left.starts_with(&says), "{left}");
    assert!(cleaned.task.reason.contains(&left), "{:?}", cleaned.task);
    assert!(temporary.join("pid").exists());

    // As if that had not been possible when the task was closed.
    make(".nook-reclaimed-1");
    kill_process(server, Signal::KILL).unwrap();
    until_ended(server).await;
    look(&app).await;

    assert!(!temporary.exists());
    let kept = kept();
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|place| place.join("tool/.git").exists()));
}

/// The directory can be gone while the process goes on, as when something else emptied it.
#[tokio::test]
async fn a_process_is_found_without_the_directory_for_temporary_files() {
    let (app, task, process) = that_leaves("1").await;
    fs::remove_dir_all(&task.worktree).unwrap();
    fs::remove_dir_all(app.nook.task_tmp(&app.project, task.id)).unwrap();

    look(&app).await;

    until_ended(process).await;
}

/// The agent deleted its `TMPDIR`, and what it left has ended since.
#[tokio::test]
async fn the_configuration_for_git_goes_also_without_the_directory_for_temporary_files() {
    let app = App::new(DO_NOTHING);
    let [closed, open] = [vec![Trigger::Drop], vec![]].map(|then| task_after(&app, &then));
    fs::create_dir_all(&open.worktree).unwrap();
    let of_git = [&closed, &open].map(|task| {
        fs::remove_dir_all(temporary(&app, task)).unwrap();
        let of_git = app.nook.git_config_of_agent(&app.project, task.id);
        fs::write(&of_git, "x").unwrap();
        of_git
    });

    look(&app).await;

    assert_eq!(of_git.map(|file| file.exists()), [false, true]);
}

#[tokio::test]
async fn what_a_task_of_a_removed_project_left_goes_too() {
    let (app, task, server) = that_leaves("chdir q(/)").await;
    let (project, id) = (app.project.clone(), task.id);
    app.scheduler.clean(project.clone(), id).await.unwrap();
    app.scheduler.remove_project(project).await.unwrap();
    kill_process(server, Signal::KILL).unwrap();
    until_ended(server).await;

    look(&app).await;

    assert!(!app.nook.task_tmp(&app.project, id).exists());
}

/// Ends the process with the test. It would also end if nobody could read what it prints.
struct Started(Child, #[expect(dead_code)] BufReader<ChildStdout>);

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Started {
    /// Starts a process in `dir` with `environment`, and returns once it runs.
    fn new(dir: &Path, environment: &[(&str, &str)]) -> Self {
        // The programs of macOS hide their environment, and this one does not.
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "system::left::stop::tests::waits_for_its_input"]);
        command.arg("--ignored").current_dir(dir);
        command.env("NOOK_TEST_LEFT", "yes");
        command.envs(environment.iter().copied());
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = crate::system::spawn::spawn_blocking(&mut command).unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        output.read_line(&mut String::new()).unwrap();
        Self(child, output)
    }

    fn goes_on(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

/// It can be the shell of a person.
#[tokio::test]
async fn who_only_works_in_a_worktree_that_is_gone_is_named_and_goes_on() {
    let app = App::new(DO_NOTHING);
    let task = task_after(&app, &[Trigger::Drop]);
    fs::create_dir_all(&task.worktree).unwrap();
    let mut shell = Started::new(&task.worktree, &[]);
    let names = |log: &str| log.contains(&format!("ids=[{}]", shell.0.id()));
    let log = look(&app).await;
    assert!(!names(&log), "the worktree is there: {log}");

    fs::remove_dir_all(&task.worktree).unwrap();
    let log = look(&app).await;

    assert!(names(&log), "{log}");
    assert!(log.contains("work in a worktree that is gone"), "{log}");
    assert!(shell.goes_on());
}

/// Records a task that has passed and to which `then` happened. It has no worktree.
fn task_after(app: &App, then: &[Trigger]) -> Task {
    let passed = [
        Trigger::PreparationSucceeded,
        Trigger::AgentSucceeded,
        Trigger::ChecksPassed,
    ];
    recorded(app, TaskState::Preparing, &[&passed, then].concat())
}

/// Records a task that is `created` in this state and to which `triggers` happened, with a
/// directory for its temporary files.
fn recorded(app: &App, first: TaskState, triggers: &[Trigger]) -> Task {
    let mut store = app.open_store();
    let number = store.tasks().unwrap().len() + 1;
    let mut new = created(&format!("nook/{number}"));
    new.state = first;
    new.worktree = app.nook.worktrees(&app.project).join(number.to_string());
    let mut task = store.create_task(|_| new).unwrap();
    for &trigger in triggers {
        let mut change = StateChanged::new(task.state, trigger, trigger.to_string()).unwrap();
        change.retry = change.starts_run().then(|| Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: trigger == Trigger::Talk,
            fix: Vec::new(),
        });
        task = store.change_state(task.id, change).unwrap();
    }
    task_dir::create(&app.nook, &app.project, task.id).unwrap();
    task
}

/// A process of `task` that works in the directory for its temporary files.
fn process_of(app: &App, task: &Task) -> Started {
    let id = task.id.to_string();
    let environment = [
        ("NOOK_TASK_ID", id.as_str()),
        ("NOOK_WORKTREE", task.worktree.to_str().unwrap()),
    ];
    Started::new(&temporary(app, task), &environment)
}

fn temporary(app: &App, task: &Task) -> PathBuf {
    app.nook.task_tmp(&app.project, task.id)
}

/// None of them has a worktree here, so only the state keeps what they have.
#[tokio::test]
async fn nothing_goes_of_a_task_that_runs_waits_or_is_in_a_conversation() {
    use Trigger::{
        AgentSucceeded, ChecksPassed, ConversationGone, PreparationSucceeded, Resume, SignalsFound,
        Talk,
    };

    let app = App::new(DO_NOTHING);
    let preparing = TaskState::Preparing;
    let verifying = [PreparationSucceeded, AgentSucceeded];
    let passed = [PreparationSucceeded, AgentSucceeded, ChecksPassed];
    let cases = [
        (TaskState::Waiting, TaskState::Waiting, vec![]),
        (TaskState::Queued, TaskState::Queued, vec![]),
        (TaskState::Preparing, preparing, vec![]),
        (TaskState::Running, preparing, vec![PreparationSucceeded]),
        (TaskState::Verifying, preparing, verifying.to_vec()),
        (
            TaskState::NeedsReview,
            preparing,
            [&verifying[..], &[SignalsFound]].concat(),
        ),
        // A conversation about a task that has passed.
        (
            TaskState::Running,
            preparing,
            [&passed[..], &[Talk]].concat(),
        ),
        // The person is asked whether to begin again without the conversation.
        (
            TaskState::Failed,
            preparing,
            [&passed[..], &[Resume, ConversationGone]].concat(),
        ),
    ];
    let mut kept = Vec::new();
    for (state, first, triggers) in cases {
        let task = recorded(&app, first, &triggers);
        assert_eq!(task.state, state);
        let process = process_of(&app, &task);
        kept.push((task, process));
    }
    // Otherwise nothing would show that the look came so far.
    let closed = task_after(&app, &[Trigger::Drop]);
    let mut of_closed = process_of(&app, &closed);

    look(&app).await;

    assert!(!temporary(&app, &closed).exists());
    assert!(!of_closed.goes_on());
    for (task, process) in &mut kept {
        assert!(temporary(&app, task).join(MARK).exists(), "{}", task.state);
        assert!(process.goes_on(), "{}", task.state);
    }
}

#[tokio::test]
async fn a_task_that_can_go_on_keeps_everything_until_its_worktree_is_gone() {
    let app = App::new(DO_NOTHING);
    let checked = [Trigger::PreparationSucceeded, Trigger::AgentSucceeded];
    let failed = [&checked[..], &[Trigger::CheckFailed]].concat();
    let open = [
        task_after(&app, &[]),
        recorded(&app, TaskState::Preparing, &failed),
        recorded(&app, TaskState::Preparing, &[Trigger::PreparationFailed]),
    ];
    let states = [TaskState::Passed, TaskState::Failed, TaskState::Error];
    assert_eq!(open.each_ref().map(|task| task.state), states);
    let closed = [Trigger::Clean, Trigger::Drop, Trigger::Merge];
    let closed = closed.map(|trigger| task_after(&app, &[trigger]));
    // Another task can have got the path of the worktree of a closed one.
    for task in open.iter().chain(&closed) {
        fs::create_dir_all(&task.worktree).unwrap();
    }
    let has = |tasks: &[Task; 3]| tasks.each_ref().map(|task| temporary(&app, task).exists());

    look(&app).await;
    assert_eq!(has(&open), [true; 3]);
    assert_eq!(has(&closed), [false; 3]);

    // What cannot be looked up may still be there.
    let worktrees = app.nook.worktrees(&app.project);
    let aside = worktrees.with_extension("aside");
    fs::rename(&worktrees, &aside).unwrap();
    fs::write(&worktrees, "x").unwrap();
    look(&app).await;
    assert_eq!(has(&open), [true; 3]);

    // Such as a link to a disk that is away.
    fs::remove_file(&worktrees).unwrap();
    std::os::unix::fs::symlink(app.home.path().join("disk"), &worktrees).unwrap();
    look(&app).await;
    assert_eq!(has(&open), [true; 3]);

    fs::remove_file(&worktrees).unwrap();
    look(&app).await;
    assert_eq!(has(&open), [false; 3]);
}

/// As a daemon leaves it that was killed while Git removed the worktree. Git has forgotten it, and
/// what is there can also be of a worktree whose disk was away for a while.
#[tokio::test]
async fn a_worktree_that_git_has_forgotten_is_named_and_does_not_keep_the_task() {
    for is_dropped in [true, false] {
        let app = App::new(DO_NOTHING);
        let task = app.run("anything").await;
        let file = task.worktree.join("nook.toml");
        let aside = task.worktree.with_extension("aside");
        fs::rename(&task.worktree, &aside).unwrap();
        app.repo.git(&["worktree", "prune"]);
        fs::rename(&aside, &task.worktree).unwrap();

        let project = app.project.clone();
        let (left, ended) = if is_dropped {
            let ended = app.scheduler.drop_task(project, task.id, None).await;
            let ended = ended.unwrap();
            (ended.left, ended.task)
        } else {
            let ended = app.scheduler.clean(project, task.id).await.unwrap();
            (ended.left, ended.task)
        };

        let left = left.unwrap();
        let expected = format!(
            "Nook could not delete {}: Git no longer knows it as a worktree, so delete it if you \
             need nothing in it",
            task.worktree.display()
        );
        assert_eq!(left, expected);
        assert!(ended.reason.contains(&left), "{}", ended.reason);
        assert!(file.exists(), "nobody knows whether it is needed");
    }
}

#[tokio::test]
async fn a_worktree_that_is_gone_for_git_and_on_the_disk_is_not_named() {
    let app = App::new(DO_NOTHING);
    let task = app.run("anything").await;
    fs::remove_dir_all(&task.worktree).unwrap();
    app.repo.git(&["worktree", "prune"]);

    let ended = app.scheduler.clean(app.project.clone(), task.id).await;

    assert_eq!(ended.unwrap().left, None);
}

/// Go makes each module read-only that it downloads, and not every project ignores them.
#[tokio::test]
async fn what_the_setup_made_read_only_goes_also_if_git_does_not_ignore_it() {
    let setup = "[worktree]\nsetup = \"mkdir mods && echo x > mods/file && chmod 500 mods\"\n";
    for is_dropped in [true, false] {
        let app = App::new(&format!("{DO_NOTHING}{setup}"));
        let task = app.run("anything").await;
        assert!(task.worktree.join("mods/file").exists(), "{}", task.reason);

        let project = app.project.clone();
        let left = if is_dropped {
            let ended = app.scheduler.drop_task(project, task.id, None).await;
            ended.unwrap().left
        } else {
            let ended = app.scheduler.clean(project, task.id).await;
            ended.unwrap().left
        };

        assert_eq!(left, None);
        assert!(!task.worktree.exists());
    }
}

/// The end of a run is recorded before the run lets go of everything.
#[tokio::test]
async fn a_run_that_is_not_over_keeps_the_temporary_files() {
    let app = App::new(DO_NOTHING);
    let task = task_after(&app, &[]);
    let key = (app.project.clone(), task.id);
    let controls = Controls {
        interruption: Interruption::default(),
        terminal: terminal::channel().1,
        changes: changes::Shared::default(),
        takes_slot: true,
        _work: app.scheduler.supervisor().room().work(),
    };
    let with_running = |change: &mut dyn FnMut(&mut super::super::Running)| {
        change(app.scheduler.running().as_mut().unwrap());
    };
    let mut controls = Some(controls);
    with_running(&mut |running| {
        let controls = controls.take().unwrap();
        running.controls.insert(key.clone(), controls);
    });

    look(&app).await;
    assert!(temporary(&app, &task).exists());

    with_running(&mut |running| {
        running.controls.remove(&key);
    });
    look(&app).await;
    assert!(!temporary(&app, &task).exists());
}

/// Otherwise the `TMPDIR` of its steps would go while they run.
#[tokio::test]
async fn the_files_of_a_trial_go_only_while_none_runs() {
    let app = App::new(DO_NOTHING);
    let tmp = app.nook.trial_tmp(&app.project);
    let create = |nook: &NookDir| task_dir::create(nook, &app.project, Whose::Trial).unwrap();
    create(&app.nook);
    let trying = |is_trying: bool| {
        let mut running = app.scheduler.running();
        let trying = &mut running.as_mut().unwrap().trying;
        if is_trying {
            trying.insert(app.project.clone());
        } else {
            trying.remove(&app.project);
        }
    };

    trying(true);
    look(&app).await;
    assert!(tmp.join(MARK).exists());

    trying(false);
    let log = look(&app).await;
    assert!(!tmp.exists());
    assert!(log.contains("whose=the trial"), "{log}");
    assert!(
        !app.nook.trial(&app.project).root().exists(),
        "a look makes none"
    );
}

/// As a daemon leaves it that could not remove the trial of an earlier one, for example because
/// Git failed. Only the records of the trial name the server.
#[tokio::test]
async fn the_files_of_a_trial_that_could_not_be_removed_stay_while_its_server_goes_on() {
    let (app, task, server) = that_leaves("chdir q(/)").await;
    let (nook, project) = (&app.nook, &app.project);
    let mut of_tasks = app.open_store().processes_left().unwrap();
    let left = ProcessesLeft {
        step: "check-1".to_owned(),
        processes: of_tasks.remove(&task.id).unwrap(),
    };
    let tmp = task_dir::create(nook, project, Whose::Trial).unwrap();
    let trial = nook.trial(project);
    let mut store = EventStore::create(&trial, project).unwrap();
    let of_trial = store.create_task(|_| created("HEAD")).unwrap();
    store.record_processes_left(of_trial.id, left).unwrap();
    drop(store);
    // The names cannot be kept here.
    let names = nook.trial_left(project);
    fs::create_dir(&names).unwrap();
    let log = look(&app).await;
    assert!(tmp.join(MARK).exists());
    assert!(log.contains("could not look for what was left"), "{log}");
    fs::remove_dir(&names).unwrap();

    look(&app).await;
    assert!(tmp.join(MARK).exists() && runs(server));
    // The names outlive the records.
    fs::remove_dir_all(trial.root()).unwrap();
    look(&app).await;
    assert!(tmp.join(MARK).exists() && runs(server));

    kill_process(server, Signal::KILL).unwrap();
    until_ended(server).await;
    look(&app).await;
    assert!(!tmp.exists() && !names.exists());
}

/// Nothing says then what still needs the files, until the computer starts again.
#[tokio::test]
async fn the_files_of_a_trial_stay_if_nobody_knows_what_it_left() {
    let app = App::new(DO_NOTHING);
    let (nook, project) = (&app.nook, &app.project);
    let tmp = task_dir::create(nook, project, Whose::Trial).unwrap();
    let names = nook.trial_left(project);
    fs::create_dir_all(&names).unwrap();
    look(&app).await;
    assert!(tmp.exists(), "the names cannot be read");
    fs::remove_dir(&names).unwrap();

    let trial = nook.trial(project);
    drop(EventStore::create(&trial, project).unwrap());
    fs::write(trial.database(project), "x".repeat(8192)).unwrap();
    let log = look(&app).await;
    assert!(tmp.exists());
    assert!(log.contains("could not look for what was left"), "{log}");
    assert!(!names.exists(), "the next look may be able to read it");

    // A broken database does not keep the next trial from starting.
    let (registered, _) = load_project(nook, project).unwrap();
    trial::discard(nook, &registered).unwrap();
    assert!(!trial.root().exists());
    for _ in 0..2 {
        let log = look(&app).await;
        assert!(tmp.exists());
        assert!(log.contains("until the computer starts again"), "{log}");
    }

    let kept = fs::read_to_string(&names).unwrap();
    let earlier = kept.replace(&boot_id().unwrap(), "an earlier start");
    fs::write(&names, earlier).unwrap();
    look(&app).await;
    assert!(!tmp.exists() && !names.exists());
}

/// Records that a step in the boot `boot` left `processes`, which are empty if Nook could not find
/// them.
fn record_left(store: &mut EventStore, id: TaskId, boot: &str, processes: Vec<LeftProcess>) {
    let group = ProcessGroupStarted {
        pgid: 1,
        boot_id: boot.to_owned(),
        leader_started: None,
        mark: None,
    };
    store.record_process_group(id, group).unwrap();
    let step = "agent".to_owned();
    let left = ProcessesLeft { step, processes };
    store.record_processes_left(id, left).unwrap();
}

/// A process that has ended.
fn ended() -> LeftProcess {
    LeftProcess {
        pid: u32::MAX >> 1,
        command: "server".to_owned(),
        started: Some("today".to_owned()),
    }
}

/// Makes everything that `store` has recorded look as if the computer had started again since.
fn start_computer_again(store: &EventStore) {
    let boot = boot_id().unwrap();
    // The events are append-only, so the trigger that says so steps aside.
    let sql = format!(
        "DROP TRIGGER events_are_not_updated;
         UPDATE events SET data = replace(data, '{boot}', 'an earlier start');"
    );
    store.conn().execute_batch(&sql).unwrap();
}

const UNTIL_THE_NEXT_START: &str = "kept the temporary files until the computer starts again";

/// A later step that names what it left says nothing about the earlier one.
#[tokio::test]
async fn the_files_of_a_task_stay_until_the_next_start_if_nobody_knows_what_a_step_left() {
    for is_dropped in [true, false] {
        let app = App::new(DO_NOTHING);
        let task = app.run("anything").await;
        let mut store = app.open_store();
        let boot = boot_id().unwrap();
        record_left(&mut store, task.id, &boot, Vec::new());
        record_left(&mut store, task.id, &boot, vec![ended()]);
        let project = app.project.clone();
        if is_dropped {
            let dropped = app.scheduler.drop_task(project, task.id, None);
            dropped.await.unwrap();
        } else {
            app.scheduler.clean(project, task.id).await.unwrap();
        }
        assert!(!task.worktree.exists());
        let temporary = temporary(&app, &task);
        assert!(temporary.join(MARK).exists());

        let log = look(&app).await;
        assert!(temporary.join(MARK).exists());
        assert!(log.contains(UNTIL_THE_NEXT_START), "{log}");
        assert!(log.contains(&format!("whose=task {}", task.id)), "{log}");
        // As the next daemon does.
        let supervisor = Arc::new(Supervisor::new());
        let next = Scheduler::new(app.nook.clone(), supervisor, Environment::default());
        next.blocking(|this: &Scheduler| this.remove_left_behind())
            .await;
        assert!(temporary.join(MARK).exists());

        start_computer_again(&store);
        look(&app).await;
        assert!(!temporary.exists());
    }
}

/// It is stopped all the same.
#[tokio::test]
async fn a_process_of_a_task_that_left_something_unknown_too_ends_and_the_files_stay() {
    let app = App::new(DO_NOTHING);
    let task = task_after(&app, &[Trigger::Drop]);
    let mut process = process_of(&app, &task);
    let mut store = app.open_store();
    record_left(&mut store, task.id, &boot_id().unwrap(), Vec::new());

    look(&app).await;

    assert!(!process.goes_on());
    assert!(temporary(&app, &task).join(MARK).exists());
}

/// The records of a trial go with it, but not that something of it is unknown.
#[tokio::test]
async fn the_files_of_a_trial_stay_until_the_next_start_if_a_step_could_not_name_what_it_left() {
    let app = App::new(DO_NOTHING);
    let (nook, project) = (&app.nook, &app.project);
    let tmp = task_dir::create(nook, project, Whose::Trial).unwrap();
    let (registered, _) = load_project(nook, project).unwrap();
    let (trial, names) = (nook.trial(project), nook.trial_left(project));
    let boot = boot_id().unwrap();
    let one_that_left = |boot: &str, processes| {
        let mut store = EventStore::create(&trial, project).unwrap();
        let of_trial = store.create_task(|_| created("HEAD")).unwrap();
        record_left(&mut store, of_trial.id, boot, processes);
    };
    one_that_left(&boot, Vec::new());
    let log = look(&app).await;
    assert!(tmp.join(MARK).exists());
    assert!(log.contains(UNTIL_THE_NEXT_START), "{log}");
    assert!(log.contains("whose=the trial"), "{log}");
    fs::remove_file(&names).unwrap();

    trial::discard(nook, &registered).unwrap();
    assert!(!trial.root().exists());
    // Nor does a later trial make it known, or one from before the last start.
    for (boot, processes) in [(&*boot, vec![ended()]), ("an earlier start", Vec::new())] {
        one_that_left(boot, processes);
        trial::discard(nook, &registered).unwrap();
        look(&app).await;
        assert!(tmp.join(MARK).exists());
    }

    let kept = fs::read_to_string(&names).unwrap();
    fs::write(&names, kept.replace(&boot, "an earlier start")).unwrap();
    look(&app).await;
    assert!(!tmp.exists() && !names.exists());
}

/// Each trial has a directory of its own, and any of them can have a process of an earlier one.
#[tokio::test]
async fn what_works_in_the_directory_of_any_trial_ends_and_all_of_them_go() {
    let app = App::new(DO_NOTHING);
    let (nook, project) = (&app.nook, &app.project);
    let tmp = task_dir::create(nook, project, Whose::Trial).unwrap();
    let worktree = nook.trial(project).worktrees(project).join("trial");
    let environment = [
        ("NOOK_TASK_ID", "0"),
        ("NOOK_WORKTREE", worktree.to_str().unwrap()),
    ];
    let mut started = ["1", "2"].map(|number| {
        let dir = tmp.join(number);
        fs::create_dir(&dir).unwrap();
        Started::new(&dir, &environment)
    });

    look(&app).await;

    assert!(started.iter_mut().all(|process| !process.goes_on()));
    assert!(!tmp.exists());
}

/// The look lists every process, and would say the same again each time.
#[tokio::test]
async fn only_a_task_that_was_really_closed_wakes_the_look() {
    let app = App::new(DO_NOTHING);
    let (scheduler, project) = (&app.scheduler, &app.project);
    for is_dropped in [true, false] {
        let task = app.run("anything").await;
        until("the run is over", || scheduler.active_tasks() == 0).await;
        assert!(!was_woken(scheduler).await, "it can go on");
        let close = async || {
            if is_dropped {
                let dropped = scheduler.drop_task(project.clone(), task.id, None);
                dropped.await.map(|_| ())
            } else {
                scheduler.clean(project.clone(), task.id).await.map(|_| ())
            }
        };
        let worktree = task.worktree.to_str().unwrap();
        app.repo.git(&["worktree", "lock", worktree]);
        let refused = close().await.unwrap_err().to_string();
        assert!(refused.contains("it is locked"), "{refused}");
        assert!(!was_woken(scheduler).await);

        app.repo.git(&["worktree", "unlock", worktree]);
        close().await.unwrap();
        assert!(was_woken(scheduler).await);
    }
}

#[tokio::test]
async fn the_daemon_looks_at_its_start_after_each_task_and_again_later() {
    let app = App::new(DO_NOTHING);
    let left = task_after(&app, &[Trigger::Drop]);
    let is_gone = || !temporary(&app, &left).exists();
    let leave_again = || {
        task_dir::create(&app.nook, &app.project, left.id).unwrap();
    };
    let never = Duration::from_hours(24);
    let looking = tokio::spawn(app.scheduler.clone().remove_leftovers(never));
    until("the first look", is_gone).await;

    for is_dropped in [true, false] {
        let task = app.run("anything").await;
        leave_again();
        let project = app.project.clone();
        if is_dropped {
            let dropped = app.scheduler.drop_task(project, task.id, None);
            dropped.await.unwrap();
        } else {
            app.scheduler.clean(project, task.id).await.unwrap();
        }
        until("the look after a task", is_gone).await;
    }
    looking.abort();

    let often = Duration::from_millis(1);
    let looking = tokio::spawn(app.scheduler.clone().remove_leftovers(often));
    for _ in 0..2 {
        leave_again();
        until("a later look", is_gone).await;
    }
    looking.abort();
}

/// Only macOS has a file that its owner cannot delete.
#[cfg(target_os = "macos")]
mod locked {
    use nook_test_support::Locked;

    use super::*;

    /// Makes a file that Git ignores, and one that it does not.
    const MAKES: &str = r#"
[[agent]]
name = "fake"
command = "/bin/sh"
args = ["-c", "mkdir -p out && echo x > out/file && echo x > code", "{prompt}"]

[[gate]]
name = "test"
command = "true"
"#;

    #[tokio::test]
    async fn a_file_that_cannot_be_deleted_is_named_and_goes_later() {
        for is_dropped in [true, false] {
            let app = App::new(MAKES);
            app.repo.write(".gitignore", "out/\n");
            app.repo.commit("ignore the output");
            let task = app.run("anything").await;
            assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
            let locked = Locked::new(app.home.path(), &task.worktree.join("out/file"));

            let project = app.project.clone();
            let (left, reason) = if is_dropped {
                let ended = app.scheduler.drop_task(project, task.id, None).await;
                let ended = ended.unwrap();
                (ended.left, ended.task.reason.clone())
            } else {
                let ended = app.scheduler.clean(project, task.id).await.unwrap();
                (ended.left, ended.task.reason.clone())
            };

            let left = left.unwrap();
            let place = temporary(&app, &task).join(".nook-left-1/out/file");
            let expected = format!(
                "Nook could not delete {}: Operation not permitted (os error 1); it tries again \
                 later",
                place.display()
            );
            assert_eq!(left, expected);
            assert!(reason.contains(&left), "{reason}");
            // The path is free for another task.
            assert!(!task.worktree.exists());
            assert!(place.exists());
            let log = look(&app).await;
            assert!(
                log.contains("could not remove all temporary files"),
                "{log}"
            );
            assert!(!log.contains("removed the temporary files"), "{log}");
            if is_dropped {
                let (scheduler, project) = (&app.scheduler, &app.project);
                let retry = scheduler.retry(project.clone(), task.id, None, None);
                retry.await.unwrap();
                let again = app.end(task.id).await;
                assert_eq!(again.state, TaskState::Passed, "{}", again.reason);
                assert!(place.exists() && task.worktree.join("out/file").exists());
                let dropped = scheduler.drop_task(project.clone(), task.id, None);
                let left = dropped.await.unwrap().left;
                assert_eq!(left, None, "only the first worktree has such a file");
            }

            drop(locked);
            look(&app).await;
            assert!(!temporary(&app, &task).exists());
        }
    }
}
