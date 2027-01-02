//! Protects `docs/security-model.md#what-nook-protects`.

use std::fs;

use nook_protocol::event::Event;
use nook_protocol::lead::LeadOf;
use nook_test_support::wait_until_exists;

use crate::records::stop::{Stop, StoppedBy};
use crate::records::task::{TaskId, TaskState};
use crate::service::scheduler::base::fixture::{OnGitHub, TOML, home_settings};
use crate::service::scheduler::fixture::until;
use crate::service::scheduler::restarted_checks_tests::{kill_for_good, restart};
use crate::service::scheduler::{NewTask, Work};
use crate::system::error::describe;

/// The lead runs the script `lead` of the home.
fn on_github() -> OnGitHub {
    let interactive = "command = \"/bin/sh\"\n\
                       interactive_args = [\"HOME/lead\", \"{prompt}\"]\n";
    let home = nook_test_support::TempHome::new();
    let interactive = interactive.replace("HOME", home.path().to_str().unwrap());
    let toml = TOML.replace("command = \"/bin/sh\"\n", &interactive);
    OnGitHub::around(crate::service::scheduler::fixture::App::in_home(
        home, &toml,
    ))
}

/// Takes the gate away in the branch here.
fn weakens(on: &OnGitHub) -> String {
    let home = on.app.home.path().display();
    format!(
        "cd '{}'\nsed 's/^command = \"true\"/command = \"echo weak\"/' nook.toml > '{home}/weak'\n\
         cat '{home}/weak' > nook.toml\ngit commit -q -a -m weak\n: > '{home}/weakened'\n",
        on.app.repo.path().display()
    )
}

/// The lead weakens the gates and stays until the file `go` is there.
async fn lead_weakens(on: &OnGitHub) {
    let home = on.app.home.path();
    let stays = wait_until_exists(&format!("'{}'", home.join("go").display()));
    fs::write(home.join("lead"), format!("{}{stays}\n", weakens(on))).unwrap();
    let of = LeadOf::Project(on.app.project.clone());
    on.app.scheduler.start_lead(of).await.unwrap();
    until("the lead has changed the gates", || {
        home.join("weakened").exists()
    })
    .await;
}

fn ends(on: &OnGitHub) {
    fs::write(on.app.home.path().join("go"), "").unwrap();
}

fn stop_of(on: &OnGitHub) -> Option<Stop> {
    on.app.open_store().stop().unwrap()
}

#[track_caller]
fn is_stopped_for_the_gates(on: &OnGitHub) {
    let stop = stop_of(on).expect("the project is stopped");
    let reason = stop.reason.clone().unwrap_or_default();
    assert_eq!(stop.by, StoppedBy::Nook, "{reason}");
    assert!(
        reason.contains("the nook.toml in the branch main here changed"),
        "{reason}"
    );
}

async fn request(on: &OnGitHub, script: &str) -> TaskId {
    let work = Work::Prompt(script.to_owned());
    let new = NewTask::new(on.app.project.clone(), work);
    on.app.scheduler.request(new).await.unwrap().id
}

fn gates_ran(on: &OnGitHub, id: TaskId) -> Vec<String> {
    let store = on.app.open_store();
    let events = store.events(id).unwrap().into_iter();
    let commands = events.filter_map(|recorded| match recorded.event {
        Event::ConfigRecorded(config) => Some(config.gates),
        _ => None,
    });
    commands.flatten().map(|gate| gate.command).collect()
}

#[tokio::test]
async fn a_lead_cannot_change_the_gates_of_a_task_that_starts_later() {
    let on = on_github();
    lead_weakens(&on).await;
    let id = request(&on, "echo mine > added").await;
    until("the project is stopped", || stop_of(&on).is_some()).await;
    is_stopped_for_the_gates(&on);
    assert_eq!(gates_ran(&on, id), [""; 0], "nothing of the task has run");

    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let refused = scheduler.for_a_lead().start_project(project.clone()).await;
    let refused = describe(&refused.unwrap_err());
    assert!(
        refused.starts_with("a person has to start the project"),
        "{refused}"
    );
    is_stopped_for_the_gates(&on);

    // Whoever starts it again has read why it is stopped.
    scheduler.start_project(project.clone()).await.unwrap();
    let task = on.app.end(id).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(gates_ran(&on, id), ["echo weak"]);
    ends(&on);
}

#[tokio::test]
async fn gates_that_a_lead_has_changed_stop_the_project_when_it_ends() {
    let on = on_github();
    lead_weakens(&on).await;
    assert!(stop_of(&on).is_none());
    ends(&on);
    until("the project is stopped", || stop_of(&on).is_some()).await;
    is_stopped_for_the_gates(&on);
}

#[tokio::test]
async fn an_agent_cannot_change_the_gates_of_a_task_that_starts_beside_it() {
    let on = on_github();
    let stays = wait_until_exists(&format!("'{}'", on.app.home.path().join("go").display()));
    let first = request(&on, &format!("echo a > a\n({})\n{stays}", weakens(&on))).await;
    let weakened = on.app.home.path().join("weakened");
    until("the agent has changed the gates", || weakened.exists()).await;
    let second = request(&on, "echo b > b").await;
    until("the project is stopped", || stop_of(&on).is_some()).await;
    is_stopped_for_the_gates(&on);
    assert_eq!(gates_ran(&on, second), [""; 0]);
    ends(&on);
    on.app.stop(second).await;
    // Its gates wait for the person too.
    until("the branch that moved is recorded", || {
        let events = on.app.open_store().events(first).unwrap();
        { events.iter() }.any(|it| matches!(it.event, Event::CommitRecorded(_)))
    })
    .await;
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    scheduler.start_project(project.clone()).await.unwrap();
    let first = on.app.end(first).await;
    assert_eq!(first.state, TaskState::NeedsReview, "{}", first.reason);
}

