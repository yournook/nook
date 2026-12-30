use std::fs;
use std::future::ready;
use std::os::unix::fs::symlink;
use std::pin::pin;
use std::time::Duration;

use tokio::join;

use super::super::fixture::{ENDS, TOML, Talks};
use super::{Choice, Instant, STILL_BUSY, STILL_WORKED, SoFar};
use crate::operation::{Answer, Message, Operation, Said};
use crate::protocol::Response;
use crate::scheduler::fixture::until;

const OTHER: &str = "1b329619-0770-493c-be36-fb69021bfc87";

/// What the hook is told whose program is over or never was.
const UNKNOWN: &str = "no agent that runs now has this secret";

#[tokio::test]
async fn before_a_message_the_copy_gets_the_last_commit_unless_the_lead_works() {
    let it = Talks::new();
    let commit = |text: &str| it.app.repo.write("readme", text).commit(text);
    let has = |text: &str| {
        assert_eq!(fs::read_to_string(it.copy().join("readme")).unwrap(), text);
    };
    let one = commit("one");
    let (_, run) = it.start_heard().await;
    let two = commit("two");
    has("one");

    let told = it.prompts(&run).await;
    has("two");
    assert!(told.starts_with("You are the lead of the project \"app\""));
    assert!(told.contains(&format!("the branch main at the commit {two}")));
    assert!(
        !told.contains(&one) && !told.contains(STILL_WORKED),
        "{told}"
    );
    assert_eq!(it.show().await.copies[0].commit, Some(two.clone()));

    // It would find other files than those that it has just read.
    let three = commit("three");
    let told = it.prompts(&run).await;
    has("two");
    assert!(told.contains(&two) && told.contains(STILL_WORKED), "{told}");

    // The person has pressed Esc.
    it.is_broken_off(&run).await;
    let told = it.prompts(&run).await;
    has("three");
    assert!(
        told.contains(&three) && !told.contains(STILL_WORKED),
        "{told}"
    );

    it.ends_turn(&run).await;
    commit("four");
    it.types_message();
    let (one, other) = join!(it.prompts(&run), it.prompts(&run));
    has("four");
    let worked = [one, other].map(|told| told.contains(STILL_WORKED));
    assert_eq!(worked, [false, true], "only the first one began the turn");
}

/// The hook gives up at some point, and the lead would hear nothing at all then.
#[tokio::test]
async fn a_message_does_not_wait_until_nook_is_done_with_something_else() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.app
        .scheduler
        .0
        .leads
        .set_message_limit(std::time::Duration::ZERO);
    let alone = it.seat().alone().await;
    assert_eq!(it.prompts(&run).await, STILL_BUSY);
    let has_message = || it.record().talk.unwrap().has_message;
    assert!(!has_message());
    // A daemon that is killed later has to know that there is something to go on with.
    drop(alone);
    until("the message is recorded", has_message).await;
}

#[tokio::test]
async fn what_the_lead_changes_is_taken_away_and_shown_to_both() {
    let it = Talks::new();
    it.app.repo.write("readme", "one\n").commit("one");
    let (_, run) = it.start().await;
    it.prompts(&run).await;
    run.does("echo x > new").await;
    // To take it away while the lead works would confuse it.
    it.prompts(&run).await;
    assert!(it.copy().join("new").exists());
    assert_eq!(it.show().await.changes, []);

    it.ends_turn(&run).await;
    assert!(!it.copy().join("new").exists());
    assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
    let files = it.change(1, 1);
    let kept = format!("- \"new\"; kept in {}", files.display());
    assert!(it.prompts(&run).await.contains(&kept));

    // This turn is broken off, so what it changed is taken away with the next message.
    run.does("echo two > readme").await;
    it.is_broken_off(&run).await;
    let told = it.prompts(&run).await;
    let files = it.change(1, 2);
    let kept_too = format!("- \"readme\"; kept in {}", files.display());
    assert!(told.contains(&kept) && told.contains(&kept_too), "{told}");
    assert_eq!(fs::read(files.join("readme")).unwrap(), b"two\n");
    assert_eq!(fs::read(it.copy().join("readme")).unwrap(), b"one\n");

    let shown = it.show().await;
    let changes: Vec<_> = { shown.changes.iter() }
        .map(|change| (change.number, change.paths.join(" "), change.files.clone()))
        .collect();
    let expected = [(1, "new"), (2, "readme")];
    let expected = expected.map(|(number, path)| (number, path.to_owned(), it.change(1, number)));
    assert_eq!(changes, expected);
}

