//! Tests of what a person does to tasks in the terminal UI, on a pseudo-terminal,
//! against a real daemon and fake agents.

mod common;

use std::process::{Command, Output};

use common::{LONG, StopDaemon};
use nook_core::event::Event;
use nook_core::note::FORM;
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{
    AgentScript, FakeAgent, Step, TempHome, Terminal, TerminalOptions, TestRepo, wait_until,
};
use serde_json::Value;

/// What is pasted, with everything that a line can begin or end with.
const PROMPT: &str = "  Fix the login\n\n- keep the limit\n\tand the test\n";

/// The registered project `app` with the agents `waits`, which never ends, and
/// `fake`, which changes nothing, so that its task needs review.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    fake: AgentScript,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let script = |name: &str, agent: &FakeAgent| {
            let dir = home.path().join(name);
            std::fs::create_dir(&dir).expect("the directory should be created");
            agent.write_to(&dir)
        };
        let never = home.path().join("never");
        let waits = script("waits", &FakeAgent::new().step(Step::WaitForFile(never)));
        let fake = script("fake", &FakeAgent::new().step(Step::RecordArgs));
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"waits\"\ncommand = \"{}\"\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            waits.path().display(),
            fake.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, fake }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> Output {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        output
    }

    /// Starts the daemon and the terminal UI, and waits until that is drawn.
    fn start(&self) -> (StopDaemon<'_>, Terminal) {
        self.nook(&["daemon", "start"]);
        let stop = StopDaemon(&self.home);
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(self.command(&[]), &size);
        terminal.wait_for_text(LONG, "No open tasks.");
        (stop, terminal)
    }

    /// The events of a task, as they are stored.
    fn events(&self, id: u64) -> Vec<Event> {
        let nook = NookDir::new(self.home.nook_dir());
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&nook, &project).expect("the store should open");
        let id = TaskId::new(id).expect("the ID is valid");
        let events = store.events(id).expect("the events should be read");
        events.into_iter().map(|recorded| recorded.event).collect()
    }

    /// Waits until the task came into `state` for the time `count`.
    fn wait_for(&self, id: u64, state: TaskState, count: usize) {
        wait_until(LONG, || {
            let events = self.events(id);
            let came = events
                .iter()
                .filter(|event| matches!(event, Event::StateChanged(change) if change.to == state));
            if came.count() == count {
                Ok(())
            } else {
                Err(events)
            }
        });
    }

    /// Waits until Nook tried to push the task, which it does on its own once the task
    /// has passed, and recorded why it cannot.
    fn wait_for_push(&self, id: u64) {
        wait_until(LONG, || {
            let events = self.events(id);
            let tried = events.iter().any(|e| matches!(e, Event::PushFailed(_)));
            tried.then_some(()).ok_or(events)
        });
    }

    /// The events of a task without what differs between two tasks that went the
    /// same way: their number, their processes, the refs before their agents, and how
    /// long a check took.
    fn comparable(&self, id: u64) -> Vec<Value> {
        let events = self.events(id).into_iter();
        events
            .filter(|event| !matches!(event, Event::ProcessGroupStarted(_) | Event::RefsRead(_)))
            .map(|event| {
                let json = serde_json::to_string(&event).expect("an event is JSON");
                let json = json
                    .replace(&format!("nook/{id}"), "nook/N")
                    .replace(&format!("nook-{id}"), "nook-N");
                let mut json: Value = serde_json::from_str(&json).expect("it is JSON");
                if let Some(data) = json["data"].as_object_mut() {
                    data.remove("duration_ms");
                }
                json
            })
            .collect()
    }
}

/// Presses `key` until the dialog with `title` is open. The terminal UI refuses the
/// key as long as it has not heard of the state that allows it.
fn open(terminal: &Terminal, key: &str, title: &str) {
    let refused = "so it cannot be";
    loop {
        terminal.send(key.as_bytes());
        let is_open = terminal.wait_for(LONG, |screen| {
            let text = screen.contents();
            if text.contains(title) {
                Some(true)
            } else {
                text.contains(refused).then_some(false)
            }
        });
        if is_open {
            return;
        }
        // Another key takes the message away.
        terminal.send(b"g");
        terminal.wait_for(LONG, |screen| {
            (!screen.contents().contains(refused)).then_some(())
        });
    }
}

/// Confirms the open dialog and waits for what is said then.
fn confirm(terminal: &Terminal, says: &str) {
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, says);
}

