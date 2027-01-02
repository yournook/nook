//! Nothing here waits until a start is due: each test starts what is planned itself. They protect
//! `docs/resume.md#automatic-retries` and `docs/task-model.md#tasks-that-run-again`.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::slice;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_protocol::event::{
    AccountUsed, Event, Retry, SessionReported, StateChanged, TaskCreated, Verdict,
};
use nook_test_support::{
    live_processes_in_group, run_until_stopped, system_path, wait_until, wait_until_exists,
};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{Instant, sleep, timeout};

use super::{
    Again, GoesOn, NextStart, Planned, Runs, after_limit, auto_retry, has_just_ended, leave_out,
    sort_out, until_due_again,
};
use crate::records::config::event::samples::sample_config;
use crate::records::config::{Config, Failure, load_project};
use crate::records::store::fixture::{created, recorded};
use crate::records::task::history::History;
use crate::records::task::samples::task;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::run::account::AccountId;
use crate::run::account::event::AccountTaken;
use crate::run::recovery::recover;
use crate::run::shell::of_task;
use crate::run::terminal::TerminalSize;
use crate::service::scheduler::fixture::{
    App, DEADLINE, HOLD, leaves_alone, until, until_retry_fails,
};
use crate::service::scheduler::old_git::tests::{TOO_OLD, put_old_git};
use crate::service::scheduler::{FOLLOW_INTERVAL, NewTask, Scheduler, Work};
use crate::system::error::{describe, describe_now};
use crate::system::lock::ProjectLock;
use crate::system::supervisor::Supervisor;

mod limit;
mod prompt;
mod refused;
mod with_daemon;

const RETRY: &str = "[retry]\nmax = 2\nwait = \"1h\"\n";

const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";

const NEEDS_FIXED: &str = "[[gate]]\nname = \"test\"\ncommand = \"test -e fixed\"\n";

#[test]
fn a_project_whose_disk_is_away_is_not_asked_for_what_is_to_start() {
    let app = app("true", PASSING);
    drop(app.open_store());
    leaves_alone(&app.nook, &app.project, || {
        assert_eq!(app.scheduler.planned_starts(), Vec::new());
    });
}

fn app(script: &str, rest: &str) -> App {
    let app = App::new(&format!(
        "max_parallel = 1\n[pull_request]\nauto = false\n{rest}\n\
         [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\ntimeout = \"60s\"\n\
         args = [\"-c\", '''{script}''', \"{{prompt}}\"]\n"
    ));
    app.repo.set_user();
    app.repo
        .git(&["config", "extensions.worktreeConfig", "true"]);
    app
}

/// The agent always fails, and task 1 waits for an automatic retry. This is a copy, so another
/// daemon ran the task.
async fn that_failed() -> (App, Task) {
    let app = App::copied(&["that_failed"], async || {
        let app = app("exit 1", &format!("{RETRY}{PASSING}"));
        app.run_to_a_retry().await;
        app
    });
    let app = app.await;
    let failed = app.task(TaskId::new(1).unwrap());
    (app, failed)
}

async fn until_there(path: PathBuf) {
    let waits = spawn_blocking(move || {
        wait_until(Duration::from_secs(60), || {
            path.exists().then_some(()).ok_or("not there")
        });
    });
    waits.await.unwrap();
}

impl App {
    async fn run_one(&self) -> Task {
        let id = self.request().await;
        self.ended(id).await
    }

    /// The same for a home that is copied, where every test would get another end of the run.
    async fn run_to_a_retry(&self) {
        let failed = self.run_one().await;
        assert!(failed.next_start().is_some(), "{}", failed.reason);
    }

    async fn ended(&self, id: TaskId) -> Task {
        let end = self.scheduler.wait(&self.project, id);
        timeout(DEADLINE, end).await.expect("it ends").unwrap()
    }

    fn failed_starts(&self, id: TaskId) -> usize {
        let events = self.open_store().events(id).unwrap();
        let failed = events.iter();
        failed
            .filter(|it| matches!(it.event, Event::StartFailed(_)))
            .count()
    }

    async fn planned(&self) -> Vec<Planned> {
        let scheduler = self.scheduler.clone();
        let planned = spawn_blocking(move || scheduler.planned_starts());
        planned.await.unwrap()
    }

