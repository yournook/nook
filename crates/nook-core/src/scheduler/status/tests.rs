//! What the list of the tasks and the details say of what is not in the task itself: a history that
//! cannot be read, the settings, and what holds back a gate.

use std::fs;

use nook_agent::Kind;

use crate::cause::ActionKind::{CorrectSettings, Drop, Fix, Recheck, Retry, Wait};
use crate::cause::{Action, CauseKind};
use crate::check::event::samples::sample_result;
use crate::error::describe;
use crate::event::{StateChanged, TaskCreated};
use crate::reach::event::samples::sample_reach;
use crate::scheduler::fixture::App;
use crate::store::fixture::{created, update_events};
use crate::task::TaskState;
use crate::transition::Trigger;

const FAILS: &str = r#"
[[agent]]
name = "fake"
command = "/bin/sh"
args = ["-c", "echo more >> code", "{prompt}"]

[[gate]]
name = "test"
command = "exit 1"
"#;

/// What is in the way is not in the task, and is gone as soon as somebody corrected it.
#[tokio::test]
async fn what_refuses_the_commands_now_is_said_with_the_task() {
    let app = App::new(FAILS);
    let id = app.run("a prompt").await.id;
    let actions = async || {
        let details = app.scheduler.task_details(&app.project, id).await.unwrap();
        let told = details.task.needs_you.unwrap().actions;
        let tasks = app.scheduler.tasks(&app.project).await.unwrap();
        assert_eq!(tasks[0].needs_you.as_ref().unwrap().actions, told);
        told
    };
    let kinds = |told: &[Action]| told.iter().map(|it| it.kind).collect::<Vec<_>>();
    let usual = kinds(&actions().await);
    assert_eq!(usual, [Fix, Retry, Recheck, Drop]);

    let settings = app.nook.config_file();
    let before = fs::read(&settings).ok();
    fs::write(&settings, "[").unwrap();
    let told = actions().await;
    assert_eq!(kinds(&told), [CorrectSettings]);
    assert!(told[0].does.contains("nook.toml"), "{}", told[0].does);
    let refused = app.scheduler.drop_task(app.project.clone(), id, None).await;
    refused.unwrap_err();
    match before {
        Some(before) => fs::write(&settings, before).unwrap(),
        None => fs::remove_file(&settings).unwrap(),
    }
    assert_eq!(kinds(&actions().await), usual);

    let stop = app.scheduler.stop_project(app.project.clone(), None, false);
    stop.await.unwrap();
    let told = actions().await;
    assert_eq!(kinds(&told), [Fix, Retry, Wait, Drop]);
    let says = "wait with `nook task recheck 1`, which runs the gates again, without the agent: ";
    let does = told[2].does.strip_prefix(says).unwrap();
    let project = app.project.clone();
    let refused = app.scheduler.recheck(project, id, Vec::new()).await;
    assert_eq!(does, describe(&refused.unwrap_err()));
}

#[tokio::test]
async fn an_agent_that_the_settings_do_not_have_anymore_is_named() {
    let app = App::new(FAILS);
    app.run("a prompt").await;
    app.repo.write_nook_toml(&FAILS.replace("fake", "other"));
    app.repo.commit("another agent");

    let tasks = app.scheduler.tasks(&app.project).await.unwrap();
    let told = &tasks[0].needs_you.as_ref().unwrap().actions;
    let kinds: Vec<_> = told.iter().map(|it| it.kind).collect();
    assert_eq!(kinds, [CorrectSettings, Recheck, Drop]);
    let says = "correct the settings of Nook: no agent named \"fake\"";
    assert!(told[0].does.starts_with(says), "{}", told[0].does);
}

