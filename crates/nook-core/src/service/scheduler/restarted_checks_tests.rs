//! Checks that a daemon runs again because the one before was killed while they ran.
//! They protect `docs/resume.md#after-the-daemon-stopped-unexpectedly`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_protocol::event::{CheckOutcome, Event, SignalKind};
use nook_test_support::{
    TempHome, run_until_stopped, stay_after, system_path, wait_until, wait_until_written,
};
use rustix::process::{Pid, test_kill_process};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::Scheduler;
use super::fixture::{App, until};
use crate::records::status::TaskDetails;
use crate::records::task::{TaskId, TaskState};
use crate::run::recovery::recover;
use crate::system::lock::ProjectLock;
use crate::system::supervisor::Supervisor;

/// The agent adds a file. The gate `test` has this command and limit. The gate `slow` runs until
/// something is in the file `go` in `home`, so that the daemon can be killed meanwhile.
pub(super) fn nook_toml(home: &Path, test: &str, limit: &str) -> String {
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
pub(super) fn app_in(home: TempHome, nook_toml: &str) -> App {
    let app = App::in_home(home, nook_toml);
    app.repo.set_user();
    app
}

/// Waits until `slow` of the task runs.
async fn slow_runs(app: &App, id: TaskId) {
    let mut recorded = app.scheduler.0.stores.subscribe(&app.project);
    let store = app.open_store();
    let slow_runs = async {
        while { store.task(id).unwrap().running_check }.is_none_or(|check| check.name != "slow") {
            recorded.changed().await.unwrap();
        }
    };
    let in_time = timeout(Duration::from_secs(60), slow_runs).await;
    assert!(in_time.is_ok(), "{:?}", store.task(id));
}

/// Waits until `slow` of the task runs, and kills the daemon: nothing records how the task ends.
pub(super) async fn kill_during_slow(app: &App, id: TaskId) {
    slow_runs(app, id).await;
    kill(app).await;
    let task = app.open_store().task(id).unwrap();
    assert_eq!(task.state, TaskState::Verifying);
}

/// Ends the daemon, which records nothing about its tasks anymore.
pub(super) async fn kill(app: &App) {
    app.scheduler.close().shutdown().await;
    app.scheduler.supervisor().shutdown().await.unwrap();
}

/// The same, and waits until nothing of the daemon can write to the store, so that the test may
/// accept again what it refused. What the daemon does on a thread where it may block goes on after
/// its tasks have ended, and holds the scheduler until it is done. The test must hold no other one.
pub(super) async fn kill_for_good(app: &App) {
    kill(app).await;
    let is_alone = || Arc::strong_count(&app.scheduler.0) == 1;
    until("nothing of the killed daemon goes on", is_alone).await;
}

/// Closes the daemon in order. Its tasks get no time at all, so none of them records how it ended.
pub(super) async fn stop_at_once(app: &App) {
    let mut running = app.scheduler.close();
    app.scheduler.keep_that_the_daemon_stops().await;
    running.shutdown().await;
}

/// Starts another daemon.
pub(super) async fn restart(app: &mut App) {
    let environment = [("PATH", system_path())].into_iter().collect();
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    let left = recover(&app.nook).await.unwrap();
    app.scheduler.check_again(left).await;
}

/// Lets another daemon run the checks of the task again, and returns what is known of it once
/// they ended.
async fn check_again(app: &mut App, id: TaskId) -> TaskDetails {
    restart(app).await;
    ended_details(app, id).await
}

/// What is known of the task once it ended.
async fn ended_details(app: &App, id: TaskId) -> TaskDetails {
    let (scheduler, project) = (&app.scheduler, &app.project);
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

#[tokio::test]
async fn a_gate_that_crashed_long_before_the_daemon_stopped_and_passes_after_it_needs_a_person() {
    let home = TempHome::new();
    let passes = home.path().join("passes");
    let test = format!("[ -e '{}' ] || kill -SEGV $$", passes.display());
    let slow = "[[gate]]\nname = \"slow\"";
    let between = "[[gate]]\nname = \"between\"\ncommand = \"true\"\n";
    let toml = nook_toml(home.path(), &test, "60s").replace(slow, &format!("{between}{slow}"));
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;

    fs::write(&passes, "").unwrap();
    fs::write(app.home.path().join("go"), "now").unwrap();
    let details = check_again(&mut app, id).await;

    assert_eq!(details.task.state, TaskState::NeedsReview, "{details:?}");
    let kinds: Vec<_> = details.signals.iter().map(|it| it.kind).collect();
    assert_eq!(kinds, [SignalKind::ResultChanged]);
}

/// Waits until it is kept how the checks of the task ended, while nothing can record it.
async fn end_is_kept(app: &App, id: TaskId) {
    let store = app.open_store();
    let is_kept = || {
        let ended = store.kept(id).unwrap().ended;
        ended.is_some_and(|ended| ended.from == TaskState::Verifying)
    };
    until("the end of the checks is kept", is_kept).await;
    assert_eq!(store.task(id).unwrap().state, TaskState::Verifying);
}

#[tokio::test]
async fn checks_that_the_user_stopped_do_not_run_again_if_the_daemon_is_killed_then() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    slow_runs(&app, id).await;
    // What changed is compared under it, so the run gets no further than that.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    let stopping = tokio::spawn(async move { scheduler.stop(&project, id).await });
    end_is_kept(&app, id).await;
    kill(&app).await;
    stopping.abort();
    drop(lock);

    restart(&mut app).await;

    let task = app.open_store().task(id).unwrap();
    assert_eq!(task.state, TaskState::Error);
    let reason = "the check \"slow\" was interrupted by the user";
    assert_eq!(task.reason, reason);
}

#[tokio::test]
async fn checks_do_not_run_again_after_the_daemon_was_stopped_on_purpose() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    slow_runs(&app, id).await;
    // What changed is compared under it, so the run gets no further than that.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    fs::write(app.home.path().join("go"), "now").unwrap();
    let is_slow =
        |event: &Event| matches!(event, Event::CheckResult(result) if result.name == "slow");
    until("the last check ended", || count(&app, id, is_slow) == 1).await;
    stop_at_once(&app).await;
    drop(lock);

    restart(&mut app).await;

    let task = app.open_store().task(id).unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert_eq!(task.reason, "the daemon was stopped");
    assert_eq!(count(&app, id, is_slow), 1);
}

