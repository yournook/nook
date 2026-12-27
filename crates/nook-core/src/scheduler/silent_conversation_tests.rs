//! Conversations in which nobody says a word, while a person saves a file in another project that the
//! agent could read. A task that was Passed, or that a person could approve as it is, is checked
//! again then, however the conversation ends.

use std::fs;

use tokio::time::timeout;

use super::fixture::{DEADLINE, until};
use super::restarted_checks_tests::{kill, restart, stop_at_once};
use super::stopped_meanwhile_tests::{DISK, Fixture, GATE, SESSION, STAYS};
use crate::Error;
use crate::event::{Event, StateChanged, Verdict};
use crate::task::{Task, TaskState};

/// The states of a task that no other check has to run for before it can pass.
const BEFORE: [TaskState; 2] = [TaskState::NeedsReview, TaskState::Passed];

/// How a conversation ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// The user finishes it, with `f`.
    Finished,
    /// The user stops it, with `s`.
    Stopped,
    /// The agent exits, with code 0 or another one.
    Exits { fails: bool },
    /// Nobody does anything for as long as the agent may have.
    TimedOut,
    /// The user stops it, and the other project cannot be compared in the time that this leaves.
    NotCompared,
}

/// The project of a task that was `before`, whose agent waits in a conversation. A person has saved a
/// file in the other project since that began.
async fn talks(before: TaskState) -> Fixture {
    let fixture = talks_with(before, &[], false).await;
    fixture.api.write("file", "of a person\n");
    fixture
}

/// The setting that ends a conversation in which nobody does anything for a second.
const SHORT: [(&str, &str); 1] = [("[[agent]]\n", "[[agent]]\ntimeout = \"1s\"\n")];

/// The settings of an agent that often cannot say whether it began, and that cannot write where this
/// test is.
const CODEX: [(&str, &str); 2] = [
    ("kind = \"claude-code\"", "kind = \"codex\""),
    (
        "interactive_args = [",
        "interactive_args = [\"-s\", \"read-only\", ",
    ),
];

/// The same with other `settings` for the conversation, each in place of another text, and nobody has
/// saved the file yet. If the `agent_saves` it, it does that before it waits.
async fn talks_with(before: TaskState, settings: &[(&str, &str)], agent_saves: bool) -> Fixture {
    let fixture = Fixture::new();
    let mut was = fixture.run_once(false).await;
    fixture.had_a_conversation();
    if before == TaskState::Passed {
        was = fixture.decide(&Verdict::Approved { reason: None }).await;
    }
    assert_eq!(was.state, before, "{}", was.reason);
    if !settings.is_empty() {
        let toml = fs::read_to_string(fixture.app.repo.path().join("nook.toml")).unwrap();
        let toml = settings.iter().fold(toml, |toml, (old, new)| {
            assert!(toml.contains(old), "{toml}");
            toml.replace(old, new)
        });
        fixture.app.repo.write_nook_toml(&toml);
        fixture.app.repo.commit("other settings");
    }
    fixture.go_on(DISK);
    fixture.silence(STAYS);
    if agent_saves {
        fs::write(fixture.at("writes"), "").unwrap();
    }
    fixture.begin_talk().await;
    fixture
}

impl Fixture {
    async fn begin_talk(&self) {
        let told = self.texts().len();
        let (scheduler, project) = (&self.app.scheduler, &self.app.project);
        let talk = scheduler.start_conversation(project.clone(), self.id);
        talk.await.unwrap();
        // That is recorded once everything was looked at, right before the agent starts.
        until("the agent starts", || self.texts().len() > told).await;
    }

    /// The task after a conversation that took too long, in which the agent saved the file before.
    /// On a slow computer, the time can be over before that. Nothing happened then, so another
    /// conversation begins.
    async fn takes_too_long(&self) -> Task {
        let talks = async {
            loop {
                let ended = self.app.end(self.id).await;
                let file = fs::read_to_string(self.api.path().join("file")).unwrap();
                if file.contains("new") {
                    return ended;
                }
                self.begin_talk().await;
            }
        };
        timeout(DEADLINE, talks).await.expect("the agent saves it")
    }

