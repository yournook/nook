//! The way from what an agent does to what a client hears. What is compared and claimed is tested in
//! `conflicts/tests.rs`, and what Git finds in `conflicts/look/tests.rs`.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::process::Command;

use nook_test_support::run_until_stopped;
use rustix::fs::OFlags;
use tokio::task::JoinHandle;

use super::*;
use crate::conflicts::{Comes, NotKnown};
use crate::during::remove_left;
use crate::event::{LeftProcess, ProcessGroupStarted, ProcessesLeft, StateChanged};
use crate::left::group;
use crate::project::Registry;
use crate::protocol::Response;
use crate::recovery::boot_id;
use crate::scheduler::Work;
use crate::scheduler::by_hand::Round;
use crate::scheduler::fixture::{App, DEADLINE, HOLD, until};
use crate::spawn;
use crate::task::TaskState;
use crate::transition::Trigger;

/// So long that no round comes in a test.
const NEVER: Duration = Duration::from_hours(100);

/// The agent writes its prompt to the file `a`. It fails if that has `fail`, and waits before its end
/// if it has `wait`. The gate waits if it has `gate`, and fails if it has `bad`. What waits does so until [`App::let_go`].
fn app() -> App {
    let app = App::new("");
    app.write_hold();
    app.repo.write("a", "nothing\n");
    app.repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"-c\", '''\n\
         echo \"$0\" > a\n\
         case \"$0\" in *fail*) exit 1 ;; *wait*) touch waits; {HOLD} ;; esac\n''', \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = '''\n\
         if grep -q gate a; then {HOLD}; fi\n\
         ! grep -q bad a\n'''\n"
    ));
    app.repo.commit("an agent");
    app
}

/// Asks for a task with `prompt`.
async fn request(app: &App, prompt: &str) -> TaskId {
    let mut new = app.new_task();
    new.work = Work::Prompt(prompt.to_owned());
    app.scheduler.request(new).await.unwrap().id
}

fn look(app: &App, interval: Duration) -> JoinHandle<()> {
    tokio::spawn(app.scheduler.clone().look_within(interval, LIMITS))
}

/// What is found in the project, once that `is_so`.
async fn found(app: &App, is_so: impl Fn(&FoundConflicts) -> bool) -> FoundConflicts {
    let mut all = app.scheduler.found_conflicts();
    let is_so = |all: &AllFound| all.get(&app.project).is_some_and(|found| is_so(found));
    let all = timeout(DEADLINE, all.wait_for(is_so)).await;
    let all = all.expect("it is found").unwrap();
    FoundConflicts::clone(&all[&app.project])
}

/// The numbers of the two tasks of each conflict.
fn between(found: &FoundConflicts) -> Vec<(TaskId, Option<TaskId>)> {
    let conflicts = found.conflicts.iter();
    conflicts.map(|found| (found.task, found.with)).collect()
}

/// A look that is not in the loop, as if the last one had found `last`. `None` if none is due.
async fn compare(app: &App, last: Option<&Last>) -> Option<(FoundConflicts, Last)> {
    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    let last = last.cloned();
    let found = spawn_blocking(move || scheduler.compare(&project, true, last.as_ref(), LIMITS));
    found.await.unwrap().unwrap()
}

/// Has the agent of `task` rested since the second `at` when it ended.
fn has_rested(app: &App, task: TaskId, at: u64) {
    let since = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
    let mut rested = app.scheduler.0.conflicts.rested();
    rested.insert((app.project.clone(), task), since);
}

/// Whether somebody has asked for a look since this was called last.
fn is_asked(app: &App) -> bool {
    std::mem::take(&mut *app.scheduler.0.conflicts.ended()).contains(&app.project)
}

/// A FIFO that makes each merge of a file that both sides have changed wait until somebody writes to
/// it.
fn stop_merges(app: &App) -> PathBuf {
    let fifo = app.home.path().join("attributes");
    let made = spawn::output(Command::new("mkfifo").arg(&fifo)).unwrap();
    assert!(made.status.success(), "{made:?}");
    let path = fifo.to_str().unwrap();
    app.repo.git(&["config", "core.attributesFile", path]);
    fifo
}