    /// Also tries again like the daemon if a slow machine did not say in time that nothing is left.
    async fn start_as(&self, id: TaskId, planned: NextStart) -> Task {
        if self.scheduler.running().is_some() {
            self.until_over(id).await;
        }
        let end = Instant::now() + DEADLINE;
        loop {
            let (scheduler, project) = (self.scheduler.clone(), self.project.clone());
            let now = SystemTime::now();
            let start = move || scheduler.start_planned(&project, id, planned, now);
            spawn_blocking(start).await.unwrap();
            let task = self.task(id);
            if Instant::now() >= end || !self.was_refused_for_nothing(&task) {
                return task;
            }
        }
    }

    fn was_refused_for_nothing(&self, task: &Task) -> bool {
        let failed = task.start_failed.as_ref().map(ToString::to_string);
        let is_refused = failed.is_some_and(|why| why.ends_with(" may still run"));
        let group = self.open_store().history(task.id).unwrap().process_group;
        task.state == TaskState::Error
            && is_refused
            && group.is_some_and(|group| live_processes_in_group(group.pgid).is_empty())
    }

    fn task(&self, id: TaskId) -> Task {
        self.open_store().task(id).unwrap()
    }

    fn changes(&self, id: TaskId) -> Vec<StateChanged> {
        let events = self.open_store().events(id).unwrap();
        let changes = events.into_iter().filter_map(|event| match event.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        changes.collect()
    }

    fn last_prompt(&self, id: TaskId) -> String {
        let events = self.open_store().events(id).unwrap();
        let mut prompts = events
            .into_iter()
            .rev()
            .filter_map(|event| match event.event {
                Event::AgentPrompted(prompted) => Some(prompted.prompt),
                _ => None,
            });
        prompts.next().unwrap()
    }
}

#[tokio::test]
async fn each_failure_that_the_agent_can_fix_is_retried_and_the_agent_is_told_about_it() {
    let runs = run_until_stopped();
    for (failure, first, told) in [
        (Failure::Check, "true", "## Gates that did not pass"),
        (
            Failure::Agent,
            "exit 3",
            "The last run failed before the work was done.",
        ),
        (Failure::Timeout, &*runs, "The last run ran out of time."),
    ] {
        let script = format!("case \"$0\" in *\"{told}\"*) echo x > fixed;; *) {first};; esac");
        let app = app(&script, &format!("{RETRY}{NEEDS_FIXED}"));
        let settings = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
        if failure == Failure::Timeout {
            let short = settings.replace("timeout = \"60s\"", "timeout = \"1s\"");
            app.repo.write_nook_toml(&short);
            app.repo.commit("less time");
        }
        let failed = app.run_one().await;
        let id = failed.id;
        let planned = failed.next_start().unwrap();
        assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
        if failure == Failure::Timeout {
            app.repo.write_nook_toml(&settings);
            app.repo.commit("more time");
        }

        app.start_as(id, planned).await;
        let retried = app.ended(id).await;

        assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
        assert_eq!((retried.runs, retried.next_start()), (2, None));
        let report = retried.retries.report().unwrap();
        assert_eq!((report.had, report.left), (1, 1), "{failure:?}");
        let prompt = app.last_prompt(id);
        assert!(prompt.contains(told), "{failure:?}: {prompt}");
        assert!(prompt.contains("a prompt"), "{failure:?}: {prompt}");
        let changes = app.changes(id);
        let failures: Vec<_> = changes.iter().filter_map(|it| it.failure).collect();
        assert_eq!(failures, [failure]);
        let by_itself = changes.iter().filter(|it| it.auto_retry);
        let reasons: Vec<_> = by_itself.map(|it| it.reason.as_str()).collect();
        assert_eq!(reasons, ["nook retried the task by itself"]);
    }
}

#[tokio::test]
async fn an_old_git_does_not_keep_a_task_from_its_retry() {
    let script = "case \"$0\" in *\"The last run failed\"*) echo x > fixed;; *) exit 3;; esac";
    let app = app(script, &format!("{RETRY}{NEEDS_FIXED}"));
    let failed = app.run_one().await;
    let bin = app.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    put_old_git(&bin);
    let env = format!("[env]\nPATH = \"{}:/usr/bin:/bin\"\n", bin.display());
    fs::write(app.nook.config_file(), env).unwrap();
    let asked = app
        .scheduler
        .retry(app.project.clone(), failed.id, None, None);
    let refused = asked.await.unwrap_err().to_string();
    assert!(refused.starts_with(TOO_OLD), "{refused}");

    app.start_as(failed.id, failed.next_start().unwrap()).await;

    let retried = app.ended(failed.id).await;
    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
}

#[tokio::test]
async fn a_failure_that_needs_a_person_is_not_retried() {
    let review = "[[gate]]\nname = \"test\"\ncommand = \"false\"\non_fail = \"review\"\n";
    let setup = "[worktree]\nsetup = \"false\"\n";
    let hook = "h=\"$(git rev-parse --git-common-dir)/hooks/pre-commit\"; \
                mkdir -p \"${h%/*}\"; echo true > \"$h\"; chmod +x \"$h\"; echo x > a";
    for (what, script, rest, state) in [
        ("setup", "echo x > a", setup, TaskState::Error),
        (
            "commit",
            "echo x > a; git checkout -q -b another",
            PASSING,
            TaskState::Error,
        ),
        ("Git setting", hook, PASSING, TaskState::Error),
        ("review", "echo x > a", review, TaskState::NeedsReview),
        ("no agent", "exit 0", PASSING, TaskState::NeedsReview),
    ] {
        let app = app(script, &format!("{RETRY}{rest}"));

        let ended = app.run_one().await;

        assert_eq!(ended.state, state, "{what}: {}", ended.reason);
        assert_eq!(ended.next_start(), None, "{what}: {}", ended.reason);
        assert_eq!(app.changes(ended.id).last().unwrap().failure, None);
        let is_stopped = app.open_store().stop().unwrap().is_some();
        assert_eq!(is_stopped, what == "Git setting", "{what}");
    }
}

#[tokio::test]
async fn a_task_that_a_person_stopped_or_rejected_is_not_retried() {
    let script = format!("touch started; {}", run_until_stopped());
    let app = app(&script, &format!("{RETRY}{PASSING}"));
    let id = app.request().await;
    until_there(app.task(id).worktree.join("started")).await;
    let stopped = app.scheduler.stop(&app.project, id).await.unwrap();
    assert_eq!(stopped.state, TaskState::Error);
    assert_eq!(stopped.next_start(), None, "{}", stopped.reason);

    let app = self::app("exit 0", &format!("{RETRY}{PASSING}"));
    let id = app.run_one().await.id;
    let reason = "not like this".to_owned();
    let verdict = Verdict::Rejected { reason };
    let decided = app.scheduler.decide(app.project.clone(), id, None, verdict);
    let (rejected, _) = decided.await.unwrap();
    assert_eq!(rejected.state, TaskState::Failed);
    assert_eq!(rejected.next_start(), None);
}

#[tokio::test]
async fn retries_end_at_the_limit_and_when_the_same_gate_fails_again() {
    let app = app("echo x >> a; exit 1", &format!("{RETRY}{PASSING}"));
    let mut task = app.run_one().await;
    for had in 1..=2 {
        app.start_as(task.id, task.next_start().unwrap()).await;
        task = app.ended(task.id).await;
        assert_eq!(task.retries.report().unwrap().had, had);
    }
    assert_eq!((task.state, task.runs), (TaskState::Error, 3));
    assert_eq!(task.next_start(), None);
    assert_eq!(app.planned().await, []);

    let failing = "[[gate]]\nname = \"lint\"\ncommand = \"date; false\"\n";
    let app = self::app("echo x >> a", &format!("{RETRY}{failing}"));
    let failed = app.run_one().await;
    let start = app.start_as(failed.id, failed.next_start().unwrap());
    until_retry_fails(&app.scheduler, start).await;
    let again = app.ended(failed.id).await;
    let report = again.retries.report().unwrap();
    assert_eq!((report.had, report.left), (1, 1));
    assert_eq!(report.same_gate.as_deref(), Some("lint"));
    assert_eq!((again.state, again.next_start()), (TaskState::Failed, None));
}

#[tokio::test]
async fn nothing_is_retried_without_the_settings() {
    let app = app("exit 1", PASSING);
    let failed = app.run_one().await;
    assert_eq!(failed.state, TaskState::Error);
    assert_eq!((failed.next_start(), failed.retries.report()), (None, None));
    assert_eq!(app.planned().await, []);
}

#[tokio::test]
async fn a_retry_waits_for_a_slot() {
    let go = wait_until_exists("go");
    let script = format!("case \"$0\" in *slow*) touch started; {go};; *) exit 1;; esac");
    let app = app(&script, &format!("{RETRY}{PASSING}"));
    let failed = app.run_one().await;
    let slow = NewTask::new(app.project.clone(), Work::Prompt("slow".to_owned()));
    let slow = app.scheduler.request(slow).await.unwrap();
    until_there(slow.worktree.join("started")).await;

    let waits = app.start_as(failed.id, failed.next_start().unwrap()).await;

    assert_eq!(waits.state, TaskState::Queued);
    let change = app.changes(failed.id).pop().unwrap();
    assert!(change.auto_retry, "{change:?}");
    let says = "nook retried the task by itself, which waits ";
    assert!(change.reason.starts_with(says), "{change:?}");
    fs::write(slow.worktree.join("go"), "").unwrap();
    app.ended(slow.id).await;
    let retried = app.ended(failed.id).await;
    assert_eq!((retried.state, retried.runs), (TaskState::Error, 2));
}

/// Protects `docs/terminal-ui/terminal.md#when-nook-waits-for-it`.
#[tokio::test]
async fn a_planned_start_waits_until_nobody_uses_the_terminal_of_the_task() {
    let (mut app, failed) = that_failed().await;
    let environment = [
        ("PATH", system_path().to_owned()),
        ("HOME", app.home.path().display().to_string()),
        ("SHELL", "/bin/sh".to_owned()),
    ];
    let (supervisor, environment) = (Supervisor::new(), environment.into_iter().collect());
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(supervisor), environment);
    let planned = failed.next_start().unwrap();
    let of = of_task(&app.project, failed.id);
    app.scheduler.open_terminal(of.clone(), None).await.unwrap();
    let size = TerminalSize::DEFAULT;
    let client = app.scheduler.attach_terminal(of.clone(), size).await;

