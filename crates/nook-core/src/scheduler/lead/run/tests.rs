use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt as _;

use nook_test_support::{TestRepo, wait_until_exists, wait_until_written, write_executable};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use tokio::time::timeout;

use super::super::fixture::{TOML, Talks, app, lead_of_app, script};
use super::*;
use crate::lead::decide::InTurn::{No, Yes};
use crate::lead::protocol::{LeadCopy, LeadState};
use crate::operation::Said;
use crate::project::lead_may::LeadMay;
use crate::scheduler::fixture::{DEADLINE, until};

#[tokio::test]
async fn the_first_talk_starts_the_agent_where_a_new_task_would_start() {
    let it = Talks::new();
    let commit = it.app.repo.write("readme", "one\n").commit("one");
    assert!(!it.leads().exists());

    let (lead, run) = it.start().await;

    let expected = Lead {
        conversation: 1,
        agent: "claude".to_owned(),
        copies: vec![LeadCopy {
            project: app(),
            label: "app".to_owned(),
            branch: "main".to_owned(),
            commit: Some(commit),
            why: None,
        }],
        is_running: true,
        still_runs: None,
        said: vec![],
        plans: vec![],
        can_make_tasks: true,
        changes: vec![],
        tasks: vec![],
        may: LeadMay::default(),
        did: vec![],
    };
    assert_eq!(lead, expected);
    assert_eq!(it.show().await, expected);
    let copy = it.copy();
    assert_eq!(run.dir(), copy);
    assert_eq!(fs::read_to_string(copy.join("readme")).unwrap(), "one\n");
    // The person says on the terminal what they want.
    assert_eq!(run.args().last().unwrap(), "--");
    assert!(run.args().contains(&"--verbose".to_owned()));
    let environment = run.environment();
    let logs = it.app.nook.lead_conversation(&it.lead, 1);
    let copies = copy.parent().unwrap();
    let above = format!(
        "{}:{}",
        copies.display(),
        copies.parent().unwrap().display()
    );
    for (name, value) in [
        ("NOOK_WORKTREE", copy.to_str().unwrap()),
        ("NOOK_TASK_ID", "0"),
        ("NOOK_BRANCH", "main"),
        ("TERM", TERM),
        // Of the adapter, only for a lead.
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
        (CEILING, &above),
    ] {
        assert_eq!(environment[name], value, "{name}");
    }
    let settings = run.option("--settings").unwrap();
    assert!(Path::new(&settings).starts_with(&logs), "{settings}");
}

/// A daemon that is killed right after the program has begun leaves its process to the next one, and
/// so does one that is killed before that, because the program waits for the record.
#[tokio::test]
async fn its_conversation_and_its_process_are_recorded_before_the_program_runs() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    // The script has copied it before it did anything else.
    let found = Record::read(&run.0.join("record")).unwrap();
    let talk = found.talk.unwrap();
    assert_eq!((talk.number, found.last), (1, 1));
    assert_eq!(talk.session, Some(run.session()));
    let process = talk.process.unwrap();
    assert_eq!(
        process.pgid,
        run.pid().as_raw_nonzero().get().cast_unsigned()
    );
    assert!(process.leader_started.is_some() && process.mark.is_some());
    assert_eq!(process.boot_id, boot_id().unwrap());
    // And before that, there was nothing but the conversation, see `plan_lead`.
    run.begins("exit");
    it.until_over().await;
    assert_eq!(it.record().talk.unwrap().process, None);
}

#[tokio::test]
async fn its_git_never_looks_above_the_copy() {
    let it = Talks::new();
    let above = TestRepo::init(it.app.nook.root().to_owned());
    assert!(above.path().join(".git").is_dir());
    let (_, run) = it.start().await;
    // The copy has none for a moment when a change is taken away.
    run.does("git rev-parse --git-dir > \"$at/with\"; rm -rf .git")
        .await;
    run.does("git rev-parse --git-dir > \"$at/without\" 2>&1; echo $? >> \"$at/without\"")
        .await;
    let said = |name| fs::read_to_string(run.0.join(name)).unwrap();
    assert_eq!(said("with"), ".git\n");
    let without = said("without");
    assert!(without.contains("not a git repository"), "{without}");
    assert!(without.ends_with("\n128\n"), "{without}");
}