    async fn agent_waits(&self) {
        until("the agent waits", || self.has("stays-waits")).await;
    }

    /// Lets the gate wait from now on.
    fn hold_gate(&self) {
        self.silence(GATE);
    }

    async fn gate_waits(&self) {
        until("the gate runs", || self.has("gate-waits")).await;
    }

    /// Asks for the gates again, as `c` does.
    async fn recheck(&self) -> Result<Task, Error> {
        let (scheduler, project) = (&self.app.scheduler, &self.app.project);
        let recheck = scheduler.recheck(project.clone(), self.id, Vec::new());
        recheck.await
    }

    /// Checks that `c` runs the gates of the task, which is an Error and was `before` the conversation,
    /// and that they have the change in the other project.
    async fn runs_its_gates_again(&self, before: TaskState) {
        assert_eq!(self.task().state, TaskState::Error, "{before}");
        self.recheck().await.unwrap();
        let ended = self.app.end(self.id).await;
        assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
        assert_eq!(self.signals(), 1, "{before}: {}", ended.reason);
    }

    /// The last changes of the state, from the one after the agent of the last run on.
    fn since_the_agent(&self) -> Vec<StateChanged> {
        let events = self.app.open_store().events(self.id).unwrap().into_iter();
        let changes = events.filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        let changes: Vec<_> = changes.collect();
        let last = changes.iter().rposition(|it| it.from == TaskState::Running);
        changes[last.unwrap()..].to_vec()
    }

    /// Checks that the gates ran after the conversation, that a person has to look at the other
    /// project, and that the task still has what it had before the conversation.
    fn assert_checked(&self, ended: &Task, case: &str) {
        let states: Vec<_> = self.since_the_agent().iter().map(|it| it.to).collect();
        let checked = [TaskState::Verifying, TaskState::NeedsReview];
        assert_eq!(states, checked, "{case}: {}", ended.reason);
        assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
        assert_eq!(self.signals(), 1, "{case}: {}", ended.reason);
        assert_eq!(self.blamed_for().len(), 1, "{case}");
        // The agent did its work there, so a resume goes on in that one.
        let history = self.app.open_store().history(self.id).unwrap();
        let last = history.conversation().map(|it| it.session.as_str());
        assert_eq!(last, Some(SESSION), "{case}");
    }
}

fn is_checked_because_of_the_conversation(task: &Task, case: &str) {
    assert_eq!(task.state, TaskState::Verifying, "{case}: {}", task.reason);
    let says = "another repository may have changed during the conversation, so the gates run: ";
    assert!(task.reason.starts_with(says), "{case}: {}", task.reason);
}

/// Lets the conversation end in this `way`, and checks that the gates run then.
async fn is_checked_after(way: Way) {
    for before in BEFORE {
        let case = format!("{way:?} {before}");
        let fixture = match way {
            Way::TimedOut => talks_with(before, &SHORT, true).await,
            Way::NotCompared => talks_with(before, &[], false).await,
            Way::Finished => {
                let fixture = talks_with(before, &CODEX, false).await;
                fixture.api.write("file", "of a person\n");
                fixture
            }
            Way::Stopped | Way::Exits { .. } => talks(before).await,
        };
        let (app, id) = (&fixture.app, fixture.id);
        if way != Way::TimedOut {
            fixture.agent_waits().await;
        }
        match way {
            Way::Finished => {
                let finish = app.scheduler.finish_session(app.project.clone(), id);
                finish.await.unwrap();
            }
            Way::Exits { fails } => {
                if fails {
                    fs::write(fixture.at("fails"), "").unwrap();
                }
                fixture.go_on(STAYS);
            }
            Way::TimedOut => {
                fixture.takes_too_long().await;
            }
            Way::Stopped => {
                is_checked_because_of_the_conversation(&app.stop(id).await, &case);
            }
            Way::NotCompared => {
                fs::remove_file(fixture.at(DISK)).unwrap();
                fs::remove_file(fixture.at("disk-waits")).unwrap();
                fixture.silence(DISK);
                is_checked_because_of_the_conversation(&app.stop(id).await, &case);
                assert!(fixture.has("disk-waits"), "Git waited");
            }
        }
        let ended = app.end(id).await;

        fixture.assert_checked(&ended, &case);
        let is_unknown = fixture.blamed_for()[0].contains("could not");
        assert_eq!(is_unknown, way == Way::NotCompared, "{case}");
    }
}

