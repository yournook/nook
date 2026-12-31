use std::fs;
use std::time::Duration;

use nook_protocol::event::{Event, Unused};
use nook_test_support::{TempHome, run_until_stopped, wait_until_exists, write_executable};
use tokio::time::{advance, pause, resume};

use crate::Error;
use crate::records::task::{TaskId, TaskState};
use crate::service::scheduler::fixture::{App, DO_NOTHING, until};
use crate::service::scheduler::restarted_checks_tests::restart;
use crate::system::lock::ProjectLock;

#[tokio::test]
async fn a_person_who_stops_a_task_does_not_wait_for_other_work_in_the_project() {
    // Codex often says nothing, so Nook looks what it changed before it records the end.
    let codex = "kind = \"codex\"\n";
    for (kind, change, is_locked, unused) in [
        ("", "", true, None),
        (codex, "", false, Some(Unused::DidNothing)),
        (codex, "echo x > code", false, None),
        // Nobody could look, so the next agent gets the text again.
        (codex, "echo x > code", true, Some(Unused::DidNothing)),
    ] {
        let home = TempHome::new();
        let (agent, started) = (home.path().join("agent"), home.path().join("started"));
        let runs = run_until_stopped();
        let script = format!("#!/bin/sh\n{change}\ntouch {started:?}\nexec {runs}\n");
        write_executable(&agent, &script);
        let app = App::in_home(
            home,
            &format!(
                "[[agent]]\nname = \"fake\"\n{kind}command = {agent:?}\n\
                 args = [\"exec\", \"{{prompt}}\"]\n"
            ),
        );
        let id = app.request().await;
        until("the agent has started", || started.exists()).await;
        let lock = app.nook.project_lock(&app.project);
        let lock = is_locked.then(|| ProjectLock::acquire(&lock).unwrap());

        let stopped = app.stop(id).await;

        assert_eq!(stopped.state, TaskState::Error, "{}", stopped.reason);
        drop(lock);
        app.until_over(id).await;
        let events = app.open_store().events(id).unwrap();
        let last = events
            .iter()
            .rev()
            .find_map(|recorded| match &recorded.event {
                Event::StateChanged(change) => Some(change),
                _ => None,
            });
        assert_eq!(last.unwrap().unused, unused, "{kind}{change} {is_locked}");
    }
}

#[tokio::test]
async fn what_an_agent_changed_is_found_also_if_something_else_worked_in_the_project() {
    let home = TempHome::new();
    let agent = home.path().join("agent");
    let [started, go, done] = ["started", "go", "done"].map(|name| home.path().join(name));
    let waits = wait_until_exists(&format!("{go:?}"));
    let script =
        format!("#!/bin/sh\necho x > code\ntouch {started:?}\n{waits}\ntouch {done:?}\nexit 1\n");
    write_executable(&agent, &script);
    let app = App::in_home(
        home,
        &format!(
            "[[agent]]\nname = \"fake\"\nkind = \"codex\"\ncommand = {agent:?}\n\
             args = [\"exec\", \"{{prompt}}\"]\n"
        ),
    );
    let id = app.request().await;
    until("the agent has started", || started.exists()).await;
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    std::fs::write(&go, "").unwrap();
    until("the agent has ended", || done.exists()).await;
    drop(lock);

    app.until_over(id).await;

    let events = app.open_store().events(id).unwrap();
    let ends = events.iter().filter_map(|recorded| match &recorded.event {
        Event::StateChanged(change) if change.from == TaskState::Running => Some(change),
        _ => None,
    });
    let ends: Vec<_> = ends.map(|end| (end.to, end.unused)).collect();
    assert_eq!(ends, [(TaskState::Error, None)]);
}

#[tokio::test]
async fn a_task_that_has_just_ended_is_not_stopped_while_its_controls_are_there() {
    let app = App::new(&DO_NOTHING.replacen("\"true\"", "\"false\"", 1));
    let (scheduler, project) = (&app.scheduler, &app.project);
    let store = app.open_store();
    let id = app.request().await;
    app.end(id).await;
    let interruption = app.hang(id);
    let events = store.events(id).unwrap();

    let stopped = scheduler.stop(project, id).await;

    assert_eq!(
        stopped.unwrap_err().to_string(),
        format!("task {id} is error; only a preparing, running, or verifying task can be stopped")
    );
    assert!(!interruption.is_requested());
    assert_eq!(store.events(id).unwrap(), events);
}

/// The start of a run can be a conflict, so the task waits again before that run lets go.
#[tokio::test]
async fn a_waiting_task_is_cancelled_also_while_its_last_run_lets_go() {
    let app = App::new(DO_NOTHING);
    let name = || app.project.clone();
    let stop = app.scheduler.stop_project(name(), None, false);
    stop.await.unwrap();
    let id = app.request().await;
    let interruption = app.hang(id);

    app.scheduler.interrupt(name(), id).await.unwrap();

    let cancelled = app.open_store().task(id).unwrap();
    assert_eq!(cancelled.state, TaskState::Cleaned, "{}", cancelled.reason);
    assert!(!interruption.is_requested());
}

