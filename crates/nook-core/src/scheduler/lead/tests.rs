use std::fs;
use std::future::ready;
use std::pin::pin;
use std::time::Duration;

use nook_test_support::TestRepo;
use tokio::join;
use tokio::time::timeout;

use super::super::fixture::{DEADLINE, listed, until};
use super::fixture::{TOML, Talks, app, project};
use super::*;
use crate::protocol::Response;
use crate::task::TaskState;

mod codex;
mod group;

/// Waits until a client that has just attached sees `text` on the screen.
async fn sees(attachment: &mut Attachment, text: &str) {
    let mut got = Vec::new();
    let mut screen = String::new();
    while !screen.contains(text) {
        let part = timeout(DEADLINE, attachment.next()).await;
        let part = part.expect("the screen has it").unwrap();
        got.extend(part.expect("the session goes on"));
        // The last line can have come in part.
        let lines = got.split(|&byte| byte == b'\n');
        let messages = lines.filter_map(|line| serde_json::from_slice(line).ok());
        let printed = messages.filter_map(|message| match message {
            Response::SessionOutput(output) => Some(output.bytes),
            _ => None,
        });
        screen = String::from_utf8_lossy(&printed.flatten().collect::<Vec<_>>()).into_owned();
    }
}

async fn attach(it: &Talks) -> Attachment {
    let attaches = it
        .app
        .scheduler
        .attach_lead(it.lead.clone(), TerminalSize::DEFAULT);
    attaches.await.unwrap()
}

#[tokio::test]
async fn all_clients_talk_with_one_program_and_come_back_to_its_screen() {
    let it = Talks::new();
    let ((one, run), two) = join!(it.start_heard(), it.try_start());
    assert_eq!(Ok(&one), two.as_ref());
    assert_eq!(it.runs(), 1);

    let (mut here, mut there) = (attach(&it).await, attach(&it).await);
    run.does("echo that is \"on the\" screen").await;
    let text = "that is on the screen";
    sees(&mut here, text).await;
    sees(&mut there, text).await;
    drop((here, there));

    // They have left, and the program goes on.
    assert_eq!(it.try_start().await, Ok(one));
    sees(&mut attach(&it).await, text).await;
    assert_eq!(it.runs(), 1);
}

#[tokio::test]
async fn a_program_starts_also_if_the_client_that_asked_for_it_is_gone() {
    let it = Talks::new();
    {
        let mut starts = pin!(it.try_start());
        let begun = async {
            let record = it.app.nook.lead_record(&it.lead);
            until("the start has begun", || record.exists()).await;
        };
        tokio::select! {
            // That takes longer than to begin, unless the computer is very busy.
            _ = &mut starts => {}
            () = begun => {}
        }
    }
    until("the script has begun", || it.runs() == 1).await;
    assert!(it.show().await.is_running);
}

#[tokio::test]
async fn a_talk_that_begins_while_the_program_ends_gets_the_next_one() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    // Whoever records the end has to wait for this.
    let alone = it.seat().alone().await;
    it.program().stop("Why.");
    let mut starts = pin!(it.start());
    tokio::select! {
        biased;
        _ = &mut starts => panic!("the last program is not over"),
        () = ready(()) => {}
    }
    drop(alone);
    let (lead, next) = starts.await;
    assert_ne!(next.0, run.0);
    assert_eq!(
        (lead.is_running, &lead.said[..]),
        (true, &["Why.".to_owned()][..])
    );
}

/// Else both would wait for each other.
#[tokio::test]
async fn who_waits_for_the_end_of_a_program_leaves_the_lead_to_whoever_ends_it() {
    let it = Talks::new();
    it.start().await;
    let seat = it.seat();
    it.program().stop("Why.");
    // Nothing else runs before the first pause of this test.
    let mut waits = pin!(settled(&seat));
    tokio::select! {
        biased;
        _ = &mut waits => panic!("the program is not over"),
        () = ready(()) => {}
    }
    let alone = timeout(Duration::ZERO, seat.alone()).await;
    drop(alone.expect("nobody holds it"));
    let (_alone, program) = timeout(DEADLINE, waits).await.expect("it is over");
    assert!(program.is_none());
    assert_eq!(it.record().said, ["Why."]);
}