    let waits = app.start_as(failed.id, planned).await;

    assert_eq!(waits.state, TaskState::Error);
    let why = waits.start_failed.unwrap().to_string();
    assert!(why.contains("its terminal is open on a screen"), "{why}");
    client.unwrap().keyboard.send(b"cat\n".to_vec()).await;
    let terminals = &app.scheduler.0.terminals;
    let refused = || {
        terminals
            .ensure_unused(&app.project, failed.id)
            .unwrap_err()
    };
    let says = || describe_now(&refused()).contains("cat runs in its terminal");
    until("it runs", says).await;
    let waits = app.start_as(failed.id, planned).await;
    let why = waits.start_failed.unwrap().to_string();
    assert!(why.contains("a program runs in its terminal"), "{why}");
    assert!(!describe(&refused()).contains("cat "), "for the log");

    let client = app.scheduler.attach_terminal(of.clone(), size).await;
    client.unwrap().keyboard.send(b"\x04".to_vec()).await;
    let is_free = || terminals.ensure_unused(&app.project, failed.id).is_ok();
    until("nobody uses it", is_free).await;
    app.start_as(failed.id, planned).await;
    assert_eq!(app.ended(failed.id).await.runs, 2);
    let was_open = app.scheduler.close_terminal(of).await.unwrap();
    assert!(was_open, "a shell at its prompt is in nobody's way");
}