/// Nothing may be restored over what could not be kept, and the lead cannot go on in it.
#[tokio::test]
async fn a_change_that_cannot_be_kept_stays_and_ends_the_program() {
    for said in [ENDS, Said::Prompted] {
        let it = Talks::new();
        let (_, run) = it.start_heard().await;
        it.remembers(&run.session());
        it.prompts(&run).await;
        run.does("echo x > new").await;
        let changes = it.app.nook.lead_changes(&it.lead, 1);
        let elsewhere = it.app.home.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(&elsewhere, &changes).unwrap();
        it.is_broken_off(&run).await;

        let why = format!(
            "Nook ended the program of the lead, because could not use {}",
            changes.join("1/files").display()
        );
        // The program waits for this, so it does not wait for the end of the program.
        match it.hears(&run, said.clone()).await.unwrap() {
            Response::PromptAnswered { text } => assert!(text.starts_with(&why), "{text}"),
            other => assert_eq!(other, Response::OperationAnswered(Answer::Allow)),
        }
        it.until_over().await;
        let shown = it.show().await;
        assert!(shown.said[0].starts_with(&why), "{:?}", shown.said);
        let again = "Nook could not look at what the lead has changed at the end, and tries it \
                     again with the next talk: ";
        assert!(shown.said[1].starts_with(again), "{:?}", shown.said);
        assert_eq!(fs::read(it.copy().join("new")).unwrap(), b"x\n");
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        let error = it.try_start().await.unwrap_err();
        assert!(error.contains("must be a directory of Nook"), "{error}");
        assert_eq!(it.runs(), 1);

        fs::remove_file(&changes).unwrap();
        let (lead, _) = it.start().await;
        assert_eq!(lead.said, shown.said);
        assert_eq!(lead.changes[0].paths, ["new"]);
        assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
        assert!(!it.copy().join("new").exists());
    }
}

/// Without the record, nobody could tell what is in the copy after a crash.
#[tokio::test]
async fn a_program_ends_if_its_record_is_gone_and_what_it_changed_is_kept() {
    let it = Talks::new();
    // Without a hook before the message, of which the record would be written in the background.
    let (_, run) = it.start().await;
    it.prompts(&run).await;
    run.does("echo x > new").await;
    let file = it.app.nook.lead_record(&it.lead);
    fs::remove_file(&file).unwrap();
    it.is_broken_off(&run).await;
    let told = it.prompts(&run).await;
    let why = format!(
        "Nook ended the program of the lead, because the conversation is gone from {}.",
        file.display()
    );
    assert_eq!(told, why);
    it.until_over().await;
    let (lead, _) = it.start().await;
    assert_eq!(lead.conversation, 2);
    // It was about to answer.
    assert_eq!(lead.said[0], why + " Its last answer is not complete.");
    assert_eq!(lead.changes, [], "it is of the conversation before");
    let files = it.change(1, 1);
    let kept = format!(
        "What the lead changed in the conversation 1 is kept in {}.",
        it.app.nook.lead_changes(&it.lead, 1).display()
    );
    assert!(lead.said.contains(&kept), "{:?}", lead.said);
    assert_eq!(fs::read(files.join("new")).unwrap(), b"x\n");
}

