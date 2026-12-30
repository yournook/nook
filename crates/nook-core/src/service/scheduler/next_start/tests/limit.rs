//! Tests of the resume after a limit of the plan, see [`crate::records::limit_wait`]. The agent
//! really runs: it says which file has its conversation, and does what the test tells it to once it
//! is there. They protect `docs/terminal-ui/usage.md#a-task-that-waits-for-its-limit`.

use std::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::time::UNIX_EPOCH;

use nook_protocol::event::ProcessGroupStarted;
use nook_test_support::{TempHome, TestRepo, kill_process_group, test_is_there, write_executable};
use tokio::time::{Instant, timeout};

use super::*;
use crate::records::limit_wait::{LimitStep, NoResume};
use crate::records::next_start::StartReason;
use crate::records::prompt::NewPrompt;
use crate::records::queue::Priority;
use crate::records::store::EventStore;
use crate::run::operation::{Message, Said};
use crate::run::recovery::event::Leader;
use crate::service::scheduler::fixture::DEADLINE;

mod let_go;

/// One slot, and an agent that Nook can ask about its conversation.
const ONE_SLOT: &str = "max_parallel = 1\n[pull_request]\nauto = false\n";

/// Stops with an exit code, as an agent does at a limit.
const STOPS: &str = "exit 1";

/// Does the work.
const WORKS: &str = "echo x > code; exit 0";

fn hours(hours: u64) -> Duration {
    Duration::from_hours(hours)
}

/// Now, in whole seconds, as an agent says it.
fn this_second() -> SystemTime {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    UNIX_EPOCH + Duration::from_secs(since.as_secs())
}

/// When Nook resumes a task whose limit is over at `end`.
fn a_minute_after(end: SystemTime) -> NextStart {
    NextStart {
        at: end + Duration::from_mins(1),
        why: StartReason::LimitOver,
    }
}

fn settings(home: &TempHome, rest: &str) -> String {
    let agent = home.path().join("agent");
    format!(
        "{ONE_SLOT}{rest}\n[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ntimeout = \"60s\"\n\
         command = {agent:?}\nargs = [\"{{prompt}}\"]\ninteractive_args = [\"{{prompt}}\"]\n"
    )
}

/// A project whose agent waits in each run for what [`App::go`] tells it, with `rest` in the
/// settings. The runs of all tasks are counted from 1.
fn limited(rest: &str) -> App {
    limited_in(TempHome::new(), rest)
}

/// Like [`limited`], and the setup of each worktree is what [`App::set_up_with`] says.
fn limited_with_setup() -> App {
    let home = TempHome::new();
    let setup = home.path().join("setup");
    fs::write(&setup, "").unwrap();
    let setup = format!("[worktree]\nsetup = \"sh '{}'\"\n", setup.display());
    limited_in(home, &format!("{RETRY}{setup}{PASSING}"))
}

fn limited_in(home: TempHome, rest: &str) -> App {
    let runs = home.path().join("runs");
    fs::create_dir(&runs).unwrap();
    let dir = runs.to_str().unwrap();
    let (waits, test_is_there) = (wait_until_exists("\"$run/go\""), test_is_there());
    let script = format!(
        "#!/bin/sh\nn=1\nwhile ! mkdir '{dir}'/$n 2>/dev/null; do {test_is_there} || exit 1; \
         n=$((n+1)); done\n\
         run='{dir}'/$n\nprintf '%s\\n' \"$@\" > \"$run/args\"\n\
         printf %s \"$NOOK_HOOK_SECRET\" > \"$run/new\"\nmv \"$run/new\" \"$run/secret\"\n\
         {waits}\n. \"$run/go\"\n"
    );
    write_executable(&home.path().join("agent"), &script);
    let toml = settings(&home, rest);
    let app = App::in_home(home, &toml);
    prepared(&app.repo);
    app
}

/// So that a worktree can have settings of its own, as in a project that Nook prepared.
fn prepared(repo: &TestRepo) {
    repo.git(&["config", "extensions.worktreeConfig", "true"]);
}

impl App {
    fn run_dir(&self, run: u32) -> PathBuf {
        self.home.path().join("runs").join(run.to_string())
    }

    /// Waits until the agent of the run `run` has started.
    async fn until_begun(&self, run: u32) {
        until_there(self.run_dir(run).join("secret")).await;
    }

    /// The file with the conversation of the task whose agent has the run `run` first.
    fn record_of(&self, run: u32) -> PathBuf {
        self.home.path().join(format!("record-{run}.jsonl"))
    }

    /// The agent of the run `run` says that its conversation is in `record`.
    fn talk_in(&self, run: u32, record: &Path) {
        let secret = fs::read_to_string(self.run_dir(run).join("secret")).unwrap();
        let message = Message {
            session: Some("0a218508-f669-482b-ad25-ea58910aeb76".to_owned()),
            transcript: Some(record.to_owned()),
            said: Said::Started,
        };
        self.scheduler.hooks().hear(&secret, message).unwrap();
    }

    /// Lets the agent of the run `run` go on with `script`.
    fn go(&self, run: u32, script: &str) {
        let dir = self.run_dir(run);
        fs::write(dir.join("script"), script).unwrap();
        fs::rename(dir.join("script"), dir.join("go")).unwrap();
    }

    /// The agent of the run `run` does its task, in the conversation of the task whose agent has
    /// the run `first` first.
    async fn work(&self, run: u32, first: u32) {
        self.until_begun(run).await;
        let record = self.record_of(first);
        let mut file = { File::options().create(true).append(true).open(&record) }.unwrap();
        writeln!(file, "{{\"type\":\"user\"}}").unwrap();
        self.talk_in(run, &record);
        self.go(run, WORKS);
    }