#[tokio::test]
async fn no_retry_starts_in_a_stopped_project_and_it_comes_after_the_stop() {
    let (app, failed) = that_failed().await;
    let planned = failed.next_start().unwrap();
    let name = || app.project.clone();
    let stop = app.scheduler.stop_project(name(), None, false);
    stop.await.unwrap();

    assert_eq!(app.planned().await, []);
    app.scheduler.start_project(name()).await.unwrap();
    assert_eq!(app.planned().await, [(name(), failed.id, planned)]);

    let stop = app.scheduler.stop_project(name(), None, false);
    stop.await.unwrap();
    let task = app.start_as(failed.id, planned).await;
    assert_eq!(task.state, TaskState::Queued);
    let says = "which waits because the project is stopped";
    assert!(task.reason.ends_with(says), "{}", task.reason);
    app.scheduler.start_project(name()).await.unwrap();
    let retried = app.ended(failed.id).await;
    assert_eq!((retried.state, retried.runs), (TaskState::Error, 2));
}

#[tokio::test]
async fn a_changed_git_setting_keeps_a_failed_agent_from_being_retried() {
    let script = "git config --worktree core.hooksPath hooks; exit 1";
    let app = app(script, &format!("{RETRY}{PASSING}"));

    let failed = app.run_one().await;

    assert_eq!(failed.next_start(), None);
    assert_eq!(app.planned().await, []);
    app.until_over(failed.id).await;
    let events = app.open_store().events(failed.id).unwrap();
    // Where the agent left the branch is known before anybody can see that the task has ended.
    let [.., left, changed, stop] = &events[..] else {
        panic!("{events:?}");
    };
    assert!(matches!(left.event, Event::BranchLeft(_)), "{events:?}");
    assert!(matches!(changed.event, Event::RefsChanged(_)), "{events:?}");
    let Event::StateChanged(stop) = &stop.event else {
        panic!("{events:?}");
    };
    assert_eq!(stop.failure, Some(Failure::Agent));
}

