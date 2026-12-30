//! Tasks and gates that wait for room, see `docs/task-model.md#space-and-memory`.

use std::fs;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;

use nook_protocol::event::WaitsFor;
use nook_test_support::{system_path, wait_until_exists};
use tokio::task::{AbortHandle, JoinSet, yield_now};
use tokio::time::{advance, pause, resume, timeout};

use super::super::fixture::{App, DEADLINE, asked, listed, until};
use super::*;
use crate::records::prompt::NewPrompt;
use crate::records::queue::{Priority, Reschedule};
use crate::records::status::TaskReport;
use crate::records::store::fixture::change;
use crate::records::task::TaskState::{
    self, Error as Broken, Failed, Passed, Preparing, Queued, Running, Verifying,
};
use crate::records::task::{Task, TaskId};
use crate::run::trial::Watched;
use crate::service::protocol::{NoRoom, Request, Response, Snapshot};
use crate::service::scheduler::{NewTask, PlannedTask, Work, as_requested};
use crate::service::subscription::LiveTasks;
use crate::system::exclusive;
use crate::system::room::LOOK_AGAIN;
use crate::system::room::tests::Fake;
use crate::system::supervisor::Supervisor;
use crate::system::task_dir;

const OFTEN: Duration = Duration::from_millis(10);

/// The project `app` on a [`Fake`] machine. The agent of the task 1 waits for the file `go-1` in
/// the home, that of the task 2 for `go-2`, and so on, and writes a file that Git ignores.
struct Fixture {
    app: App,
    fake: Fake,
    /// What runs in the background, until the test ends.
    background: JoinSet<()>,
}

