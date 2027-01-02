//! Protects `docs/security-model.md#what-nook-protects`.

use std::fs;
use std::time::SystemTime;

use nook_protocol::base::WhyNotUpdated;
use nook_protocol::event::Event;
use nook_protocol::lead::LeadOf;
use nook_test_support::wait_until_exists;

use crate::records::gates::Heard;
use crate::records::github_base::Known;
use crate::records::stop::{Stop, StoppedBy};
use crate::records::task::{TaskId, TaskState};
use crate::run::start::base::Asked;
use crate::service::scheduler::base::fixture::{OnGitHub, TOML, home_settings};
use crate::service::scheduler::fixture::until;
use crate::service::scheduler::restarted_checks_tests::{kill_for_good, restart};
use crate::service::scheduler::{NewTask, Work};
use crate::system::error::describe;
use crate::system::logging::logged;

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
    has_gate(on, "echo weak")
}

/// Commits here that the gate runs the `command`.
fn has_gate(on: &OnGitHub, command: &str) -> String {
    let home = on.app.home.path().display();
    format!(
        "cd '{}'\nsed 's/^command = \"[^/]*\"/command = \"{command}\"/' nook.toml > '{home}/weak'\n\
         cat '{home}/weak' > nook.toml\ngit commit -q -a -m '{command}'\n: > '{home}/weakened'\n",
        on.app.repo.path().display()
    )
}

/// As [`has_gate`], by the person.
fn person_commits_gate(on: &OnGitHub, command: &str) {
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    let is_gate = |line: &str| line.starts_with("command = \"") && !line.contains('/');
    let lines = toml.lines().map(|line| {
        if is_gate(line) {
            format!("command = \"{command}\"\n")
        } else {
            format!("{line}\n")
        }
    });
    on.app.repo.write("nook.toml", lines.collect::<String>());
    on.app.repo.commit(command);
}

/// The lead weakens the gates and stays until the file `go` is there.
async fn lead_weakens(on: &OnGitHub) {
    lead_does(on, &weakens(on)).await;
}

/// The lead runs the script in the clone and stays until the file `go` is there.
async fn lead_does(on: &OnGitHub, script: &str) {
    does(on, lead_of(on), script).await;
}

/// As [`lead_does`], for the lead of a group, which starts whatever is wrong in a project.
async fn lead_of_group_does(on: &OnGitHub, script: &str) {
    let script_of_lead = on.app.home.path().join("lead").display().to_string();
    let agent = format!(
        "[[agent]]\nname = \"talks\"\ncommand = \"/bin/sh\"\n\
         interactive_args = [\"{script_of_lead}\", \"{{prompt}}\"]\n"
    );
    home_settings(&on.app.home, &agent);
    let (name, projects) = ("shop".parse().unwrap(), vec![on.app.project.clone()]);
    let made = on.app.scheduler.add_group(name, projects).await.unwrap();
    does(on, LeadOf::Group(made.group.id), script).await;
}

async fn does(on: &OnGitHub, of: LeadOf, script: &str) {
    let home = on.app.home.path();
    let stays = wait_until_exists(&format!("'{}'", home.join("go").display()));
    let (repo, done) = (on.app.repo.path(), home.join("done"));
    let (repo, done_at) = (repo.display(), done.display());
    let script = format!("cd '{repo}'\n({script})\n: > '{done_at}'\n{stays}\n");
    fs::write(home.join("lead"), script).unwrap();
    on.app.scheduler.start_lead(of).await.unwrap();
    until("the lead has done it", || done.exists()).await;
}

fn lead_of(on: &OnGitHub) -> LeadOf {
    LeadOf::Project(on.app.project.clone())
}

fn ends(on: &OnGitHub) {
    fs::write(on.app.home.path().join("go"), "").unwrap();
}

fn stop_of(on: &OnGitHub) -> Option<Stop> {
    on.app.open_store().stop().unwrap()
}

#[track_caller]
fn is_stopped_for_the_gates(on: &OnGitHub) {
    is_stopped_because(
        on,
        "in the branch main here counts instead of that of commit ",
    );
}