#[tokio::test]
async fn an_agent_is_not_retried_if_nook_cannot_find_out_what_it_changed() {
    let script = "printf '[broken' > \"$(git rev-parse --git-dir)/config.worktree\"; exit 3";
    let app = app(script, &format!("{RETRY}{PASSING}"));

    let failed = app.run_one().await;

    assert_eq!(failed.state, TaskState::Error);
    let says = "the agent exited with code 3; could not find out whether Git settings changed: ";
    assert!(failed.reason.starts_with(says), "{}", failed.reason);
    assert_eq!(failed.next_start(), None);
    app.until_over(failed.id).await;
    assert_eq!(app.task(failed.id).next_start(), None);
    assert_eq!(app.planned().await, []);
}

#[tokio::test]
async fn an_agent_is_not_retried_if_the_daemon_ended_before_it_knew_what_changed() {
    let go = wait_until_exists("go");
    let script = format!("git config --worktree core.hooksPath hooks; touch started; {go}; exit 1");
    let app = app(&script, &format!("{RETRY}{PASSING}"));
    let id = app.request().await;
    let worktree = app.task(id).worktree;
    until_there(worktree.join("started")).await;
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    fs::write(worktree.join("go"), "").unwrap();
    let group = app.open_store().history(id).unwrap().process_group.unwrap();
    let ends = spawn_blocking(move || {
        wait_until(Duration::from_secs(60), || {
            let left = live_processes_in_group(group.pgid);
            left.is_empty().then_some(()).ok_or(left)
        });
    });
    ends.await.unwrap();
    assert_eq!(app.task(id).state, TaskState::Running);

    drop(app.scheduler.close());
    drop(lock);
    recover(&app.nook).await.unwrap();

    let failed = app.task(id);
    assert_eq!(failed.state, TaskState::Error);
    assert_eq!(failed.next_start(), None);
    let run = app.open_store().history(id).unwrap().runs.pop().unwrap();
    let changes = { run.ref_changes.iter() }.flat_map(|changed| &changed.changes);
    let names: Vec<_> = changes.map(|change| change.name.as_str()).collect();
    assert_eq!(names, ["worktree config core.hookspath"]);
}

#[tokio::test]
async fn how_an_agent_failed_is_known_after_the_daemon_stopped_before_it_recorded_that() {
    let go = wait_until_exists("go");
    let script = format!("[ -e go ] && exit 0; touch started; {go}; exit 7");
    let mut app = app(&script, &format!("{RETRY}{PASSING}"));
    let id = app.request().await;
    let worktree = app.task(id).worktree;
    until_there(worktree.join("started")).await;
    // The settings are compared under it, so the run gets no further than that.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    fs::write(worktree.join("go"), "").unwrap();
    let store = app.open_store();
    let is_kept = || store.kept(id).unwrap().ended.is_some();
    until("the end of the agent is kept", is_kept).await;
    assert_eq!(app.task(id).state, TaskState::Running);

    app.scheduler.close().shutdown().await;
    drop(lock);
    recover(&app.nook).await.unwrap();

    let failed = app.task(id);
    assert_eq!(failed.state, TaskState::Error);
    assert_eq!(failed.reason, "the agent exited with code 7");
    let planned = failed.next_start().expect("a retry is planned");

    let environment = [("PATH", system_path())].into_iter().collect();
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    app.start_as(id, planned).await;
    let retried = app.ended(id).await;
    assert_eq!((retried.state, retried.runs), (TaskState::Passed, 2));
    let details = app.scheduler.task_details(&app.project, id).await.unwrap();
    let why = "nook retried the task by itself after: the agent exited with code 7";
    assert_eq!(details.began_again, [why]);
}

