//! What is recorded for the question whether Nook may merge a task by itself. What follows from it
//! is decided in `nook-protocol`, see `pull_request/by_nook.rs`. These tests protect
//! `docs/task-model.md#what-nook-merges-by-itself`.

use std::process::Stdio;

use nook_protocol::event::StartedBy;
use nook_protocol::pull_request::{ByNook, Held, Wait};
use nook_test_support::run_until_stopped;
use tokio::process::Command;

use super::*;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::system::launch::Output;
use crate::system::supervisor::Role;

const MINE: &str = "echo mine > code";

impl Fixture {
    /// Both files ask for it.
    fn merging_by_itself() -> Self {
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