/// Whether something waits for the FIFO `path` now. It goes on then.
fn lets_go_on(path: &PathBuf) -> bool {
    let no_wait = OFlags::NONBLOCK.bits().cast_signed();
    let mut options = OpenOptions::new();
    options.write(true).custom_flags(no_wait);
    options.open(path).is_ok()
}

/// #644, "once when an agent ends": before the gates have ended, and for everybody who asks.
#[tokio::test]
async fn once_an_agent_has_ended_both_tasks_say_that_they_conflict() {
    let app = app();
    let looks = look(&app, NEVER);
    let first = app.run("one").await.id;
    let second = request(&app, "two gate").await;

    let found = found(&app, |found| !found.conflicts.is_empty()).await;

    assert_eq!(between(&found), [(first, Some(second))]);
    let state = app.open_store().task(second).unwrap().state;
    assert_eq!(state, TaskState::Verifying);
    let client = app.scheduler.subscribe(app.project.clone(), None).await;
    let messages = client.unwrap().next().await.unwrap();
    assert!(messages.contains(&Response::Conflicts(found)));
    for (task, other, state) in [
        (first, second, TaskState::Verifying),
        (second, first, TaskState::Passed),
    ] {
        let details = app.scheduler.task_details(&app.project, task).await;
        let known = details.unwrap().conflicts.unwrap();
        assert_eq!(known.not_known, None);
        let [with] = &known.with[..] else {
            panic!("{known:?}");
        };
        assert_eq!(
            (&with.files[..], with.comes),
            (&["a".to_owned()][..], Comes::AfterAMerge)
        );
        let it = with.task.as_ref().unwrap();
        assert_eq!((it.id, it.state), (other, state));
    }
    app.let_go();
    app.end(second).await;
    looks.abort();
}

/// Also one that nobody has looked at, so that a client can say so.
#[tokio::test]
async fn a_client_hears_whatever_a_look_at_its_project_finds() {
    let app = app();
    let client = app.scheduler.subscribe(app.project.clone(), None).await;
    let mut client = client.unwrap();
    let never = Response::Conflicts(FoundConflicts::default());
    assert!(client.next().await.unwrap().contains(&never));
    // That there are no worktrees.
    client.next().await.unwrap();
    let looks = &app.scheduler.0.conflicts;
    let failed = |why: &str| FoundConflicts::failed(SystemTime::UNIX_EPOCH, why.to_owned());
    looks.tell(&"other".parse().unwrap(), failed("of another one"));
    looks.tell(&app.project, failed("a lock"));
    let heard = timeout(DEADLINE, client.next()).await.unwrap().unwrap();
    assert_eq!(heard, [Response::Conflicts(failed("a lock"))]);
}

/// An agent that fails does not get to its gates, and nobody commits what it has written. That is
/// still there.
#[tokio::test]
async fn nook_looks_also_after_an_agent_that_failed() {
    let app = app();
    let first = app.run("one").await.id;
    let looks = look(&app, NEVER);
    let failed = app.run("fail").await;
    assert_eq!(failed.state, TaskState::Error, "{}", failed.reason);
    let found = found(&app, |found| !found.conflicts.is_empty()).await;
    assert_eq!(between(&found), [(first, Some(failed.id))]);
    let details = app.scheduler.task_details(&app.project, first).await;
    let known = details.unwrap().conflicts.unwrap();
    assert_eq!((known.with.len(), known.not_known), (1, None));
    looks.abort();
}