#[test]
fn an_agent_that_only_talked_so_far_is_not_retried_without_its_text() {
    let app = App::new("");
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    for (interactive, arg, starts) in [
        (true, "{prompt}", true),
        (true, "chat", false),
        (false, "chat", true),
    ] {
        let mut config = loaded.config.clone();
        config.agents = sample_config().agents;
        config.agents[0].args = vec![arg.to_owned()];
        let first = TaskCreated {
            agent: Some(config.agents[0].name.clone()),
            interactive,
            ..created("nook/1")
        };
        let history = History::read(recorded(vec![Event::TaskCreated(first)]));
        let accounts = app.scheduler.accounts();
        let retry = auto_retry(&task(TaskState::Failed), &history, accounts, &config);
        let why = retry.err().map(|error| error.to_string());
        assert_eq!(why.is_none(), starts, "{interactive} {arg}: {why:?}");
        if let Some(why) = why {
            assert!(why.contains("does not get a prompt when it works alone"));
        }
    }
}

#[test]
fn a_text_that_no_agent_got_is_no_prompt_of_the_retry() {
    let app = App::new(
        "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n",
    );
    let record = app.home.path().join("record.jsonl");
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let asks = Retry {
        prompt: Some("left".to_owned()),
        agent: "fake".to_owned(),
        interactive: false,
        fix: Vec::new(),
    };
    let first = TaskCreated {
        agent: Some("fake".to_owned()),
        ..created("nook/1")
    };
    let history = History::read(recorded(vec![
        Event::TaskCreated(first),
        Event::ConfigRecorded((&loaded).into()),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
        Event::SessionReported(SessionReported {
            session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
            transcript: Some(record),
        }),
        Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed)),
        Event::StateChanged(step(TaskState::Error, Trigger::Resume).with_retry(asks)),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed)),
    ]));
    assert_eq!(history.undelivered.last(), Some("left"));

    let (stopped, accounts) = (task(TaskState::Error), app.scheduler.accounts());
    let retry = auto_retry(&stopped, &history, accounts, &loaded.config).unwrap();

    let Runs::Agent(retry, _, goes_on) = retry.runs else {
        panic!("an agent runs");
    };
    assert_eq!((retry.prompt, goes_on), (None, GoesOn::Yes));
}

/// A retry that began anew would give up the conversation for good.
#[tokio::test]
async fn a_retry_keeps_the_conversation_until_the_accounts_and_the_record_can_be_read_again() {
    let agent = "[[agent]]\nname = \"other\"\nkind = \"claude-code\"\ncommand = \"/bin/sh\"\n\
                 args = [\"{prompt}\"]\n";
    let app = app("exit 1", &format!("{RETRY}{PASSING}{agent}"));
    let record = app.home.path().join("record.jsonl");
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
    let id = AccountId::try_from("0000000a".to_owned()).unwrap();
    fs::create_dir_all(app.nook.account_home(id)).unwrap();
    let file = app.nook.accounts_file();
    let there = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
    let left = format!("{there}unfinished = \"removing\"\n");
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let first = TaskCreated {
        agent: Some("other".to_owned()),
        interactive: true,
        ..created("nook/1")
    };
    let used = AccountUsed {
        id,
        name: "work".parse().unwrap(),
    };
    let history = History::read(recorded(vec![
        Event::TaskCreated(first),
        Event::ConfigRecorded((&loaded).into()),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
        Event::AccountTaken(AccountTaken {
            account: Some(used),
        }),
        Event::SessionReported(SessionReported {
            session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
            transcript: Some(record.clone()),
        }),
        Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed)),
    ]));
    let (stopped, accounts) = (task(TaskState::Error), app.scheduler.accounts());
    let retry = |config: &Config| match auto_retry(&stopped, &history, accounts, config) {
        Ok(Again {
            runs: Runs::Agent(_, _, goes_on),
            ..
        }) => Ok(goes_on),
        Ok(_) => panic!("an agent runs"),
        Err(error) => Err(error.to_string()),
    };

    for (text, why) in [
        ("account = 7", "accounts.toml"),
        (&*left, "whose removal did not come to its end"),
    ] {
        fs::write(&file, text).unwrap();
        let refused = retry(&loaded.config).unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    fs::write(&file, there).unwrap();
    assert_eq!(retry(&loaded.config), Ok(GoesOn::Yes));
    // The conversation is over if the account is gone, or something else decides.
    let mut decided = loaded.config.clone();
    let key = "ANTHROPIC_API_KEY".to_owned();
    decided.env.insert(key, "key".to_owned());
    assert_eq!(retry(&decided), Ok(GoesOn::No));

    fs::remove_file(&record).unwrap();
    // A link to itself is an error for everyone, also for root.
    symlink(&record, &record).unwrap();
    let refused = retry(&loaded.config).unwrap_err();
    assert!(refused.contains("cannot be read"), "{refused}");
    fs::remove_file(&record).unwrap();
    assert_eq!(retry(&loaded.config), Ok(GoesOn::No));
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
    // The retry works alone, so the arguments for a terminal say nothing about it.
    let mut elsewhere = loaded.config.clone();
    for agent in &mut elsewhere.agents {
        agent.args.push("--continue".to_owned());
        agent.interactive_args = Some(Vec::new());
    }
    assert_eq!(retry(&elsewhere), Ok(GoesOn::No));
    fs::write(&file, "").unwrap();
    assert_eq!(retry(&loaded.config), Ok(GoesOn::No));
}

