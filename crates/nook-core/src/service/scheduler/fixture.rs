use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use nook_protocol::event::{ProcessGroupStarted, TaskCreated};
use nook_test_support::{
    TempHome, TestRepo, kill_process_group, run_until_stopped, stay_after, system_path, wait_until,
    wait_until_exists, wait_until_written,
};
use rustix::process::{Pid, test_kill_process};
use tokio::time::{advance, pause, resume, sleep, timeout};

use crate::records::queue::Next;
use crate::records::status::TaskReport;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::repository::branch::BranchName;
use crate::repository::changes;
use crate::repository::project::ProjectName;
use crate::run::check::with_daemon::MOMENT;
use crate::run::interruption::Interruption;
use crate::run::recovery::event::Leader;
use crate::run::terminal;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::service::scheduler::{Controls, NewTask, Scheduler, Work};
use crate::system::boot::boot_id;
use crate::system::left::group;
use crate::system::logging::logged;
use crate::system::paths::NookDir;
use crate::system::spawn::spawn_blocking;
use crate::system::supervisor::Supervisor;

mod copied;

pub(super) const DEADLINE: Duration = Duration::from_secs(60);

pub(super) const DO_NOTHING: &str = "[[agent]]\nname = \"fake\"\ncommand = \"true\"\n\
                                     args = [\"{prompt}\"]\n\
                                     [[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// Waits until [`App::let_go`], with the script that [`App::write_hold`] writes. It names neither
/// the home nor the test.
pub(super) const HOLD: &str = ". ../../../../hold";

pub(super) struct App {
    pub(super) scheduler: Scheduler,
    pub(super) project: ProjectName,
    pub(super) nook: NookDir,
    pub(super) repo: TestRepo,
    // The last one, because it removes the files of all others.
    pub(super) home: TempHome,
}

impl App {
    pub(super) fn new(nook_toml: &str) -> Self {
        Self::in_home(TempHome::new(), nook_toml)
    }

    /// `home` already has what `nook_toml` names.
    pub(super) fn in_home(home: TempHome, nook_toml: &str) -> Self {
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(nook_toml);
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self::at(home)
    }

