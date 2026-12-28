//! What the list of the tasks and the details say of what is not in the task itself: a history that
//! cannot be read, the settings, and what holds back a gate.

use std::fs;

use crate::cause::ActionKind::{CorrectSettings, Drop, Fix, Recheck, Retry, Wait};
use crate::cause::{Action, CauseKind};
use crate::error::describe;
use crate::scheduler::fixture::App;
use crate::store::fixture::update_events;
use crate::task::TaskState;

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
