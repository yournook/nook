//! Checks that a daemon runs again because the one before was killed while they ran.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_test_support::{TempHome, run_until_stopped, wait_until, wait_until_written};
use rustix::process::{Pid, test_kill_process};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::Scheduler;
use super::fixture::App;
use crate::config::load_project;
use crate::event::{CheckOutcome, Event, SignalKind, StateChanged};
use crate::status::TaskDetails;
use crate::supervisor::Supervisor;
use crate::task::{TaskId, TaskState};
use crate::transition::Trigger;

/// The agent adds a file. The gate `test` has this command and limit. The gate `slow` runs until
/// something is in the file `go` in `home`, so that the daemon can be killed meanwhile.
fn nook_toml(home: &Path, test: &str, limit: &str) -> String {
    let go = home.join("go");
    let slow = wait_until_written(&format!("'{}'", go.display()));
    format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", \"echo new > added\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = '''{test}'''\ntimeout = \"{limit}\"\n\
         [[gate]]\nname = \"slow\"\ncommand = '''{slow}'''\n"
    )
}

/// The project in `home`, whose repository has a user, so that both daemons can commit in it.
fn app_in(home: TempHome, nook_toml: &str) -> App {
    let app = App::in_home(home, nook_toml);
    app.repo.set_user();
    app
}

/// Waits until `slow` of the task runs, and kills the daemon: nothing records how the task ends.
async fn kill_during_slow(app: &App, id: TaskId) {
    let mut recorded = app.scheduler.0.stores.subscribe();
    let store = app.open_store();
    let slow_runs = async {
        while { store.task(id).unwrap().running_check }.is_none_or(|check| check.name != "slow") {
            recorded.changed().await.unwrap();
        }
    };
    let in_time = timeout(Duration::from_secs(60), slow_runs).await;
    assert!(in_time.is_ok(), "{:?}", store.task(id));

    let mut runs = app.scheduler.close();
    runs.shutdown().await;
    app.scheduler.supervisor().shutdown().await.unwrap();
    assert_eq!(store.task(id).unwrap().state, TaskState::Verifying);
}

/// Lets another daemon run the checks of the task again, and returns what is known of it once
/// they ended.
async fn check_again(app: &mut App, id: TaskId) -> TaskDetails {
    let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    let (scheduler, project) = (&app.scheduler, &app.project);
    let reason = "the daemon was restarted".to_owned();
    let change = StateChanged::new(TaskState::Verifying, Trigger::ChecksRestarted, reason);
    let task = app.open_store().change_state(id, change.unwrap()).unwrap();
    let loaded = load_project(&app.nook, project).unwrap();
    let started = scheduler.running().as_mut().map(|running| {
        running.start(scheduler, project, task, &loaded);
    });
    assert!(started.is_some(), "the scheduler is open");

    let ended = timeout(Duration::from_secs(60), scheduler.wait(project, id)).await;
    ended.expect("the task should end").unwrap();
    scheduler.task_details(project, id).await.unwrap()
}

