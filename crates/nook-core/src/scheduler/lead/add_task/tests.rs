use std::fs;
use std::future::ready;
use std::pin::pin;

use nook_test_support::TestRepo;
use tokio::time::timeout;

use super::super::super::fixture::DEADLINE;
use super::super::fixture::{ENDS, Run, Talks, app};
use super::*;
use crate::operation::Said;
use crate::project::DisplayName;
use crate::requests::AskedBy;
use crate::task::{Task, TaskState};

pub(in crate::scheduler::lead) fn asked(call: &str) -> AskedTask {
    AskedTask {
        call: call.to_owned(),
        project_name: None,
        title: "Retry failed uploads".to_owned(),
        prompt: "Try each upload\n- three times.".to_owned(),
    }
}

/// A lead whose program runs, in a project that starts no task. It has got no message yet.
async fn lead() -> (Talks, Run) {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    let stops = it.app.scheduler.stop_project(app(), None, false);
    stops.await.unwrap();
    (it, run)
}

pub(in crate::scheduler::lead) async fn adds_with(
    it: &Talks,
    secret: &str,
    asked: AskedTask,
) -> Result<AddedTask, String> {
    let adds = it.app.scheduler.add_lead_task(secret, asked);
    let added = timeout(DEADLINE, adds).await.expect("it answers");
    added.map_err(|error| describe(&error))
}

pub(in crate::scheduler::lead) async fn adds(
    it: &Talks,
    run: &Run,
    asked: AskedTask,
) -> Result<LeadTask, String> {
    let added = adds_with(it, &run.secret(), asked).await;
    added.map(|added| added.task)
}

fn tasks(it: &Talks) -> Vec<Task> {
    let store = it.app.scheduler.open_store(&app()).unwrap();
    store.tasks().unwrap()
}

/// Starts the project again without its only task, whose agent would be another run of the script. The
/// lead of a stopped project does not start.
async fn lets_go_on(it: &Talks, task: &LeadTask) {
    let scheduler = &it.app.scheduler;
    scheduler.drop_task(app(), task.id, None).await.unwrap();
    scheduler.start_project(app()).await.unwrap();
}

#[tokio::test]
async fn a_task_of_a_lead_waits_as_any_other_and_everybody_sees_whose_it_is() {
    let (it, run) = lead().await;
    it.prompts(&run).await;

    let answer = adds_with(&it, &run.secret(), asked("call-1")).await;
    let AddedTask {
        task: added,
        reason,
    } = answer.unwrap();

    assert_eq!(
        added.line(),
        "+ task 1 for app · Retry failed uploads · queued"
    );
    assert!(reason.contains("stopped"), "{reason}");
    // There is no other project that its agent could read.
    assert!(!reason.contains("reads only"), "{reason}");
    let [task] = &tasks(&it)[..] else {
        panic!("there is one task");
    };
    let expected = ByLead {
        lead: it.lead.clone(),
        label: "app".to_owned(),
        conversation: 1,
        call: "call-1".to_owned(),
        by_itself: false,
        reason: None,
        reasons: [].into(),
    };
    assert_eq!(task.by_lead.as_deref(), Some(&expected));
    assert_eq!(task.prompt, Some(asked("").prompt));
    assert_eq!(task.agent.as_deref(), Some("claude"));
    assert_eq!((&task.reach, task.interactive), (&None, false));
    let project = app();
    let details = it.app.scheduler.task_details(&project, task.id);
    let details = details.await.unwrap();
    assert_eq!(details.asked[0].by, AskedBy::Lead);
    let by_lead = details.by_lead.unwrap();
    assert_eq!(by_lead.describe(), "from the lead of app, conversation 1");

    assert_eq!(it.show().await.tasks, std::slice::from_ref(&added));
    let told = it.prompts(&run).await;
    assert!(told.ends_with(&added.line()), "{told}");

    // The person cancels it like any other.
    let drops = it.app.scheduler.drop_task(app(), task.id, None);
    drops.await.unwrap();
    let shown = it.show().await.tasks;
    assert_eq!(shown[0].state, TaskState::Dropped);
}