#[test]
fn directories_of_the_person_where_git_stops_stay() {
    let copy = Path::new("/n/app/copies/app");
    for (own, expected) in [
        (None, "/n/app/copies:/n/app"),
        (Some("/net:/mnt"), "/n/app/copies:/n/app:/net:/mnt"),
    ] {
        let own = own.map(|own| (CEILING, own));
        let environment = Environment::from_iter(own);
        let variables = ceiling(&environment, copy).unwrap();
        assert_eq!(
            variables,
            [(CEILING.to_owned(), expected.to_owned())].into()
        );
    }
}

#[tokio::test]
async fn a_talk_goes_on_in_the_conversation_after_its_program_has_ended() {
    let it = Talks::new();
    let (first, run) = it.start().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let shown = it.show().await;
    // Nothing has to be said of an end that the person wanted.
    let ended = Lead {
        is_running: false,
        ..first.clone()
    };
    assert_eq!(shown, ended);

    let (second, next) = it.start().await;
    assert_eq!(second, first);
    assert_eq!(next.option("--resume"), Some(run.session()));
    assert_eq!(next.option("--session-id"), None);
}

#[tokio::test]
async fn without_a_message_the_next_talk_has_the_same_number() {
    let it = Talks::new();
    let (first, run) = it.start().await;
    it.hears(&run, Said::Started).await.unwrap();
    run.begins("exit");
    it.until_over().await;
    let (second, next) = it.start().await;
    assert_eq!(second, first);
    // The agent has kept nothing of it.
    assert_eq!(next.option("--resume"), None);
    assert_ne!(next.session(), run.session());
}

#[tokio::test]
async fn a_conversation_whose_record_is_gone_is_followed_by_a_new_one() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let transcript = it.transcript(&run.session());

    // Nobody can tell what is there, so the conversation is not given up.
    fs::remove_file(&transcript).unwrap();
    symlink(&transcript, &transcript).unwrap();
    let error = it.try_start().await.unwrap_err();
    let begins = "the lead cannot go on in its conversation now: the record of its last \
                  conversation cannot be read: ";
    assert!(error.starts_with(begins), "{error}");
    assert_eq!(it.record().last, 1);

    fs::remove_file(&transcript).unwrap();
    let (second, run) = it.start().await;
    assert_eq!(second.conversation, 2);
    let begins = "The lead begins a new conversation, because the record of its last conversation \
                  is gone: ";
    assert!(second.said[0].starts_with(begins), "{:?}", second.said);
    assert_eq!(second.said.len(), 1);
    assert_eq!(run.option("--resume"), None);

    // What an earlier conversation left is not mixed with a new one.
    run.begins("exit");
    it.until_over().await;
    let file = it.app.nook.lead_record(&it.lead);
    fs::remove_file(&file).unwrap();
    let (third, _) = it.start().await;
    assert_eq!(third.conversation, 3);
    let why = format!(
        "The lead begins a new conversation, because {} was gone.",
        file.display()
    );
    assert!(third.said.contains(&why), "{:?}", third.said);
}

/// Such as if somebody has moved the directory of the lead away and only a part of it back.
#[tokio::test]
async fn what_is_in_the_copy_before_the_first_conversation_is_kept_in_that_one() {
    let it = Talks::new();
    fs::create_dir_all(it.copy()).unwrap();
    fs::write(it.copy().join("notes"), "of somebody\n").unwrap();
    let (lead, _) = it.start().await;
    assert_eq!(lead.conversation, 1);
    let kept = it.change(1, 1).join("notes");
    assert_eq!(fs::read_to_string(kept).unwrap(), "of somebody\n");
    assert!(!it.app.nook.lead_conversation(&it.lead, 0).exists());
    assert!(!lead.said.iter().any(|it| it.contains("conversation 0")));
}