#[tokio::test]
async fn a_task_is_checked_after_a_conversation_that_the_user_finished_if_another_project_changed()
{
    is_checked_after(Way::Finished).await;
}

#[tokio::test]
async fn a_task_is_checked_after_a_conversation_that_the_user_stopped_if_another_project_changed() {
    is_checked_after(Way::Stopped).await;
}

#[tokio::test]
async fn a_task_is_checked_after_an_agent_that_exits_if_another_project_changed() {
    is_checked_after(Way::Exits { fails: false }).await;
    is_checked_after(Way::Exits { fails: true }).await;
}

#[tokio::test]
async fn a_task_is_checked_after_a_conversation_that_took_too_long_if_another_project_changed() {
    is_checked_after(Way::TimedOut).await;
}

#[tokio::test]
async fn a_task_is_checked_if_another_project_could_not_be_compared_in_the_time_of_a_stop() {
    is_checked_after(Way::NotCompared).await;
}

/// The first stop was for the conversation, and the next one is for what runs then.
#[tokio::test]
async fn another_stop_ends_the_gates_that_follow_a_stopped_conversation() {
    for before in BEFORE {
        let fixture = talks(before).await;
        fixture.agent_waits().await;
        fixture.hold_gate();

        let talked = fixture.app.stop(fixture.id).await;
        is_checked_because_of_the_conversation(&talked, "the first stop");
        fixture.gate_waits().await;
        let stopped = fixture.app.stop(fixture.id).await;

        assert_eq!(stopped.state, TaskState::Error, "{}", stopped.reason);
        let last = fixture.since_the_agent().pop().unwrap();
        assert!(last.interrupted, "{last:?}");
        // The next gates still have it.
        assert_eq!(fixture.blamed_for().len(), 1, "{before}");
    }
}

/// No gate starts there, so whoever stops everything does not wait for one.
#[tokio::test]
async fn a_project_that_is_stopped_with_its_conversations_waits_for_no_gate() {
    for before in BEFORE {
        let fixture = talks(before).await;
        fixture.agent_waits().await;

        let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
        let stop = scheduler.stop_project(project.clone(), None, true);
        timeout(DEADLINE, stop).await.expect("it stops").unwrap();

        let task = fixture.task();
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert_eq!(fixture.blamed_for().len(), 1, "{before}");
    }
}

#[tokio::test]
async fn the_gates_after_a_stopped_conversation_wait_for_the_start_of_the_project() {
    let fixture = talks(TaskState::NeedsReview).await;
    fixture.agent_waits().await;
    let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
    let stop = scheduler.stop_project(project.clone(), None, false);
    stop.await.unwrap();
    fixture.hold_gate();

    let talked = fixture.app.stop(fixture.id).await;
    is_checked_because_of_the_conversation(&talked, "the project is stopped");
    let room = scheduler.supervisor().room();
    until("the task waits", || !room.is_at_work()).await;
    assert!(!fixture.has("gate-waits"));
    assert_eq!(fixture.task().state, TaskState::Verifying);

    fixture.go_on(GATE);
    scheduler.start_project(project.clone()).await.unwrap();
    let ended = fixture.app.end(fixture.id).await;
    fixture.assert_checked(&ended, "after the start");
}

/// The next daemon does not take the task for one that the user stopped.
#[tokio::test]
async fn the_gates_after_a_stopped_conversation_run_again_after_a_crash() {
    let mut fixture = talks(TaskState::NeedsReview).await;
    fixture.agent_waits().await;
    fixture.hold_gate();
    let talked = fixture.app.stop(fixture.id).await;
    is_checked_because_of_the_conversation(&talked, "before the crash");
    fixture.gate_waits().await;

    kill(&fixture.app).await;
    assert_eq!(fixture.task().state, TaskState::Verifying);
    fixture.go_on(GATE);
    restart(&mut fixture.app).await;
    let ended = fixture.app.end(fixture.id).await;

    assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
    assert_eq!(fixture.signals(), 1, "{}", ended.reason);
}