/// Such as one that a command has made as another user.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_program_ends_if_its_copy_had_to_be_taken_away_as_a_whole() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    run.does("mkdir locked && echo x > locked/new").await;
    let locked = it.copy().join("locked");
    let _locked = nook_test_support::Locked::new(it.app.home.path(), &locked);
    it.ends_turn(&run).await;
    it.until_over().await;

    let shown = it.show().await;
    let why = "Nook ended the program of the lead, because Nook had to take its whole copy away to \
               keep what it changed.";
    assert_eq!(shown.said, [why]);
    let change = &shown.changes[0];
    assert_eq!(change.paths, ["locked/"]);
    assert_eq!(change.problems.len(), 1, "{change:?}");
    let kept = change.files.join("copy/locked/new");
    assert_eq!(fs::read(kept).unwrap(), b"x\n");
    let (lead, _) = it.start().await;
    assert_eq!(lead.conversation, 1);
}

#[tokio::test]
async fn a_lead_goes_on_in_its_commit_if_nobody_can_tell_the_last_one() {
    let it = Talks::new();
    let one = it.app.repo.head();
    let (_, run) = it.start_heard().await;
    it.app.repo.write_nook_toml("no settings").commit("two");
    run.does("echo x > new").await;
    let told = it.prompts(&run).await;
    let why = "The copy that the lead reads was not brought up to date, because Nook could not \
               find out what the last commit is: ";
    assert!(told.contains(why) && told.contains(&one), "{told}");
    let shown = it.show().await;
    assert!(shown.is_running);
    assert_eq!(shown.copies[0].commit, Some(one));
    assert!(shown.said[0].starts_with(why), "{:?}", shown.said);
    assert!(it.change(1, 1).join("new").exists(), "it is looked at");

    it.ends_turn(&run).await;
    let three = it.app.repo.write_nook_toml(TOML).commit("three");
    assert!(it.prompts(&run).await.contains(&three));
    assert_eq!(it.show().await.said, [""; 0], "that is no longer so");
}

/// The program would go on in a directory that is not there any more.
#[tokio::test]
async fn a_program_ends_if_somebody_deleted_its_copy() {
    for (said, answer) in [
        (ENDS, ""),
        (Said::Prompted, " Its last answer is not complete."),
    ] {
        let it = Talks::new();
        let (_, run) = it.start_heard().await;
        it.remembers(&run.session());
        it.prompts(&run).await;
        // A directory that is only empty is still the same one.
        run.does("rm -rf .git nook.toml").await;
        it.is_broken_off(&run).await;
        it.prompts(&run).await;
        assert!(it.seat().program().is_some_and(|it| !it.is_ending()));

        fs::remove_dir_all(it.copy()).unwrap();
        it.is_broken_off(&run).await;
        it.hears(&run, said).await.unwrap();
        it.until_over().await;
        let gone = "The copy that the lead reads was gone, so Nook made it again.";
        let why = "Nook ended the program of the lead, because somebody deleted the copy in which \
                   it worked.";
        let why = format!("{why}{answer}");
        assert_eq!(it.show().await.said, [gone, &why]);
        let (_, next) = it.start().await;
        assert_eq!(next.option("--resume"), Some(run.session()));
        assert!(it.copy().join("nook.toml").exists());
    }
}

#[tokio::test]
async fn another_conversation_in_the_program_is_the_one_that_goes_on() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    // The person has typed `/clear`.
    it.hears_in(&run, OTHER, Said::Started).await.unwrap();
    // A daemon that is killed right then leaves this to the next one.
    let is_recorded = || it.record().talk.unwrap().session.as_deref() == Some(OTHER);
    until("it is recorded", is_recorded).await;
    assert_eq!(
        it.record().talk.unwrap().transcript,
        Some(it.transcript(OTHER))
    );
    it.remembers(OTHER);
    run.begins("exit");
    it.until_over().await;
    let (lead, next) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(next.option("--resume").as_deref(), Some(OTHER));
}