/// A task whose worktree is being made, while a filter hangs, such as Git LFS that waits for a
/// server. It hangs only once.
async fn with_a_filter_that_hangs(app: &App) -> TaskId {
    let [hangs, hung, filter] = ["hangs", "hung", "filter"].map(|name| app.home.path().join(name));
    let stays = run_until_stopped();
    let script = format!("#!/bin/sh\nmv {hangs:?} {hung:?} && exec {stays}\ncat\n");
    write_executable(&filter, &script);
    app.repo.write(".gitattributes", "code filter=slow\n");
    app.repo.write("code", "x\n").commit("a filter");
    let smudge = ["config", "filter.slow.smudge", filter.to_str().unwrap()];
    app.repo.git(&smudge);
    fs::write(&hangs, "").unwrap();
    let id = app.request().await;
    until("the filter hangs", || hung.exists()).await;
    id
}

#[tokio::test]
async fn a_filter_that_hangs_while_a_worktree_is_made_holds_up_only_its_own_task() {
    let app = App::new(DO_NOTHING);
    let earlier = app.run("one").await;
    let id = with_a_filter_that_hangs(&app).await;

    let other = app.run("another").await;
    let dropped = app
        .scheduler
        .drop_task(app.project.clone(), earlier.id, None);
    dropped.await.unwrap();
    assert!(other.worktree.join("code").exists(), "{}", other.reason);

    let stopped = app.stop(id).await;
    app.until_over(id).await;
    assert_eq!(stopped.state, TaskState::Error);
    assert!(stopped.reason.contains("interrupted"), "{}", stopped.reason);
    assert!(!stopped.worktree.exists());
    let branch = ["for-each-ref", &format!("refs/heads/{}", stopped.branch)];
    assert_eq!(app.repo.git(&branch), "");
    let retried = app.scheduler.retry(app.project.clone(), id, None, None);
    retried.await.unwrap();
    assert!(app.end(id).await.worktree.join("code").exists());
}

/// No Git can remove it then, so that is left to the next run.
#[tokio::test]
async fn a_worktree_that_is_being_made_when_the_daemon_stops_is_no_failure_of_git() {
    let mut app = App::new(DO_NOTHING);
    let id = with_a_filter_that_hangs(&app).await;

    app.scheduler.supervisor().shutdown().await.unwrap();

    let stopped = app.end(id).await;
    let says = Error::daemon_stopping().to_string();
    assert_eq!((stopped.state, stopped.reason), (TaskState::Error, says));
    restart(&mut app).await;
    let retried = app.scheduler.retry(app.project.clone(), id, None, None);
    retried.await.unwrap();
    assert!(app.end(id).await.worktree.join("code").exists());
}

/// nook cannot do the rest of a worktree, but one in which only a hook failed has everything.
#[tokio::test]
async fn a_worktree_stays_after_a_hook_that_fails_and_not_after_a_filter_that_fails() {
    let app = App::new(DO_NOTHING);
    app.repo.write(".gitattributes", "code filter=strict\n");
    app.repo.write("code", "x\n").commit("a filter");
    let filter = |key: &str, value: &str| {
        let key = format!("filter.strict.{key}");
        app.repo.git(&["config", &key, value]);
    };
    filter("required", "true");
    filter("clean", "cat");
    filter("smudge", "false");
    let hooks = app.repo.path().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let fails = "#!/bin/sh\necho 'the hook fails' >&2\nexit 1\n";
    write_executable(&hooks.join("post-checkout"), fails);
    let again = async |id| {
        let retried = app.scheduler.retry(app.project.clone(), id, None, None);
        retried.await.unwrap();
        app.end(id).await
    };

    let task = app.run("a prompt").await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let says = "smudge filter strict failed";
    assert!(task.reason.contains(says), "{}", task.reason);
    assert!(!task.worktree.exists());
    let branch = ["for-each-ref", &format!("refs/heads/{}", task.branch)];
    assert_eq!(app.repo.git(&branch), "");

    filter("smudge", "cat");
    let task = again(task.id).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("the hook fails"), "{}", task.reason);
    let code = fs::read_to_string(task.worktree.join("code")).unwrap();
    assert_eq!(code, "x\n");

    // It changes nothing.
    let task = again(task.id).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
}

/// Until there is a branch, no other task can change the repository.
#[tokio::test]
async fn a_hook_that_hangs_before_there_is_a_branch_is_stopped_after_a_minute() {
    let app = App::new(DO_NOTHING);
    let [hangs, hung] = ["hangs", "hung"].map(|name| app.home.path().join(name));
    let hooks = app.repo.path().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let script = format!(
        "#!/bin/sh\ntest \"$1\" = prepared && grep -q refs/heads/nook/ && mv {hangs:?} {hung:?} \
         && exec {}\nexit 0\n",
        run_until_stopped()
    );
    write_executable(&hooks.join("reference-transaction"), &script);
    fs::write(&hangs, "").unwrap();
    let id = app.request().await;
    until("the hook hangs", || hung.exists()).await;

    pause();
    advance(Duration::from_secs(61)).await;
    resume();

    let task = app.end(id).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let says = "Git did not make the worktree in 1m, so nook stopped it";
    assert!(task.reason.contains(says), "{}", task.reason);
    // There is no branch that a person would have to delete.
    assert!(!task.reason.contains("still there"), "{}", task.reason);
}