/// The daemon can be killed, or the connection lost, after the task was recorded and before the lead
/// got the answer.
#[tokio::test]
async fn the_same_call_finds_its_task_and_makes_no_second_one() {
    let (mut it, run) = lead().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    let added = adds(&it, &run, asked("call-1")).await.unwrap();
    assert_eq!(adds(&it, &run, asked("call-1")).await.unwrap(), added);
    // Also once it could make none.
    it.ends_turn(&run).await;
    assert_eq!(adds(&it, &run, asked("call-1")).await.unwrap(), added);

    lets_go_on(&it, &added).await;
    it.kill_daemon().await;
    it.start_daemon().await;
    let error = adds(&it, &run, asked("call-1")).await.unwrap_err();
    assert!(error.contains("no agent that runs now"), "{error}");
    let (lead, run) = it.start_heard().await;
    assert_eq!((lead.conversation, lead.tasks.len()), (1, 1));
    let told = it.prompts(&run).await;
    assert!(told.contains("+ task 1 for app"), "{told}");
    let found = adds(&it, &run, asked("call-1")).await.unwrap();
    assert_eq!(found.id, added.id);
    assert_eq!(tasks(&it).len(), 1);
}

#[tokio::test]
async fn another_conversation_has_calls_and_tasks_of_its_own() {
    let (it, run) = lead().await;
    it.prompts(&run).await;
    let first = adds(&it, &run, asked("call-1")).await.unwrap();
    let cleared = it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    assert_eq!(cleared.tasks, std::slice::from_ref(&first));
    let error = adds(&it, &run, asked("call-2")).await.unwrap_err();
    assert!(error.contains("no agent that runs now"), "{error}");

    lets_go_on(&it, &first).await;
    let (lead, run) = it.start_heard().await;
    it.app
        .scheduler
        .stop_project(app(), None, false)
        .await
        .unwrap();
    assert_eq!((lead.conversation, lead.tasks), (2, vec![]));
    let told = it.prompts(&run).await;
    assert!(!told.contains("+ task"), "{told}");
    let second = adds(&it, &run, asked("call-1")).await.unwrap();
    assert_ne!(second.id, first.id);
    assert_eq!(it.show().await.tasks, std::slice::from_ref(&second));
    // Whoever was there while the first one was cleared still asks for its tasks.
    let made = async |conversation| {
        let tasks = it.app.scheduler.lead_tasks(it.lead.clone(), conversation);
        let ids = tasks.await.unwrap().0.into_iter().map(|task| task.id);
        ids.collect::<Vec<_>>()
    };
    assert_eq!(made(1).await, [first.id]);
    assert_eq!(made(2).await, [second.id]);
}

#[tokio::test]
async fn a_message_is_good_for_ten_tasks_and_what_was_refused_does_not_count() {
    let (it, run) = lead().await;
    let without = "this turn is over or began without one";
    let refused = |error: Result<LeadTask, String>, why: &str| {
        let error = error.unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    refused(adds(&it, &run, asked("early")).await, without);

    it.prompts(&run).await;
    let blank = AskedTask {
        prompt: " \n".to_owned(),
        ..asked("blank")
    };
    refused(adds(&it, &run, blank).await, "the prompt is empty");
    for number in 1..=10 {
        let call = format!("call-{number}");
        adds(&it, &run, asked(&call)).await.unwrap();
        // The same one again does not count either.
        adds(&it, &run, asked(&call)).await.unwrap();
    }
    refused(adds(&it, &run, asked("more")).await, "at most 10 tasks");
    it.prompts(&run).await;
    adds(&it, &run, asked("more")).await.unwrap();

    it.hears(&run, ENDS).await.unwrap();
    refused(adds(&it, &run, asked("late")).await, without);
    it.prompts(&run).await;
    it.hears(&run, Said::Interrupted).await.unwrap();
    refused(adds(&it, &run, asked("late")).await, without);
    assert_eq!(tasks(&it).len(), 11);
}

#[tokio::test]
async fn a_lead_without_hooks_is_told_that_it_never_can_make_a_task() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    let error = adds(&it, &run, asked("call-1")).await.unwrap_err();
    assert!(error.contains("disableAllHooks"), "{error}");
    assert_eq!(tasks(&it), []);
}