/// Without an agent, a task gets a commit from a person and from an update of earlier changes.
#[tokio::test]
async fn nook_looks_also_after_a_commit_that_no_agent_made() {
    let app = app();
    app.repo.set_user();
    let first = app.run("one").await;
    assert!(is_asked(&app));
    let mut new = app.new_task();
    new.after = vec![first.id];
    new.work = Work::Prompt("two".to_owned());
    let second = app.scheduler.request(new).await.unwrap().id;
    app.end(second).await;
    assert!(is_asked(&app));
    let bad = app.run("bad").await;
    assert_eq!(bad.state, TaskState::Failed, "{}", bad.reason);
    assert!(is_asked(&app));
    // Only the gates run again.
    let project = app.project.clone();
    let recheck = app.scheduler.recheck(project, bad.id, Vec::new());
    recheck.await.unwrap();
    app.end(bad.id).await;
    assert!(!is_asked(&app));

    fs::write(first.worktree.join("by-hand"), "x\n").unwrap();
    let git = |args: &[&str]| nook_test_support::git(&first.worktree, args);
    git(&["add", "by-hand"]);
    git(&["commit", "--quiet", "-m", "by hand"]);
    let commit = git(&["rev-parse", "HEAD"]).trim().to_owned();
    let project = Registry::load(&app.nook).unwrap();
    let project = project.find_by_name(&app.project).unwrap();
    let scheduler = app.scheduler.clone();
    let round = move || scheduler.look_after(&project, &Round::default());
    spawn_blocking(round).await.unwrap();
    let taken = app
        .scheduler
        .recheck_seen(app.project.clone(), first.id, Vec::new(), Some(commit));
    taken.await.unwrap();
    let taken = app.end(first.id).await;
    assert_eq!(taken.state, TaskState::Passed, "{}", taken.reason);
    assert!(is_asked(&app));

    let update = app.scheduler.update(app.project.clone(), second);
    update.await.unwrap();
    let updated = app.end(second).await;
    assert_eq!(updated.state, TaskState::Passed, "{}", updated.reason);
    assert!(is_asked(&app));
}

/// #644, "Not known is never 'no conflict'". What was the reason can be over, although no task has
/// changed.
#[tokio::test]
async fn what_was_not_known_is_looked_at_again_without_a_change() {
    let app = app();
    app.run("one").await;
    let failed = app.run("fail").await;
    has_rested(&app, failed.id, 1);
    let worktree = failed.worktree;
    let away = app.home.path().join("away");
    fs::rename(&worktree, &away).unwrap();
    let (found, last) = compare(&app, None).await.unwrap();
    assert_eq!((found.conflicts.len(), found.not_known.len()), (0, 1));
    fs::rename(&away, &worktree).unwrap();
    let (found, last) = compare(&app, Some(&last)).await.unwrap();
    assert_eq!((found.conflicts.len(), found.not_known.len()), (1, 0));
    assert!(compare(&app, Some(&last)).await.is_none());
}

/// docs/terminal-ui/conflicts.md, "It also goes for a task whose agent was stopped or has failed".
#[tokio::test]
async fn a_worktree_is_read_each_time_while_something_that_a_run_left_can_write_there() {
    let app = app();
    app.run("one").await;
    let failed = app.run("fail").await.id;
    // Whether the worktree is read again right after a look.
    let is_read_again = async || {
        let (_, last) = compare(&app, None).await.unwrap();
        compare(&app, Some(&last)).await.is_some()
    };
    let left = |started: Option<String>| {
        let process = LeftProcess {
            pid: std::process::id(),
            command: "a server".to_owned(),
            started,
        };
        let left = ProcessesLeft {
            step: "agent".to_owned(),
            processes: vec![process],
        };
        app.open_store()
            .record_processes_left(failed, left)
            .unwrap();
    };

    // The agent told of no operation, so nobody knows what it has started.
    assert!(is_read_again().await);
    has_rested(&app, failed, 1);
    assert!(!is_read_again().await);
    // Nobody could stop the agent.
    let mut agent = Command::new("/bin/sh");
    agent.args(["-c", &format!("exec {}", run_until_stopped())]);
    let mut agent = spawn::spawn_blocking(agent.process_group(0)).unwrap();
    let started = ProcessGroupStarted {
        pgid: agent.id(),
        boot_id: boot_id().unwrap(),
        beside: None,
        leader_started: group::started(agent.id()).await,
        beside_started: None,
        mark: None,
        beside_mark: None,
    };
    let mut store = app.open_store();
    store.record_process_group(failed, started).unwrap();
    assert!(is_read_again().await);
    agent.kill().unwrap();
    agent.wait().unwrap();
    // Another process has the ID by now, so this one is gone.
    left(Some("long ago".to_owned()));
    assert!(!is_read_again().await);
    // This one is there.
    left(group::started(std::process::id()).await);
    assert!(is_read_again().await);
}