    /// The agent of the run `run` reaches a limit in the conversation `record`, which is over at
    /// `end`, and then does `script`.
    async fn reach_limit(&self, run: u32, record: &Path, end: Option<SystemTime>, script: &str) {
        self.until_begun(run).await;
        let mut info = serde_json::json!({ "status": "rejected", "rateLimitType": "five_hour" });
        if let Some(end) = end {
            let end = end.duration_since(UNIX_EPOCH).unwrap().as_secs();
            info["resetsAt"] = end.into();
        }
        let line = serde_json::json!({
            "type": "assistant",
            "isApiErrorMessage": true,
            "error": "rate_limit",
            "apiError": "usage_limit_reached",
            "apiErrorParams": { "rate_limit_info": info },
            "message": { "content": [] },
        });
        let mut file = { File::options().create(true).append(true).open(record) }.unwrap();
        write!(file, "{{\"type\":\"user\"}}\n{line}\n").unwrap();
        self.talk_in(run, record);
        self.go(run, script);
    }

    /// Runs a new task whose agent has the run `run` and stops at a limit that is over at `end`.
    async fn stopped_at(&self, run: u32, end: Option<SystemTime>) -> Task {
        let id = self.request().await;
        let record = self.record_of(run);
        self.reach_limit(run, &record, end, STOPS).await;
        self.end(id).await
    }

    /// The next run of the task `id` does `script` as its setup, as after a cleanup of its worktree.
    fn set_up_with(&self, id: TaskId, script: &str) {
        fs::write(self.home.path().join("setup"), script).unwrap();
        fs::write(self.nook.setup_again(&self.project, id), "").unwrap();
    }

    /// Nook resumes the task `id` after its limit, and its setup runs until it is stopped.
    async fn until_set_up(&self, id: TaskId) {
        let began = self.home.path().join("began");
        let runs = run_until_stopped();
        self.set_up_with(id, &format!("touch '{}'; {runs}", began.display()));
        let planned = self.task(id).next_start().unwrap();
        self.start_as(id, planned).await;
        until_there(began).await;
        assert_eq!(self.task(id).state, TaskState::Preparing);
    }

    /// The daemon is gone, and another one starts.
    async fn restart(&mut self) {
        drop(self.scheduler.close());
        recover(&self.nook).await.unwrap();
        let environment = [("PATH", system_path())].into_iter().collect();
        let supervisor = Arc::new(Supervisor::new());
        self.scheduler = Scheduler::new(self.nook.clone(), supervisor, environment);
    }

    fn args(&self, run: u32) -> String {
        fs::read_to_string(self.run_dir(run).join("args")).unwrap()
    }

    async fn began_again(&self, id: TaskId) -> Vec<String> {
        let details = self.scheduler.task_details(&self.project, id).await;
        details.unwrap().began_again
    }

    async fn stop_all(&self) {
        let stop = self
            .scheduler
            .stop_project(self.project.clone(), None, false);
        stop.await.unwrap();
    }

    async fn start_all(&self) {
        let start = self.scheduler.start_project(self.project.clone());
        start.await.unwrap();
    }
}

#[tokio::test]
async fn a_task_is_resumed_once_its_limit_is_over_also_after_the_machine_slept() {
    for sleeps in [false, true] {
        let app = limited(PASSING);
        let begin = this_second();
        let end = begin + hours(2);
        let stopped = app.stopped_at(1, Some(end)).await;
        let id = stopped.id;
        assert_eq!(stopped.state, TaskState::Error, "{}", stopped.reason);
        assert_eq!(stopped.next_start(), Some(a_minute_after(end)));

        // Now only the clock below says how late it is, and it stands still while something works.
        tokio::time::pause();
        let paused = Instant::now();
        let due = end + Duration::from_mins(1);
        let fell_asleep = Duration::from_mins(10);
        let (early_looks, first_due) = (Cell::new(0), Cell::new(None));
        let is_due = tokio::sync::Notify::new();
        let clock = || {
            let awake = paused.elapsed();
            let is_after = sleeps && awake >= fell_asleep;
            let now = begin + awake + if is_after { hours(8) } else { Duration::ZERO };
            if now < due {
                assert_eq!(app.task(id).runs, 1, "it started too early");
                early_looks.set(early_looks.get() + 1);
            } else if first_due.get().is_none() {
                first_due.set(Some((now, awake)));
                // From here on the agent works, which takes real time.
                tokio::time::resume();
                is_due.notify_one();
            }
            now
        };
        let works = async {
            // What waits on another thread before that would keep the paused time from going on.
            is_due.notified().await;
            app.work(2, 1).await;
            app.ended(id).await
        };
        let resumed = tokio::select! {
            () = app.scheduler.clone().start_planned_tasks(clock) => unreachable!(),
            resumed = works => resumed,
        };

        let (now, awake) = first_due.get().unwrap();
        if sleeps {
            // The first look after it woke, which is never long after.
            assert!(awake <= fell_asleep + FOLLOW_INTERVAL, "{awake:?}");
        } else {
            let late = now.duration_since(due).unwrap();
            assert!(late < Duration::from_secs(1), "{late:?}");
        }
        assert!(early_looks.get() >= 10, "{}", early_looks.get());
        assert_eq!(resumed.state, TaskState::Passed, "{}", resumed.reason);
        assert_eq!((resumed.runs, resumed.next_start()), (2, None));
    }
}