#[tokio::test]
async fn a_problem_of_nook_is_no_reason_of_the_task() {
    let (app, failed) = that_failed().await;
    let scheduler = &app.scheduler;
    let unknown = scheduler.retry("other".parse().unwrap(), failed.id, None, None);
    let unknown = unknown.await.unwrap_err();
    assert!(scheduler.is_not_about_task(&unknown), "{unknown:?}");
    let refused = scheduler.retry(app.project.clone(), failed.id, Some(" ".to_owned()), None);
    let refused = refused.await.unwrap_err();
    assert!(!scheduler.is_not_about_task(&refused), "{refused:?}");

    let other = "other".parse().unwrap();
    fs::create_dir_all(app.nook.database(&other)).unwrap();
    let unreadable = scheduler.open_store(&other).err().unwrap();
    assert!(scheduler.is_not_about_task(&unreadable), "{unreadable:?}");
}

#[tokio::test]
async fn a_retry_that_cannot_start_says_why_and_starts_once_it_can() {
    let (app, failed) = that_failed().await;
    let (id, planned) = (failed.id, failed.next_start().unwrap());
    app.until_over(id).await;
    let settings = app.home.nook_dir().join("nook.toml");
    let before = fs::read(&settings).ok();
    let moved = failed.worktree.with_extension("moved");

    fs::write(&settings, "[retry").unwrap();
    for _ in 0..2 {
        let task = app.start_as(id, planned).await;
        assert_eq!((task.state, task.runs), (TaskState::Error, 1));
        let why = task.start_failed.as_ref().unwrap().to_string();
        assert!(why.starts_with("no retry yet: "), "{why}");
        assert!(why.contains("nook.toml"), "{why}");
        assert_eq!(task.next_start(), None, "it needs the user");
        assert_eq!(app.failed_starts(id), 1);
    }
    match before {
        Some(before) => fs::write(&settings, before).unwrap(),
        None => fs::remove_file(&settings).unwrap(),
    }
    fs::rename(&failed.worktree, &moved).unwrap();
    let task = app.start_as(id, planned).await;
    let why = task.start_failed.as_ref().unwrap().to_string();
    assert!(why.starts_with("no retry yet: the worktree "), "{why}");
    assert_eq!(app.failed_starts(id), 2);
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);

    fs::rename(&moved, &failed.worktree).unwrap();
    app.start_as(id, planned).await;
    let retried = app.ended(id).await;
    assert_eq!((retried.runs, retried.start_failed), (2, None));
}

/// A person who works in the worktree would see an agent change their files.
#[tokio::test]
async fn no_agent_starts_by_itself_while_somebody_uses_the_terminal_of_the_task() {
    let (app, failed) = that_failed().await;
    let (id, planned) = (failed.id, failed.next_start().unwrap());
    app.until_over(id).await;
    let of = of_task(&app.project, id);
    app.scheduler.open_terminal(of.clone(), None).await.unwrap();
    let client = app
        .scheduler
        .attach_terminal(of.clone(), TerminalSize::DEFAULT)
        .await;

    let waits = app.start_as(id, planned).await;

    assert_eq!((waits.state, waits.runs), (TaskState::Error, 1));
    let why = waits.start_failed.as_ref().unwrap().to_string();
    assert!(why.contains("its terminal is open on a screen"), "{why}");
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
    drop(client);
    app.start_as(id, planned).await;
    assert_eq!(app.ended(id).await.runs, 2);
    assert!(app.scheduler.close_terminal(of).await.unwrap());
}

#[tokio::test]
async fn a_plan_that_is_not_the_one_of_the_task_anymore_does_nothing() {
    let (app, failed) = that_failed().await;
    let planned = failed.next_start().unwrap();
    let retry = app
        .scheduler
        .retry(app.project.clone(), failed.id, None, None);
    retry.await.unwrap();
    let retried = app.ended(failed.id).await;
    assert_ne!(retried.next_start(), Some(planned));

    assert_eq!(app.start_as(failed.id, planned).await, retried);
}