#[tokio::test]
async fn only_the_program_that_runs_is_heard() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    let message = Message {
        session: None,
        transcript: None,
        text: None,
        said: Said::Started,
    };
    let heard = it.app.scheduler.hear("wrong".to_owned(), message).await;
    assert_eq!(heard.unwrap_err().to_string(), UNKNOWN);

    let runs = |command: &str| Operation::Command {
        command: command.to_owned(),
    };
    let edits = Operation::Edit {
        paths: vec!["readme".to_owned()],
    };
    for (operation, is_allowed) in [
        (runs("git log"), true),
        (runs("git push"), false),
        (edits, false),
    ] {
        let call = None;
        let said = Said::Asks { call, operation };
        let answer = it.hears(&run, said).await.unwrap();
        let allowed = Response::OperationAnswered(Answer::Allow);
        assert_eq!(answer == allowed, is_allowed, "{answer:?}");
    }

    run.begins("exit");
    it.until_over().await;
    for said in [Said::Started, Said::Prompted, ENDS] {
        assert_eq!(it.hears(&run, said).await, Err(UNKNOWN.to_owned()));
    }
    let (_, next) = it.start().await;
    assert_ne!(next.secret(), run.secret());
    assert_eq!(it.hears(&run, ENDS).await, Err(UNKNOWN.to_owned()));
    assert!(it.hears(&next, ENDS).await.is_ok());
}

/// Whoever ends the program needs the lead for itself, so nothing may wait for the end then.
#[tokio::test]
async fn a_hook_that_waits_for_its_turn_while_the_program_is_ended_is_answered() {
    for (said, expected, why) in [
        (
            Said::Prompted,
            Err(UNKNOWN.to_owned()),
            "Why. Its last answer is not complete.",
        ),
        (ENDS, Ok(Response::OperationAnswered(Answer::Allow)), "Why."),
    ] {
        let it = Talks::new();
        it.app.repo.write("readme", "one\n").commit("one");
        let (_, run) = it.start().await;
        it.app.repo.write("readme", "two\n").commit("two");
        let alone = it.seat().alone().await;
        let mut hears = pin!(it.hears(&run, said));
        tokio::select! {
            biased;
            answer = &mut hears => panic!("it does not wait: {answer:?}"),
            () = ready(()) => {}
        }
        it.program().stop("Why.");
        drop(alone);
        assert_eq!(hears.await, expected);
        it.until_over().await;
        assert_eq!(it.show().await.said, [why]);
        assert_eq!(fs::read(it.copy().join("readme")).unwrap(), b"one\n");
    }
}

/// `nook hook` gives up after a minute, and a change of the copy can take longer.
#[tokio::test]
async fn what_a_hook_asked_for_is_done_also_if_it_is_gone() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    let two = it.app.repo.write("readme", "two\n").commit("two");
    {
        let mut hears = pin!(it.hears(&run, Said::Prompted));
        tokio::select! {
            biased;
            answer = &mut hears => panic!("it does not wait: {answer:?}"),
            () = ready(()) => {}
        }
    }
    // This waits until nobody else is at the copy.
    let shown = it.show().await;
    assert_eq!(shown.copies[0].commit, Some(two));
    assert_eq!(fs::read(it.copy().join("readme")).unwrap(), b"two\n");
}

/// If the time is over then, the lead must not take the new commit of the first copy for an old one.
#[tokio::test]
async fn while_the_last_copy_is_brought_up_to_date_only_that_one_can_be_old() {
    let (it, api) = Talks::shop();
    let _run = it.start_heard().await;
    api.write("new", "new\n").commit("new");
    let old = it.app.repo.head();
    it.app.repo.write("new", "new\n").commit("new");
    let (lead, program) = (it.lead.clone(), it.program());
    let tells = it.app.scheduler.blocking(move |this| {
        let so_far = SoFar::default();
        let until = Instant::now() + Duration::from_secs(1000);
        this.before_message(&lead, &program, (false, &Choice::Nothing), until, &so_far);
        so_far.into_inner().unwrap().unwrap()
    });
    let told = tells.await;
    assert!(told.contains("the copy of app up to date"), "{told}");
    assert!(
        told.contains(&format!("{old}. This can be old. ")),
        "{told}"
    );
    assert!(told.contains(&api.head()), "{told}");
    assert_eq!(told.matches("This can be old.").count(), 1, "{told}");
}
