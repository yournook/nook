//! Tests of the subscription of a client to the events of a project, through
//! the daemon binary and its socket.

mod common;

use std::collections::BTreeMap;
use std::fmt::{Debug, Write as _};
use std::io::{self, BufRead, BufReader, Write};
use std::num::NonZeroUsize;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use common::{LONG, error_code, open_gate, task_id};
use nook_core::event::{CheckStarted, Event, RecordedEvent};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response, Snapshot};
use nook_core::scheduler::{NewTask, Work};
use nook_core::status::TaskReport;
use nook_core::stop::Stop;
use nook_core::store::EventStore;
use nook_core::subscription::Slots;
use nook_core::task::{Task, TaskId, TaskState};
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, wait_until, wait_until_exists};
use rustix::process::{Pid, Signal, kill_process};

/// A `nook daemon run` process. It is stopped when the guard is dropped, so
/// that a failing test leaves neither it nor the agents it runs behind.
struct Daemon(Child);

impl Daemon {
    fn start(home: &TempHome) -> Self {
        let mut daemon = Self(home.start_daemon(env!("CARGO_BIN_EXE_nook")));
        let lock = home.nook_dir().join("daemon.lock");
        let pid = daemon.0.id().to_string();
        wait_until(LONG, || {
            home.assert_daemon_runs(&mut daemon.0);
            match std::fs::read_to_string(&lock) {
                Ok(content) if content.trim() == pid => Ok(()),
                other => Err(format!("the lock file holds {other:?}")),
            }
        });
        daemon
    }

    fn terminate(&self) {
        let pid = Pid::from_raw(self.0.id().cast_signed()).expect("the pid is valid");
        // An error means that the daemon is gone.
        let _ = kill_process(pid, Signal::TERM);
    }