#[tokio::test]
async fn what_cannot_be_a_task_says_why_and_nothing_is_made() {
    let (it, run) = lead().await;
    it.prompts(&run).await;
    let title = |title: &str| AskedTask {
        title: title.to_owned(),
        ..asked("call-1")
    };
    let prompt = |prompt: &str| AskedTask {
        prompt: prompt.to_owned(),
        ..asked("call-1")
    };
    let other = AskedTask {
        project_name: Some("api".to_owned()),
        ..asked("call-1")
    };
    for (asked, why) in [
        (asked("no ID"), "the ID of the call"),
        (other, "only for this project, and not for \"api\""),
        (title(" "), "it is blank"),
        (title("One\ntwo"), "a control character"),
        (title(&"a".repeat(257)), "longer than 256 characters"),
        (prompt("/cost"), "begins with a `/`"),
        (prompt("\u{1b}[2J"), "a control character"),
        (prompt(&"a".repeat(200_000)), "too long"),
    ] {
        let error = adds(&it, &run, asked).await.unwrap_err();
        assert!(error.contains(why), "{why}: {error}");
    }
    let error = adds_with(&it, "another", asked("call-1")).await;
    assert!(error.unwrap_err().contains("no agent that runs now"));
    assert_eq!(tasks(&it), []);
}

#[tokio::test]
async fn a_lead_can_name_its_project_as_people_do() {
    let (it, run) = lead().await;
    let new: DisplayName = "My app".parse().unwrap();
    let renames = it.app.scheduler.rename_project(app(), new);
    renames.await.unwrap();
    it.prompts(&run).await;
    // It was told the first one when it started, which is also the name in Nook.
    for name in ["app", "My app"] {
        let named = AskedTask {
            project_name: Some(name.to_owned()),
            ..asked(&name.replace(' ', "-"))
        };
        let added = adds(&it, &run, named).await.unwrap();
        assert_eq!((added.project, added.label), (app(), "My app".to_owned()));
    }
}

/// The lead was told a name when it started, and that can be the one of another project by now.
#[tokio::test]
async fn a_name_that_another_project_has_now_is_not_that_of_the_lead() {
    let it = Talks::new();
    let scheduler = &it.app.scheduler;
    let renames = async |project: &str, name: &str| {
        let project = project.parse().unwrap();
        let renames = scheduler.rename_project(project, name.parse().unwrap());
        renames.await.unwrap();
    };
    renames("app", "api").await;
    let (_, run) = it.start_heard().await;
    scheduler.stop_project(app(), None, false).await.unwrap();
    renames("app", "web").await;
    let api = TestRepo::init(it.app.home.path().join("api"));
    it.app.home.register_project("api", api.path());
    renames("api", "app").await;

    it.prompts(&run).await;
    let named = |name: &str| AskedTask {
        project_name: Some(name.to_owned()),
        ..asked(name)
    };
    for name in ["api", "app"] {
        let error = adds(&it, &run, named(name)).await.unwrap_err();
        assert!(error.contains("only for this project"), "{error}");
    }
    assert_eq!(tasks(&it), []);
    let added = adds(&it, &run, named("web")).await.unwrap();
    assert_eq!((added.project, added.label), (app(), "web".to_owned()));
}

/// Whoever clears the conversation or removes the project ends the program first.
#[tokio::test]
async fn a_call_that_waits_while_the_program_is_ended_makes_nothing() {
    let (it, run) = lead().await;
    it.prompts(&run).await;
    let alone = it.seat().alone().await;
    let mut waits = pin!(adds(&it, &run, asked("call-1")));
    tokio::select! {
        biased;
        _ = &mut waits => panic!("somebody else has the lead"),
        () = ready(()) => {}
    }
    it.program().stop("Why.");
    drop(alone);
    let error = waits.await.unwrap_err();
    assert!(error.contains("no agent that runs now"), "{error}");
    assert_eq!(tasks(&it), []);
}

#[tokio::test]
async fn a_lead_goes_on_if_nobody_can_tell_which_tasks_it_has_made() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    let database = it.app.nook.database(&app());
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::write(&database, "this is no database, and long enough to be read").unwrap();
    let lead = it.show().await;
    let why = "Nook cannot tell now which tasks the lead has made: ";
    assert!(lead.said[0].starts_with(why), "{:?}", lead.said);
    let told = it.prompts(&run).await;
    assert!(told.contains(why), "{told}");
    assert!(!it.program().is_ending());
    let error = adds(&it, &run, asked("call-1")).await.unwrap_err();
    assert!(error.contains("database"), "{error}");
}