    pub(super) fn at(home: TempHome) -> Self {
        let repo = TestRepo::at(home.path().join("repo"));
        let nook = NookDir::new(home.nook_dir());
        let environment = [("PATH", system_path())].into_iter().collect();
        Self {
            scheduler: Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment),
            project: "app".parse().unwrap(),
            nook,
            repo,
            home,
        }
    }

    /// The script has the process of this test in it, so a copy needs a new one.
    pub(super) fn write_hold(&self) {
        let go = format!("'{}'", self.home.path().join("go").display());
        fs::write(self.home.path().join("hold"), wait_until_exists(&go)).unwrap();
    }

    pub(super) fn let_go(&self) {
        fs::write(self.home.path().join("go"), "").unwrap();
    }

    pub(super) fn open_store(&self) -> EventStore {
        EventStore::create(&self.nook, &self.project).unwrap()
    }

    /// All projects share `running`, so a disk that does not answer would hold up the others.
    pub(super) fn opens_the_store_before_it_locks(&self, ask: impl FnOnce(&Scheduler) + Send) {
        let runtime = tokio::runtime::Handle::current();
        std::thread::scope(|threads| {
            let locked = self.scheduler.running();
            let asks = threads.spawn(move || {
                let _runtime = runtime.enter();
                ask(&self.scheduler);
            });
            let database = self.nook.database(&self.project);
            wait_until(DEADLINE, || {
                database.exists().then_some(()).ok_or("nothing is opened")
            });
            assert!(!asks.is_finished(), "a task needs the lock");
            drop(locked);
            asks.join().unwrap();
        });
    }

    pub(super) fn new_task(&self) -> NewTask {
        NewTask::new(self.project.clone(), Work::Prompt("a prompt".to_owned()))
    }

    pub(super) async fn request(&self) -> TaskId {
        self.scheduler.request(self.new_task()).await.unwrap().id
    }

    pub(super) async fn run(&self, prompt: &str) -> Task {
        let mut new = self.new_task();
        new.work = Work::Prompt(prompt.to_owned());
        let id = self.scheduler.request(new).await.unwrap().id;
        self.end(id).await
    }

    pub(super) async fn end(&self, id: TaskId) -> Task {
        let end = self.scheduler.wait(&self.project, id);
        let task = timeout(DEADLINE, end).await.expect("it ends").unwrap();
        self.until_over(id).await;
        task
    }

    /// Waits on no thread of its own: one that never ends would keep a failed test from ending.
    pub(super) async fn until_over(&self, id: TaskId) {
        let is_over = || self.scheduler.is_over(&self.project, id).unwrap();
        until("the run is over", is_over).await;
    }

    /// The controls of a run are removed a moment after its end is recorded, so putting them back
    /// stands for that moment, or for a run that hangs there. It takes no slot, so that another
    /// task can start.
    pub(super) fn hang(&self, id: TaskId) -> Interruption {
        let interruption = Interruption::default();
        let controls = Controls {
            interruption: interruption.clone(),
            terminal: terminal::channel().1,
            changes: changes::Shared::default(),
            takes_slot: false,
            _work: self.scheduler.supervisor().room().work(),
        };
        let mut running = self.scheduler.running();
        let running = running.as_mut().unwrap();
        running
            .controls
            .insert((self.project.clone(), id), controls);
        interruption
    }

    pub(super) fn end_hang(&self, id: TaskId) {
        let mut running = self.scheduler.running();
        let running = running.as_mut().unwrap();
        running.controls.remove(&(self.project.clone(), id));
        self.scheduler.0.ended.send_replace(());
        self.scheduler.0.to_start.notify_one();
    }

    pub(super) async fn stop(&self, id: TaskId) -> Task {
        let stop = self.scheduler.stop(&self.project, id);
        timeout(DEADLINE, stop).await.expect("it stops").unwrap()
    }
}

/// Leaves a process in a session of its own, and a file, and says both in `$TMPDIR`.
const LEAVES: &str = r#"
[[agent]]
name = "fake"
command = "/bin/sh"
args = ["-c", '''
LEFT &
WRITTEN
echo x > code
''', "{prompt}"]

[[gate]]
name = "test"
command = "true"
"#;

/// The process does these `steps` first, as in [`stay_after`].
pub(super) async fn that_leaves(steps: &str) -> (App, Task, Pid) {
    let leaves = LEAVES
        .replace(
            "LEFT",
            &stay_after(&format!("setsid {steps} pid \"$TMPDIR/pid\"")),
        )
        .replace("WRITTEN", &wait_until_written("\"$TMPDIR/pid\""));
    let app = App::new(&leaves);
    let task = app.run("pass").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let temporary = app.nook.task_tmp(&app.project, task.id);
    let pid = fs::read_to_string(temporary.join("pid")).unwrap();
    let pid = Pid::from_raw(pid.parse().unwrap()).unwrap();
    test_kill_process(pid).expect("it runs");
    (app, task, pid)
}

pub(super) fn queue_task(nook: &NookDir, project: &ProjectName) -> TaskId {
    let mut store = EventStore::create(nook, project).unwrap();
    let queued = store.create_task(|id| {
        let branch = BranchName::for_task(id);
        let worktree = nook.task_worktree(project, &branch);
        let branch = branch.as_str().to_owned();
        TaskCreated::new(Trigger::RunAtLimit, branch, worktree, "queued".to_owned())
            .unwrap()
            .with_agent("fake".to_owned())
            .with_prompt("b1".to_owned())
    });
    queued.unwrap().id
}