#[tokio::test]
async fn a_daemon_that_stops_records_nothing_about_the_retry() {
    let (app, failed) = that_failed().await;
    app.until_over(failed.id).await;
    drop(app.scheduler.close());

    let task = app.start_as(failed.id, failed.next_start().unwrap()).await;

    assert_eq!(task, failed);
}

#[test]
fn what_is_due_starts_and_the_next_look_is_when_another_one_is() {
    let now = SystemTime::now();
    let at = |at| {
        let why = crate::records::next_start::StartReason::AutoRetry;
        let id: TaskId = "1".parse().unwrap();
        ("app".parse().unwrap(), id, NextStart { at, why })
    };
    let second = Duration::from_secs(1);
    let (over, exact) = (at(now - second), at(now));
    let (soon, later) = (at(now + second), at(now + 2 * second));

    let sorted = sort_out(vec![later, over.clone(), soon, exact.clone()], now);
    assert_eq!(sorted, (vec![over, exact], second));
    let far = at(now + 2 * FOLLOW_INTERVAL);
    assert_eq!(sort_out(vec![far], now), (Vec::new(), FOLLOW_INTERVAL));
}

/// The paused time goes on only once nothing else is left to do.
#[tokio::test(start_paused = true)]
async fn what_was_due_during_its_start_is_looked_at_again_and_nothing_else_is() {
    let planned = |id: &str| -> Planned {
        let why = crate::records::next_start::StartReason::AutoRetry;
        let at = SystemTime::UNIX_EPOCH;
        (
            "app".parse().unwrap(),
            id.parse().unwrap(),
            NextStart { at, why },
        )
    };
    let (one, other) = (planned("1"), planned("2"));
    let mut starting = HashMap::new();
    let mut starts = JoinSet::new();
    let look = |starting: &mut HashMap<_, _>, found: &[&Planned]| {
        let mut due: Vec<_> = found.iter().map(|start| (*start).clone()).collect();
        leave_out(starting, &mut due);
        due
    };
    let second = Duration::from_secs(1);

    assert_eq!(look(&mut starting, &[&one]), slice::from_ref(&one));
    let begun = vec![one.clone()];
    starts.spawn(async { begun });
    let again = until_due_again(&mut starting, &mut starts);
    assert!(timeout(second, again).await.is_err());
    assert_eq!(starting, HashMap::new());

    assert_eq!(
        look(&mut starting, &[&one, &other]),
        [one.clone(), other.clone()]
    );
    assert_eq!(look(&mut starting, &[&other]), []);
    let (first, second_one) = (vec![one.clone()], vec![other]);
    starts.spawn(async { first });
    starts.spawn(async move {
        sleep(second).await;
        second_one
    });
    let since = Instant::now();
    let again = until_due_again(&mut starting, &mut starts);
    timeout(DEADLINE, again).await.expect("one was left out");
    assert_eq!(since.elapsed(), second);
    assert_eq!(starting, HashMap::new());
}

#[test]
fn a_run_that_has_just_ended_is_no_reason_of_the_task() {
    let mut task = task(TaskState::Error);
    let now = SystemTime::now();
    let moment = Duration::from_millis(1);
    for (since, just_ended) in [
        (now, true),
        (now - FOLLOW_INTERVAL + moment, true),
        (now - FOLLOW_INTERVAL, false),
        (now + moment, false),
    ] {
        task.state_since = since;
        assert_eq!(has_just_ended(&task, now), just_ended);
    }
}

#[tokio::test]
async fn a_person_who_interrupts_a_task_that_will_be_retried_is_told_so() {
    for (rest, is_retried) in [(RETRY, true), ("", false)] {
        let app = app("exit 1", &format!("{rest}{PASSING}"));
        let failed = app.run_one().await;
        app.until_over(failed.id).await;
        assert_eq!(failed.next_start().is_some(), is_retried);
        let events = app.open_store().events(failed.id).unwrap();

        let answer = app
            .scheduler
            .interrupt(app.project.clone(), failed.id)
            .await;

        let told = answer.err().map(|error| error.to_string());
        let says = "task 1 is error already, and nook will retry it by itself; \
                    `nook task stop 1` stops it once it runs again";
        assert_eq!(told.as_deref(), is_retried.then_some(says));
        assert_eq!(app.open_store().events(failed.id).unwrap(), events);
    }
}