#[tokio::test]
async fn an_agent_that_does_not_know_the_conversation_gets_a_new_one_next_time() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let session = run.session();

    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    run.begins(&format!(
        "echo 'No conversation found with session ID: {session}'; exit 1"
    ));
    it.until_over().await;
    let failed = "The program of the lead exited with code 1.";
    assert_eq!(it.show().await.said, [failed]);

    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 2);
    assert_eq!(lead.said[0], failed);
    let begins = "The lead begins a new conversation, because ";
    assert!(lead.said[1].starts_with(begins), "{:?}", lead.said);
    assert!(
        !lead.said[1].contains('?'),
        "nobody is asked: {:?}",
        lead.said
    );
    assert_eq!(run.option("--resume"), None);
}

#[tokio::test]
async fn a_program_that_was_heard_has_not_lost_its_conversation_whatever_it_prints() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let session = run.session();

    let (_, run) = it.start_heard().await;
    run.begins(&format!(
        "echo 'No conversation found with session ID: {session}'; exit 1"
    ));
    it.until_over().await;
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(run.option("--resume"), Some(session.clone()));

    // Nor one that was not, if it fails for another reason.
    run.begins("echo 'The disk is full'; exit 1");
    it.until_over().await;
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(run.option("--resume"), Some(session));
}

#[tokio::test]
async fn how_a_program_failed_is_told_with_the_next_talk_and_not_after_that() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.begins("exit 3");
    it.until_over().await;
    let failed = "The program of the lead exited with code 3.";
    assert_eq!(it.show().await.said, [failed]);

    let (lead, run) = it.start().await;
    assert_eq!(lead.said, [failed]);
    drop(it.attach().await);
    // The next daemon does not say it either.
    until("that is recorded", || it.record().said.is_empty()).await;
    // Another client can come later.
    assert_eq!(it.show().await.said, [failed]);
    assert_eq!(it.start().await.0.said, [failed]);
    run.begins("exit");
    it.until_over().await;
    assert_eq!(it.show().await.said, [""; 0]);
}

/// Its client was gone before the lead ran, so nobody has read it.
#[tokio::test]
async fn what_there_is_to_say_waits_for_somebody_who_gets_it() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.begins("exit 3");
    it.until_over().await;
    let failed = "The program of the lead exited with code 3.";
    for _ in 0..2 {
        let (lead, run) = it.start().await;
        assert_eq!(lead.said, [failed]);
        run.begins("exit");
        it.until_over().await;
    }
    assert_eq!(it.show().await.said, [failed]);

    let (_, run) = it.start().await;
    // The end comes right after, so perhaps only that records it.
    drop(it.attach().await);
    run.begins("exit");
    it.until_over().await;
    assert_eq!(it.show().await.said, [""; 0]);
}

/// Such as while it waits for a permission and nobody is there.
#[tokio::test]
async fn a_lead_that_asks_the_person_is_not_ended_like_one_that_is_done() {
    let it = Talks::new();
    let leads = &it.app.scheduler.0.leads;
    leads.set_idle_limit(Duration::from_millis(1));
    let (_, run) = it.start().await;
    it.prompts(&run).await;
    it.asks(&run).await;
    let listed = it.app.scheduler.leads().await.unwrap();
    assert_eq!(listed[0].state, Some(LeadState::Asking));
    assert_eq!(leads.working(), 1);
    assert!(!leads.close_unless_busy("Why."));
    let error = it.app.scheduler.remove_project(app()).await.unwrap_err();
    assert!(
        describe(&error).contains("in the middle of an answer"),
        "{error}"
    );
    sleep(Duration::from_millis(50)).await;
    assert!(!it.program().is_ending());

    // Not for ever: it ends because nobody is there, and nobody knows whether the turn was over.
    it.passes(Duration::from_hours(1));
    it.until_over().await;
    let said = &it.record().said[0];
    assert!(
        said.ends_with(" Its last answer may not be complete."),
        "{said}"
    );
}