#[tokio::test]
async fn a_resume_after_a_limit_goes_on_in_the_conversation_and_is_no_automatic_retry() {
    let app = limited(&format!("{RETRY}{PASSING}"));
    let end = this_second() + hours(2);
    let stopped = app.stopped_at(1, Some(end)).await;
    let id = stopped.id;
    let planned = stopped.next_start().unwrap();
    assert_eq!(planned, a_minute_after(end));
    assert_eq!(stopped.retries.report().unwrap().left, 2);

    app.start_as(id, planned).await;
    app.work(2, 1).await;
    let resumed = app.ended(id).await;

    assert_eq!(resumed.state, TaskState::Passed, "{}", resumed.reason);
    let report = resumed.retries.report().unwrap();
    assert_eq!((report.had, report.left), (0, 2));
    assert!(app.args(2).contains("0a218508-f669-482b-ad25-ea58910aeb76"));
    let told = app.last_prompt(id);
    assert!(told.contains("had stopped at a usage limit"), "{told}");
    // It remembers what it was asked.
    assert!(!told.contains("a prompt"), "{told}");
    let changes = app.changes(id);
    let again = changes.iter().find(|change| change.starts_run()).unwrap();
    assert_eq!(
        again.reason,
        "nook resumed the task by itself after the usage limit"
    );
    assert_eq!(again.limit_step, Some(LimitStep::Over));
    assert!(again.resumes && !again.auto_retry, "{again:?}");
    let why = "nook resumed the task by itself after: usage limit";
    assert_eq!(app.began_again(id).await, [why]);
}