impl Fixture {
    fn new(more: &str) -> Self {
        let home = nook_test_support::TempHome::new();
        let go = home.path().join("go-");
        let wait = wait_until_exists(&format!("\"{}$NOOK_TASK_ID\"", go.display()));
        let more = more.replace("{wait}", &wait);
        let app = App::in_home(
            home,
            &format!(
                "max_parallel = 3\n[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
                 args = [\"-c\", '''{wait}\nmkdir -p out && echo x > out/built && echo x > code''',\"{{prompt}}\"]\n\
                 interactive_args = [\"-c\", '''{wait}''', \"{{prompt}}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\ntimeout = \"60s\"\n{more}"
            ),
        );
        app.repo.write(".gitignore", "out/\n");
        app.repo.commit("ignore the output");
        let fake = Fake::new();
        app.scheduler.supervisor().room().measure_with(fake.clone());
        Self {
            app,
            fake,
            background: JoinSet::new(),
        }
    }

    /// Looks for room every `interval` from now on.
    fn look_every(&mut self, interval: Duration) -> AbortHandle {
        let scheduler = self.app.scheduler.clone();
        self.background.spawn(scheduler.wait_for_room(interval))
    }

    async fn request(&self) -> Task {
        self.app
            .scheduler
            .request(self.app.new_task())
            .await
            .unwrap()
    }

    /// Lets the agent of the task `id` end.
    fn go(&self, id: u64) {
        fs::write(self.app.home.path().join(format!("go-{id}")), "").unwrap();
    }

    fn task(&self, id: u64) -> Task {
        self.app.open_store().task(id_of(id)).unwrap()
    }

    async fn end(&self, id: u64) -> TaskState {
        self.app.end(id_of(id)).await.state
    }

    async fn until_waiting(&self, id: u64) {
        let what = "the gate waits for memory";
        until(what, || {
            let waiting = self.task(id).waiting_check;
            waiting.is_some_and(|waiting| waiting.to_string() == "test waits for memory")
        })
        .await;
    }

    /// Why the next task does not start.
    async fn why(&self) -> String {
        let (scheduler, project) = (&self.app.scheduler, &self.app.project);
        let tasks = scheduler.tasks(project).await.unwrap();
        let next = scheduler.next_of(project, &tasks).await.unwrap();
        next.expect("a task waits").reason
    }

    fn held(&self) -> Vec<Hold> {
        self.app
            .scheduler
            .held()
            .borrow()
            .all()
            .map(|(_, hold)| hold.clone())
            .collect()
    }

    /// Waits for the turn of an exclusive gate in another project, or has it if no other one does.
    fn join_the_line(&self) -> exclusive::Place {
        let line = &self.app.scheduler.0.line;
        line.join(("other".parse().unwrap(), None))
    }

    /// Runs a task to its end, and returns the output that Nook can remove.
    async fn built(&self) -> PathBuf {
        let id = self.request().await.id;
        self.go(id.get());
        let task = self.app.end(id).await;
        assert_eq!(task.state, Passed, "{}", task.reason);
        task.worktree.join("out")
    }

    fn short_text(&self) -> String {
        let nook = self.app.nook.root().display();
        format!("the disk of {nook} has 3.1 GB free, and min_free_disk is 5 GB")
    }
}

impl Drop for Fixture {
    /// Lets agents that still wait exit, even when the test panics.
    fn drop(&mut self) {
        for id in 0..5 {
            let _ = fs::write(self.app.home.path().join(format!("go-{id}")), "");
        }
    }
}

/// Everything that a trial says until its end.
async fn all_told(mut trial: Watched) -> String {
    let mut told = Vec::new();
    while let Some(message) = timeout(DEADLINE, trial.next()).await.expect("it goes on") {
        told.push(format!("{message:?}"));
    }
    told.join("\n")
}

/// Waits until the trial says something with `last` in it.
async fn told_until(trial: &mut Watched, last: &str) {
    let mut told = Vec::new();
    while let Some(message) = timeout(DEADLINE, trial.next()).await.expect("it goes on") {
        told.push(format!("{message:?}"));
        if told.last().unwrap().contains(last) {
            return;
        }
    }
    panic!("not {last}: {told:?}");
}

fn id_of(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

const RECLAIMS: &str = "[worktree]\nreclaim = [\"out\"]\n";
const HINT: &str = " (with worktree.reclaim, Nook could remove old build output)";

#[tokio::test]
async fn a_task_waits_for_space_on_the_disk_says_why_and_starts_when_there_is_some() {
    let mut fixture = Fixture::new("");
    fixture.fake.says().free = 3_140_000_000;
    let task = fixture.request().await;
    assert_eq!(task.state, Queued);
    assert_eq!(task.reason, "waiting for space on the disk");
    let why = format!("{}{HINT}", fixture.short_text());
    assert_eq!(fixture.why().await, why);

    // It looks more than once and starts nothing.
    fixture.look_every(OFTEN);
    let asked = fixture.fake.says().asked;
    until("it looks", || fixture.fake.says().asked > asked + 20).await;
    assert_eq!(fixture.task(1).state, Queued);
    // What is said is what is free now.
    fixture.fake.says().free = 4_000_000_000;
    until("it is said", || {
        fixture.held()[0].to_string().contains("has 4 GB free")
    })
    .await;

    fixture.fake.says().free = 5_000_000_000;
    fixture.go(1);
    assert_eq!(fixture.end(1).await, Passed);
    assert_eq!(fixture.held(), []);
}

#[tokio::test]
async fn a_daemon_in_which_no_task_waits_for_room_does_not_look() {
    let mut fixture = Fixture::new("");
    fixture.look_every(Duration::ZERO);
    for _ in 0..100 {
        yield_now().await;
    }
    assert_eq!(fixture.fake.says().asked, 0);
}

#[tokio::test]
async fn a_task_waits_for_memory_only_while_something_of_nook_works() {
    let fixture = Fixture::new("");
    fixture.fake.says().is_memory_short = true;
    assert_eq!(fixture.request().await.state, Preparing);
    let second = fixture.request().await;
    assert_eq!(second.state, Queued);
    assert_eq!(second.reason, "waiting for memory");
    let why = "memory is short, and wait_for_memory is true";
    assert_eq!(fixture.why().await, why);

    fixture.go(1);
    fixture.go(2);
    assert_eq!(fixture.end(1).await, Passed);
    assert_eq!(fixture.end(2).await, Passed);
}

#[tokio::test]
async fn the_settings_turn_both_off() {
    let fixture = Fixture::new("");
    let settings = "min_free_disk = \"0\"\nwait_for_memory = false\n";
    fs::write(fixture.app.nook.config_file(), settings).unwrap();
    fixture.fake.says().free = 0;
    fixture.fake.says().is_memory_short = true;
    for _ in 1..3 {
        assert_eq!(fixture.request().await.state, Preparing);
    }
    // The gates do not wait either, also not in a trial beside the tasks.
    let repo = fixture.app.repo.path().to_owned();
    let trial = fixture.app.scheduler.try_gates(repo).await.unwrap();
    let told = all_told(trial).await;
    assert!(told.contains("Over") && !told.contains("Waiting"), "{told}");
    fixture.go(1);
    fixture.go(2);
    for id in 1..3 {
        assert_eq!(fixture.end(id).await, Passed);
        let events = fixture.app.open_store().events(id_of(id)).unwrap();
        assert!(!format!("{events:?}").contains("CheckWaiting"));
    }
}

#[tokio::test]
async fn a_conversation_starts_on_a_full_disk_and_the_person_is_told() {
    let fixture = Fixture::new(RECLAIMS);
    fixture.fake.says().free = 3_140_000_000;
    fixture.fake.says().is_memory_short = true;
    let work = Work::Conversation(Some("talk".to_owned()));
    let new = NewTask::new(fixture.app.project.clone(), work);
    let task = fixture.app.scheduler.request(new).await.unwrap();
    assert!(task.state.is_active());
    fixture.go(1);
    fixture.app.end(task.id).await;
    let short = fixture.short_text();
    // Also if the agent has ended before the answer is made.
    let answer = as_requested(&fixture.app.open_store(), &task).unwrap();
    assert_eq!(crate::records::hold::warning(&answer.reason), Some(&*short));
    let created = &fixture.app.open_store().events(task.id).unwrap()[0].event;
    let says = format!("a conversation needs no slot, although {short}");
    assert!(format!("{created:?}").contains(&says), "{created:?}");

    let project = fixture.app.project.clone();
    let talks = fixture.app.scheduler.start_conversation(project, task.id);
    let talks = talks.await.unwrap();
    let warning = crate::records::hold::warning(&talks.reason);
    assert_eq!(warning, Some(&*short), "{}", talks.reason);
    fixture.app.end(task.id).await;
}

#[tokio::test]
async fn checks_that_a_person_asks_for_are_refused_with_the_reason_and_retries_wait() {
    let fixture = Fixture::new(RECLAIMS);
    fixture.built().await;
    let mut store = fixture.app.open_store();
    store
        .change_state(id_of(1), change(Passed, Failed, "test"))
        .unwrap();
    fixture.fake.says().free = 3_140_000_000;
    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);

    let recheck = scheduler.recheck(project.clone(), id_of(1), Vec::new());
    let error = recheck.await.unwrap_err().to_string();
    let short = fixture.short_text();
    assert!(error.starts_with(&short), "{error}");
    assert_eq!(fixture.task(1).state, Failed);
    // Nook makes room all the same, and then nothing waits.
    assert_eq!(fixture.held()[0].to_string(), short);
    scheduler.start_queued().await;
    assert_eq!(fixture.held(), []);

    let retry = scheduler.retry(project.clone(), id_of(1), None, None);
    let task = retry.await.unwrap();
    assert_eq!(task.state, Queued);
    assert!(task.reason.ends_with(", which waits for space on the disk"));
    assert_eq!(fixture.held()[0].to_string(), short);
}

#[tokio::test]
async fn only_what_was_refused_for_lack_of_room_is_looked_at_again() {
    let mut fixture = Fixture::new("");
    let (scheduler, project) = (fixture.app.scheduler.clone(), fixture.app.project.clone());
    let refused = |hold| Error::HeldBack { hold };
    scheduler.note_refused(&project, &refused(Hold::Others));
    scheduler.note_refused(&project, &Error::other("another one"));
    scheduler.note_refused_update(&project, Hold::Others);
    assert_eq!(fixture.held(), []);
    scheduler.note_refused(&project, &refused(Hold::Memory));
    assert_eq!(fixture.held(), [Hold::Memory]);
    scheduler.note_refused_update(&project, Hold::Memory);
    assert_eq!(fixture.held(), [Hold::Memory, Hold::Memory]);

    // There is room, so Nook tries the update again.
    fixture.look_every(OFTEN);
    let pushes = scheduler.0.to_push.notified();
    timeout(DEADLINE, pushes).await.expect("it is woken");
    until("both are forgotten", || fixture.held().is_empty()).await;
}

#[tokio::test]
async fn a_refused_update_is_forgotten_if_nothing_is_left_to_push() {
    let mut fixture = Fixture::new("");
    fixture.fake.says().free = 1_000_000_000;
    let (scheduler, project) = (fixture.app.scheduler.clone(), fixture.app.project.clone());
    scheduler.note_refused_update(&project, Hold::Memory);
    // Only that is known here, so nothing else ends the wait.
    fixture.look_every(OFTEN);
    until("it is forgotten", || fixture.held().is_empty()).await;
}

#[tokio::test]
async fn a_reason_from_when_the_task_was_queued_never_says_that_the_machine_lacks_what_it_has() {
    let fixture = Fixture::new("");
    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
    let of = |id| (project.clone(), id_of(id));
    let ask = async |request| {
        let mut answer = asked(scheduler, request).await;
        let mut tasks = answer.tasks_mut().into_iter();
        tasks.next().expect("a task is told").clone()
    };
    let told = async |id: u64| {
        let listed = listed(scheduler, project).await.0;
        let listed = listed.into_iter().find(|task| task.id == id_of(id));
        let (project, task) = of(id);
        let details = ask(Request::ShowTask { project, task }).await;
        assert_eq!(details.reason, listed.unwrap().reason);
        details.reason
    };
    fixture.fake.says().is_memory_short = true;
    // By the next request, its agent can already run.
    assert_eq!(fixture.request().await.state, Preparing);
    for _ in 0..2 {
        fixture.request().await;
    }
    assert_eq!(told(2).await, "waiting for memory");
    assert_eq!(told(3).await, "waiting for memory");

    // Another lack is not the recorded one.
    fixture.fake.says().is_memory_short = false;
    fixture.fake.says().free = 3_140_000_000;
    assert_eq!(told(2).await, "waiting for space on the disk");

    // There is room, and something else holds the tasks back.
    fixture.fake.says().free = 5_000_000_000;
    let settings = "max_parallel_total = 1\n";
    fs::write(fixture.app.nook.config_file(), settings).unwrap();
    let total = "waiting because as many tasks run over all projects as max_parallel_total \
                 allows, which is 1";
    assert_eq!(told(2).await, total);
    let (project_of, task) = of(2);
    let urgent = Request::ChangeTask {
        project: project_of.clone(),
        task,
        change: Reschedule {
            priority: Some(Priority::Urgent),
            ..Reschedule::default()
        },
    };
    let edit = Request::EditPrompt {
        project: project_of,
        task,
        new: NewPrompt {
            text: "another prompt".to_owned(),
            expects: None,
        },
    };
    for request in [urgent, edit] {
        let changed = ask(request).await;
        assert_eq!((changed.state, &*changed.reason), (Queued, total));
    }
    assert_eq!(fixture.task(2).reason, "waiting for memory", "as recorded");

    // Nothing is known without the settings.
    fs::write(fixture.app.nook.config_file(), "nonsense").unwrap();
    assert_eq!(told(2).await, "waiting for its turn");
    fs::write(fixture.app.nook.config_file(), "").unwrap();
    fixture.fake.says().is_memory_short = false;
    // Nothing holds it back any more, and it starts with the next look.
    assert_eq!(told(2).await, "waiting for its turn");

    // What is over is not corrected, whatever it says.
    let stop = scheduler.stop(project, id_of(1)).await.unwrap();
    let mut over = TaskReport::from(stop);
    over.reason = "it asked for memory".to_owned();
    scheduler.tell_why_now(project, [&mut over]);
    assert_eq!(over.reason, "it asked for memory");
}

#[tokio::test]
async fn nook_makes_room_by_itself_before_a_task_has_to_wait_for_long() {
    let mut fixture = Fixture::new(RECLAIMS);
    let out = fixture.built().await;
    fixture.fake.says().full_with = Some(out.clone());
    assert_eq!(fixture.request().await.state, Queued);

    // It does not wait for the next look.
    fixture.look_every(DEADLINE * 60);
    fixture.go(2);

    assert_eq!(fixture.end(2).await, Passed);
    assert!(!out.exists());
}

#[tokio::test]
async fn only_as_much_goes_as_is_needed_and_what_was_left_behind_goes_first() {
    let mut fixture = Fixture::new(RECLAIMS);
    let (one, two) = (fixture.built().await, fixture.built().await);
    let (nook, project) = (&fixture.app.nook, fixture.app.project.clone());
    let clean = fixture.app.scheduler.clean(project.clone(), id_of(1));
    clean.await.unwrap();
    assert!(!one.exists());
    let left = task_dir::create(nook, &project, id_of(1)).unwrap();
    fixture.fake.says().full_with = Some(left.clone());
    // Nothing that Nook can remove is on the disk with the repository, which stays full.
    let repo = fs::canonicalize(fixture.app.repo.path()).unwrap();
    fixture.fake.says().others = vec![(1, repo.clone(), 1)];
    assert_eq!(fixture.request().await.state, Queued);

    fixture.look_every(OFTEN);
    fixture.go(3);

    let only_repo = format!("the disk of {} has 0 MB free, and", repo.display());
    until("only the disk with the repository is short", || {
        fixture.held()[0].to_string().starts_with(&only_repo)
    })
    .await;
    assert!(!left.exists());
    assert!(two.exists());
    fixture.fake.says().others.clear();
    assert_eq!(fixture.end(3).await, Passed);
    assert!(two.exists());
}

#[tokio::test]
async fn nook_tries_to_make_room_again_after_a_task_ended_or_some_time() {
    let mut fixture = Fixture::new(RECLAIMS);
    let out = fixture.built().await;
    fixture.fake.says().free = 1;
    assert_eq!(fixture.request().await.state, Queued);
    fixture.look_every(OFTEN);
    until("the output goes", || !out.exists()).await;
    let looks = |fixture: &Fixture| {
        let (fake, asked) = (fixture.fake.clone(), fixture.fake.says().asked);
        async move { until("it looks", || fake.says().asked > asked + 20).await }
    };
    looks(&fixture).await;

    // Somebody builds there again.
    fs::create_dir(&out).unwrap();
    looks(&fixture).await;
    assert!(out.exists(), "it is not yet time");
    fixture.app.scheduler.0.ended.send_replace(());
    until("the output goes", || !out.exists()).await;

    looks(&fixture).await;
    fs::create_dir(&out).unwrap();
    looks(&fixture).await;
    assert!(out.exists(), "it is not yet time");
    pause();
    advance(MAKE_ROOM_AGAIN).await;
    resume();
    until("the output goes", || !out.exists()).await;
}

#[test]
fn nook_can_only_make_room_where_it_has_files() {
    let short = |place| ShortDisk {
        name: "/".to_owned(),
        free: 0,
        place,
    };
    let disk = |places: &[Place]| Hold::Disk {
        disks: places.iter().map(|&place| short(place)).collect(),
        min: 1,
        can_reclaim: true,
    };
    assert!(has_files_of_nook(&disk(&[Place::Worktrees])));
    assert!(has_files_of_nook(&disk(&[
        Place::Repository,
        Place::Temporary
    ])));
    assert!(!has_files_of_nook(&disk(&[Place::Repository])));
    assert!(!has_files_of_nook(&Hold::Memory));
}

#[tokio::test]
async fn after_a_restart_the_task_still_waits_and_then_starts() {
    let mut fixture = Fixture::new("");
    fixture.fake.says().free = 1;
    fixture.request().await;
    let environment = [("PATH", system_path())].into_iter().collect();
    let supervisor = Arc::new(Supervisor::new());
    supervisor.room().measure_with(fixture.fake.clone());
    fixture.app.scheduler = Scheduler::new(fixture.app.nook.clone(), supervisor, environment);
    assert_eq!(fixture.held(), []);

    fixture.app.scheduler.start_queued().await;
    assert_eq!(fixture.held().len(), 1);
    assert_eq!(fixture.task(1).state, Queued);
    fixture.look_every(OFTEN);
    fixture.fake.says().free = 5_000_000_000;
    fixture.go(1);
    assert_eq!(fixture.end(1).await, Passed);
}

#[tokio::test]
async fn a_task_still_waits_while_its_settings_or_the_store_cannot_be_read_and_then_starts() {
    let mut fixture = Fixture::new("");
    fixture.fake.says().free = 1;
    fixture.request().await;
    // The person makes a mistake when they lower the least free space.
    let settings = fixture.app.nook.config_file();
    fs::write(&settings, "min_free_disk = 1GB").unwrap();
    fixture.app.scheduler.start_queued().await;
    assert_eq!(fixture.held().len(), 1);

    // The store fails, as on a full disk.
    let database = fixture.app.nook.database(&fixture.app.project);
    let aside = database.with_extension("aside");
    fs::rename(&database, &aside).unwrap();
    fs::create_dir(&database).unwrap();
    fixture.app.scheduler.start_queued().await;
    assert_eq!(fixture.held().len(), 1);
    fs::remove_dir(&database).unwrap();
    fs::rename(&aside, &database).unwrap();

    fixture.look_every(OFTEN);
    fs::write(&settings, "min_free_disk = \"1MB\"").unwrap();
    fixture.fake.says().free = 1_000_000;
    fixture.go(1);
    assert_eq!(fixture.end(1).await, Passed);
}

#[tokio::test]
async fn several_tasks_that_are_created_at_once_say_that_they_wait_for_room() {
    let fixture = Fixture::new("");
    fixture.fake.says().free = 1;
    let planned = |prompt: &str| PlannedTask {
        prompt: Some(prompt.to_owned()),
        ..PlannedTask::default()
    };
    let tasks = vec![planned("one"), planned("two")];
    let scheduler = &fixture.app.scheduler;
    let requested = scheduler.request_all(fixture.app.project.clone(), tasks, false, None);
    let Response::TasksRequested { tasks } = requested.await.unwrap() else {
        panic!("they are created");
    };
    for requested in tasks {
        assert_eq!(requested.task.state, Queued);
        assert_eq!(requested.task.reason, "waiting for space on the disk");
    }
    assert_eq!(fixture.held().len(), 1);
}

#[tokio::test]
async fn who_follows_the_project_hears_when_its_tasks_wait_for_room() {
    let fixture = Fixture::new(RECLAIMS);
    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
    let mut follows = scheduler.subscribe(project.clone(), None).await.unwrap();
    let mut live = LiveTasks::default();
    for message in follows.next().await.unwrap() {
        live.apply(message);
    }
    let no_room = |live: &LiveTasks| -> Vec<Option<NoRoom>> {
        live.tasks()
            .map(|task| task.no_room.as_deref().cloned())
            .collect()
    };

    fixture.fake.says().free = 3_140_000_000;
    fixture.request().await;
    let expected = NoRoom {
        reason: fixture.short_text(),
        short: format!("3.1 GB free on {}", fixture.app.nook.root().display()),
    };
    while no_room(&live) != [Some(expected.clone())] {
        let next = timeout(DEADLINE, follows.next()).await;
        next.expect("it is told")
            .unwrap()
            .into_iter()
            .for_each(|it| live.apply(it));
    }

    // A conversation waits for no room, also while it is queued.
    let mut of_talk = live.clone();
    let mut talk = of_talk.tasks().next().unwrap().clone();
    talk.talks = true;
    let tasks = vec![talk];
    of_talk.apply(Response::Snapshot(Snapshot { seq: 1, tasks }));
    assert_eq!(no_room(&of_talk), [None]);

    // Nothing is recorded when only the room changes, and who waits already is told.
    let told = Response::NoRoom {
        no_room: Some(Hold::Memory.no_room()),
    };
    {
        let mut next = pin!(follows.next());
        // The time passes at once when all wait.
        pause();
        let waits = timeout(DEADLINE, &mut next).await;
        assert!(waits.is_err(), "there is nothing to tell yet");
        resume();
        scheduler.note_held(project, Some(Hold::Memory));
        let next = timeout(DEADLINE, next).await.expect("it is told");
        assert_eq!(next.unwrap(), [told]);
    }
    scheduler.note_held(project, None);
    let next = timeout(DEADLINE, follows.next()).await.expect("it is told");
    assert_eq!(next.unwrap(), [Response::NoRoom { no_room: None }]);
    live.apply(Response::NoRoom { no_room: None });
    assert_eq!(no_room(&live), [None]);
}

/// The tasks 1 and 2, whose agents work.
async fn two_that_work() -> Fixture {
    let fixture = Fixture::new("");
    for _ in 0..2 {
        assert_eq!(fixture.request().await.state, Preparing);
    }
    fixture.fake.says().is_memory_short = true;
    fixture
}

#[tokio::test]
async fn a_gate_waits_for_memory_without_using_up_its_time_and_starts_when_there_is_some() {
    let fixture = two_that_work().await;
    fixture.go(2);
    fixture.until_waiting(2).await;

    pause();
    advance(Duration::from_secs(61)).await;
    resume();
    let task = fixture.task(2);
    assert_eq!(task.state, Verifying);
    assert!(task.waiting_check.is_some());

    fixture.fake.says().is_memory_short = false;
    pause();
    advance(LOOK_AGAIN).await;
    resume();
    assert_eq!(fixture.end(2).await, Passed);
}

#[tokio::test]
async fn gates_of_which_nothing_else_works_do_not_wait_for_ever() {
    let fixture = two_that_work().await;
    fixture.go(2);
    fixture.until_waiting(2).await;
    fixture.go(1);
    assert_eq!(fixture.end(1).await, Passed);
    assert_eq!(fixture.end(2).await, Passed);
}

/// Waits until nothing of Nook counts as at work, although tasks are active.
async fn until_all_rest(fixture: &Fixture) {
    let room = fixture.app.scheduler.supervisor().room();
    until("all rest", || !room.is_at_work()).await;
}

#[tokio::test]
async fn nothing_waits_for_memory_because_of_a_conversation() {
    let fixture = Fixture::new("");
    fixture.fake.says().is_memory_short = true;
    let work = Work::Conversation(Some("talk".to_owned()));
    let new = NewTask::new(fixture.app.project.clone(), work);
    fixture.app.scheduler.request(new).await.unwrap();
    until_all_rest(&fixture).await;
    assert!(fixture.task(1).state.is_active());
    assert_eq!(fixture.request().await.state, Preparing);
    fixture.go(2);
    assert_eq!(fixture.end(2).await, Passed);
    fixture.go(1);
    fixture.end(1).await;
}

#[tokio::test]
async fn nothing_waits_for_memory_because_of_a_stopped_project() {
    let fixture = Fixture::new("");
    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
    assert_eq!(fixture.request().await.state, Preparing);
    until("the agent works", || fixture.task(1).state == Running).await;
    assert!(scheduler.supervisor().room().is_at_work());
    let stop = scheduler.stop_project(project.clone(), None, false);
    stop.await.unwrap();
    fixture.go(1);
    until_all_rest(&fixture).await;
    assert_eq!(fixture.task(1).state, Verifying);
    scheduler.start_project(project.clone()).await.unwrap();
    assert_eq!(fixture.end(1).await, Passed);
}

#[tokio::test]
async fn nothing_waits_for_memory_because_of_gates_that_wait_for_their_turn() {
    let fixture = Fixture::new("exclusive = true\n");
    let turn = fixture.join_the_line();
    for _ in 0..2 {
        assert_eq!(fixture.request().await.state, Preparing);
    }
    fixture.fake.says().is_memory_short = true;
    fixture.go(1);
    fixture.go(2);
    until_all_rest(&fixture).await;
    assert_eq!(fixture.task(1).state, Verifying);
    assert_eq!(fixture.task(2).state, Verifying);
    drop(turn);
    assert_eq!(fixture.end(2).await, Passed);
    assert_eq!(fixture.end(1).await, Passed);
}

#[tokio::test]
async fn an_exclusive_gate_that_waits_for_memory_leaves_the_turn_to_others_and_takes_it_again() {
    let fixture = Fixture::new("exclusive = true\n");
    for _ in 0..2 {
        assert_eq!(fixture.request().await.state, Preparing);
    }
    fixture.fake.says().is_memory_short = true;
    fixture.go(2);
    fixture.until_waiting(2).await;
    // A gate before the end of an agent does not wait for memory, and could run now.
    let turn = fixture.join_the_line();
    until("the turn is free", || turn.waits_for().is_none()).await;

    // Nothing else works any more, but another gate has the turn.
    fixture.go(1);
    until("it waits for the turn", || {
        let waiting = fixture.task(2).waiting_check;
        waiting.is_some_and(|waiting| matches!(waiting.waits_for, WaitsFor::Task(_)))
    })
    .await;
    drop(turn);
    assert_eq!(fixture.end(2).await, Passed);
    assert_eq!(fixture.end(1).await, Passed);
}

#[tokio::test]
async fn nothing_waits_for_memory_because_of_a_trial_that_waits_for_its_turn() {
    let fixture = Fixture::new("exclusive = true\n");
    let turn = fixture.join_the_line();
    fixture.fake.says().is_memory_short = true;
    let repo = fixture.app.repo.path().to_owned();
    let mut trial = fixture.app.scheduler.try_gates(repo).await.unwrap();
    told_until(&mut trial, "waits_for: Task").await;
    until_all_rest(&fixture).await;
    drop(turn);
    let told = all_told(trial).await;
    assert!(!told.contains("Memory"), "{told}");
    assert!(told.contains("Over"), "{told}");
}

#[tokio::test]
async fn an_exclusive_gate_of_a_trial_that_waits_for_memory_leaves_the_turn_to_others() {
    let fixture = Fixture::new("exclusive = true\n");
    assert_eq!(fixture.request().await.state, Preparing);
    fixture.fake.says().is_memory_short = true;
    let repo = fixture.app.repo.path().to_owned();
    let mut trial = fixture.app.scheduler.try_gates(repo).await.unwrap();
    told_until(&mut trial, "waits_for: Memory").await;
    let turn = fixture.join_the_line();
    until("the turn is free", || turn.waits_for().is_none()).await;
    fixture.go(1);
    told_until(&mut trial, "waits_for: Task").await;
    drop(turn);
    assert_eq!(fixture.end(1).await, Passed);
    let told = all_told(trial).await;
    assert!(told.contains("Over"), "{told}");
}

#[tokio::test]
async fn a_task_whose_gate_waits_for_memory_can_be_stopped() {
    let fixture = two_that_work().await;
    fixture.go(2);
    fixture.until_waiting(2).await;
    let stop = fixture.app.scheduler.stop(&fixture.app.project, id_of(2));
    let stopped = timeout(DEADLINE, stop).await.expect("the wait ends");
    let stopped = stopped.unwrap();
    assert_eq!(stopped.state, Broken);
    assert_eq!(stopped.waiting_check, None);
}

#[tokio::test]
async fn a_trial_of_the_gates_waits_for_memory_and_says_so() {
    let fixture = Fixture::new("");
    assert_eq!(fixture.request().await.state, Preparing);
    fixture.fake.says().is_memory_short = true;
    let repo = fixture.app.repo.path().to_owned();
    let mut trial = fixture.app.scheduler.try_gates(repo).await.unwrap();
    let waits = "Waiting { step: Gate(\"test\"), waits_for: Memory { memory: true } }";
    told_until(&mut trial, waits).await;
    // The task ends, and the trial is alone.
    fixture.go(1);
    told_until(&mut trial, "Started { step: Gate(\"test\") }").await;
    told_until(&mut trial, "Over").await;
}

/// Without it, Nook would look again and again although nothing waits.
#[test]
fn nothing_is_held_only_without_queued_tasks_and_updates_that_wait() {
    let name = || "app".parse::<ProjectName>().unwrap();
    let waits = || BTreeMap::from([(name(), Hold::Memory)]);
    assert!(Held::default().is_empty());
    let queued = Held {
        queued: waits(),
        ..Held::default()
    };
    let updates = Held {
        updates: waits(),
        ..Held::default()
    };
    assert!(!queued.is_empty() && !updates.is_empty());
}