#[tokio::test]
async fn a_program_that_cannot_start_leaves_a_lead_that_can() {
    let it = Talks::with(&TOML.replace("agent.sh", "later.sh"));
    let error = it.try_start().await.unwrap_err();
    assert!(error.contains("later.sh"), "{error}");
    assert!(it.seat().program().is_none());
    let talk = it.record().talk.unwrap();
    // Whoever wanted to talk got the error, so the next daemon has nothing to say of it.
    assert_eq!((talk.process, talk.is_over), (None, true));
    assert_eq!(it.runs(), 0);
    // The next start finds the copy as it has to be.
    fs::remove_dir_all(it.copy()).unwrap();
    it.try_start().await.unwrap_err();

    let home = it.app.home.path();
    write_executable(&home.join("later.sh"), &script(home));
    let (lead, _) = it.start().await;
    assert_eq!(lead.conversation, 1);
    let gone = "The copy that the lead reads was gone, so Nook made it again.";
    assert_eq!(lead.said, [gone]);
}

/// On macOS, a process does not finish its exit while nobody reads what it has printed.
#[tokio::test]
async fn a_process_that_prints_and_ends_before_the_command_runs_holds_up_nothing() {
    let mut it = Talks::new();
    it.replaces_nook("echo Usage; exit 2");
    let error = it.try_start().await.unwrap_err();
    assert!(error.contains("exited with code 2"), "{error}");
    assert!(it.seat().program().is_none());
    assert_eq!(it.record().talk.unwrap().process, None);
    let clears = timeout(DEADLINE, it.app.scheduler.clear_lead(it.lead.clone()));
    clears.await.expect("nobody holds the lead").unwrap();
}

/// The copy keeps the commit of the branch that it had, also for the next conversation.
#[tokio::test]
async fn the_branch_is_that_of_the_commit_that_the_lead_reads() {
    let it = Talks::new();
    let repo = &it.app.repo;
    let one = repo.head();
    it.start().await;
    it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    let toml = format!("[worktree]\nbase = \"other\"\n\n{TOML}");
    repo.write("new", "new\n")
        .write_nook_toml(&toml)
        .commit("two");
    repo.git(&["branch", "other"]);
    let file = repo.git(&["rev-parse", "other:new"]);
    let object = format!(".git/objects/{}/{}", &file[..2], file[2..].trim());
    let object = repo.path().join(object);
    let away = it.app.home.path().join("away");
    fs::rename(&object, &away).unwrap();

    let (lead, run) = it.start_heard().await;

    let reads = |lead: &Lead| {
        let copy = lead.copies[0].clone();
        (copy.branch, copy.commit.unwrap())
    };
    assert_eq!(reads(&lead), ("main".to_owned(), one.clone()));
    let behind = format!("The lead still reads the commit {one}, because ");
    assert!(lead.said[0].starts_with(&behind), "{:?}", lead.said);
    let told = it.prompts(&run).await;
    assert!(told.contains("the branch main at the commit"), "{told}");
    it.ends_turn(&run).await;

    fs::rename(&away, &object).unwrap();
    it.prompts(&run).await;
    let lead = it.show().await;
    assert_eq!(reads(&lead), ("other".to_owned(), repo.head()));
    assert_eq!(lead.said, [""; 0]);
}

#[tokio::test]
async fn an_agent_that_cannot_start_as_a_lead_says_why() {
    let own = "[\"--settings\", \"missing.json\"";
    let it = Talks::with(&TOML.replace("[\"--verbose\"", own));
    let error = it.try_start().await.unwrap_err();
    assert!(error.starts_with("the lead cannot start: "), "{error}");
    assert!(error.contains("missing.json"), "{error}");
    assert!(it.seat().program().is_none());
}