#[test]
fn what_is_done_by_keys_records_the_same_events_as_the_commands() {
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.start();
    let review = TaskState::NeedsReview;

    open(&terminal, "n", "New task");
    terminal.wait_for_text(LONG, " waits ");
    terminal.send(format!("\x1b[200~{PROMPT}\x1b[201~").as_bytes());
    // The agent, past the conversation and the branch, and the scope.
    terminal.send(b"\t\x1b[C\t\t\tsrc/**");
    terminal.wait_for_text(LONG, "src/**");
    confirm(&terminal, "Created task 1 on nook/1.");
    fixture.wait_for(1, review, 1);
    assert_eq!(fixture.fake.args(), [format!("{PROMPT}\n\n{FORM}")]);
    // The new task is the only one.
    open_first(&terminal);

    open(&terminal, "c", "Check task 1 again?");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("Reading which gates")).then_some(())
    });
    confirm(&terminal, "The gates of task 1 run again.");
    fixture.wait_for(1, review, 2);
    open(&terminal, "r", "Reject task 1");
    terminal.send(b"Too slow");
    confirm(&terminal, "Rejected task 1.");
    open(&terminal, "t", "Run task 1 again");
    terminal.send(b"!");
    confirm(&terminal, "Task 1 ");
    fixture.wait_for(1, review, 3);
    open(&terminal, "a", "Approve task 1");
    terminal.wait_for_text(LONG, "You have ");
    terminal.send(b"Fine");
    confirm(&terminal, "Approved task 1.");
    fixture.wait_for_push(1);
    open(&terminal, "D", "Drop task 1?");
    terminal.send(b"Not worth it");
    confirm(&terminal, "Dropped task 1.");
    fixture.wait_for(1, TaskState::Dropped, 1);

    fixture.nook(&["run", PROMPT, "--agent", "fake", "--scope", "src/**"]);
    fixture.wait_for(2, review, 1);
    fixture.nook(&["task", "recheck", "2"]);
    fixture.wait_for(2, review, 2);
    fixture.nook(&["task", "reject", "2", "--reason", "Too slow"]);
    let added = "The last attempt was rejected: Too slow!";
    fixture.nook(&["task", "retry", "2", "--prompt", added, "--agent", "fake"]);
    fixture.wait_for(2, review, 3);
    fixture.nook(&["task", "approve", "2", "--reason", "Fine"]);
    fixture.wait_for_push(2);
    fixture.nook(&["task", "drop", "2", "--note", "Not worth it"]);
    assert_eq!(fixture.comparable(1), fixture.comparable(2));

    // The details of a dropped task are closed, and it is in the list of `v`.
    terminal.wait_for_text(LONG, "No open tasks.");
    open(&terminal, "v", "closed  2 tasks");
    terminal.wait_for_text(LONG, "Not worth it");
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "No open tasks.");

    // An active task, from the board this time.
    fixture.nook(&["run", "wait"]);
    fixture.wait_for(3, TaskState::Running, 1);
    terminal.wait_for_text(LONG, "the agent works");
    open(&terminal, "s", "Stop task 3?");
    confirm(&terminal, "Stopped task 3.");
    fixture.nook(&["run", "wait"]);
    fixture.wait_for(4, TaskState::Running, 1);
    fixture.nook(&["task", "stop", "4"]);
    assert_eq!(fixture.comparable(3), fixture.comparable(4));
}

#[test]
fn a_task_that_changed_since_the_dialog_was_opened_is_refused_and_the_dialog_says_why() {
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.start();
    fixture.nook(&["run", "change nothing", "--agent", "fake"]);
    fixture.wait_for(1, TaskState::NeedsReview, 1);
    open_first(&terminal);
    open(&terminal, "r", "Reject task 1");
    terminal.send(b"Too slow");
    terminal.wait_for_text(LONG, "Too slow");

    fixture.nook(&["task", "approve", "1"]);
    fixture.wait_for_push(1);
    let before = fixture.events(1);
    confirm(&terminal, "task 1 is passed");

    let screen = terminal.screen_text();
    assert!(screen.contains("Reject task 1"), "{screen}");
    assert!(screen.contains("Too slow"), "{screen}");
    assert_eq!(fixture.events(1), before);
}

/// Opens the details of task 1 once it needs the user.
fn open_first(terminal: &Terminal) {
    terminal.wait_for_text(LONG, "? 1 ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "undecided");
}