/// The agent is in the settings, but it cannot be kept from changing the other projects that the
/// task reads.
#[tokio::test]
async fn an_agent_that_cannot_read_the_other_projects_of_the_task_is_named() {
    let app = App::new(FAILS);
    let mut store = app.open_store();
    let task = store.create_task(|_| TaskCreated {
        prompt: Some("a prompt".to_owned()),
        reach: Some(sample_reach()),
        ..created("nook/1")
    });
    let id = task.unwrap().id;
    for (from, trigger) in [
        (TaskState::Preparing, Trigger::PreparationSucceeded),
        (TaskState::Running, Trigger::AgentSucceeded),
        (TaskState::Verifying, Trigger::CheckFailed),
    ] {
        if trigger == Trigger::CheckFailed {
            store.record_check(id, sample_result()).unwrap();
        }
        let change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        store.change_state(id, change).unwrap();
    }

    let tasks = app.scheduler.tasks(&app.project).await.unwrap();
    let told = &tasks[0].needs_you.as_ref().unwrap().actions;

    let kinds: Vec<_> = told.iter().map(|it| it.kind).collect();
    // It has no commit that the gates could check again.
    assert_eq!(kinds, [CorrectSettings, Drop]);
    // In the words with which Nook refuses both.
    let (scheduler, project) = (&app.scheduler, || app.project.clone());
    let retry = scheduler.retry(project(), id, None, None).await;
    let plan = scheduler.plan_fix(project(), id, 0).await.unwrap();
    let (faults, prompt) = (plan.faults(), "fix it".to_owned());
    let fix = scheduler.fix(project(), id, faults, prompt, plan.as_of, None);
    for refused in [retry, fix.await] {
        let why = describe(&refused.unwrap_err());
        assert!(why.contains("cannot be given the repositories"), "{why}");
        assert_eq!(told[0].does, format!("correct the settings of Nook: {why}"));
    }
}

/// Such a task has a retry only with the `interactive_args` of its agent.
#[tokio::test]
async fn an_agent_that_cannot_talk_anymore_is_named_for_a_task_that_was_created_to_talk() {
    let app = App::new(FAILS);
    let task = app.open_store().create_task(|_| TaskCreated {
        interactive: true,
        ..created("nook/1")
    });
    let id = task.unwrap().id;
    let (from, trigger) = (TaskState::Preparing, Trigger::DaemonCrashed);
    let stopped = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    app.open_store().change_state(id, stopped).unwrap();

    let tasks = app.scheduler.tasks(&app.project).await.unwrap();
    let told = &tasks[0].needs_you.as_ref().unwrap().actions;

    assert_eq!(told[0].kind, CorrectSettings);
    assert!(told.iter().all(|it| it.kind != Retry), "{told:?}");
    let retry = app.scheduler.retry(app.project.clone(), id, None, None);
    let why = describe(&retry.await.unwrap_err());
    assert!(why.contains("interactive_args"), "{why}");
    let says = format!("correct the settings of Nook: {why}");
    assert_eq!(told[0].does, says);
}

/// So a resume that is possible is never refused because of what the task reads. A kind for which
/// this is not so needs a look at that in [`InTheWay`](crate::cause::InTheWay).
#[test]
fn every_kind_of_agent_that_can_be_resumed_can_read_other_projects() {
    let mut resumed = Kind::all().filter(|kind| kind.resume().is_some());
    assert!(resumed.all(|kind| kind.reads_others().is_some()));
}

#[tokio::test]
async fn a_task_whose_history_cannot_be_read_hides_neither_its_cause_nor_the_other_tasks() {
    let app = App::new(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"-c\", \"exit 1\", \"{prompt}\"]\n",
    );
    for _ in 0..2 {
        assert_eq!(app.run("a prompt").await.state, TaskState::Error);
    }
    let actions = async || {
        let tasks = app.scheduler.tasks(&app.project).await.unwrap();
        let needs = tasks.into_iter().map(|task| {
            let needs = task.needs_you.unwrap();
            assert_eq!(needs.causes[0].kind, CauseKind::AgentFailed);
            needs.actions.len()
        });
        needs.collect::<Vec<_>>()
    };
    let before = actions().await;
    assert!(before[0] > 0 && before[0] == before[1], "{before:?}");

    let database = app.nook.database(&app.project);
    update_events(
        &database,
        "data = '{}' WHERE task_id = 1 AND kind = 'agent_started'",
    );

    assert_eq!(actions().await, [0, before[1]]);
}
