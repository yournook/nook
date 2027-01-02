//! What is recorded for the question whether Nook may merge a task by itself. What follows from it
//! is decided in `nook-protocol`, see `pull_request/by_nook.rs`. These tests protect
//! `docs/task-model.md#what-nook-merges-by-itself`.

use std::process::Stdio;

use nook_protocol::event::{HoldBy, MergeHeld, StartedBy};
use nook_protocol::pull_request::{ByNook, Held, Wait};
use nook_test_support::run_until_stopped;
use tokio::process::Command;

use super::*;
use crate::records::prompt::NewPrompt;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::system::launch::Output;
use crate::system::supervisor::Role;

const MINE: &str = "echo mine > code";

/// Only such a task can be retried.
const FAILS: &str = "exit 1";

impl Fixture {
    /// Both files ask for it.
    pub(super) fn merging_by_itself() -> Self {
        let fixture = Self::new();
        let on = "[pull_request]\nauto_merge = true\n";
        let project = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
        fixture.repo.write_nook_toml(&format!("{project}{on}"));
        fixture.repo.commit("merge what passed");
        let remote = fixture.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "main"];
        fixture.repo.git(&push);
        fs::write(fixture.home.nook_dir().join("nook.toml"), on).unwrap();
        fixture
    }

    fn started_by(&self, number: u64) -> Option<StartedBy> {
        let events = self.store().events(id(number)).unwrap();
        match &events[0].event {
            Event::TaskCreated(created) => created.started_by,
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_run_records_that_its_settings_ask_for_the_merge_and_into_which_branch() {
    let fixture = Fixture::merging_by_itself();
    let task = fixture.run(MINE).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let events = fixture.store().events(id(1)).unwrap().into_iter();
    let asks = events.filter_map(|recorded| match recorded.event {
        Event::ConfigRecorded(config) => Some((config.auto_merge, config.base_branch)),
        _ => None,
    });
    let asks: Vec<_> = asks.collect();
    assert_eq!(asks, [(true, Some("main".to_owned()))]);
    assert_eq!(task.merge_by_nook(false), ByNook::NotYet(Wait::Readiness));
}

/// Each of them starts a task while the program of a lead runs.
#[tokio::test]
async fn a_task_says_whether_a_person_or_a_lead_started_it() {
    let fixture = Fixture::merging_by_itself();
    let supervisor = fixture.scheduler.supervisor();
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    let output = Output::To([Stdio::null(), Stdio::null()]);
    let role = Role::Lead { asks: true };
    let (lead, _waits) = supervisor.launch(&command, output, Some(role)).unwrap();
    let engine = Engine::new(fixture.scheduler.clone());

    let peers = [Peer::with_id(lead.pgid), Peer::own()];
    for (number, peer) in (1..).zip(peers) {
        let new = NewTask::new(project(), Work::Prompt(MINE.to_owned()));
        let reply = engine.handle(Request::Run(new), peer).await;
        let Reply::One(Response::Task(task)) = reply else {
            panic!("{reply:?}");
        };
        assert_eq!(task.id, id(number));
    }
    supervisor.stop(lead.pgid).await.unwrap();

    let by_lead = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    let by_person = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(fixture.started_by(1), Some(StartedBy::Lead));
    assert_eq!(fixture.started_by(2), Some(StartedBy::Person));
    let held = ByNook::Held(vec![Held::NobodyStarted]);
    assert_eq!(by_lead.merge_by_nook(false), held);
    let waits = by_person.merge_by_nook(false);
    assert_eq!(waits, ByNook::NotYet(Wait::Readiness));
}

/// Nobody has read such a text. What gives no text leaves the one that a person wrote.
#[tokio::test]
async fn a_text_that_a_lead_gives_to_a_task_of_a_person_keeps_nook_from_merging_it() {
    let fixture = Fixture::new();
    fixture.run(FAILS).await;
    let person = &fixture.scheduler;
    let lead = person.for_a_lead();
    let text = || Some(FAILS.to_owned());
    let over = async |started: Result<Task, crate::Error>| {
        started.unwrap();
        person.wait(&project(), id(1)).await.unwrap();
        fixture.changed_holds().len()
    };
    let by = HoldBy::Nobody;
    let (held, released) = (MergeHeld { held: true, by }, MergeHeld { held: false, by });

    over(lead.retry(project(), id(1), None, None).await).await;
    over(person.retry(project(), id(1), text(), None).await).await;
    assert_eq!(fixture.changed_holds(), []);

    assert_eq!(
        over(lead.retry(project(), id(1), text(), None).await).await,
        1
    );
    // It is held already, and a text of a person is no release.
    assert_eq!(
        over(lead.retry(project(), id(1), text(), None).await).await,
        1
    );
    assert_eq!(
        over(person.retry(project(), id(1), text(), None).await).await,
        1
    );
    assert_eq!(fixture.changed_holds(), [held]);

    person.hold_merge(project(), id(1), false).await.unwrap();
    assert_eq!(fixture.changed_holds(), [held, released]);
    lead.start_conversation(project(), id(1)).await.unwrap();
    fixture.told().await;
    assert_eq!(fixture.changed_holds(), [held, released, held]);

    // What it types while the agent runs is not recorded anywhere.
    person.hold_merge(project(), id(1), false).await.unwrap();
    let size = NonZeroU16::new(80).unwrap();
    let size = TerminalSize {
        rows: size,
        cols: size,
    };
    let attached = lead.attach(project(), id(1), size).await.unwrap();
    assert_eq!(fixture.changed_holds().len(), 5);
    attached.keyboard.send(b"true\r".to_vec()).await;
    person.wait(&project(), id(1)).await.unwrap();
}

/// Nobody can tell whether the commits are of the person or of the lead.
#[tokio::test]
async fn a_run_that_a_lead_starts_on_commits_by_hand_keeps_nook_from_merging_them() {
    let held = MergeHeld {
        held: true,
        by: HoldBy::Nobody,
    };
    for (script, by_lead) in [(MINE, true), (MINE, false), (FAILS, true), (FAILS, false)] {
        let fixture = Fixture::new();
        fixture.run(script).await;
        let commit = fixture.commit_by_hand("more");
        let person = &fixture.scheduler;
        let scheduler = if by_lead {
            person.for_a_lead()
        } else {
            person.clone()
        };
        // No text comes with either of them.
        let started = if script == MINE {
            let seen = Some(commit);
            { scheduler.recheck_seen(project(), id(1), Vec::new(), seen) }.await
        } else {
            scheduler.retry(project(), id(1), None, None).await
        };
        started.unwrap();
        person.wait(&project(), id(1)).await.unwrap();
        let expected: &[MergeHeld] = if by_lead { &[held] } else { &[] };
        assert_eq!(fixture.changed_holds(), expected, "{script} {by_lead}");
    }
}

#[tokio::test]
async fn a_text_of_a_lead_for_a_task_that_waits_keeps_nook_from_merging_it() {
    let fixture = Fixture::new();
    let slow = fixture.scheduler.request(NewTask::new(
        project(),
        Work::Prompt(format!("exec {}", run_until_stopped())),
    ));
    let slow = slow.await.unwrap().id;
    let mut waits = NewTask::new(project(), Work::Prompt(MINE.to_owned()));
    waits.after = vec![slow];
    let id = fixture.scheduler.request(waits).await.unwrap().id;
    let edit = async |scheduler: &Scheduler, text: &str| {
        let new = NewPrompt {
            text: text.to_owned(),
            expects: None,
        };
        let task = scheduler.edit_prompt(project(), id, new).await.unwrap();
        task.hold_merge_for_nobody().is_none()
    };
    assert!(!edit(&fixture.scheduler, "a person").await);
    assert!(edit(&fixture.scheduler.for_a_lead(), "a lead").await);
    fixture
        .scheduler
        .stop_project(project(), None, true)
        .await
        .unwrap();
}

/// So the events say what the person decided about.
#[tokio::test]
async fn a_release_is_recorded_for_each_hold_and_only_a_person_can_ask_for_it() {
    let fixture = Fixture::new();
    fixture.run(FAILS).await;
    let hold = async |scheduler: &Scheduler, held| {
        let held = scheduler.hold_merge(project(), id(1), held);
        held.await.unwrap();
        fixture.changed_holds().len()
    };
    let person = &fixture.scheduler;
    let lead = person.for_a_lead();
    assert_eq!(hold(person, false).await, 0, "nothing is held");
    let text = Some(FAILS.to_owned());
    lead.retry(project(), id(1), text, None).await.unwrap();
    person.wait(&project(), id(1)).await.unwrap();
    // What a lead may ask for is said in the protocol, see `Request::allowed`.
    assert_eq!(hold(&lead, true).await, 2);
    assert_eq!(hold(person, true).await, 2, "it is held already");

    assert_eq!(hold(person, false).await, 4);
    let released = [HoldBy::Nobody, HoldBy::Person].map(|by| MergeHeld { held: false, by });
    assert_eq!(fixture.changed_holds()[2..], released);
}

/// Another check can come after the first one has passed.
#[tokio::test]
async fn a_commit_has_all_of_its_checks_two_minutes_after_the_push_and_not_before() {
    let mut fixture = Fixture::with_pull_request(MINE).await;
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.round().await;
    let status = fixture.status();
    assert!(status.checks_registered && !status.had_time_for_checks);

    fixture.make_earlier(PUSHED, Duration::from_secs(120));
    fixture.round().await;
    assert!(fixture.status().had_time_for_checks);
}

/// GitHub lists the job that waits for the first one only later.
#[tokio::test]
async fn a_pull_request_is_not_ready_while_its_workflow_runs() {
    let mut fixture = Fixture::with_pull_request(MINE).await;
    fixture.github.leave_runs_open(true);
    fixture.github.set_checks(1, &[("first", Some("SUCCESS"))]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ checks run");

    // A person does not wait for the app of somebody else.
    let other = [(0, "first", Some("SUCCESS"))];
    fixture.github.set_checks_of_jobs(1, &other);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
    assert!(fixture.status().has_open_suite);

    fixture.github.leave_runs_open(false);
    fixture.github.set_checks(1, &[("first", Some("SUCCESS"))]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
    assert!(!fixture.status().has_open_suite);
}
