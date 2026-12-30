//! What the tests of the scheduler with one project share.

use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::Duration;

use nook_protocol::event::TaskCreated;
use nook_test_support::{
    TempHome, TestRepo, system_path, wait_until, wait_until_exists, wait_until_written,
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
use crate::run::terminal;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::service::scheduler::{Controls, NewTask, Scheduler, Work};
use crate::system::logging::logged;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;

mod copied;

/// How long something may take on a slow computer.
pub(super) const DEADLINE: Duration = Duration::from_secs(60);

/// A `nook.toml` whose agent and gate do nothing and succeed.
pub(super) const DO_NOTHING: &str = "[[agent]]\nname = \"fake\"\ncommand = \"true\"\n\
                                     args = [\"{prompt}\"]\n\
                                     [[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// What an agent runs in its worktree to wait until [`App::let_go`], with the script that
/// [`App::write_hold`] writes. It names neither the home nor the test.
pub(super) const HOLD: &str = ". ../../../../hold";

/// The project `app` and a scheduler that runs its tasks.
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

    /// Like [`new`](Self::new), in a `home` that already has what `nook_toml` names.
    pub(super) fn in_home(home: TempHome, nook_toml: &str) -> Self {
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(nook_toml);
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self::at(home)
    }

    /// The project that is in `home` already.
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

    /// Writes the script for [`HOLD`]. It has the process of this test in it, so a copy needs a new
    /// one.
    pub(super) fn write_hold(&self) {
        let go = format!("'{}'", self.home.path().join("go").display());
        fs::write(self.home.path().join("hold"), wait_until_exists(&go)).unwrap();
    }

    /// Lets everything go on that waits with [`HOLD`].
    pub(super) fn let_go(&self) {
        fs::write(self.home.path().join("go"), "").unwrap();
    }

    pub(super) fn open_store(&self) -> EventStore {
        EventStore::create(&self.nook, &self.project).unwrap()
    }

    /// Checks that `ask`, which creates the first task, has opened the store before it waits for
    /// `running`. All projects share that, so a disk that does not answer would hold up the others.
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

    /// A task for the agent, which nobody has asked for yet.
    pub(super) fn new_task(&self) -> NewTask {
        NewTask::new(self.project.clone(), Work::Prompt("a prompt".to_owned()))
    }

    /// Asks for a task, which starts if a slot is free.
    pub(super) async fn request(&self) -> TaskId {
        self.scheduler.request(self.new_task()).await.unwrap().id
    }

    /// Runs a task with `prompt` to its end.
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

    /// The run of the task `id`, which has ended, does not let go. The controls of a run are
    /// removed a moment after its end is recorded, so putting them back stands for that moment, or
    /// for a run that hangs there. Returns what tells whether the run is stopped. It takes no slot,
    /// so that another task can start.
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

    /// The run of the task `id` hangs no longer, and says so as [`Scheduler::run`] does at its end.
    pub(super) fn end_hang(&self, id: TaskId) {
        let mut running = self.scheduler.running();
        let running = running.as_mut().unwrap();
        running.controls.remove(&(self.project.clone(), id));
        self.scheduler.0.ended.send_replace(());
        self.scheduler.0.to_start.notify_one();
    }

    /// Stops the task `id`, and fails if that takes too long.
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
perl -e 'use POSIX; setsid(); PLACE; open(F, q(>), $ENV{TMPDIR}.q(/pid)); print F $$; close F;
    sleep 1 while kill 0, TEST' &
WRITTEN
echo x > code
''', "{prompt}"]

[[gate]]
name = "test"
command = "true"
"#;

/// Runs a task that leaves something, whose process does `place` in Perl first. Returns the task
/// and the process.
pub(super) async fn that_leaves(place: &str) -> (App, Task, Pid) {
    let leaves = LEAVES
        .replace("PLACE", place)
        .replace("TEST", &std::process::id().to_string())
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

/// Records that the first task of `project` is queued for the agent `fake`, and starts nothing.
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

/// Does `rounds` while the disk is away to which a link leads that is the directory of `project`:
/// first its place is left as an empty directory, then that is gone too. Fails if one of them made
/// something there. The disk is back afterwards.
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

/// Checks that a `round` in the background leaves `project` alone while its disk is away, and that
/// the log says why once for all rounds.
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

/// Whether the one that looks for what was left behind was woken since this was asked last.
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

/// Waits until `is_so`, which is `what`.
pub(super) async fn until(what: &str, is_so: impl Fn() -> bool) {
    let waited = async {
        while !is_so() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(DEADLINE, waited).await.expect(what);
}

/// Does `start`, after which a gate of an automatic retry fails. Nook waits a [`MOMENT`] before it
/// records that, and the clock goes on by so much at once.
pub(super) async fn until_retry_fails(scheduler: &Scheduler, start: impl Future) {
    let mut waits = scheduler.supervisor().waited_for.subscribe();
    start.await;
    let fails = timeout(DEADLINE, waits.changed()).await;
    fails.expect("the retry fails").unwrap();
    pause();
    advance(MOMENT).await;
    resume();
}

/// What a client hears that sends `request`.
pub(super) async fn asked(scheduler: &Scheduler, request: Request) -> Response {
    let engine = Engine::new(scheduler.clone());
    match engine.handle(request, Peer::own()).await {
        Reply::One(Response::Error { message, .. }) => panic!("{message}"),
        Reply::One(response) => response,
        other => panic!("expected one answer, got {other:?}"),
    }
}

/// The tasks of `project` and the next one, as a client hears of them.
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