/// No gate can start in a daemon that stops. What changed is there for the ones that a person runs.
#[tokio::test]
async fn a_conversation_that_the_daemon_stops_is_an_error_whose_next_gates_know_of_the_change() {
    for before in BEFORE {
        let mut fixture = talks(before).await;
        fixture.agent_waits().await;

        let scheduler = &fixture.app.scheduler;
        let mut running = scheduler.close();
        let stops = scheduler.keep_that_the_daemon_stops();
        let supervisor = scheduler.supervisor();
        supervisor.shutdown_after(stops).await.unwrap();
        let recorded = async { while running.join_next().await.is_some() {} };
        timeout(DEADLINE, recorded).await.expect("it ends");
        let changes = fixture.since_the_agent();
        let states: Vec<_> = changes.iter().map(|change| change.to).collect();
        assert_eq!(states, [TaskState::Verifying, TaskState::Error], "{before}");

        restart(&mut fixture.app).await;
        fixture.runs_its_gates_again(before).await;
    }
}

/// How the daemon is gone during a conversation, before it can record what came of that.
#[derive(Debug, Clone, Copy)]
enum Gone {
    /// The user stopped it, and its time was over.
    Stopped,
    /// It crashed or was killed.
    Killed,
}

impl Gone {
    /// Lets the daemon of the `fixture` end so, and starts the next one.
    async fn happens(self, fixture: &mut Fixture) {
        match self {
            Self::Stopped => {
                stop_at_once(&fixture.app).await;
                fixture.app.scheduler.supervisor().shutdown().await.unwrap();
            }
            Self::Killed => kill(&fixture.app).await,
        }
        assert_eq!(fixture.task().state, TaskState::Running, "{self:?}");
        restart(&mut fixture.app).await;
        let task = fixture.task();
        assert_eq!(task.state, TaskState::Error, "{self:?}");
        let why = match self {
            Self::Stopped => "the daemon was stopped",
            Self::Killed => "daemon stopped unexpectedly",
        };
        assert_eq!(task.reason, why);
    }
}

/// Nobody knows what the agent did then, and what it began can still go on. So the gates alone do not
/// run, and they have the change after the next agent.
#[tokio::test]
async fn the_gates_do_not_run_alone_if_the_daemon_was_gone_during_a_conversation() {
    for before in BEFORE {
        for gone in [Gone::Stopped, Gone::Killed] {
            let mut fixture = talks(before).await;
            fixture.agent_waits().await;
            gone.happens(&mut fixture).await;

            let refused = fixture.recheck().await.unwrap_err().to_string();

            assert_eq!(refused, "task 1 has no recorded commit", "{gone:?}");
            assert_eq!(fixture.task().state, TaskState::Error, "{gone:?}");
            fixture.go_on(STAYS);
            // As `T` does.
            let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
            let retried = scheduler.retry(project.clone(), fixture.id, None, None);
            retried.await.unwrap();
            let ended = fixture.app.end(fixture.id).await;
            assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
            assert_eq!(fixture.signals(), 1, "{before}, {gone:?}: {}", ended.reason);
        }
    }
}

#[tokio::test]
async fn the_gates_can_run_again_after_the_start_of_a_project_that_was_stopped_at_once() {
    for before in BEFORE {
        let fixture = talks(before).await;
        fixture.agent_waits().await;
        let (scheduler, project) = (&fixture.app.scheduler, &fixture.app.project);
        let stop = scheduler.stop_project(project.clone(), None, true);
        timeout(DEADLINE, stop).await.expect("it stops").unwrap();

        scheduler.start_project(project.clone()).await.unwrap();

        fixture.runs_its_gates_again(before).await;
    }
}