/// A project whose agent waits for the file `end` in the home, and whose only gate passes.
/// Returns it once the agent of its task runs.
async fn while_agent_runs() -> (App, TaskId) {
    let home = TempHome::new();
    let dir = home.path().display().to_string();
    let end = wait_until_written(&format!("'{dir}/end'"));
    let toml = format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", '''echo new > added; touch '{dir}/started'; {end}''', \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
    );
    let app = app_in(home, &toml);
    let id = app.request().await;
    let started = app.home.path().join("started");
    until("the agent runs", || started.exists()).await;
    (app, id)
}

fn let_agent_end(app: &App) {
    fs::write(app.home.path().join("end"), "now").unwrap();
}

#[tokio::test]
async fn a_daemon_that_stops_before_the_commit_is_recorded_leaves_an_error_and_no_new_commit() {
    let (mut app, id) = while_agent_runs().await;
    // What the agent changed is compared under it before anything is committed.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    let_agent_end(&app);
    let store = app.open_store();
    let state = || store.task(id).unwrap().state;
    until("the agent ended", || state() == TaskState::Verifying).await;
    kill(&app).await;
    drop(lock);

    restart(&mut app).await;

    let task = store.task(id).unwrap();
    assert_eq!(task.state, TaskState::Error);
    let reason = "daemon stopped unexpectedly; task 1 has no recorded commit";
    assert_eq!(task.reason, reason);
    assert_eq!(app.repo.git(&["rev-parse", "nook/1"]), app.repo.head());
}

#[tokio::test]
async fn a_commit_that_the_daemon_had_no_time_to_record_is_not_checked_and_stays() {
    let (mut app, id) = while_agent_runs().await;
    let store = app.open_store();
    // Neither the commit nor the error about that can be recorded.
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                   WHEN NEW.kind = 'commit_recorded'
                   OR (NEW.kind = 'state_changed' AND NEW.data ->> 'from' = 'verifying')
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    store.conn().execute_batch(refuses).unwrap();
    let_agent_end(&app);
    let base = app.repo.head();
    let commit = |app: &App| app.repo.git(&["rev-parse", "nook/1"]);
    until("it is committed", || commit(&app) != base).await;
    let committed = commit(&app);
    kill_for_good(&app).await;
    let accepts = store.conn().execute_batch("DROP TRIGGER refusal");
    accepts.unwrap();

    restart(&mut app).await;

    let task = store.task(id).unwrap();
    assert_eq!(task.state, TaskState::Error);
    let reason = "daemon stopped unexpectedly; task 1 has no recorded commit";
    assert_eq!(task.reason, reason);
    assert_eq!(commit(&app), committed);
}

fn is_diff(event: &Event) -> bool {
    matches!(event, Event::DiffSummaryRecorded(_))
}

