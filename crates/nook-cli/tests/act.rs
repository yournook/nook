//! What a person does to tasks in the terminal UI, on a pseudo-terminal, against a real daemon and
//! fake agents.

mod common;

use std::ops::Deref;

use common::LONG;
use common::project::Project;
use nook_core::records::note::FORM;
use nook_core::records::task::TaskState;
use nook_protocol::event::Event;
use nook_test_support::{AgentScript, FakeAgent, Step, TempHome, Terminal, wait_until};
use serde_json::Value;

/// With everything that a line can begin or end with.
const PROMPT: &str = "  Fix the login\n\n- keep the limit\n\tand the test\n";

/// The agent `waits` never ends, and `fake` changes nothing, so that its task needs review.
struct Fixture {
    project: Project,
    fake: AgentScript,
}

impl Deref for Fixture {
    type Target = Project;

    fn deref(&self) -> &Project {
        &self.project
    }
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
        script("waits", &FakeAgent::new().step(Step::WaitForFile(never)));
        let fake = script("fake", &FakeAgent::new().step(Step::RecordArgs));
        let settings = "[[agent]]\nname = \"waits\"\ncommand = \"{home}/waits/agent.sh\"\n\
                        [[agent]]\nname = \"fake\"\ncommand = \"{home}/fake/agent.sh\"\n\
                        args = [\"{prompt}\"]\n\
                        [[gate]]\nname = \"test\"\ncommand = \"true\"\n";
        let project = Project::create(home, &[], settings);
        Self { project, fake }
    }

    fn start(&self) -> Terminal {
        self.nook(&["daemon", "start"], 0);
        let terminal = self.open(&[], 40, 132);
        terminal.wait_for_text(LONG, "No open tasks.");
        terminal
    }

    fn wait_for_times(&self, id: u64, state: TaskState, count: usize) {
        wait_until(LONG, || {
            let events = self.events_in_order(id);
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

    /// Without what differs between two tasks that went the same way: their number, their
    /// processes, and how long a check took.
    fn comparable(&self, id: u64) -> Vec<Value> {
        let events = self.events_in_order(id).into_iter();
        events
            .filter(|event| {
                !matches!(
                    event,
                    Event::ProcessGroupStarted(_) | Event::AgentStarted(_)
                )
            })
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

/// The terminal UI refuses the key as long as it has not heard of the state that allows it.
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

/// Until then, `enter` does nothing in the dialog that checks a task again. The screen can have a
/// part of a frame, and the last row of the dialog comes after the one that says it still reads.
fn wait_for_results(terminal: &Terminal) {
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("Cancel") && !text.contains("Reading which gates")).then_some(())
    });
}

fn confirm(terminal: &Terminal, says: &str) {
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, says);
}

#[test]
fn what_is_done_by_keys_records_the_same_events_as_the_commands() {
    let fixture = Fixture::new();
    let terminal = fixture.start();
    let review = TaskState::NeedsReview;

    open(&terminal, "n", "New task");
    terminal.wait_for_text(LONG, " waits ");
    terminal.send(format!("\x1b[200~{PROMPT}\x1b[201~").as_bytes());
    // The agent, past the conversation and the branch, and the scope.
    terminal.send(b"\t\x1b[C\t\t\tsrc/**");
    terminal.wait_for_text(LONG, "src/**");
    confirm(&terminal, "Created task 1 on nook/1.");
    fixture.wait_for_times(1, review, 1);
    assert_eq!(fixture.fake.args(), [format!("{PROMPT}\n\n{FORM}")]);
    open_first(&terminal);

    open(&terminal, "c", "Check task 1 again?");
    wait_for_results(&terminal);
    confirm(&terminal, "The gates of task 1 run again.");
    fixture.wait_for_times(1, review, 2);
    open(&terminal, "r", "Reject task 1");
    terminal.send(b"Too slow");
    confirm(&terminal, "Rejected task 1.");
    open(&terminal, "T", "Retry task 1?");
    terminal.send(b"!");
    confirm(&terminal, "Task 1 ");
    fixture.wait_for_times(1, review, 3);
    open(&terminal, "a", "Approve task 1");
    terminal.wait_for_text(LONG, "You have ");
    terminal.send(b"Fine");
    confirm(&terminal, "Approved task 1.");
    open(&terminal, "D", "Drop task 1?");
    terminal.send(b"Not worth it");
    confirm(&terminal, "Dropped task 1.");
    fixture.wait_for_times(1, TaskState::Dropped, 1);

    fixture.nook(&["run", PROMPT, "--agent", "fake", "--scope", "src/**"], 0);
    fixture.wait_for_times(2, review, 1);
    fixture.nook(&["task", "recheck", "2"], 0);
    fixture.wait_for_times(2, review, 2);
    fixture.nook(&["task", "reject", "2", "--reason", "Too slow"], 0);
    let added = "The last attempt was rejected: Too slow!";
    fixture.nook(
        &["task", "retry", "2", "--prompt", added, "--agent", "fake"],
        0,
    );
    fixture.wait_for_times(2, review, 3);
    fixture.nook(&["task", "approve", "2", "--reason", "Fine"], 0);
    fixture.nook(&["task", "drop", "2", "--note", "Not worth it"], 0);
    assert_eq!(fixture.comparable(1), fixture.comparable(2));

    terminal.wait_for_text(LONG, "No open tasks.");
    open(&terminal, "v", "Closed  2 tasks");
    terminal.wait_for_text(LONG, "Not worth it");
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "No open tasks.");

    fixture.nook(&["run", "wait"], 0);
    fixture.wait_for_times(3, TaskState::Running, 1);
    terminal.wait_for_text(LONG, "The agent works");
    open(&terminal, "s", "Stop task 3?");
    confirm(&terminal, "Stopped task 3.");
    fixture.nook(&["run", "wait"], 0);
    fixture.wait_for_times(4, TaskState::Running, 1);
    fixture.nook(&["task", "stop", "4"], 0);
    assert_eq!(fixture.comparable(3), fixture.comparable(4));
}

#[test]
fn a_task_that_changed_since_the_dialog_was_opened_is_refused_and_the_dialog_says_why() {
    let fixture = Fixture::new();
    let terminal = fixture.start();
    fixture.nook(&["run", "change nothing", "--agent", "fake"], 0);
    fixture.wait_for_times(1, TaskState::NeedsReview, 1);
    open_first(&terminal);
    open(&terminal, "r", "Reject task 1");
    terminal.send(b"Too slow");
    terminal.wait_for_text(LONG, "Too slow");

    fixture.nook(&["task", "approve", "1"], 0);
    let before = fixture.events_in_order(1);
    confirm(&terminal, "Task 1 is passed");

    let screen = terminal.screen_text();
    assert!(screen.contains("Reject task 1"), "{screen}");
    assert!(screen.contains("Too slow"), "{screen}");
    assert_eq!(fixture.events_in_order(1), before);
}

fn open_first(terminal: &Terminal) {
    terminal.wait_for_text(LONG, "? 1 ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Look at  1 of 1");
}