#[tokio::test]
async fn who_asks_while_the_program_ends_hears_why_it_did() {
    let it = Talks::new();
    let _run = it.start().await;
    let mut session = attach(&it).await;
    let alone = it.seat().alone().await;
    it.program().stop("Why.");
    let attaches = it
        .app
        .scheduler
        .attach_lead(it.lead.clone(), TerminalSize::DEFAULT);
    let error = attaches.await.unwrap_err();
    assert!(error.to_string().contains("does not run"), "{error}");
    let mut shows = pin!(it.show());
    tokio::select! {
        biased;
        _ = &mut shows => panic!("not everything about the end is known"),
        () = ready(()) => {}
    }
    drop(alone);
    let lead = shows.await;
    assert_eq!(
        (lead.is_running, &lead.said[..]),
        (false, &["Why.".to_owned()][..])
    );
    // The session of the client is over only then too.
    let ends = async { while session.next().await.unwrap().is_some() {} };
    timeout(DEADLINE, ends).await.expect("the session ends");
}

#[tokio::test]
async fn there_is_no_lead_without_a_project_or_a_talk() {
    let it = Talks::new();
    let scheduler = &it.app.scheduler;
    let size = TerminalSize::DEFAULT;
    let unknown = LeadKey::Project(project("other"));
    for error in [
        scheduler.start_lead(unknown.clone()).await.unwrap_err(),
        scheduler.show_lead(unknown.clone()).await.unwrap_err(),
        scheduler.attach_lead(unknown, size).await.unwrap_err(),
    ] {
        assert!(matches!(error, Error::ProjectNotFound { .. }), "{error}");
    }
    let shows = scheduler.show_lead(it.lead.clone());
    let error = shows.await.unwrap_err().to_string();
    let none = "nobody has talked with the lead of this project yet; `nook lead` does";
    assert_eq!(error, none);
    let attaches = scheduler.attach_lead(it.lead.clone(), size);
    let error = attaches.await.unwrap_err();
    let ended = "the lead of this project does not run; `nook lead` starts it again";
    assert_eq!(error.to_string(), ended);
    assert!(!it.leads().exists());
}

#[tokio::test]
async fn an_agent_that_cannot_be_the_lead_is_refused_and_nothing_is_made() {
    let it = Talks::with(&TOML.replace("claude-code", "opencode"));
    let error = it.try_start().await.unwrap_err();
    assert!(
        error.contains("because only Claude Code and Codex can for now"),
        "{error}"
    );
    assert!(!it.leads().exists());
}

/// The default agent is another one, and the lead is still the one that can be it.
#[tokio::test]
async fn a_lead_is_no_task_and_takes_no_slot() {
    let toml = format!(
        "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{{prompt}}\"]\n\
         {TOML}[[gate]]\nname = \"test\"\ncommand = \"true\"\n"
    );
    let it = Talks::with(&toml);
    let (lead, run) = it.start_heard().await;
    assert_eq!(lead.agent, "claude");
    it.prompts(&run).await;
    let (tasks, next) = listed(&it.app.scheduler, &app()).await;
    assert_eq!((tasks.len(), next), (0, None));

    let id = it.app.request().await;
    let task = it.app.end(id).await;
    assert!(task.state.is_finished(), "{task:?}");
    assert_ne!(task.state, TaskState::Error, "{}", task.reason);
    assert!(it.show().await.is_running);
    // Only a restart and a newer client have to wait for its answer.
    until("the task is gone", || it.app.scheduler.active_tasks() == 1).await;
    it.ends_turn(&run).await;
    assert_eq!(it.app.scheduler.active_tasks(), 0);
}

#[tokio::test]
async fn a_stopped_project_starts_no_lead_and_one_that_runs_goes_on() {
    let it = Talks::new();
    let (lead, run) = it.start_heard().await;
    let scheduler = &it.app.scheduler;
    let stops = scheduler.stop_project(app(), Some("a freeze".to_owned()), false);
    stops.await.unwrap();
    assert_eq!(it.try_start().await, Ok(lead));
    assert!(it.prompts(&run).await.contains("the branch main"));

    run.begins("exit");
    it.until_over().await;
    let error = it.try_start().await.unwrap_err();
    assert!(error.contains("a freeze"), "{error}");
    assert_eq!(it.runs(), 1);
    scheduler.start_project(app()).await.unwrap();
    it.start().await;
}