/// A lead writes nowhere, but it can ask the servers that its agent needs.
#[tokio::test]
async fn a_lead_is_in_a_sandbox_that_opens_nothing_for_writing() {
    let settings_of = async |more: &str| {
        let it = Talks::with(&format!("{TOML}{more}"));
        let (_, run) = it.start().await;
        let settings = fs::read(run.option("--settings").unwrap()).unwrap();
        let settings: serde_json::Value = serde_json::from_slice(&settings).unwrap();
        settings["sandbox"].clone()
    };
    let plain = settings_of("").await;
    assert_eq!(plain["enabled"], true, "it is always on");
    let opens = "sandbox = true\nsandbox_write = [\"/opened\"]\n\
                 sandbox_hosts = [\"example.com\"]\nsandbox_localhost = true\n";
    let open = settings_of(opens).await;
    for settings in [plain, open.clone()] {
        assert_eq!(settings["filesystem"]["allowWrite"], serde_json::json!([]));
        assert_eq!(settings["filesystem"]["denyWrite"][0], "/");
    }
    assert_eq!(open["network"]["allowedDomains"][0], "example.com");
    assert_eq!(open["network"]["allowLocalBinding"], true);
}

#[tokio::test]
async fn a_talk_goes_on_with_the_account_in_which_it_began() {
    let it = Talks::new();
    let account = |id: &str, name: &str| {
        fs::create_dir_all(it.app.nook.root().join("accounts").join(id)).unwrap();
        format!("[[account]]\nid = \"{id}\"\nkind = \"claude-code\"\nname = \"{name}\"\n")
    };
    let both = account("0000000a", "work") + &account("0000000b", "home");
    let chosen = |id: &str| {
        let file = format!("[chosen]\nclaude-code = \"{id}\"\n{both}");
        fs::write(it.app.nook.accounts_file(), file).unwrap();
    };
    chosen("0000000a");
    let (_, run) = it.start().await;
    let home = run.environment()["CLAUDE_CONFIG_DIR"].clone();
    assert!(home.to_str().unwrap().contains("0000000a"), "{home:?}");
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    assert_eq!(
        it.record().talk.unwrap().account.unwrap().name.as_str(),
        "work"
    );

    chosen("0000000b");
    let (lead, next) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(next.environment()["CLAUDE_CONFIG_DIR"], home);
}

#[tokio::test]
async fn an_agent_without_arguments_for_a_talk_is_refused_and_nothing_is_made() {
    let toml = TOML.replace("interactive_args", "# interactive_args");
    let it = Talks::with(&toml);
    let error = it.try_start().await.unwrap_err();
    assert!(error.contains("add `interactive_args`"), "{error}");
    assert!(!it.leads().exists());
}

#[tokio::test]
async fn what_the_lead_changed_last_is_kept_when_its_program_has_ended() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.does("echo x > new").await;
    run.begins("exit");
    it.until_over().await;
    let lead = it.show().await;
    assert_eq!(lead.changes.len(), 1);
    let change = &lead.changes[0];
    assert_eq!(
        (change.number, &change.paths[..]),
        (1, &["new".to_owned()][..])
    );
    assert_eq!(fs::read_to_string(change.files.join("new")).unwrap(), "x\n");
    assert!(!it.copy().join("new").exists());
}

#[tokio::test]
async fn a_program_ends_once_nobody_was_there_for_a_while_and_the_next_talk_goes_on() {
    let it = Talks::new();
    // It ends as soon as it waits for the person.
    { &it.app.scheduler.0.leads }.set_idle_limit(Duration::from_millis(1));
    let (_, run) = it.start().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    assert!(it.show().await.is_running, "it works");
    it.ends_turn(&run).await;
    it.until_over().await;
    let lead = it.show().await;
    let why = "Nook ended the program of the lead, because nobody was there for 0 minutes.";
    assert_eq!(
        (lead.is_running, &lead.said[..]),
        (false, &[why.to_owned()][..])
    );
    until("it is gone", || test_kill_process(run.pid()).is_err()).await;

    let (lead, next) = it.start().await;
    assert_eq!(
        (lead.conversation, &lead.said[..]),
        (1, &[why.to_owned()][..])
    );
    assert_eq!(next.option("--resume"), Some(run.session()));
}