/// The daemon that starts next knows what was there before.
#[tokio::test]
async fn gates_that_changed_while_no_daemon_looked_stop_the_project_too() {
    let mut on = on_github();
    let home = on.app.home.path().to_owned();
    let stays = wait_until_exists(&format!("'{}'", home.join("go").display()));
    let first = request(
        &on,
        &format!("echo a > a\n: > '{}/runs'\n{stays}", home.display()),
    )
    .await;
    until("the agent runs", || home.join("runs").exists()).await;
    kill_for_good(&on.app).await;
    on.app.repo.write(
        "nook.toml",
        TOML.replace("command = \"true\"", "command = \"echo weak\""),
    );
    on.app.repo.commit("weak");
    restart(&mut on.app).await;
    on.app.end(first).await;
    // It can be stopped already for the branch that moved, which says nothing about the gates.
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    scheduler.start_project(project.clone()).await.unwrap();
    let second = request(&on, "echo b > b").await;
    until("the project is stopped", || stop_of(&on).is_some()).await;
    is_stopped_for_the_gates(&on);
    assert_eq!(gates_ran(&on, second), [""; 0]);
    on.app.stop(second).await;
}

#[tokio::test]
async fn a_nook_toml_that_the_person_commits_while_nobody_works_counts_at_once() {
    let on = on_github();
    assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.app
        .repo
        .write("nook.toml", toml.replace("\"true\"", "\"echo mine\""));
    on.app.repo.commit("not pushed");
    let id = request(&on, "echo b > b").await;
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    assert_eq!(gates_ran(&on, id), ["echo mine"]);
    assert!(stop_of(&on).is_none());
}

/// All settings are those of the person then.
#[tokio::test]
async fn a_nook_toml_that_an_agent_adds_stops_the_project_too() {
    let on = on_github();
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    home_settings(&on.app.home, &toml);
    on.app.repo.git(&["rm", "-q", "nook.toml"]);
    on.app.repo.commit("without");
    assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
    let adds = "cd \"$repo\"; echo '[env]' > nook.toml; git add nook.toml; git commit -q -m own";
    on.app.run(&format!("echo b > b; ({adds})")).await;
    until("the project is stopped", || stop_of(&on).is_some()).await;
    is_stopped_for_the_gates(&on);
}

/// Two runs have found the change, and the second one comes to stop the project only after the
/// person has started it.
#[tokio::test]
async fn a_change_that_the_person_agreed_to_stops_the_project_only_once() {
    let on = on_github();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    lead_weakens(&on).await;
    let (_, _, is_changed) = scheduler.settings_now(project).await.unwrap();
    assert!(is_changed);
    scheduler.stop_for(project).await.unwrap();
    is_stopped_for_the_gates(&on);
    scheduler.start_project(project.clone()).await.unwrap();

    scheduler.stop_for(project).await.unwrap();

    assert_eq!(stop_of(&on), None);
    ends(&on);
}

/// It says how many tasks there can be, and nothing about what they have to pass.
#[tokio::test]
async fn another_limit_counts_at_once_also_if_somebody_works() {
    let on = on_github();
    let home = on.app.home.path().to_owned();
    let stays = wait_until_exists(&format!("'{}'", home.join("go").display()));
    let first = request(
        &on,
        &format!("echo a > a\n: > '{}/runs'\n{stays}", home.display()),
    )
    .await;
    until("the agent runs", || home.join("runs").exists()).await;
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    let toml = toml.replace("max_parallel = 10", "max_parallel = 11");
    on.app.repo.write("nook.toml", toml).commit("more at once");
    let second = request(&on, "echo b > b").await;
    assert_eq!(on.app.end(second).await.state, TaskState::Passed);
    ends(&on);
    on.app.end(first).await;
    assert!(stop_of(&on).is_none());
}

#[tokio::test]
async fn a_nook_toml_that_github_has_counts_also_if_somebody_works() {
    let on = on_github();
    let home = on.app.home.path().to_owned();
    let stays = wait_until_exists(&format!("'{}'", home.join("go").display()));
    let first = request(
        &on,
        &format!("echo a > a\n: > '{}/runs'\n{stays}", home.display()),
    )
    .await;
    until("the agent runs", || home.join("runs").exists()).await;
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.others_push("nook.toml", &toml.replace("\"true\"", "\"echo theirs\""));
    on.update().await.unwrap();
    let second = request(&on, "echo b > b").await;
    assert_eq!(on.app.end(second).await.state, TaskState::Passed);
    assert_eq!(gates_ran(&on, second), ["echo theirs"]);
    ends(&on);
    assert_eq!(on.app.end(first).await.state, TaskState::Passed);
    assert!(stop_of(&on).is_none());
}