/// The outcome of `test` each time that it ended.
fn ended(app: &App, id: TaskId) -> Vec<CheckOutcome> {
    let events = app.open_store().events(id).unwrap().into_iter();
    events
        .filter_map(|recorded| match recorded.event {
            Event::CheckResult(result) if result.name == "test" => Some(result.outcome),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_gate_that_failed_before_the_daemon_stopped_and_passes_after_it_needs_a_person() {
    use CheckOutcome::{Failed, Passed};
    let home = TempHome::new();
    let passes = home.path().join("passes");
    let test = format!("[ -e '{}' ]", passes.display());
    let toml = nook_toml(home.path(), &test, "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;

    fs::write(&passes, "").unwrap();
    fs::write(app.home.path().join("go"), "now").unwrap();
    let details = check_again(&mut app, id).await;

    assert_eq!(ended(&app, id), [Failed, Passed]);
    assert_eq!(details.task.state, TaskState::NeedsReview, "{details:?}");
    let signals = details.signals.iter();
    let signals: Vec<_> = signals.map(|it| (it.kind, &*it.detail)).collect();
    let detail = "the check \"test\" failed before the daemon stopped and passed after it, on the \
                  same commit";
    assert_eq!(signals, [(SignalKind::ResultChanged, detail)]);
    // Only the signal is about the interrupted checks. The others ran after the start.
    let checks = details.checks.iter();
    let checks: Vec<_> = checks
        .map(|check| (&*check.step, &*check.result.name, check.result.outcome))
        .collect();
    assert_eq!(
        checks,
        [
            ("pass-2/check-1", "test", Passed),
            ("pass-2/check-2", "slow", Passed),
        ]
    );
    assert_eq!(details.unfinished_checks, []);
}

#[tokio::test]
async fn a_gate_that_was_killed_just_before_the_daemon_and_passes_after_it_needs_nobody() {
    let home = TempHome::new();
    let passes = home.path().join("passes");
    let test = format!("[ -e '{}' ] || kill -TERM $$", passes.display());
    let toml = nook_toml(home.path(), &test, "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;

    fs::write(&passes, "").unwrap();
    fs::write(app.home.path().join("go"), "now").unwrap();
    let details = check_again(&mut app, id).await;

    let outcomes = [CheckOutcome::Failed, CheckOutcome::Passed];
    assert_eq!(ended(&app, id), outcomes);
    assert_eq!(details.task.state, TaskState::Passed, "{details:?}");
    assert_eq!(details.signals, []);
}

/// No step names it, because the check that started it never ended for Nook.
#[tokio::test]
async fn what_interrupted_checks_left_running_goes_with_the_task() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    // The programs of macOS hide their environment, and this one does not.
    let program = std::env::current_exe().unwrap();
    let leaves = format!(
        "[ -s \"$TMPDIR/pid\" ] || NOOK_TEST_PID={} perl -e 'use POSIX; setsid(); exec @ARGV' \
         '{}' --exact scheduler::restarted_checks_tests::runs_until_the_test_is_gone --ignored \
         > '{}' 2>&1 &\n",
        std::process::id(),
        program.display(),
        home.path().join("printed").display()
    );
    let slow = "name = \"slow\"\ncommand = '''";
    let mut app = app_in(home, &toml.replace(slow, &format!("{slow}{leaves}")));
    let id = app.request().await;
    let temporary = app.nook.task_tmp(&app.project, id);
    let written = temporary.join("pid");
    let started = move || {
        wait_until(Duration::from_secs(60), || {
            let pid = fs::read_to_string(&written).unwrap_or_default();
            pid.strip_suffix('\n')
                .ok_or("not written")?
                .parse()
                .map_err(|_| "no ID")
        })
    };
    let pid = spawn_blocking(started).await.unwrap();
    let pid = Pid::from_raw(pid).unwrap();
    kill_during_slow(&app, id).await;
    test_kill_process(pid).expect("it is in a session of its own");

    fs::write(app.home.path().join("go"), "now").unwrap();
    let details = check_again(&mut app, id).await;
    assert_eq!(details.task.state, TaskState::Passed, "{details:?}");
    test_kill_process(pid).expect("nothing stops it while the task has its worktree");
    assert!(temporary.join("pid").exists(), "both passes share it");

    let worktree = app.open_store().task(id).unwrap().worktree;
    assert!(worktree.exists());
    let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
    dropped.await.unwrap();
    assert!(!worktree.exists());
    assert!(!temporary.exists());
    // The system may still have to clear up after the process.
    let ended = move || {
        wait_until(Duration::from_secs(60), || match test_kill_process(pid) {
            Ok(()) => Err("it still runs"),
            Err(_) => Ok(()),
        });
    };
    spawn_blocking(ended).await.unwrap();
}

#[test]
#[ignore = "runs as a process of another test"]
fn runs_until_the_test_is_gone() {
    let Ok(test) = std::env::var("NOOK_TEST_PID") else {
        return;
    };
    let test = Pid::from_raw(test.parse().unwrap()).unwrap();
    let written = PathBuf::from(std::env::var_os("TMPDIR").unwrap()).join("pid");
    fs::write(written, format!("{}\n", std::process::id())).unwrap();
    while test_kill_process(test).is_ok() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test]
async fn a_gate_that_timed_out_before_the_daemon_stopped_gets_its_files_after_it() {
    let home = TempHome::new();
    let found = home.path().join("found");
    // It never ends by itself before the daemon is killed.
    let test = format!(
        "[ -s '{}' ] || exec {}; echo \"$NOOK_STOPPED_CHECK_DIR\" > '{}'",
        home.path().join("go").display(),
        run_until_stopped(),
        found.display()
    );
    let toml = nook_toml(home.path(), &test, "1s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;

    // With its old limit, it could be stopped before it has written the file.
    let toml = nook_toml(app.home.path(), &test, "60s");
    app.repo.write_nook_toml(&toml);
    app.repo.commit("more time");
    fs::write(app.home.path().join("go"), "now").unwrap();
    let details = check_again(&mut app, id).await;

    let outcomes = [CheckOutcome::TimedOut, CheckOutcome::Passed];
    assert_eq!(ended(&app, id), outcomes);
    let stopped = app.nook.task_logs(&app.project, id).join("check-1.files");
    let found = PathBuf::from(fs::read_to_string(found).unwrap().trim());
    assert_eq!(found, stopped);
    // More time does not make it flaky.
    assert_eq!(details.task.state, TaskState::Passed, "{details:?}");
}