/// A setup works in the worktree too, and it can fail before the agent starts.
#[tokio::test]
async fn nook_looks_also_after_a_setup_that_failed() {
    let app = App::new("");
    app.repo.write_nook_toml(
        "[worktree]\nsetup = \"exit 1\"\n\
         [[agent]]\nname = \"fake\"\ncommand = \"true\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    app.repo.commit("a setup");
    let failed = app.run("one").await;
    assert_eq!(failed.state, TaskState::Error, "{}", failed.reason);
    assert!(is_asked(&app));
}

/// The same. The scheduler sees only what is there when the run ends.
#[test]
fn an_agent_has_rested_at_its_end_unless_an_operation_can_have_left_something() {
    let (looks, watch) = (Looks::default(), Watch::default());
    let project: ProjectName = "app".parse().unwrap();
    let task = TaskId::new(1).unwrap();
    let ends = || {
        drop(looks.look_after(&project, task, &watch));
        looks.rested().get(&(project.clone(), task)).copied()
    };
    assert_eq!(ends(), None);
    watch.heard_operation(SystemTime::UNIX_EPOCH);
    assert_eq!(ends(), Some(SystemTime::UNIX_EPOCH));
    watch.begin_operation(Some("a".to_owned()));
    assert_eq!(ends(), None);
}

/// #644, "every 5 minutes while an agent of the project works", here more often.
#[tokio::test]
async fn nook_looks_at_an_agent_while_it_works_and_leaves_nothing() {
    let app = app();
    let first = app.run("one").await.id;
    let looks = look(&app, Duration::from_millis(10));
    let second = request(&app, "two wait").await;

    let conflict = found(&app, |found| !found.conflicts.is_empty()).await;

    assert_eq!(between(&conflict), [(first, Some(second))]);
    assert_eq!(
        app.open_store().task(second).unwrap().state,
        TaskState::Running
    );
    assert_eq!(conflict.tasks[1].commit, None);
    looks.abort();
    let dir = app.nook.conflicts(&app.project);
    until("the directory is deleted", || !dir.exists()).await;
    app.let_go();
    app.end(second).await;
}

/// #644, "A project in which nobody works costs nothing".
#[tokio::test]
async fn nook_does_not_look_by_itself_where_nobody_works() {
    let app = app();
    app.run("one").await;
    assert_eq!(app.scheduler.projects_at_work(), BTreeSet::new());
    let waits = request(&app, "wait").await;
    let expected = BTreeSet::from([app.project.clone()]);
    assert_eq!(app.scheduler.projects_at_work(), expected);

    // What the agent of this run tells counts, and not how the last one ended.
    has_rested(&app, waits, 1);
    let rests_since = async || {
        let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
        let store = app.open_store();
        let task = store.task(waits).unwrap();
        let since = spawn_blocking(move || scheduler.rests_since(&project, &store, &task));
        since.await.unwrap()
    };
    assert_eq!(rests_since().await, None);
    let agent = (app.project.clone(), waits);
    let second = SystemTime::UNIX_EPOCH + Duration::from_secs(2);
    if let Some(running) = &*app.scheduler.running() {
        running.controls[&agent]
            .terminal
            .watch
            .heard_operation(second);
    }
    assert_eq!(rests_since().await, Some(second));
    app.let_go();
    app.end(waits).await;
}

/// #644, "If nothing changed ..., its result holds and no Git starts".
#[tokio::test]
async fn a_look_needs_a_change_and_an_empty_directory() {
    let app = app();
    app.run("one").await;
    // As a daemon left it that was killed.
    let dir = app.nook.conflicts(&app.project);
    fs::create_dir_all(dir.join("merges")).unwrap();
    fs::write(dir.join("merges/HEAD"), "x").unwrap();

    let (found, last) = compare(&app, None).await.unwrap();

    assert_eq!(found.not_known, []);
    assert_eq!(last.merges.files.len(), 1);
    assert!(!dir.exists());
    assert!(compare(&app, Some(&last)).await.is_none());
    app.run("two").await;
    let (found, _) = compare(&app, Some(&last)).await.unwrap();
    assert_eq!(found.conflicts.len(), 1);
}

/// #644, "tasks in Needs review and in Ready ...", which count with their commit: whatever is in the
/// worktree by then is of a person.
#[tokio::test]
async fn a_task_that_is_ready_counts_with_its_commit_and_not_with_its_worktree() {
    let app = app();
    let first = app.run("one").await;
    let second = app.run("two").await;
    fs::remove_dir_all(&first.worktree).unwrap();
    fs::write(second.worktree.join("a"), "nothing\n").unwrap();

    let (found, _) = compare(&app, None).await.unwrap();

    assert_eq!(found.not_known, []);
    assert_eq!(between(&found), [(first.id, Some(second.id))]);
}

/// docs/security-model.md: a daemon that starts deletes what one left that was killed.
#[tokio::test]
async fn what_a_killed_daemon_left_goes_at_the_next_start() {
    let app = app();
    let dir = app.nook.conflicts(&app.project);
    fs::create_dir_all(dir.join("objects")).unwrap();
    remove_left(&app.nook.project_dir(&app.project));
    assert!(!dir.exists());
}

/// #644, "Not known is never 'no conflict'": what was found before is not claimed any more. The next look
/// is due whatever has changed, and still has it.
#[tokio::test]
async fn a_look_that_fails_says_why() {
    let app = app();
    app.run("one").await;
    let (_, last) = compare(&app, None).await.unwrap();
    let merges = last.merges.clone();
    app.run("two").await;
    app.repo.git(&["branch", "-m", "main", "trunk"]);
    app.repo.write_nook_toml("[worktree]\nbase = \"main\"\n");

    let project = app.project.clone();
    let look = app
        .scheduler
        .clone()
        .look_for_conflicts_in(project, true, Some(last), LIMITS);
    let (_, next) = look.await;

    let next = next.unwrap();
    assert_eq!((next.signs, next.merges), (None, merges));
    let found = found(&app, |_| true).await;
    let [NotKnown { about, why }] = &found.not_known[..] else {
        panic!("{found:?}");
    };
    assert_eq!(*about, crate::conflicts::About::Project);
    assert!(why.contains("main"), "{why}");
}

/// #644, "It has a time limit". What it finds after that is not told either.
#[tokio::test]
async fn a_look_that_takes_too_long_is_given_up() {
    let app = app();
    app.run("one").await;
    app.run("two").await;
    stop_merges(&app);
    let limits = Limits {
        git: Duration::from_secs(3),
        all: Duration::from_secs(3),
        patience: Duration::from_millis(100),
    };
    let project = app.project.clone();
    let look = app
        .scheduler
        .clone()
        .look_for_conflicts_in(project, true, None, limits);
    let (_, next) = timeout(DEADLINE, look).await.unwrap();
    assert!(next.is_none());
    let found = found(&app, |_| true).await;
    assert_eq!(found.not_known[0].why, "the look takes too long");
}

/// #644, "A stop of the daemon ends it", also while a Git hangs.
#[tokio::test]
async fn the_git_of_a_look_ends_with_the_daemon() {
    let app = app();
    app.run("one").await;
    app.run("two").await;
    let fifo = stop_merges(&app);
    let long = Limits {
        git: NEVER,
        all: NEVER,
        patience: NEVER,
    };
    let project = app.project.clone();
    let look = tokio::spawn(
        app.scheduler
            .clone()
            .look_for_conflicts_in(project, true, None, long),
    );
    until("a merge waits", || lets_go_on(&fifo)).await;
    drop(app.scheduler.close());
    timeout(DEADLINE, look).await.unwrap().unwrap();
    assert!(!app.nook.conflicts(&app.project).exists());
}

/// #644, "one at a time for a project". Nobody forgets an agent that ends meanwhile.
#[tokio::test]
async fn an_agent_that_ends_during_a_look_is_looked_at_after_it() {
    let app = app();
    app.run("one").await;
    let second = app.run("two").await.id;
    let fifo = stop_merges(&app);
    let looks = look(&app, NEVER);
    app.scheduler.0.conflicts.look_at(&app.project);
    until("a merge waits", || lets_go_on(&fifo)).await;

    // It is dropped while the first look goes on, and that one has read the tasks already.
    let mut store = app.open_store();
    let change = StateChanged::new(TaskState::Passed, Trigger::Drop, "test".to_owned());
    store.change_state(second, change.unwrap()).unwrap();
    app.scheduler.0.conflicts.look_at(&app.project);
    let feeds = tokio::spawn(async move {
        loop {
            lets_go_on(&fifo);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });

    let found = found(&app, |found| found.tasks.len() == 1).await;
    assert_eq!(found.conflicts, []);
    feeds.abort();
    looks.abort();
}