#[tokio::test]
async fn a_task_whose_limit_has_no_known_end_waits_for_a_person() {
    let app = limited(&format!("{RETRY}{PASSING}"));

    let stopped = app.stopped_at(1, None).await;

    let id = stopped.id;
    assert_eq!(stopped.reason, "usage limit");
    assert_eq!(stopped.no_resume(), Some(NoResume::TimeUnknown));
    assert_eq!(stopped.next_start(), None);
    assert_eq!(app.planned().await, []);
    // They can resume it at any time.
    let resumed = app
        .scheduler
        .resume(app.project.clone(), id, None, false)
        .await;
    resumed.unwrap();
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn an_agent_that_stops_at_the_limit_again_waits_only_for_a_later_end() {
    let app = limited(PASSING);
    let end = this_second() + hours(2);
    let mut task = app.stopped_at(1, Some(end)).await;
    let (id, record) = (task.id, app.record_of(1));
    for (run, next, planned) in [
        (2, end + hours(5), Some(a_minute_after(end + hours(5)))),
        (3, end + hours(5), None),
    ] {
        app.start_as(id, task.next_start().unwrap()).await;
        app.reach_limit(run, &record, Some(next), STOPS).await;
        task = app.end(id).await;
        assert_eq!((task.runs, task.next_start()), (run, planned));
    }
    assert_eq!(task.no_resume(), Some(NoResume::SameLimit));
    assert_eq!(app.planned().await, []);
}

/// As after a sleep between the stop of the agent and the record of it.
#[tokio::test]
async fn a_later_limit_that_is_over_when_it_is_recorded_is_due_at_once() {
    let app = limited(PASSING);
    let first = this_second() - hours(6);
    let stopped = app.stopped_at(1, Some(first)).await;
    let (id, record) = (stopped.id, app.record_of(1));
    app.start_as(id, stopped.next_start().unwrap()).await;
    let later = first + hours(5);
    app.reach_limit(2, &record, Some(later), STOPS).await;

    let again = app.end(id).await;

    let planned = a_minute_after(later);
    assert_eq!((again.runs, again.no_resume()), (2, None));
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
    app.start_as(id, planned).await;
    app.work(3, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

/// The most urgent one is first, then the one whose limit was over first, and then the older one.
#[tokio::test]
async fn tasks_whose_limits_are_over_start_by_priority_and_only_in_free_slots() {
    let app = limited(PASSING);
    let end = this_second() - hours(2);
    let minute = Duration::from_mins(1);
    let mut ids = Vec::new();
    for (run, priority, end) in [
        (1, Priority::Normal, end + minute),
        (2, Priority::Normal, end),
        (3, Priority::Normal, end),
        (4, Priority::Urgent, end + 2 * minute),
    ] {
        let mut new = app.new_task();
        new.priority = priority;
        ids.push(app.scheduler.request(new).await.unwrap().id);
        let record = app.record_of(run);
        app.reach_limit(run, &record, Some(end), STOPS).await;
        app.end(ids[ids.len() - 1]).await;
    }
    let order = [ids[3], ids[1], ids[2], ids[0]];
    let planned = app.planned().await;
    let found: Vec<_> = planned.iter().map(|(_, id, _)| *id).collect();
    assert_eq!(found, order);

    let starts = app.scheduler.clone();
    let tried = starts.start_in_order(planned.clone(), SystemTime::now());
    let tried = tried.await;

    assert_eq!(tried, planned);
    for ((run, first), id) in (5..).zip([4, 2, 3, 1]).zip(order) {
        app.until_begun(run).await;
        let states: Vec<_> = order.iter().map(|id| app.task(*id).state).collect();
        let running = states.iter().filter(|state| **state == TaskState::Running);
        assert_eq!(running.count(), 1, "{states:?}");
        assert_eq!(app.task(id).state, TaskState::Running, "{states:?}");
        app.work(run, first).await;
        assert_eq!(app.end(id).await.state, TaskState::Passed);
    }
}

#[tokio::test]
async fn a_changed_git_setting_keeps_the_task_from_being_resumed() {
    let app = limited(PASSING);
    let id = app.request().await;
    let script = "git config --worktree core.hooksPath hooks; exit 1";
    let end = Some(this_second() + hours(2));
    app.reach_limit(1, &app.record_of(1), end, script).await;

    let stopped = app.end(id).await;

    assert_eq!(stopped.next_start(), None);
    assert_eq!(stopped.no_resume(), Some(NoResume::SettingsChanged));
    assert_eq!(app.planned().await, []);
    // There was no moment in which a resume was planned, and the change is recorded once.
    app.until_over(id).await;
    let events = app.open_store().events(id).unwrap();
    // Where the agent left the branch is known before anybody can see that the task has ended.
    let [.., left, changed, stop] = &events[..] else {
        panic!("{events:?}");
    };
    assert!(matches!(left.event, Event::BranchLeft(_)), "{events:?}");
    assert!(matches!(changed.event, Event::RefsChanged(_)), "{events:?}");
    assert!(matches!(stop.event, Event::StateChanged(_)), "{events:?}");
    let refs =
        |it: &&nook_protocol::event::RecordedEvent| matches!(it.event, Event::RefsChanged(_));
    assert_eq!(events.iter().filter(refs).count(), 1, "{events:?}");
}

#[tokio::test]
async fn a_task_is_not_resumed_if_nook_cannot_find_out_what_its_agent_changed() {
    let app = limited(PASSING);
    let id = app.request().await;
    let script = "printf '[broken' > \"$(git rev-parse --git-dir)/config.worktree\"; exit 1";
    let end = Some(this_second() + hours(2));
    app.reach_limit(1, &app.record_of(1), end, script).await;

    let stopped = app.end(id).await;

    let says = "usage limit; could not find out whether Git settings changed: ";
    assert!(stopped.reason.starts_with(says), "{}", stopped.reason);
    assert_eq!(stopped.next_start(), None);
    assert!(stopped.stopped_at_limit.is_some());
    assert_eq!(app.planned().await, []);
}

#[tokio::test]
async fn a_task_that_a_person_stops_right_after_its_limit_is_not_resumed() {
    let app = limited(PASSING);
    let id = app.request().await;
    app.until_begun(1).await;
    // The settings are compared under it, so the run gets no further than that.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    let end = Some(this_second() + hours(2));
    app.reach_limit(1, &app.record_of(1), end, STOPS).await;
    let store = app.open_store();
    let is_kept = || store.kept(id).unwrap().ended.is_some();
    until("the end of the agent is kept", is_kept).await;

    // Nobody waits for whatever else works in the project.
    let stopped = app.stop(id).await;
    drop(lock);

    assert_eq!(stopped.state, TaskState::Error);
    assert_eq!(stopped.reason, "usage limit; the user stopped the task");
    assert_eq!((stopped.next_start(), stopped.no_resume()), (None, None));
    app.until_over(id).await;
    assert_eq!(app.planned().await, []);
}

#[tokio::test]
async fn a_daemon_that_stopped_before_it_recorded_the_limit_still_resumes_the_task() {
    let mut app = limited(PASSING);
    let id = app.request().await;
    app.until_begun(1).await;
    // The settings are compared under it, so the run gets no further than that.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    let end = this_second() + hours(2);
    app.reach_limit(1, &app.record_of(1), Some(end), STOPS)
        .await;
    let store = app.open_store();
    let is_kept = || store.kept(id).unwrap().ended.is_some();
    until("the end of the agent is kept", is_kept).await;
    assert_eq!(app.task(id).state, TaskState::Running);

    app.scheduler.close().shutdown().await;
    drop(lock);
    recover(&app.nook).await.unwrap();

    let planned = a_minute_after(end);
    let stopped = app.task(id);
    assert_eq!(stopped.reason, "usage limit");
    assert_eq!(stopped.next_start(), Some(planned));
    let environment = [("PATH", system_path())].into_iter().collect();
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
    app.start_as(id, planned).await;
    app.work(2, 1).await;
    let resumed = app.ended(id).await;
    assert_eq!((resumed.state, resumed.runs), (TaskState::Passed, 2));
}

/// As on a full disk: nothing is written for a run but where its conversation is.
const DISK_FULL: &str = "
    CREATE TRIGGER no_end BEFORE INSERT ON refs_read
    BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;
    CREATE TRIGGER no_event BEFORE INSERT ON events WHEN NEW.kind <> 'session_reported'
    BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";

/// It cannot be recorded that an agent started.
const NO_START: &str = "
    CREATE TRIGGER no_agent BEFORE INSERT ON events WHEN NEW.kind = 'agent_started'
    BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";

impl App {
    /// The disk is full from now on.
    fn fill_disk(&self) {
        self.open_store().conn().execute_batch(DISK_FULL).unwrap();
    }

    /// Waits until the run of the task `id` could not record how its agent ended. Still no event can
    /// be recorded then.
    async fn until_run_gave_up(&self, id: TaskId) {
        let has_end = |store: &EventStore| store.kept(id).unwrap().ended.is_some();
        let of_the_daemon = self.scheduler.open_store(&self.project).unwrap();
        let is_known = || has_end(&of_the_daemon);
        until("the daemon knows how the agent ended", is_known).await;
        // The run does not try to keep it again, so this comes from what follows it.
        let store = self.open_store();
        assert!(!has_end(&store));
        store.conn().execute_batch("DROP TRIGGER no_end").unwrap();
        until("the run gave up", || has_end(&store)).await;
        assert_eq!(self.task(id).state, TaskState::Running);
    }

    /// There is room on the disk again.
    fn free_disk(&self) {
        let store = self.open_store();
        store.conn().execute_batch("DROP TRIGGER no_event").unwrap();
    }
}

#[tokio::test]
async fn a_task_that_stops_at_its_limit_while_the_disk_is_full_waits_for_the_end_all_the_same() {
    for is_stopped in [false, true] {
        let app = limited(PASSING);
        let id = app.request().await;
        app.until_begun(1).await;
        app.fill_disk();
        let end = this_second() + hours(2);
        app.reach_limit(1, &app.record_of(1), Some(end), STOPS)
            .await;
        app.until_run_gave_up(id).await;
        if is_stopped {
            let project = app.project.clone();
            app.scheduler.interrupt_active(project, id).unwrap();
        }

        app.free_disk();
        let ended = app.end(id).await;

        assert_eq!(ended.state, TaskState::Error);
        if is_stopped {
            assert_eq!(ended.reason, "usage limit; the user stopped the task");
            assert_eq!(ended.next_start(), None);
        } else {
            assert_eq!(ended.reason, "usage limit");
            assert_eq!(ended.next_start(), Some(a_minute_after(end)));
        }
    }
}

/// The settings are compared only once there is room again.
#[tokio::test]
async fn a_setting_that_changed_while_the_disk_was_full_keeps_the_task_from_being_resumed() {
    let app = limited(PASSING);
    let id = app.request().await;
    app.until_begun(1).await;
    app.fill_disk();
    let end = Some(this_second() + hours(2));
    let script = "git config --worktree core.hooksPath hooks; exit 1";
    app.reach_limit(1, &app.record_of(1), end, script).await;
    app.until_run_gave_up(id).await;

    app.free_disk();
    let ended = app.end(id).await;

    assert_eq!(ended.no_resume(), Some(NoResume::SettingsChanged));
    assert_eq!(ended.next_start(), None);
}

#[tokio::test]
async fn an_agent_that_fails_while_the_disk_is_full_is_retried_and_what_it_got_stays_in_doubt() {
    let app = limited(&format!("{RETRY}{PASSING}"));
    let id = app.request().await;
    app.until_begun(1).await;
    app.fill_disk();
    // It has told Nook nothing, which cannot be recorded either.
    app.go(1, "exit 3");
    app.until_run_gave_up(id).await;

    app.free_disk();
    let ended = app.end(id).await;

    assert!(!ended.reason.contains("refused"), "{}", ended.reason);
    let why = ended.next_start().map(|next| next.why);
    assert_eq!(why, Some(StartReason::AutoRetry));
    let last = app.changes(id).pop().unwrap();
    assert_eq!(last.failure, Some(Failure::Agent));
    assert!(last.agent_in_doubt);
}

/// Whether the next start of `task` is planned for `wait` after its last one failed.
#[track_caller]
fn assert_tries_again_after(task: &Task, wait: Duration) {
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let expected = NextStart {
        at: task.state_since + wait,
        why: StartReason::LimitOver,
    };
    assert_eq!(task.next_start(), Some(expected), "{}", task.reason);
}

#[tokio::test]
async fn a_daemon_that_is_killed_during_the_setup_of_a_resume_does_not_end_it() {
    let mut app = limited_with_setup();
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.until_set_up(id).await;

    app.restart().await;

    let left = app.task(id);
    assert_eq!(left.reason, "daemon stopped unexpectedly");
    assert_tries_again_after(&left, Duration::from_mins(5));
    let planned = left.next_start().unwrap();
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
    app.set_up_with(id, "");
    app.start_as(id, planned).await;
    app.work(2, 1).await;
    let resumed = app.ended(id).await;
    assert_eq!((resumed.state, resumed.runs), (TaskState::Passed, 3));
    // It goes on where its agent was, and that is still told why it had stopped.
    assert!(app.args(2).contains("0a218508"), "{}", app.args(2));
    let told = app.last_prompt(id);
    assert!(told.contains("usage limit"), "{told}");
    // None of it was an automatic retry.
    assert_eq!(resumed.retries.report().unwrap().had, 0);
}

#[tokio::test]
async fn a_person_who_stops_the_setup_of_a_resume_keeps_it_from_starting_again() {
    let mut app = limited_with_setup();
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.until_set_up(id).await;

    let stopped = app.stop(id).await;

    assert_eq!(stopped.state, TaskState::Error);
    assert_eq!((stopped.next_start(), stopped.no_resume()), (None, None));
    assert!(stopped.reason.contains("interrupted"), "{}", stopped.reason);
    app.until_over(id).await;
    app.restart().await;
    assert_eq!(app.task(id), stopped);
    assert_eq!(app.planned().await, []);
}

/// Whatever is wrong with it can go away, but the setup costs time in each start.
#[tokio::test]
async fn a_resume_whose_setup_fails_is_tried_again_only_so_often_and_says_why() {
    let app = limited_with_setup();
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    let mut task = stopped;
    for wait in [Some(Duration::from_mins(5)), Some(hours(1)), None] {
        app.until_over(id).await;
        app.set_up_with(id, "exit 3");
        app.start_as(id, task.next_start().unwrap()).await;
        task = app.ended(id).await;
        assert!(task.reason.contains("setup"), "{}", task.reason);
        match wait {
            Some(wait) => assert_tries_again_after(&task, wait),
            None => assert_eq!(task.no_resume(), Some(NoResume::NoProgress)),
        }
    }
    assert_eq!(app.planned().await, []);
    assert!(!app.run_dir(2).exists(), "no agent started");

    // A person who made it work resumes the task.
    app.until_over(id).await;
    app.set_up_with(id, "");
    let resumed = app.scheduler.resume(app.project.clone(), id, None, false);
    resumed.await.unwrap();
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn a_resume_whose_agent_cannot_start_is_tried_again() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    let (agent, moved) = (app.home.path().join("agent"), app.home.path().join("moved"));
    fs::rename(&agent, &moved).unwrap();

    app.start_as(id, stopped.next_start().unwrap()).await;
    let failed = app.ended(id).await;

    assert_eq!(failed.runs, 2);
    assert!(failed.reason.contains("agent"), "{}", failed.reason);
    assert_tries_again_after(&failed, Duration::from_mins(5));
    app.until_over(id).await;
    fs::rename(&moved, &agent).unwrap();
    app.start_as(id, failed.next_start().unwrap()).await;
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

/// It goes on without that, and what it may have done to the settings still counts.
#[tokio::test]
async fn a_resume_whose_agent_ran_is_not_tried_again_if_its_start_could_not_be_recorded() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.open_store().conn().execute_batch(NO_START).unwrap();
    app.start_as(id, stopped.next_start().unwrap()).await;
    app.until_begun(2).await;
    let breaks = "printf '[broken' > \"$(git rev-parse --git-dir)/config.worktree\"; exit 1";
    app.go(2, breaks);

    let failed = app.ended(id).await;

    assert!(!app.open_store().history(id).unwrap().agent_started());
    let why = "could not find out whether Git settings changed";
    assert!(failed.reason.contains(why), "{}", failed.reason);
    assert_eq!(
        (failed.state, failed.next_start()),
        (TaskState::Error, None)
    );
}

/// The process group that the last run of a task started last. It runs until this is dropped.
struct Unstoppable {
    group: u32,
    child: Child,
}

impl Unstoppable {
    /// Its leader was recorded as `started` then, or as it is if that is `None`.
    async fn of(app: &App, id: TaskId, started: Option<&str>) -> Self {
        let mut command = Command::new("sh");
        command.args(["-c", &run_until_stopped()]).process_group(0);
        let child = crate::system::spawn::spawn_blocking(&mut command).unwrap();
        let group = child.id();
        let started = match started {
            Some(started) => Some(started.to_owned()),
            None => crate::system::left::group::started(group).await,
        };
        assert!(started.is_some());
        let leader = Leader {
            pgid: group,
            started,
            mark: None,
        };
        let boot = crate::system::boot::boot_id().unwrap();
        let started = ProcessGroupStarted::new(leader, boot);
        let recorded = app.open_store().record_process_group(id, started);
        recorded.unwrap();
        Self { group, child }
    }
}

impl Drop for Unstoppable {
    fn drop(&mut self) {
        kill_process_group(self.group);
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn a_resume_is_not_tried_again_while_a_process_of_the_last_try_may_run() {
    let app = limited_with_setup();
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.set_up_with(id, "exit 3");
    app.start_as(id, stopped.next_start().unwrap()).await;
    let failed = app.ended(id).await;
    app.until_over(id).await;
    // As if nobody could stop the setup.
    let left = Unstoppable::of(&app, id, None).await;
    app.set_up_with(id, "");
    let planned = failed.next_start().unwrap();

    let waits = app.start_as(id, planned).await;

    assert_eq!((waits.state, waits.runs), (TaskState::Error, 2));
    let why = waits.start_failed.unwrap().to_string();
    let group = left.group;
    let says = format!("no resume yet: its process group {group} may still run");
    assert_eq!(why, says);
    drop(left);
    app.start_as(id, planned).await;
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

/// The group of the last try has ended, and a program that has nothing to do with Nook got its ID.
#[tokio::test]
async fn a_resume_is_tried_again_if_the_id_of_the_last_try_is_that_of_another_program() {
    let app = limited_with_setup();
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.set_up_with(id, "exit 3");
    app.start_as(id, stopped.next_start().unwrap()).await;
    let failed = app.ended(id).await;
    app.until_over(id).await;
    let other = Unstoppable::of(&app, id, Some("long ago")).await;
    app.set_up_with(id, "");

    let started = app.start_as(id, failed.next_start().unwrap()).await;

    drop(other);
    assert_eq!((started.runs, started.start_failed), (3, None));
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

/// As after a daemon that was killed while it stopped everything: it had recorded the end already.
#[tokio::test]
async fn no_agent_starts_by_itself_while_a_process_of_the_last_one_may_run() {
    for is_at_limit in [true, false] {
        let app = limited(&format!("{RETRY}{PASSING}"));
        let (stopped, no_start) = if is_at_limit {
            let end = Some(this_second() - hours(1));
            (app.stopped_at(1, end).await, "no resume yet")
        } else {
            let id = app.request().await;
            app.until_begun(1).await;
            app.talk_in(1, &app.record_of(1));
            app.go(1, "exit 3");
            (app.end(id).await, "no retry yet")
        };
        let (id, planned) = (stopped.id, stopped.next_start().unwrap());
        let is_resume = planned.why == StartReason::LimitOver;
        assert_eq!(is_resume, is_at_limit);
        let left = Unstoppable::of(&app, id, None).await;

        let waits = app.start_as(id, planned).await;

        assert_eq!((waits.state, waits.runs), (TaskState::Error, 1));
        let why = waits.start_failed.as_ref().unwrap().to_string();
        let group = left.group;
        let says = format!("{no_start}: its process group {group} may still run");
        assert_eq!(why, says);
        assert_eq!(waits.planned_start(), Some(planned), "it is tried again");
        drop(left);
        app.start_as(id, planned).await;
        app.work(2, 1).await;
        assert_eq!(app.ended(id).await.state, TaskState::Passed);
    }
}

/// The runtime of the daemon has one thread, which waits for `running` at any moment. What asks the
/// system needs that thread, so if it is asked under the lock, nothing goes on ever again.
#[test]
fn a_text_that_comes_during_a_start_by_itself_does_not_stop_the_daemon() {
    let goes_on = async |starts_process: bool| {
        let app = limited(PASSING);
        let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
        let id = stopped.id;
        let other = Unstoppable::of(&app, id, Some("long ago")).await;
        let scheduler = app.scheduler.clone();
        let locks = tokio::spawn(async move {
            loop {
                drop(scheduler.running());
                sleep(Duration::from_millis(1)).await;
            }
        });
        let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
        let mut store = app.open_store();
        let started = spawn_blocking(move || {
            let comes = move || {
                if starts_process {
                    let leader = Leader {
                        // No process has an ID as high as this.
                        pgid: i32::MAX.unsigned_abs(),
                        started: None,
                        mark: None,
                    };
                    let started = ProcessGroupStarted::new(leader, "now".to_owned());
                    store.record_process_group(id, started).unwrap();
                } else {
                    let new = NewPrompt {
                        text: "keep the name".to_owned(),
                        expects: None,
                    };
                    store.edit_prompt(id, &new).unwrap();
                }
            };
            let comes = Cell::new(Some(comes));
            scheduler.run_again_if_over(&project, id, |task, history, _, config| {
                if let Some(mut comes) = comes.take() {
                    comes();
                }
                after_limit(task, history, scheduler.accounts(), config)
            })
        });

        let started = started.await.unwrap();

        locks.abort();
        drop(other);
        if starts_process {
            let error = started.unwrap_err().to_string();
            assert_eq!(error, "another process was started for it meanwhile");
            assert_eq!(app.task(id).runs, 1);
        } else {
            assert_eq!(started.unwrap().runs, 2);
            app.work(2, 1).await;
            assert_eq!(app.ended(id).await.state, TaskState::Passed);
            assert!(app.last_prompt(id).contains("keep the name"));
        }
    };
    let (done, is_done) = std::sync::mpsc::channel();
    // On a thread of its own, because a runtime that stands still cannot end the test.
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.enable_all().build().unwrap();
        runtime.block_on(async {
            for starts_process in [false, true] {
                goes_on(starts_process).await;
            }
        });
        done.send(()).unwrap();
    });
    let ended = is_done.recv_timeout(DEADLINE);
    ended.expect("the daemon goes on, and the test in it does not fail");
}

/// Its end could only be kept too, and the caller has to record one for it.
#[tokio::test]
async fn an_agent_that_did_its_work_while_the_disk_was_full_counts_as_started() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    // There is room again just after the run gave up.
    let no_success = "
        CREATE TRIGGER no_success BEFORE INSERT ON events
        WHEN NEW.kind = 'state_changed' AND NEW.data LIKE '%\"to\":\"verifying\"%'
        BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    let store = app.open_store();
    { store.conn() }
        .execute_batch(&format!("{NO_START};{no_success}"))
        .unwrap();
    app.start_as(id, stopped.next_start().unwrap()).await;
    app.until_begun(2).await;
    app.go(2, WORKS);

    let ended = app.end(id).await;

    assert!(!app.open_store().history(id).unwrap().agent_started());
    assert_eq!((ended.state, ended.runs), (TaskState::Error, 2));
    assert!(ended.reason.contains("refused"), "{}", ended.reason);
    assert_eq!(ended.next_start(), None);
}

#[tokio::test]
async fn a_setting_that_changed_is_found_also_if_a_person_stops_the_task_at_its_limit() {
    let app = limited(PASSING);
    let id = app.request().await;
    app.until_begun(1).await;
    // The settings are compared under it, so the run gets no further than that.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    let end = Some(this_second() + hours(2));
    let script = "git config --worktree core.hooksPath hooks; exit 1";
    app.reach_limit(1, &app.record_of(1), end, script).await;
    let store = app.open_store();
    let is_kept = || store.kept(id).unwrap().ended.is_some();
    until("the end of the agent is kept", is_kept).await;

    app.stop(id).await;
    drop(lock);
    app.until_over(id).await;

    let run = app.open_store().history(id).unwrap().runs.pop().unwrap();
    let changes = { run.ref_changes.iter() }.flat_map(|changed| &changed.changes);
    let names: Vec<_> = changes.map(|change| change.name.as_str()).collect();
    assert_eq!(names, ["worktree config core.hookspath"]);
}

#[tokio::test]
async fn a_task_whose_conversation_is_gone_is_retried_in_a_new_one_and_says_so() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    fs::remove_file(app.record_of(1)).unwrap();

    app.start_as(id, stopped.next_start().unwrap()).await;
    app.work(2, 1).await;
    let retried = app.ended(id).await;

    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
    assert!(!app.args(2).contains("0a218508"), "{}", app.args(2));
    let changes = app.changes(id);
    let again = changes.iter().find(|change| change.starts_run()).unwrap();
    let says = "nook retried the task by itself in a new conversation after the usage limit, \
                because ";
    assert!(again.reason.starts_with(says), "{}", again.reason);
    assert!(!again.resumes);
    assert_eq!(
        app.began_again(id).await,
        std::slice::from_ref(&again.reason)
    );
    let told = app.last_prompt(id);
    let says = "because it had stopped at a usage limit, which is over now";
    assert!(told.contains(says), "{told}");
    assert!(told.contains("a prompt"), "{told}");
}

#[tokio::test]
async fn a_conversation_that_is_lost_while_its_resume_waits_for_a_slot_is_replaced_by_a_new_one() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    let other = app.request().await;
    app.until_begun(2).await;
    let waits = app.start_as(id, stopped.next_start().unwrap()).await;
    assert_eq!(waits.state, TaskState::Queued);
    let says = "nook resumed the task by itself after the usage limit, which waits ";
    assert!(waits.reason.starts_with(says), "{}", waits.reason);

    // Whoever reads it now is told, and the agent gets it with the rest.
    let new = NewPrompt {
        text: "keep the name".to_owned(),
        expects: None,
    };
    let added = app.scheduler.edit_prompt(app.project.clone(), id, new);
    assert_eq!(added.await.unwrap().state, TaskState::Queued);
    fs::remove_file(app.record_of(1)).unwrap();
    app.work(2, 2).await;
    app.ended(other).await;
    app.work(3, 1).await;
    let retried = app.ended(id).await;

    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
    assert!(!app.args(3).contains("0a218508"), "{}", app.args(3));
    let told = app.last_prompt(id);
    assert_eq!(told.matches("keep the name").count(), 1, "{told}");
    assert!(told.contains("a prompt"), "{told}");
    let began = app.began_again(id).await;
    let [resumed, anew] = &began[..] else {
        panic!("{began:?}");
    };
    assert_eq!(
        resumed,
        "nook resumed the task by itself after: usage limit"
    );
    let says = "its conversation could not go on, so the agent started a new one: ";
    assert!(anew.starts_with(says), "{anew}");
}

#[tokio::test]
async fn a_resume_whose_agent_finds_its_conversation_gone_goes_on_in_a_new_one() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.start_as(id, stopped.next_start().unwrap()).await;
    app.until_begun(2).await;
    assert!(app.args(2).contains("0a218508"), "{}", app.args(2));
    fs::remove_file(app.record_of(1)).unwrap();
    app.go(2, STOPS);

    app.work(3, 3).await;
    let resumed = app.ended(id).await;

    // It is still the same run.
    assert_eq!((resumed.state, resumed.runs), (TaskState::Passed, 2));
    assert!(!app.args(3).contains("0a218508"), "{}", app.args(3));
    let told = app.last_prompt(id);
    assert!(told.contains("a prompt"), "{told}");
    let began = app.began_again(id).await;
    assert_eq!(began.len(), 2, "{began:?}");
    let says = "its conversation could not go on, so the agent started a new one: ";
    assert!(began[1].starts_with(says), "{began:?}");
}

#[tokio::test]
async fn a_task_that_a_person_keeps_from_being_resumed_does_not_start() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let (id, planned) = (stopped.id, stopped.next_start().unwrap());
    let decline = |project: &str, id| {
        let project = project.parse().unwrap();
        app.scheduler.decline_resume(project, id)
    };
    let unknown = decline("other", id).await.unwrap_err().to_string();
    assert!(unknown.contains("other"), "{unknown}");
    assert_eq!(app.task(id), stopped);

    let declined = decline("app", id).await.unwrap();

    assert_eq!(declined.no_resume(), Some(NoResume::Declined));
    assert_eq!(app.planned().await, []);
    // One that was found just before does nothing.
    assert_eq!(app.start_as(id, planned).await, declined);
    assert_eq!(app.failed_starts(id), 0);
    let resumed = app
        .scheduler
        .resume(app.project.clone(), id, None, false)
        .await;
    resumed.unwrap();
    app.until_begun(2).await;
    let late = decline("app", id).await.unwrap_err().to_string();
    assert!(late.contains("has started already"), "{late}");
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn nothing_is_resumed_in_a_stopped_project_until_that_goes_on() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let (id, planned) = (stopped.id, stopped.next_start().unwrap());
    app.stop_all().await;
    assert_eq!(app.planned().await, []);

    app.start_all().await;

    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);
    app.start_as(id, planned).await;
    app.work(2, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn a_resume_that_could_not_start_is_tried_again() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    let settings = app.home.nook_dir().join("nook.toml");
    fs::write(&settings, "[retry").unwrap();
    let looks = async {
        until("why it did not start is recorded", || {
            app.failed_starts(id) == 1
        })
        .await;
        let failed = app.task(id).start_failed.unwrap().to_string();
        assert!(failed.contains("nook.toml"), "{failed}");
        fs::remove_file(&settings).unwrap();
        // Instead of a look every minute.
        until("it is tried again", || {
            app.scheduler.0.to_start.notify_one();
            app.run_dir(2).join("secret").exists()
        })
        .await;
        app.work(2, 1).await;
        app.ended(id).await
    };

    let resumed = tokio::select! {
        () = app.scheduler.clone().start_planned_tasks(SystemTime::now) => unreachable!(),
        resumed = looks => resumed,
    };

    assert_eq!((resumed.state, resumed.runs), (TaskState::Passed, 2));
    assert_eq!(resumed.start_failed, None);
}