#[tokio::test]
async fn a_daemon_that_stops_ends_the_lead_and_keeps_what_it_changed() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.prompts(&run).await;
    run.does("echo x > new").await;
    it.stop_daemon().await;

    let record = it.record();
    let why = "The daemon of Nook stopped before the lead was done, so its last answer is not \
               complete.";
    assert_eq!(record.said, [why]);
    assert_eq!(record.talk.unwrap().process, None);
    assert_eq!(
        fs::read_to_string(it.change(1, 1).join("new")).unwrap(),
        "x\n"
    );
    assert!(!it.copy().join("new").exists());
    let error = it.try_start().await.unwrap_err();
    assert_eq!(error, describe(&Error::daemon_stopping()));
    assert_eq!(it.runs(), 1);
}

#[tokio::test]
async fn a_daemon_that_stops_while_a_program_is_about_to_start_says_so() {
    let mut it = Talks::new();
    let begun = it.app.home.path().join("begun");
    let waits = wait_until_exists("\"$0.never\"");
    it.replaces_nook(&format!("echo > '{}'\n{waits}", begun.display()));
    let (started, ()) = tokio::join!(it.try_start(), async {
        until("the process runs", || begun.exists()).await;
        it.stop_daemon().await;
    });
    assert_eq!(started.unwrap_err(), describe(&Error::daemon_stopping()));
}

/// Starts a process that leaves the groups of the program, and writes its ID to `left`.
fn leaves_a_process() -> String {
    format!(
        "perl -e 'use POSIX; setsid(); open(F, q(>), $ARGV[0]); print F $$; close F; \
             sleep 1 while kill 0, {}' \"$at/left\" &\n{}",
        std::process::id(),
        wait_until_written("\"$at/left\"")
    )
}

#[tokio::test]
async fn a_process_that_the_lead_leaves_is_named_and_goes_on() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.does(&leaves_a_process()).await;
    run.begins("exit");
    it.until_over().await;
    let left = fs::read_to_string(run.0.join("left")).unwrap();
    let said = it.show().await.said;
    let begins = "What the lead started still runs, and Nook does not stop it: process ";
    assert!(
        said[0].starts_with(&format!("{begins}{left} (")),
        "{said:?}"
    );
    let left = Pid::from_raw(left.parse().unwrap()).unwrap();
    kill_process(left, Signal::KILL).expect("it goes on");
}

#[tokio::test]
async fn a_daemon_that_stops_does_not_look_for_what_the_lead_leaves() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.does(&leaves_a_process()).await;
    it.stop_daemon().await;
    let left = fs::read_to_string(run.0.join("left")).unwrap();
    let left = Pid::from_raw(left.parse().unwrap()).unwrap();
    kill_process(left, Signal::KILL).expect("it goes on");
    let ended = "The program of the lead ended with the daemon of Nook.";
    assert_eq!(it.record().said, [ended]);
}