/// The disk is that to which a link leads that is the directory of `project`: first its place is
/// left as an empty directory, then that is gone too. Fails if one of the `rounds` made something
/// there.
pub(super) fn while_disk_is_away(nook: &NookDir, project: &ProjectName, mut rounds: impl FnMut()) {
    let link = nook.project_dir(project);
    let [aside, place] = ["aside", "place"].map(|name| nook.root().join(name));
    fs::rename(&link, &aside).unwrap();
    fs::create_dir(&place).unwrap();
    symlink(&place, &link).unwrap();
    rounds();
    fs::remove_dir(&place).expect("nothing was made there");
    rounds();
    assert!(!place.exists());
    fs::remove_file(&link).unwrap();
    fs::rename(&aside, &link).unwrap();
}

pub(super) fn leaves_alone(nook: &NookDir, project: &ProjectName, round: impl Fn()) {
    while_disk_is_away(nook, project, || {
        let ((), log) = logged(|| (0..3).for_each(|_| round()));
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("nothing is done for the project"), "{log}");
        assert!(log.contains("or delete the link"), "{log}");
    });
    let ((), log) = logged(round);
    assert!(!log.contains("WARN"), "the disk is back: {log}");
}

pub(super) async fn was_woken(scheduler: &Scheduler) -> bool {
    tokio::select! {
        biased;
        () = scheduler.0.closed.notified() => true,
        () = std::future::ready(()) => false,
    }
}

/// Waits until `pid` is gone. The system can have to clear up after a process that was stopped.
pub(super) async fn until_ended(pid: Pid) {
    until("the process ends", || test_kill_process(pid).is_err()).await;
}

pub(super) async fn until(what: &str, is_so: impl Fn() -> bool) {
    let waited = async {
        while !is_so() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(DEADLINE, waited).await.expect(what);
}

/// Nook waits a [`MOMENT`] before it records that a gate failed, and the clock goes on by so much
/// at once.
pub(super) async fn until_retry_fails(scheduler: &Scheduler, start: impl Future) {
    let mut waits = scheduler.supervisor().waited_for.subscribe();
    start.await;
    let fails = timeout(DEADLINE, waits.changed()).await;
    fails.expect("the retry fails").unwrap();
    pause();
    advance(MOMENT).await;
    resume();
}

pub(super) async fn asked(scheduler: &Scheduler, request: Request) -> Response {
    let engine = Engine::new(scheduler.clone());
    match engine.handle(request, Peer::own()).await {
        Reply::One(Response::Error { message, .. }) => panic!("{message}"),
        Reply::One(response) => response,
        other => panic!("expected one answer, got {other:?}"),
    }
}

pub(super) async fn listed(
    scheduler: &Scheduler,
    project: &ProjectName,
) -> (Vec<TaskReport>, Option<Next>) {
    let project = project.clone();
    match asked(scheduler, Request::ListTasks { project }).await {
        Response::Tasks { tasks, next, .. } => (tasks, next),
        other => panic!("expected the tasks, got {other:?}"),
    }
}

/// As after a clean that was cut short because its daemon was killed, on a system that was too slow
/// to say what runs when the next one started. It runs until this is dropped.
pub(super) struct LeftTeardown(Child);

impl LeftTeardown {
    pub(super) async fn of(store: &mut EventStore, id: TaskId) -> Self {
        Self::recorded(store, id, |started| started).await
    }

    pub(super) async fn recorded(
        store: &mut EventStore,
        id: TaskId,
        change: impl FnOnce(ProcessGroupStarted) -> ProcessGroupStarted,
    ) -> Self {
        let mut teardown = Command::new("sh");
        teardown.args(["-c", &format!("exec {}", run_until_stopped())]);
        teardown.process_group(0).stdin(Stdio::null());
        let teardown = Self(spawn_blocking(&mut teardown).unwrap());
        let pgid = teardown.group();
        let leader = Leader {
            pgid,
            started: group::started(pgid).await,
            mark: None,
        };
        let started = ProcessGroupStarted::new(leader, boot_id().unwrap());
        store.record_process_group(id, change(started)).unwrap();
        teardown
    }

    pub(super) fn group(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for LeftTeardown {
    fn drop(&mut self) {
        kill_process_group(self.0.id());
        self.0.wait().unwrap();
    }
}