#[tokio::test]
async fn what_waits_for_one_lead_holds_up_nothing_else() {
    let it = Talks::with(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{{prompt}}\"]\n{TOML}"
    ));
    let other = TestRepo::init(it.app.home.path().join("other"));
    other.write_nook_toml(TOML).commit("a commit");
    it.app.home.register_project("other", other.path());
    let other = LeadKey::Project(project("other"));

    let _alone = it.seat().alone().await;
    let mut waits = pin!(it.try_start());
    tokio::select! {
        biased;
        _ = &mut waits => panic!("somebody else is at this lead"),
        () = ready(()) => {}
    }
    let starts = it.app.scheduler.start_lead(other.clone());
    let lead = timeout(DEADLINE, starts).await.expect("it starts").unwrap();
    assert!(lead.is_running);
    let shows = it.app.scheduler.show_lead(other);
    assert_eq!(timeout(DEADLINE, shows).await.unwrap().unwrap(), lead);
    let id = it.app.request().await;
    it.app.end(id).await;
}

#[tokio::test]
async fn a_person_learns_that_the_hook_of_the_lead_is_silent() {
    let it = Talks::new();
    let (lead, run) = it.start().await;
    assert_eq!(lead.said, [""; 0], "it can still say something");
    let client = attach(&it).await;
    client.keyboard.send(b"hello\r".to_vec()).await;
    until("Nook sees the message", || it.program().is_silent()).await;
    let shown = it.show().await;
    assert_eq!(shown.said, [SILENT]);
    assert!(!shown.can_make_tasks);
    assert_eq!(
        it.app.scheduler.active_tasks(),
        1,
        "nobody can say that it waits"
    );

    run.does("echo x > new").await;
    run.begins("exit");
    it.until_over().await;
    let shown = it.show().await;
    assert_eq!(shown.said, [WAS_SILENT]);
    assert!(!shown.can_make_tasks);
    assert_eq!(shown.changes[0].paths, ["new"]);
    // It got a message, and nobody knows where it keeps the conversation.
    let (lead, _) = it.start().await;
    let lost = "never said where it keeps";
    assert!(lead.said[0].contains(lost), "{:?}", lead.said);
    assert_eq!((lead.conversation, lead.can_make_tasks), (2, false));
    assert_eq!(lead.said.last().unwrap(), WAS_SILENT);
}

#[tokio::test]
async fn silence_is_known_until_the_hook_of_a_later_program_says_something() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    let client = attach(&it).await;
    client.keyboard.send(b"hello\r".to_vec()).await;
    until("Nook sees the message", || it.program().is_silent()).await;
    run.begins("exit");
    it.until_over().await;

    // Somebody is told that, and leaves without a message.
    let (_, run) = it.start().await;
    drop(attach(&it).await);
    run.begins("exit");
    it.until_over().await;
    it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    let (lead, run) = it.start().await;
    assert_eq!(lead.said, [WAS_SILENT]);
    assert!(!lead.can_make_tasks);

    let started = crate::operation::Said::Started;
    it.hears(&run, started).await.unwrap();
    let shown = it.show().await;
    assert_eq!(shown.said, [""; 0]);
    assert!(shown.can_make_tasks);
    run.begins("exit");
    it.until_over().await;
    let (lead, _) = it.start().await;
    assert_eq!(lead.said, [""; 0]);
    assert!(lead.can_make_tasks);
}

#[tokio::test]
async fn what_changed_is_unknown_if_nobody_can_read_that() {
    let it = Talks::new();
    it.start_heard().await;
    let conversation = it.app.nook.lead_conversation(&it.lead, 1);
    fs::write(conversation.join("changes"), "no directory").unwrap();
    let lead = it.show().await;
    assert_eq!(lead.changes, []);
    let begins = "Nook cannot tell now what the lead has changed: ";
    assert!(lead.said[0].starts_with(begins), "{:?}", lead.said);
    assert!(lead.is_running);
}

/// What an update asks for, and a newer client, see [`plan_restart`](Scheduler::plan_restart).
#[tokio::test]
async fn a_restart_waits_for_a_lead_that_works_and_ends_one_that_waits() {
    let mut it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    let scheduler = it.app.scheduler.clone();
    assert_eq!(scheduler.plan_restart(), 1);
    let mut closes = pin!(scheduler.closed_to_restart());
    tokio::select! {
        biased;
        () = &mut closes => panic!("the lead works"),
        () = ready(()) => {}
    }
    assert!(!it.program().is_ending());

    it.ends_turn(&run).await;
    timeout(DEADLINE, closes).await.expect("the lead waits");
    it.stop_daemon().await;
    let why = "Nook ended the program of the lead, because its daemon started again after an \
               update.";
    assert_eq!(it.record().said, [why]);

    it.start_daemon().await;
    let (lead, next) = it.start().await;
    assert_eq!(
        (lead.conversation, &lead.said[..]),
        (1, &[why.to_owned()][..])
    );
    assert_eq!(next.option("--resume"), Some(run.session()));
}