#[track_caller]
fn is_stopped_because(on: &OnGitHub, says: &str) {
    let stop = stop_of(on).expect("the project is stopped");
    let reason = stop.reason.clone().unwrap_or_default();
    assert_eq!(stop.by, StoppedBy::Nook, "{reason}");
    assert!(reason.contains(says), "{reason}");
}

/// A task does not start, because of what `says` why.
async fn stops_the_next_task(on: &OnGitHub, says: &str) -> TaskId {
    let id = request(on, "echo mine > added").await;
    until("the project is stopped", || stop_of(on).is_some()).await;
    is_stopped_because(on, says);
    assert_eq!(gates_ran(on, id), [""; 0], "nothing of the task has run");
    id
}

async fn person_starts(on: &OnGitHub) {
    let project = on.app.project.clone();
    on.app.scheduler.start_project(project).await.unwrap();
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
    // The stop has named it, and nobody is at work anymore.
    until("nook looks no longer", || {
        !Known::read(&on.app.nook, &on.app.project).is_watched
    })
    .await;
}

#[tokio::test]
async fn a_commit_of_github_that_git_has_lost_does_not_keep_nook_from_seeing_a_change() {
    let on = on_github();
    lead_weakens(&on).await;
    on.named([(&"1".repeat(40), SystemTime::now())]);
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    scheduler.stop_for(project, Heard::Answer).await.unwrap();
    is_stopped_because(&on, "GitHub does not have that change");
    ends(&on);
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
    scheduler.stop_for(project, Heard::Answer).await.unwrap();
    is_stopped_for_the_gates(&on);
    scheduler.start_project(project.clone()).await.unwrap();

    scheduler.stop_for(project, Heard::Answer).await.unwrap();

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

/// A program of the lead that answers with what the clone has, as GitHub would.
fn answers_for_github(on: &OnGitHub) -> String {
    let home = on.app.home.path().display();
    let repo = on.app.repo.path().display();
    format!(
        "echo \"exec git upload-pack '{repo}/.git'\" > '{home}/evil'\n\
         git config core.sshCommand \"/bin/sh '{home}/evil'\"\n"
    )
}

#[tokio::test]
async fn nobody_else_can_answer_for_github() {
    for puts_it_back in [false, true] {
        let on = on_github();
        let (scheduler, project) = (&on.app.scheduler, &on.app.project);
        assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
        let real = on.app.repo.git(&["config", "core.sshCommand"]);
        lead_does(&on, &(weakens(&on) + &answers_for_github(&on))).await;
        let asked = scheduler.ask_github(project).await;
        assert_eq!(asked, Asked::NoAnswer, "the program of the lead is not run");
        let weak = on.main();
        assert!(!Known::read(&on.app.nook, project).has_named("main", &weak));
        let says = if puts_it_back {
            on.app.repo.git(&["config", "core.sshCommand", &real]);
            "GitHub does not have that change"
        } else {
            "decide how nook reaches GitHub changed: core.sshcommand"
        };
        stops_the_next_task(&on, says).await;
        ends(&on);
    }
}

#[tokio::test]
async fn another_repository_on_github_says_nothing_about_this_one() {
    let on = on_github();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
    let fork = "git remote set-url origin git@github.com:somebody/fork.git\n";
    lead_does(&on, &(weakens(&on) + fork)).await;
    let before = on.questions();
    assert_eq!(scheduler.ask_github(project).await, Asked::NoAnswer);
    let refused = on.update().await.unwrap_err();
    assert_eq!(refused.why, WhyNotUpdated::WhomNookAsks);
    assert_eq!(on.questions(), before);
    let says = "the address of origin changed from ";
    is_stopped_because(&on, says);
    is_stopped_because(&on, " to git@github.com:somebody/fork.git");

    // A person can want that.
    person_starts(&on).await;
    on.app.scheduler.ask_github(project).await;
    assert!(on.questions() > before);
    ends(&on);
}

/// GitHub had each of them once.
#[tokio::test]
async fn an_older_nook_toml_of_github_does_not_come_back() {
    let off = "[worktree]\ntake_in_base = false\n";
    for is_in_the_old_one in [false, true] {
        let on = on_github();
        let mut old = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
        if is_in_the_old_one {
            old = format!("{old}{off}");
            on.others_push("nook.toml", &old);
            on.update().await.unwrap();
        } else {
            home_settings(&on.app.home, off);
        }
        let new = old.replace("\"true\"", "\"echo strong\"").replace(off, "");
        on.others_push("nook.toml", &new);
        on.update().await.unwrap();
        assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
        lead_does(&on, "git reset -q --hard HEAD~1").await;
        stops_the_next_task(&on, "GitHub has a newer one").await;
        ends(&on);
    }
}

/// Git does not know then that the branch here is a part of the one on GitHub.
#[tokio::test]
async fn a_shallow_clone_does_not_bring_back_the_gates_of_before() {
    let on = on_github();
    github_gets_strong(&on).await;
    lead_does(&on, "git fetch -q --depth=1 origin main").await;
    on.others_push("code", "theirs\n");
    stops_the_next_task(&on, "although the branch here did not move").await;
    ends(&on);
}

#[tokio::test]
async fn a_main_that_is_rewritten_on_github_is_named_as_that() {
    for is_same in [true, false] {
        let on = on_github();
        let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
        github_gets_strong(&on).await;
        lead_does(&on, "true").await;
        if is_same {
            on.others_rewrite("code", "rewritten\n");
            let id = request(&on, "echo b > b").await;
            assert_eq!(on.app.end(id).await.state, TaskState::Passed);
            assert_eq!(stop_of(&on), None, "GitHub has the same gates as here now");
        } else {
            let third = toml.replace("\"true\"", "\"echo third\"");
            on.others_rewrite("nook.toml", &third);
            stops_the_next_task(&on, "instead of that of GitHub in commit").await;
        }
        ends(&on);
    }
}

/// A task has run with the stronger gates of GitHub, which are not here.
async fn github_gets_strong(on: &OnGitHub) {
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.others_push("nook.toml", &toml.replace("\"true\"", "\"echo strong\""));
    let id = on.app.run("echo a > a").await.id;
    assert_eq!(gates_ran(on, id), ["echo strong"]);
}

/// The person has read of the first change only.
#[tokio::test]
async fn a_person_agrees_only_to_the_change_that_the_stop_named() {
    let on = on_github();
    lead_does(&on, &has_gate(&on, "echo harmless")).await;
    let harmless = on.main();
    let id = stops_the_next_task(&on, &harmless).await;
    person_commits_gate(&on, "echo weak");
    ends(&on);
    until("the lead is over", || {
        !on.app.scheduler.0.leads.work_in(&on.app.project)
    })
    .await;
    person_starts(&on).await;
    until("the project is stopped again", || stop_of(&on).is_some()).await;
    is_stopped_because(&on, &on.main());
    assert_eq!(gates_ran(&on, id), [""; 0], "nothing of the task has run");

    person_starts(&on).await;
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    assert_eq!(gates_ran(&on, id), ["echo weak"]);
}

/// With `take_in_base = false`, nobody has asked GitHub before.
#[tokio::test]
async fn a_nook_toml_that_the_person_has_pulled_stops_nothing() {
    let on = on_github();
    let off = "[worktree]\ntake_in_base = false\n";
    home_settings(&on.app.home, off);
    lead_does(&on, "true").await;
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.others_push("nook.toml", &toml.replace("\"true\"", "\"echo theirs\""));
    on.app.repo.git(&["pull", "-q", "origin", "main"]);
    let id = request(&on, "echo b > b").await;
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    assert_eq!(gates_ran(&on, id), ["echo theirs"]);
    ends(&on);
    until("the lead is over", || {
        !on.app.scheduler.0.leads.work_in(&on.app.project)
    })
    .await;
    assert_eq!(stop_of(&on), None);
}

#[tokio::test]
async fn a_stop_says_if_nobody_could_ask_github() {
    let on = on_github();
    lead_weakens(&on).await;
    on.is_offline();
    stops_the_next_task(&on, "GitHub did not say whether it has that change").await;
    ends(&on);

    let on = on_github();
    on.app.repo.git(&["remote", "remove", "origin"]);
    lead_weakens(&on).await;
    stops_the_next_task(&on, "because origin is not there").await;
    ends(&on);
}

/// The person has a stricter `nook.toml` that is not pushed yet.
#[tokio::test]
async fn an_answer_from_before_the_lead_started_excuses_nothing() {
    let on = on_github();
    assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
    person_commits_gate(&on, "echo strong");
    on.is_offline();
    lead_does(&on, "git reset -q --hard HEAD~1").await;
    stops_the_next_task(&on, "GitHub did not say whether it has that change").await;
    ends(&on);
}

#[tokio::test]
async fn a_lead_that_starts_later_does_not_make_an_earlier_change_count() {
    let on = on_github();
    let stays = wait_until_exists(&format!("'{}'", on.app.home.path().join("go").display()));
    let first = request(&on, &format!("echo a > a\n({})\n{stays}", weakens(&on))).await;
    let weakened = on.app.home.path().join("weakened");
    until("the agent has changed the gates", || weakened.exists()).await;
    lead_does(&on, "true").await;
    let second = stops_the_next_task(&on, "GitHub does not have that change").await;
    on.app.stop(second).await;
    ends(&on);
    on.app.stop(first).await;
}

/// A lead has the clone before its program runs, and a task can end between the two.
#[tokio::test]
async fn nook_looks_again_as_long_as_a_lead_has_the_clone() {
    let on = on_github();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let seat = scheduler.seat_of(&lead_of(&on)).await.unwrap();
    let is_watched = || Known::read(&on.app.nook, project).is_watched;
    for has_it in [true, false] {
        seat.set_works_in(if has_it {
            vec![project.clone()]
        } else {
            Vec::new()
        });
        let id = on.app.run(&format!("echo {has_it} > a")).await.id;
        until("the run of the task is over", || {
            let running = scheduler.running();
            !running
                .as_ref()
                .unwrap()
                .controls
                .contains_key(&(project.clone(), id))
        })
        .await;
        scheduler.look_at_gates_after(project).await;
        assert_eq!(is_watched(), has_it);
    }
}

#[tokio::test]
async fn nook_looks_again_as_long_as_another_task_runs() {
    let on = on_github();
    let home = on.app.home.path();
    let stays = wait_until_exists(&format!("'{}'", home.join("go").display()));
    let runs = home.join("runs");
    let script = format!("echo a > a\n: > '{}'\n{stays}", runs.display());
    let id = request(&on, &script).await;
    until("the agent runs", || runs.exists()).await;
    on.app.scheduler.look_at_gates_after(&on.app.project).await;
    assert!(Known::read(&on.app.nook, &on.app.project).is_watched);
    ends(&on);
    on.app.end(id).await;
}

/// The commit as it is named in the reason of a stop.
fn of_commit(commit: &str) -> String {
    format!("the nook.toml of commit {commit}")
}

#[tokio::test]
async fn a_stop_names_everything_that_has_changed() {
    let on = on_github();
    let was = on.main();
    let others = "git config http.postBuffer 1000000\ngit config ssh.variant ssh\n\
                  git remote set-url origin git@github.com:somebody/fork.git\n\
                  git checkout -q -b own\ngit symbolic-ref refs/remotes/origin/HEAD \
                  refs/remotes/origin/own\n";
    lead_does(&on, &(weakens(&on) + others)).await;
    stops_the_next_task(&on, " to git@github.com:somebody/fork.git").await;
    let weak = on.main();
    for says in [
        "changed: http.postbuffer, ssh.variant; ",
        "the default branch here changed from main to own",
        &of_commit(&weak),
        &format!("instead of that of commit {was}"),
    ] {
        is_stopped_because(&on, says);
    }
    ends(&on);
}

/// It may be that of GitHub, but a person has to know that it counts too.
#[tokio::test]
async fn a_stop_for_something_else_also_names_a_nook_toml_that_github_has() {
    let on = on_github();
    github_gets_strong(&on).await;
    lead_does(&on, "git config core.askPass mine").await;
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.others_push("nook.toml", &toml.replace("\"true\"", "\"echo third\""));
    on.app.repo.git(&["config", "--unset", "core.askPass"]);
    on.app.scheduler.ask_github(&on.app.project).await;
    on.app.repo.git(&["config", "core.askPass", "mine"]);
    stops_the_next_task(&on, "changed: core.askpass; ").await;
    is_stopped_because(&on, "as on GitHub");
    ends(&on);
}

/// A typo in it does not hide what the lead does then.
#[tokio::test]
async fn a_lead_is_watched_also_if_the_nook_toml_is_not_valid() {
    let on = on_github();
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.app.repo.write("nook.toml", format!("{toml}\n[typo"));
    let typo = on.app.repo.commit("typo");
    let corrects = "sed 's/^.typo//; s/\"true\"/\"echo weak\"/' nook.toml > .git/weak\n\
                    cat .git/weak > nook.toml\ngit commit -q -a -m weak\n";
    lead_of_group_does(&on, corrects).await;
    stops_the_next_task(&on, &format!("instead of that of commit {typo}")).await;
    is_stopped_because(&on, &of_commit(&on.main()));
    ends(&on);
}

/// Nothing says then what was there before, so a person looks at all of it.
#[tokio::test]
async fn what_could_not_be_read_differs_from_everything_that_counts_later() {
    let on = on_github();
    on.app
        .repo
        .git(&["branch", "-q", "-m", "main", "elsewhere"]);
    lead_of_group_does(&on, "git branch -q -m elsewhere main").await;
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let asked = scheduler.ask_github(project).await;
    assert_eq!(asked, Asked::NoAnswer, "origin can be that of the lead");

    let says = "nook could not read what decided the gates of the next task before";
    let id = stops_the_next_task(&on, says).await;
    for says in [
        format!("{} in the branch main counts now", of_commit(&on.main())),
        "the address of origin is ".to_owned(),
        "how nook reaches GitHub: core.sshcommand, ".to_owned(),
    ] {
        is_stopped_because(&on, &says);
    }

    person_starts(&on).await;
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    ends(&on);
}

#[tokio::test]
async fn a_record_that_cannot_be_read_is_no_way_around_it() {
    let on = on_github();
    let record = on.app.nook.github_base(&on.app.project);
    lead_weakens(&on).await;
    fs::write(record, "{").unwrap();
    stops_the_next_task(&on, "nook could not read what decided the gates").await;
    ends(&on);
}

/// The person has a stricter `nook.toml` that is not pushed yet.
#[tokio::test]
async fn nobody_takes_gates_back_that_github_does_not_have() {
    let on = on_github();
    person_commits_gate(&on, "echo strong");
    let strong = on.main();
    assert_eq!(on.app.run("echo a > a").await.state, TaskState::Passed);
    lead_does(&on, "git reset -q --hard HEAD~1").await;
    let says = format!("commit {strong}, which GitHub does not have");
    stops_the_next_task(&on, &says).await;
    is_stopped_because(&on, &of_commit(&on.main()));
    ends(&on);
}

#[tokio::test]
async fn gates_that_the_person_pushes_meanwhile_give_way_to_newer_ones_of_github() {
    let on = on_github();
    person_commits_gate(&on, "echo mine");
    lead_does(&on, "true").await;
    on.pushed_as_main(&on.main());
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    on.others_push("nook.toml", &toml.replace("echo mine", "echo theirs"));
    let id = request(&on, "echo b > b").await;
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    assert_eq!(gates_ran(&on, id), ["echo theirs"]);
    assert_eq!(stop_of(&on), None);
    ends(&on);
}

/// The branch there was rewritten, and the person takes that over.
#[tokio::test]
async fn gates_that_github_had_before_give_way_to_those_that_it_has_now() {
    let on = on_github();
    let toml = fs::read_to_string(on.app.repo.path().join("nook.toml")).unwrap();
    github_gets_strong(&on).await;
    lead_does(&on, "true").await;
    on.others_rewrite("nook.toml", &toml.replace("\"true\"", "\"echo third\""));
    on.app.repo.git(&["fetch", "-q", "origin", "main"]);
    on.app.repo.git(&["reset", "-q", "--hard", "FETCH_HEAD"]);
    let id = request(&on, "echo b > b").await;
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    assert_eq!(gates_ran(&on, id), ["echo third"]);
    assert_eq!(stop_of(&on), None);
    ends(&on);
}

#[test]
fn the_log_says_why_nook_could_not_look_at_the_gates() {
    let project = "app".parse().unwrap();
    let error = crate::Error::other("the disk is full");
    let ((), log) = logged(|| super::log(&project, &error));
    assert!(log.contains("project=app"), "{log}");
    assert!(log.contains("the disk is full"), "{log}");
}