    fn wait_for_exit(&mut self) -> ExitStatus {
        wait_until(LONG, || self.0.try_wait().unwrap().ok_or("still running"))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.terminate();
        let deadline = std::time::Instant::now() + LONG;
        while self.0.try_wait().is_ok_and(|status| status.is_none()) {
            if std::time::Instant::now() >= deadline {
                let _ = self.0.kill();
                let _ = self.0.wait();
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A connection to the daemon. Reads time out, so a daemon that says nothing
/// fails the test instead of hanging it.
struct Client(BufReader<UnixStream>);

impl Client {
    fn send(&mut self, request: &Request) {
        let mut line = serde_json::to_vec(request).expect("a request serializes");
        line.push(b'\n');
        self.0
            .get_mut()
            .write_all(&line)
            .expect("the request should be sent");
    }

    /// The next message, `None` if the daemon closed the connection, or an error
    /// if neither came in time.
    fn read(&mut self) -> io::Result<Option<Response>> {
        let mut line = String::new();
        self.0.read_line(&mut line)?;
        // A line that the daemon had not finished when it closed is no message.
        Ok(line.ends_with('\n').then(|| {
            serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line:?}"))
        }))
    }

    /// The next message, or `None` if the daemon closed the connection.
    #[track_caller]
    fn try_receive(&mut self) -> Option<Response> {
        self.read()
            .expect("a message or the end of the stream should come")
    }

    #[track_caller]
    fn receive(&mut self) -> Response {
        self.try_receive()
            .expect("the daemon should not have closed the connection")
    }

    #[track_caller]
    fn request(&mut self, request: &Request) -> Response {
        self.send(request);
        match self.read() {
            Ok(Some(response)) => response,
            other => panic!("no answer to {}: {other:?}", shortened(request)),
        }
    }

    fn run(&mut self, project: &ProjectName, prompt: &str) -> TaskReport {
        let new = NewTask::new(project.clone(), Work::Prompt(prompt.to_owned()));
        let response = self.request(&Request::Run(new));
        let Response::Task(task) = response else {
            panic!("expected a task, got {response:?}");
        };
        task
    }

    fn interrupt(&mut self, project: &ProjectName, task: TaskId) {
        let response = self.request(&Request::Interrupt {
            project: project.clone(),
            task,
        });
        assert_eq!(response, Response::InterruptRequested);
    }

    /// Waits until the task has ended.
    fn wait(&mut self, project: &ProjectName, task: TaskId) -> TaskReport {
        let response = self.request(&Request::Wait {
            project: project.clone(),
            task,
        });
        let Response::Task(task) = response else {
            panic!("expected a task, got {response:?}");
        };
        task
    }

    /// Asks to follow `project`, and reads nothing.
    fn send_subscribe(&mut self, project: &ProjectName, after: Option<u64>) {
        self.send(&Request::Subscribe {
            project: project.clone(),
            after,
        });
    }
}

/// What a subscription has delivered, checked as it arrives: the snapshot
/// comes first, and the events follow each other without a gap or a repeat.
struct Received {
    snapshot: Option<(u64, Vec<Task>)>,
    events: Vec<RecordedEvent>,
    slots: Vec<Slots>,
    stops: Vec<Option<Stop>>,
    /// The sequence number that the last message ends at.
    seq: u64,
}

impl Received {
    /// What a subscription with `after` delivers.
    fn after(after: Option<u64>) -> Self {
        Self {
            snapshot: None,
            events: Vec::new(),
            slots: Vec::new(),
            stops: Vec::new(),
            seq: after.unwrap_or(0),
        }
    }

    fn absorb(&mut self, response: Response) {
        match response {
            Response::Snapshot(Snapshot { seq, tasks }) => {
                assert!(
                    self.snapshot.is_none() && self.events.is_empty() && self.slots.is_empty(),
                    "a snapshot comes first, and only once"
                );
                self.seq = seq;
                self.snapshot = Some((seq, tasks));
            }
            Response::Event(event) => {
                assert_eq!(event.seq, self.seq + 1, "an event is missing or repeated");
                self.seq = event.seq;
                self.events.push(*event);
            }
            Response::Slots(slots) => self.slots.push(slots),
            Response::ProjectStop { stop } => self.stops.push(stop),
            // An activity comes at any time while a task runs.
            Response::RetryStop { stop: None }
            | Response::IssueSync { .. }
            | Response::Activity { .. }
            | Response::NoRoom { .. }
            | Response::RulesPutOff { .. }
            | Response::TasksNotClosed { .. }
            | Response::Conflicts { .. }
            | Response::WorktreesDisk { .. } => {}
            other => panic!("unexpected message {other:?}"),
        }
    }

    /// Reads messages until `done` holds, which `wanted` describes.
    #[track_caller]
    fn read_until(&mut self, client: &mut Client, wanted: &str, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            match client.read() {
                Ok(Some(response)) => self.absorb(response),
                Ok(None) => panic!(
                    "the daemon closed the connection before {wanted}, after {}",
                    self.summary()
                ),
                Err(error) => panic!(
                    "no message came while waiting for {wanted} ({error}), after {}",
                    self.summary()
                ),
            }
        }
    }

    /// Reads messages until the event `seq` has come.
    #[track_caller]
    fn read_to(&mut self, client: &mut Client, seq: u64) {
        self.read_until(client, &format!("event {seq}"), |received| {
            received.seq >= seq
        });
    }

    /// Everything that was received, with one line for each event.
    fn summary(&self) -> String {
        let snapshot = self
            .snapshot
            .as_ref()
            .map(|(seq, tasks)| (seq, tasks.len()));
        let mut text = format!(
            "a snapshot (event, tasks) {snapshot:?}, {:?}, and {} events:",
            self.slots,
            self.events.len()
        );
        for recorded in &self.events {
            write!(
                text,
                "\n{} task {}: {}",
                recorded.seq,
                recorded.task,
                shortened(&recorded.event)
            )
            .expect("writing to a string does not fail");
        }
        text
    }

    fn snapshot_seq(&self) -> u64 {
        self.snapshot
            .as_ref()
            .expect("the subscription started with a snapshot")
            .0
    }

    /// The number of tasks that have ended, according to the snapshot and the
    /// events.
    fn ended_tasks(&self) -> usize {
        let in_snapshot = self
            .snapshot
            .iter()
            .flat_map(|(_, tasks)| tasks)
            .filter(|task| task.state.is_finished())
            .count();
        let since = self
            .events
            .iter()
            .filter(|recorded| {
                matches!(&recorded.event, Event::StateChanged(change) if change.to.is_finished())
            })
            .count();
        in_snapshot + since
    }

    fn has_event(&self, wanted: impl Fn(&RecordedEvent) -> bool) -> bool {
        self.events.iter().any(wanted)
    }
}

/// `value` for a message of a test, without the rest of a long prompt.
fn shortened(value: &impl Debug) -> String {
    let text = format!("{value:?}");
    match text.char_indices().nth(200) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

/// A registered project.
struct Project {
    name: ProjectName,
    repo: TestRepo,
    nook: NookDir,
    /// The script of the agent.
    agent: PathBuf,
}

impl Project {
    fn store(&self) -> EventStore {
        EventStore::open(&self.nook, &self.name).expect("the store should open")
    }

    /// Every event of the project, ordered by sequence number.
    fn events(&self) -> Vec<RecordedEvent> {
        let mut events = self
            .store()
            .events_after(0, 1_000_000)
            .expect("the events should be read");
        events.sort_by_key(|recorded| recorded.seq);
        events
    }

    /// The events after `seq`.
    fn events_after(&self, seq: u64) -> Vec<RecordedEvent> {
        self.events()
            .into_iter()
            .filter(|recorded| recorded.seq > seq)
            .collect()
    }

    fn last_seq(&self) -> u64 {
        self.store().last_seq().expect("the last event is read")
    }

    fn write_config(&self, max_parallel: usize, checks: &[(&str, &str)]) {
        self.repo
            .write_nook_toml(&nook_toml(&self.agent, max_parallel, checks));
    }
}

fn nook_toml(agent: &Path, max_parallel: usize, checks: &[(&str, &str)]) -> String {
    let mut text = format!(
        "max_parallel = {max_parallel}\n\
         [[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n",
        agent.display()
    );
    for (name, command) in checks {
        writeln!(text, "[[gate]]\nname = \"{name}\"\ncommand = \"{command}\"")
            .expect("writing to a string does not fail");
    }
    text
}

/// A shell command that waits until `path` exists.
fn wait_for(path: &Path) -> String {
    wait_until_exists(&format!("'{}'", path.display()))
}

/// A home with a daemon and the projects registered in it.
struct World {
    home: TempHome,
    daemon: Daemon,
    nook: NookDir,
}

impl World {
    fn new() -> Self {
        let home = TempHome::new();
        let daemon = Daemon::start(&home);
        let nook = NookDir::new(home.nook_dir());
        Self { home, daemon, nook }
    }

    /// Registers the project `name`, whose agent runs `agent`, with one
    /// check `true` unless `checks` names others.
    fn project(
        &self,
        name: &str,
        agent: &FakeAgent,
        max_parallel: usize,
        checks: &[(&str, &str)],
    ) -> Project {
        let dir = self.home.path().join(name);
        std::fs::create_dir_all(&dir).expect("the project directory should be created");
        let script = agent.write_to(&dir);
        let repo = TestRepo::init(dir.join("repo"));
        repo.set_user();
        let project = Project {
            name: name.parse().expect("the name is valid"),
            repo,
            nook: self.nook.clone(),
            agent: script.path().to_owned(),
        };
        let checks = if checks.is_empty() {
            &[("test", "true")]
        } else {
            checks
        };
        project.write_config(max_parallel, checks);
        project.repo.commit("initial commit");
        self.home.register_project(name, project.repo.path());
        project
    }

    /// A connection that has shaken hands.
    fn client(&mut self) -> Client {
        let socket = self.home.nook_dir().join("daemon.sock");
        let stream = wait_until(LONG, || {
            self.home.assert_daemon_runs(&mut self.daemon.0);
            UnixStream::connect(&socket).map_err(|error| format!("cannot connect: {error}"))
        });
        stream
            .set_read_timeout(Some(LONG))
            .expect("the read timeout should be set");
        let mut client = Client(BufReader::new(stream));
        let response = client.request(&Request::Hello {
            protocol: PROTOCOL_VERSION,
        });
        assert!(matches!(response, Response::Welcome { .. }), "{response:?}");
        client
    }

    /// A connection that follows `project`.
    fn subscriber(&mut self, project: &Project, after: Option<u64>) -> Client {
        let mut client = self.client();
        client.send_subscribe(&project.name, after);
        client
    }

    /// A path in the home for a file that a test creates to open a gate.
    fn gate(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }
}

fn limit(max_parallel: usize) -> Option<NonZeroUsize> {
    NonZeroUsize::new(max_parallel)
}

/// Creates `count` tasks that wait for a free slot, each with a prompt of
/// 20 KB, and interrupts each while it is queued.
fn queue_and_cancel(client: &mut Client, project: &ProjectName, count: usize) {
    for number in 0..count {
        let prompt = format!("{number:03} {}", "x".repeat(20 * 1024));
        let task = client.run(project, &prompt);
        assert_eq!(task.state, TaskState::Queued, "{task:?}");
        client.interrupt(project, task.id);
    }
}

#[test]
fn a_client_that_subscribes_while_tasks_are_created_gets_every_event_once() {
    let mut world = World::new();
    let project = world.project("app", &FakeAgent::new(), 2, &[]);
    let mut creator = world.client();
    let mut subscriber = world.client();
    let mut control = world.client();
    let (created, creations) = mpsc::channel();

    thread::scope(|scope| {
        scope.spawn(|| {
            for number in 1..=8_u64 {
                creator.run(&project.name, &format!("task {number}"));
                created.send(number).expect("the test is listening");
            }
        });
        // Some tasks exist before the subscription, and the rest come after.
        for _ in 0..3 {
            creations
                .recv_timeout(LONG)
                .expect("a task should be created");
        }
        subscriber.send_subscribe(&project.name, None);
        let mut received = Received::after(None);
        received.read_until(&mut subscriber, "the end of 8 tasks", |received| {
            received.ended_tasks() == 8
        });
        for number in 1..=8 {
            control.wait(&project.name, task_id(number));
        }
        // Something is recorded after the end of a task too.
        received.read_to(&mut subscriber, project.last_seq());

        let snapshot_seq = received.snapshot_seq();
        assert_eq!(received.events, project.events_after(snapshot_seq));
        let (_, tasks) = received.snapshot.as_ref().expect("a snapshot came");
        let mut expected = BTreeMap::new();
        for recorded in project.events() {
            if recorded.seq > snapshot_seq {
                break;
            }
            match recorded.event {
                Event::TaskCreated(created) => {
                    expected.insert(recorded.task, (created.state, recorded.recorded_at));
                }
                Event::StateChanged(change) => {
                    expected.insert(recorded.task, (change.to, recorded.recorded_at));
                }
                _ => {}
            }
        }
        let in_snapshot: BTreeMap<_, _> = tasks
            .iter()
            .map(|task| (task.id, (task.state, task.state_since)))
            .collect();
        assert_eq!(in_snapshot, expected);
        assert!(
            !received.slots.is_empty(),
            "the slots come with the snapshot"
        );
    });
}

#[test]
fn a_client_that_resumes_after_its_last_event_gets_exactly_the_missed_ones() {
    let mut world = World::new();
    let project = world.project("app", &FakeAgent::new(), 1, &[]);
    let mut control = world.client();
    let mut subscriber = world.subscriber(&project, None);
    let mut seen = Received::after(None);
    let first = control.run(&project.name, "first").id;
    control.wait(&project.name, first);
    seen.read_until(&mut subscriber, "the end of the first task", |received| {
        received.ended_tasks() == 1
    });
    let last_seen = seen.seq;
    drop(subscriber);

    let second = control.run(&project.name, "second").id;
    let third = control.run(&project.name, "third").id;
    control.wait(&project.name, second);
    control.wait(&project.name, third);
    let last = project.last_seq();
    assert!(last > last_seen, "events happened meanwhile");

    let mut resumed = world.subscriber(&project, Some(last_seen));
    let mut missed = Received::after(Some(last_seen));
    missed.read_to(&mut resumed, last);

    assert_eq!(
        missed.snapshot, None,
        "a resumed subscription has no snapshot"
    );
    assert_eq!(missed.events, project.events_after(last_seen));
    // With nothing missed, the first message is the slots.
    let mut caught_up = world.subscriber(&project, Some(last));
    assert!(matches!(caught_up.receive(), Response::Slots(_)));
}

#[test]
fn a_client_that_never_reads_delays_neither_the_tasks_nor_another_client() {
    let mut world = World::new();
    let gate = world.gate("gate");
    let agent = FakeAgent::new().step(Step::WaitForFile(gate.clone()));
    let project = world.project("app", &agent, 1, &[]);
    let mut control = world.client();
    let mut stalled = world.subscriber(&project, None);
    let first = control.run(&project.name, "first").id;
    queue_and_cancel(&mut control, &project.name, 60);

    open_gate(&gate);
    let ended = control.wait(&project.name, first);

    assert_eq!(ended.state, TaskState::NeedsReview, "{ended:?}");
    let last = project.last_seq();
    let mut other = world.subscriber(&project, Some(0));
    let mut other_received = Received::after(Some(0));
    other_received.read_to(&mut other, last);
    assert_eq!(other_received.events, project.events());
    // Nothing was lost for the client that did not read.
    let mut late = Received::after(None);
    late.read_to(&mut stalled, last);
    assert_eq!(late.events, project.events_after(late.snapshot_seq()));
    assert_eq!(late.seq, last);
}

#[test]
fn a_client_gets_only_the_events_of_the_project_it_follows() {
    let mut world = World::new();
    let alpha = world.project("alpha", &FakeAgent::new(), 1, &[]);
    let beta = world.project("beta", &FakeAgent::new(), 1, &[]);
    let mut control = world.client();
    let mut subscriber = world.subscriber(&alpha, None);

    let in_beta = control.run(&beta.name, "in beta").id;
    let in_alpha = control.run(&alpha.name, "in alpha").id;
    control.wait(&beta.name, in_beta);
    control.wait(&alpha.name, in_alpha);

    let mut received = Received::after(None);
    received.read_to(&mut subscriber, alpha.last_seq());
    assert_eq!(received.events, alpha.events_after(received.snapshot_seq()));
    assert!(beta.last_seq() > 0, "the other project recorded events too");
    let prompts: Vec<_> = received
        .events
        .iter()
        .filter_map(|recorded| match &recorded.event {
            Event::TaskCreated(created) => created.prompt.clone(),
            _ => None,
        })
        .collect();
    assert!(!prompts.contains(&"in beta".to_owned()), "{prompts:?}");
}

#[test]
fn one_client_follows_two_projects_with_two_connections() {
    let mut world = World::new();
    let alpha = world.project("alpha", &FakeAgent::new(), 1, &[]);
    let beta = world.project("beta", &FakeAgent::new(), 2, &[]);
    let mut control = world.client();
    let mut in_alpha = world.subscriber(&alpha, None);
    let mut in_beta = world.subscriber(&beta, None);

    let alpha_task = control.run(&alpha.name, "one").id;
    let beta_tasks = [
        control.run(&beta.name, "one").id,
        control.run(&beta.name, "two").id,
    ];
    control.wait(&alpha.name, alpha_task);
    for task in beta_tasks {
        control.wait(&beta.name, task);
    }

    let mut alpha_received = Received::after(None);
    alpha_received.read_to(&mut in_alpha, alpha.last_seq());
    let mut beta_received = Received::after(None);
    beta_received.read_to(&mut in_beta, beta.last_seq());
    assert_eq!(
        alpha_received.events,
        alpha.events_after(alpha_received.snapshot_seq())
    );
    assert_eq!(
        beta_received.events,
        beta.events_after(beta_received.snapshot_seq())
    );
}

#[test]
fn the_stream_ends_when_the_daemon_stops_even_for_a_client_that_does_not_read() {
    let mut world = World::new();
    let never = world.gate("never");
    let agent = FakeAgent::new().step(Step::WaitForFile(never));
    let project = world.project("app", &agent, 1, &[]);
    let mut control = world.client();
    let mut stalled = world.subscriber(&project, None);
    let mut reading = world.subscriber(&project, None);
    let running = control.run(&project.name, "runs until the daemon stops").id;
    queue_and_cancel(&mut control, &project.name, 30);
    let mut received = Received::after(None);
    received.read_until(&mut reading, "the start of the agent", |received| {
        // The snapshot can be from after it.
        let mut in_snapshot = received.snapshot.iter().flat_map(|(_, tasks)| tasks);
        in_snapshot.any(|task| task.id == running && task.state == TaskState::Running)
            || received.has_event(|recorded| {
                matches!(&recorded.event, Event::StateChanged(change)
                    if recorded.task == running && change.to == TaskState::Running)
            })
    });

    world.daemon.terminate();

    while let Some(response) = reading.try_receive() {
        received.absorb(response);
    }
    let status = world.daemon.wait_for_exit();
    assert!(status.success(), "{status}");
    // The client that did not read gets what was pending, then the end.
    let mut pending = Received::after(None);
    while let Some(response) = stalled.try_receive() {
        pending.absorb(response);
    }
}

#[test]
fn a_client_sees_the_name_and_position_of_the_check_that_runs() {
    let mut world = World::new();
    let (first_gate, second_gate) = (world.gate("first"), world.gate("second"));
    let (first, second) = (wait_for(&first_gate), wait_for(&second_gate));
    let checks = [("lint", first.as_str()), ("test", second.as_str())];
    let project = world.project("app", &FakeAgent::new(), 1, &checks);
    let mut control = world.client();
    let mut subscriber = world.subscriber(&project, None);
    let mut received = Received::after(None);
    let task = control.run(&project.name, "check it").id;
    let started = |number: u32| {
        move |received: &Received| {
            received.has_event(|recorded| {
                matches!(&recorded.event, Event::CheckStarted(started) if started.number == number)
            })
        }
    };
    let overview = |client: &mut Client| {
        let mut fresh = Received::after(None);
        fresh.absorb(client.receive());
        let (_, tasks) = fresh.snapshot.expect("a snapshot came first");
        tasks
            .into_iter()
            .find(|overview| overview.id == task)
            .expect("the task is in the snapshot")
    };
    let running_check = |number, name: &str| {
        Some(CheckStarted {
            name: name.to_owned(),
            number,
            total: 2,
        })
    };

    received.read_until(&mut subscriber, "the start of check 1", started(1));
    // The first check waits for its file, so it still runs.
    let mut fresh = world.subscriber(&project, None);
    let during_first = overview(&mut fresh);
    assert_eq!(during_first.state, TaskState::Verifying);
    assert_eq!(during_first.running_check, running_check(1, "lint"));
    assert_eq!(during_first.prompt.as_deref(), Some("check it"));
    open_gate(&first_gate);
    received.read_until(&mut subscriber, "the start of check 2", started(2));
    let mut fresh = world.subscriber(&project, None);
    assert_eq!(overview(&mut fresh).running_check, running_check(2, "test"));
    open_gate(&second_gate);
    let ended = control.wait(&project.name, task);
    assert_eq!(ended.state, TaskState::NeedsReview);

    let mut fresh = world.subscriber(&project, None);
    let ended = overview(&mut fresh);
    assert_eq!(ended.state, TaskState::NeedsReview);
    assert_eq!(ended.running_check, None);
    received.read_to(&mut subscriber, project.last_seq());
    assert_eq!(
        received.events,
        project.events_after(received.snapshot_seq())
    );
}

#[test]
fn the_slots_follow_the_tasks_and_a_new_limit_shows_with_the_next_event() {
    let mut world = World::new();
    let gate = world.gate("gate");
    let agent = FakeAgent::new().step(Step::WaitForFile(gate.clone()));
    let project = world.project("app", &agent, 2, &[]);
    let mut control = world.client();
    let mut subscriber = world.subscriber(&project, None);
    let mut received = Received::after(None);
    // The first message is the snapshot, and the slots come with it.
    received.read_until(&mut subscriber, "the first slots", |received| {
        !received.slots.is_empty()
    });
    assert_eq!(
        received.slots,
        [Slots {
            max_parallel: limit(2),
            used: 0,
        }]
    );

    for prompt in ["one", "two", "three"] {
        control.run(&project.name, prompt);
    }
    // Both agents run, which is when the last event of the two tasks is in.
    let agents_run = |received: &Received| {
        let agents = received
            .events
            .iter()
            .filter(|recorded| matches!(recorded.event, Event::AgentStarted(_)))
            .count();
        let third_queued = received.has_event(|recorded| {
            recorded.task == task_id(3) && matches!(recorded.event, Event::TaskCreated(_))
        });
        agents == 2 && third_queued && received.slots.iter().any(|slots| slots.used == 2)
    };
    received.read_until(
        &mut subscriber,
        "two running agents, a third task, and two used slots",
        agents_run,
    );
    assert!(
        received
            .slots
            .iter()
            .all(|slots| slots.max_parallel == limit(2))
    );

    project.write_config(3, &[("test", "true")]);
    project.repo.commit("raise the limit");
    let before = received.events.len();
    control.run(&project.name, "four");
    received.read_until(&mut subscriber, "the new limit", |received| {
        received
            .slots
            .iter()
            .any(|slots| slots.max_parallel == limit(3))
    });
    let since = &received.events[before..];
    assert!(
        since.iter().any(|recorded| recorded.task == task_id(4)),
        "the new limit came with the next event: {since:?}"
    );

    open_gate(&gate);
    received.read_until(
        &mut subscriber,
        "the end of 4 tasks and no used slot",
        |received| {
            received.ended_tasks() == 4
                && received.slots.last().is_some_and(|slots| slots.used == 0)
        },
    );
    for number in 1..=4 {
        control.wait(&project.name, task_id(number));
    }
    received.read_to(&mut subscriber, project.last_seq());
    assert_eq!(
        received.events,
        project.events_after(received.snapshot_seq())
    );
}

#[test]
fn a_client_hears_of_a_stop_and_a_start_once_also_if_it_resumes() {
    let mut world = World::new();
    let project = world.project("app", &FakeAgent::new(), 1, &[]);
    let mut control = world.client();
    let mut subscriber = world.subscriber(&project, None);
    let mut received = Received::after(None);
    received.read_until(&mut subscriber, "no stop", |received| {
        !received.stops.is_empty()
    });

    let stopped = control.request(&Request::StopProject {
        project: project.name.clone(),
        reason: Some("a test".to_owned()),
        now: false,
    });
    let Response::ProjectStop { stop: Some(stop) } = stopped else {
        panic!("expected a stop, got {stopped:?}");
    };
    // An event shows that the stop is not sent again with it.
    let task = control.run(&project.name, "waits");
    assert_eq!(task.state, TaskState::Queued);
    received.read_to(&mut subscriber, project.last_seq());
    let mut resumed = world.subscriber(&project, Some(project.last_seq()));
    let mut known = Received::after(Some(project.last_seq()));
    known.read_until(&mut resumed, "the stop", |known| !known.stops.is_empty());
    assert_eq!(known.stops, [Some(stop.clone())]);

    let started = control.request(&Request::StartProject {
        project: project.name.clone(),
    });
    assert_eq!(started, Response::ProjectStop { stop: None });
    received.read_until(&mut subscriber, "the end of the task", |received| {
        received.ended_tasks() == 1
    });
    assert_eq!(received.stops, [None, Some(stop), None]);
}

#[test]
fn a_nook_toml_that_cannot_be_read_gives_no_limit_and_the_stream_goes_on() {
    let mut world = World::new();
    let gate = world.gate("gate");
    let agent = FakeAgent::new().step(Step::WaitForFile(gate.clone()));
    let project = world.project("app", &agent, 1, &[]);
    let mut control = world.client();
    let task = control.run(&project.name, "runs while the file breaks").id;
    let mut subscriber = world.subscriber(&project, None);
    let mut received = Received::after(None);
    received.read_until(&mut subscriber, "the first slots", |received| {
        !received.slots.is_empty()
    });
    assert_eq!(received.slots[0].max_parallel, limit(1));

    project.repo.write_nook_toml("this is not = = toml");
    project.repo.commit("break the file");
    open_gate(&gate);
    control.wait(&project.name, task);

    received.read_until(
        &mut subscriber,
        "the end of the task and no used slot",
        |received| {
            received.ended_tasks() == 1
                && received.slots.last().is_some_and(|slots| slots.used == 0)
        },
    );
    assert_eq!(
        received.slots.last().map(|slots| slots.max_parallel),
        Some(None)
    );
    received.read_to(&mut subscriber, project.last_seq());
    assert_eq!(
        received.events,
        project.events_after(received.snapshot_seq())
    );
}

#[test]
fn a_subscription_that_is_refused_is_an_error_and_the_connection_goes_on() {
    let mut world = World::new();
    let project = world.project("app", &FakeAgent::new(), 1, &[]);
    let mut client = world.client();

    let beyond = client.request(&Request::Subscribe {
        project: project.name.clone(),
        after: Some(1),
    });
    assert_eq!(error_code(beyond), ErrorCode::RequestFailed);
    assert_eq!(client.request(&Request::Ping), Response::Pong);

    let unknown = client.request(&Request::Subscribe {
        project: "nobody".parse().expect("the name is valid"),
        after: None,
    });
    assert_eq!(error_code(unknown), ErrorCode::RequestFailed);
    assert_eq!(client.request(&Request::Ping), Response::Pong);
}