#[tokio::test]
async fn a_project_that_something_else_works_in_delays_only_its_own_resumes() {
    let mut app = limited(PASSING);
    let repo = TestRepo::init(app.home.path().join("web"));
    repo.set_user();
    repo.write_nook_toml(&settings(&app.home, PASSING));
    repo.commit("initial commit");
    prepared(&repo);
    app.home.register_project("web", repo.path());
    let end = Some(this_second() - hours(1));
    let first = app.stopped_at(1, end).await.id;
    app.project = "web".parse().unwrap();
    let second = app.stopped_at(2, end).await.id;
    let locked = "app".parse().unwrap();
    // As while Nook makes a worktree there.
    let lock = ProjectLock::acquire(&app.nook.project_lock(&locked)).unwrap();
    let works = async {
        app.work(3, 2).await;
        assert_eq!(app.ended(second).await.runs, 2);
        drop(lock);
        app.work(4, 1).await;
        let resumed = app.scheduler.wait(&locked, first);
        timeout(DEADLINE, resumed).await.expect("it ends").unwrap()
    };

    let resumed = tokio::select! {
        () = app.scheduler.clone().start_planned_tasks(SystemTime::now) => unreachable!(),
        resumed = works => resumed,
    };

    assert_eq!((resumed.state, resumed.runs), (TaskState::Passed, 2));
}