/// How many events of the task `is_it` holds for.
fn count(app: &App, id: TaskId, is_it: fn(&Event) -> bool) -> usize {
    let events = app.open_store().events(id).unwrap();
    events.iter().filter(|it| is_it(&it.event)).count()
}

/// A project that was stopped before the first check of its task, and whose daemon was killed
/// then. The next one has the task, and its checks still wait.
async fn checks_wait_after_restart() -> (App, TaskId) {
    let (mut app, id) = while_agent_runs().await;
    let stop = app.scheduler.stop_project(app.project.clone(), None, false);
    stop.await.unwrap();
    let_agent_end(&app);
    until("the commit is recorded", || count(&app, id, is_diff) == 1).await;
    kill(&app).await;

    let configs = |app: &App| count(app, id, |event| matches!(event, Event::ConfigRecorded(_)));
    let before = configs(&app);
    restart(&mut app).await;
    until("the next daemon has it", || configs(&app) > before).await;
    (app, id)
}

#[tokio::test]
async fn a_daemon_that_stops_before_the_first_check_leaves_all_of_them_to_the_next_one() {
    let (app, id) = checks_wait_after_restart().await;
    let commit = app.repo.git(&["rev-parse", "nook/1"]);
    // What the user repairs meanwhile is no change by the task.
    app.repo.git(&["config", "core.hooksPath", "hooks"]);
    let project = app.project.clone();
    app.scheduler.start_project(project).await.unwrap();
    let details = ended_details(&app, id).await;

    assert_eq!(details.task.state, TaskState::Passed, "{details:?}");
    assert_eq!(details.runs, 1);
    let why = "daemon stopped unexpectedly, so the checks run again on the same commit (1 of 3)";
    assert_eq!(details.began_again, [why]);
    assert_eq!(ended(&app, id), [CheckOutcome::Passed]);
    // Nothing was committed again.
    assert_eq!(count(&app, id, is_diff), 1);
    assert_eq!(app.repo.git(&["rev-parse", "nook/1"]), commit);
}

#[tokio::test]
async fn what_the_user_changes_while_the_checks_wait_is_not_from_the_task_after_another_crash() {
    let (mut app, id) = checks_wait_after_restart().await;
    app.repo.git(&["config", "core.hooksPath", "hooks"]);
    kill(&app).await;

    restart(&mut app).await;
    let project = app.project.clone();
    app.scheduler.start_project(project).await.unwrap();
    let details = ended_details(&app, id).await;

    assert_eq!(details.task.state, TaskState::Passed, "{details:?}");
    let why = "daemon stopped unexpectedly, so the checks run again on the same commit (2 of 3)";
    assert_eq!(details.began_again, [why]);
    let found = |event: &Event| matches!(event, Event::RefsChanged(_));
    assert_eq!(count(&app, id, found), 0);
}

#[tokio::test]
async fn checks_that_wait_for_the_start_of_their_project_after_a_restart_can_be_stopped() {
    let (app, id) = checks_wait_after_restart().await;

    let stopped = app.scheduler.stop(&app.project, id).await.unwrap();

    assert_eq!(stopped.state, TaskState::Error);
    let reason = "running the checks was interrupted by the user";
    assert_eq!(stopped.reason, reason);
    assert_eq!(ended(&app, id), []);
}

#[tokio::test]
async fn a_task_whose_settings_cannot_be_read_anymore_ends_instead_of_being_checked() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;
    fs::write(app.home.nook_dir().join("nook.toml"), "[retry").unwrap();

    restart(&mut app).await;

    let ended = app.scheduler.wait(&app.project, id).await.unwrap();
    assert_eq!(ended.state, TaskState::Error);
    assert!(ended.reason.contains("nook.toml"), "{}", ended.reason);
}

/// No step names it, because the check that started it never ended for Nook.
#[tokio::test]
async fn what_interrupted_checks_left_running_goes_with_the_task() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    // The programs of macOS hide their environment, and this one does not.
    let program = std::env::current_exe().unwrap();
    let leaves = format!(
        "[ -s \"$TMPDIR/pid\" ] || NOOK_TEST_PID={} {} \
         '{}' --exact service::scheduler::restarted_checks_tests::runs_until_the_test_is_gone --ignored \
         > '{}' 2>&1 &\n",
        std::process::id(),
        stay_after("setsid run"),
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
    // More time does not make it flaky. The commit above is found, as it is while a task runs.
    let kinds: Vec<_> = details.signals.iter().map(|it| it.kind).collect();
    assert_eq!(kinds, [SignalKind::RefChanged]);
}