/// What becomes of the record if the program ended in these ways.
#[tokio::test]
async fn everything_about_an_end_is_recorded() {
    let it = Talks::new();
    let (_, _run) = it.start().await;
    let program = it.program();
    let itself = || Ended {
        ending: Ending::Itself { failure: None },
        was_told: false,
        lost: None,
        stopped: Ok(()),
        left: None,
    };
    let before = it.record().talk.unwrap();
    assert!(before.process.is_some() && !before.has_message);
    let ends = async |ended: Ended| {
        let mut record = it.record();
        record.talk = Some(before.clone());
        record.said.clear();
        record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
        let of = Arc::clone(&program);
        let records = it.app.scheduler.blocking(move |this| {
            this.record_end(&lead_of_app(), &of, ended);
        });
        records.await;
        let record = it.record();
        (record.talk.unwrap(), record.said)
    };
    let ended = Talk {
        process: None,
        is_over: true,
        ..before.clone()
    };
    assert_eq!(ends(itself()).await, (ended.clone(), vec![]));

    let lost = ends(Ended {
        lost: Some("It is lost.".to_owned()),
        ..itself()
    });
    let lost_talk = Talk {
        lost: Some("It is lost.".to_owned()),
        ..ended.clone()
    };
    assert_eq!(lost.await, (lost_talk, vec![]));

    // Its hooks are off, so only the terminal knows of the message.
    let told = ends(Ended {
        was_told: true,
        ..itself()
    });
    let told_talk = Talk {
        has_message: true,
        ..ended
    };
    assert!(!it.record().is_silent);
    assert_eq!(told.await, (told_talk, vec![]));
    assert!(it.record().is_silent);

    let left = ends(Ended {
        left: Some("process 7 (sleep)".to_owned()),
        ..itself()
    });
    let says = "What the lead started still runs, and Nook does not stop it: process 7 (sleep).";
    assert_eq!(left.await.1, [says]);
    // Without a message, nobody has learned anything about the hooks.
    assert!(it.record().is_silent);

    // It can still write there, so the copy stays as it is. The next step stops it or is refused.
    let new = it.copy().join("new");
    fs::create_dir_all(it.copy()).unwrap();
    fs::write(&new, "x\n").unwrap();
    let not_stopped = ends(Ended {
        stopped: Err(Error::other("why")),
        ..itself()
    });
    let still_runs = Talk {
        is_over: true,
        ..before.clone()
    };
    assert_eq!(not_stopped.await, (still_runs, vec![]));
    assert!(new.exists());
}

#[test]
fn who_ended_a_program_is_known() {
    let by_itself = |status: i32| Exit::Itself(Ok(ExitStatus::from_raw(status)));
    let unknown = || Exit::Itself(Err(Error::other("why")));
    let full = || Exit::Nook(Some(Error::other("the disk is full")));
    let failure = |how: &str| Ending::Itself {
        failure: Some(how.to_owned()),
    };
    let stopped = |why: &str, in_turn| Ending::Stopped {
        why: why.to_owned(),
        in_turn,
    };
    let not_recorded = "Nook ended the program of the lead, because the disk is full.";
    let daemon = |in_turn| Ending::WithDaemon { in_turn };
    let wanted = Some("Wanted.");
    for (exit, wanted, with_daemon, in_turn, expected) in [
        (
            by_itself(0),
            None,
            false,
            No,
            Ending::Itself { failure: None },
        ),
        (
            by_itself(0x100),
            None,
            false,
            Yes,
            failure("exited with code 1"),
        ),
        (
            unknown(),
            None,
            false,
            Yes,
            failure("ended, and nobody knows how: why"),
        ),
        (by_itself(0), None, true, Yes, daemon(Yes)),
        (by_itself(0), None, true, No, daemon(No)),
        (by_itself(0x100), wanted, true, Yes, stopped("Wanted.", Yes)),
        (Exit::Nook(None), wanted, false, No, stopped("Wanted.", No)),
        (full(), wanted, false, Yes, stopped("Wanted.", Yes)),
        (full(), None, true, Yes, stopped(not_recorded, Yes)),
        (full(), None, false, No, stopped(not_recorded, No)),
        (Exit::Nook(None), None, true, No, daemon(No)),
        (
            Exit::Nook(None),
            None,
            false,
            No,
            Ending::Itself { failure: None },
        ),
    ] {
        let ending = exit.ending(wanted.map(str::to_owned), with_daemon, in_turn);
        assert_eq!(ending, expected);
    }
}
