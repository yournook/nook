//! A lead with Codex, which chooses the ID of a conversation itself and runs only the hooks that the
//! person trusts. They protect `docs/lead.md#a-lead-with-codex`.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use nook_test_support::write_executable;

use super::super::add_task::tests::{adds, asked};
use super::super::fixture::{CHOSEN, CODEX, ENDS, Run, TOML, Talks};
use super::*;
use crate::operation::{Operation, Said};
use crate::project::group::{self, GroupKey, ToGroup};
use crate::task_log;

/// What is said as long as the person has not trusted the hooks.
const NOT_TRUSTED: &str = "Codex did not trust all hooks of Nook for a lead when it started: ";

/// Another ID of Codex.
const OTHER: &str = "1b329619-0770-493c-be36-fb69021bfc87";

impl Talks {
    /// Codex says that it has begun `session`, gets a message, and answers.
    async fn codex_answers(&self, run: &Run, session: &str) {
        self.codex_remembers(session);
        for said in [Said::Started, Said::Prompted, ENDS] {
            self.hears_in(run, session, said).await.unwrap();
        }
    }

    async fn ends(&self, run: &Run) {
        run.begins("exit");
        self.until_over().await;
    }

    /// The next start gets another agent.
    fn gets_agent(&self, toml: &str) {
        self.app.repo.write_nook_toml(toml).commit("another agent");
    }

    /// The person trusts what Nook has written for them.
    fn trusts(&self, conversation: u32) {
        let logs = self.app.nook.lead_conversation(&self.lead, conversation);
        let lines = fs::read_to_string(task_log::agent_files(&logs).join("trust.toml")).unwrap();
        let codex = self.app.home.path().join(".codex");
        fs::create_dir_all(&codex).unwrap();
        fs::write(codex.join("config.toml"), lines).unwrap();
    }
}

/// The lead runs a command.
fn reads() -> Said {
    let command = "ls".to_owned();
    Said::Asks {
        call: None,
        operation: Operation::Command { command },
    }
}

/// A program in the place of `nook` that does the Perl `script` once it may become the agent. By then,
/// the conversation is recorded.
fn once_let_go(script: &str) -> String {
    format!("exec perl -e 'open(S, q(+<&=), 0); sysread(S, $x, 1 << 20); {script}'")
}

/// Whether `run` has `words` one after the other in its arguments.
fn has(run: &Run, words: &[&str]) -> bool {
    run.args().windows(words.len()).any(|args| args == words)
}

#[tokio::test]
async fn it_goes_on_in_the_conversation_whose_id_codex_has_said_and_writes_nowhere() {
    let opens =
        "sandbox = true\nsandbox_write = [\"/opened\"]\nsandbox_hosts = [\"example.com\"]\n";
    let it = Talks::with(&format!("{CODEX}{opens}"));
    let (lead, run) = it.start().await;
    assert_eq!((&*lead.agent, lead.conversation), ("codex", 1));
    assert_eq!(run.dir(), it.copy());
    assert!(has(&run, &["--sandbox", "read-only"]), "{:?}", run.args());
    assert!(has(&run, &["--model", "large"]), "{:?}", run.args());
    let args = run.args().join("\n");
    assert!(!args.contains("/opened") && !args.contains("example.com"));
    // Everybody on the computer can list them.
    assert!(!args.contains(&run.secret()), "{args}");
    assert_eq!(it.record().talk.unwrap().session, None);

    it.codex_answers(&run, CHOSEN).await;
    it.ends(&run).await;
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());
    assert!(has(&run, &["--sandbox", "read-only"]), "{:?}", run.args());

    // A person can begin another one there, and then it goes on in that.
    it.codex_answers(&run, OTHER).await;
    it.ends(&run).await;
    let (_, run) = it.start().await;
    assert!(has(&run, &["resume", OTHER]), "{:?}", run.args());
}

/// The person has sent a message, but the hook with the ID was not trusted or never came.
#[tokio::test]
async fn a_conversation_whose_id_nobody_heard_is_followed_by_a_new_one_that_says_so() {
    let mut it = Talks::with(CODEX);
    let (_, run) = it.start().await;
    it.types_message();
    run.does("trap '' HUP").await;
    it.kill_daemon().await;
    it.start_daemon().await;

    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 2);
    let why = "The lead begins a new conversation, because the ID of its last conversation is not \
               known.";
    assert!(lead.said.contains(&why.to_owned()), "{:?}", lead.said);
    for word in ["resume", "--last"] {
        assert!(!has(&run, &[word]), "{:?}", run.args());
    }
}

#[tokio::test]
async fn another_kind_of_agent_begins_a_new_conversation_and_the_old_one_is_kept() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    it.ends(&run).await;

    it.gets_agent(CODEX);
    let (lead, run) = it.start().await;
    assert_eq!((&*lead.agent, lead.conversation), ("codex", 2));
    let why = "The lead begins a new conversation, because the last one was with Claude Code, and \
               its agent \"codex\" is Codex.";
    assert_eq!(lead.said[0], why);
    assert!(!has(&run, &["resume"]), "{:?}", run.args());
    assert!(it.app.nook.lead_conversation(&it.lead, 1).exists());
    it.codex_answers(&run, CHOSEN).await;
    it.ends(&run).await;

    // The same holds for the way back.
    it.gets_agent(TOML);
    let (lead, run) = it.start().await;
    assert_eq!((&*lead.agent, lead.conversation), ("claude", 3));
    let why = "because the last one was with Codex, and its agent \"claude\" is Claude Code.";
    // What there was to say of Codex is over.
    assert!(lead.said.last().unwrap().ends_with(why), "{:?}", lead.said);
    assert!(!lead.said.concat().contains(NOT_TRUSTED));
    assert_eq!(run.option("--resume"), None);
}

#[tokio::test]
async fn a_codex_that_is_too_old_does_not_start_and_loses_no_conversation() {
    let it = Talks::with(CODEX);
    let old = "the lead cannot start: only Codex 0.180.0 or a later version can be the lead, and \
               this is 0.179.0";
    // There is no directory yet in which it could be asked.
    it.has_version("codex-cli 0.179.0");
    assert_eq!(it.try_start().await.unwrap_err(), old);
    assert_eq!(it.runs(), 0);

    it.has_version("codex-cli 0.181.0");
    let (_, run) = it.start().await;
    it.codex_answers(&run, CHOSEN).await;
    it.ends(&run).await;
    let before = fs::read(it.app.nook.lead_record(&it.lead)).unwrap();
    it.has_version("codex-cli 0.179.0");
    assert_eq!(it.try_start().await.unwrap_err(), old);
    let after = fs::read(it.app.nook.lead_record(&it.lead)).unwrap();
    assert_eq!((after, it.runs()), (before, 1));

    // Nor is one of another kind given up for it.
    it.has_version("codex-cli 0.180.0");
    let (_, run) = it.start().await;
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());
}

/// It does not answer the question for its version, so that the daemon would wait for it.
#[tokio::test]
async fn a_daemon_that_stops_while_codex_is_asked_for_its_version_says_so() {
    let it = Talks::with(CODEX);
    let asked = it.app.home.path().join("asked");
    let waits = nook_test_support::run_until_stopped();
    let script = format!("#!/bin/sh\n: > '{}'\n{waits}\n", asked.display());
    write_executable(&it.app.home.path().join("agent.sh"), &script);
    let stops = async {
        until("it is asked", || asked.exists()).await;
        it.stop_daemon().await;
    };
    let (started, ()) = join!(it.try_start(), stops);
    let error = started.unwrap_err();
    assert!(
        error.contains(&Error::daemon_stopping().to_string()),
        "{error}"
    );
}

#[tokio::test]
async fn options_that_nook_does_not_know_are_refused_before_anything_is_made() {
    let it = Talks::with(&CODEX.replace("\"large\"", "\"large\", \"--opens-all\""));
    let error = it.try_start().await.unwrap_err();
    assert!(
        error.starts_with("the lead cannot start: `--opens-all` is in the interactive_args "),
        "{error}"
    );
    assert!(!it.leads().exists());
}

#[tokio::test]
async fn a_person_is_told_to_trust_the_hooks_until_they_have() {
    let it = Talks::with(CODEX);
    let (lead, run) = it.start().await;
    let says = &lead.said[0];
    assert!(says.starts_with(NOT_TRUSTED), "{says}");
    assert_eq!(lead.said.len(), 1);
    assert_eq!(it.show().await.said, lead.said);

    it.trusts(1);
    it.ends(&run).await;
    it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    let (lead, _) = it.start().await;
    assert_eq!(lead.said, [""; 0]);
}

/// So it is for whoever has trusted only the hooks of the tasks: Codex says that it has started.
#[tokio::test]
async fn a_lead_whose_messages_are_not_heard_makes_no_task_and_says_so() {
    let it = Talks::with(CODEX);
    let (_, run) = it.start().await;
    it.codex_remembers(CHOSEN);
    it.hears_in(&run, CHOSEN, Said::Started).await.unwrap();
    // What it says of the hooks says that too, so nobody is offered one.
    assert!(!it.show().await.can_make_tasks);

    it.types_message();
    // It answers from what it knows and uses no tool, so that nothing more is heard of it.
    until("Nook sees the message", || it.program().is_silent()).await;
    assert_eq!(it.show().await.said.last().unwrap(), SILENT);
    it.hears_in(&run, CHOSEN, reads()).await.unwrap();
    let shown = it.show().await;
    assert!(!shown.can_make_tasks);
    assert_eq!(shown.said.last().unwrap(), SILENT);
    let error = adds(&it, &run, asked("call-1")).await.unwrap_err();
    assert!(error.contains("not trusted the hooks of Nook"), "{error}");

    // It is known until a later program tells of a message, or nobody can say that it does not.
    it.ends(&run).await;
    assert!(it.record().is_silent);
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(lead.said.last().unwrap(), WAS_SILENT);
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());
    it.hears_in(&run, CHOSEN, Said::Started).await.unwrap();
    assert!(it.record().is_silent, "that tells nothing of a message");
    assert!(it.show().await.said.concat().contains(NOT_TRUSTED));

    // They have trusted them meanwhile, and what was said before is not true anymore.
    it.hears_in(&run, CHOSEN, Said::Prompted).await.unwrap();
    assert!(!it.record().is_silent);
    let shown = it.show().await;
    assert!(shown.can_make_tasks);
    assert!(!shown.said.contains(&WAS_SILENT.to_owned()));
    for said in [reads(), ENDS] {
        it.hears_in(&run, CHOSEN, said).await.unwrap();
    }
    assert_eq!(it.show().await.said, [""; 0]);
}

/// Some terminals send Enter in a way that Nook does not know, and only the hook before an operation is
/// trusted.
#[tokio::test]
async fn a_message_that_only_a_command_has_shown_is_part_of_a_conversation_that_goes_on() {
    let it = Talks::with(CODEX);
    let (_, run) = it.start().await;
    it.codex_remembers(CHOSEN);
    for said in [Said::Started, reads()] {
        it.hears_in(&run, CHOSEN, said).await.unwrap();
    }
    it.ends(&run).await;
    assert!(it.record().is_silent);
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());
}

/// Nook knows its ID, but a message can have come of which no hook has told.
#[tokio::test]
async fn a_conversation_goes_on_after_a_kill_before_its_hook_for_messages_was_trusted() {
    let mut it = Talks::with(CODEX);
    let (_, run) = it.start().await;
    it.codex_remembers(CHOSEN);
    it.hears_in(&run, CHOSEN, Said::Started).await.unwrap();
    // Nook records the ID only after it has answered the hook.
    let is_recorded = || { it.record().talk }.is_some_and(|talk| talk.session.is_some());
    until("the ID is recorded", is_recorded).await;
    it.types_message();
    run.does("trap '' HUP").await;
    it.kill_daemon().await;
    it.start_daemon().await;

    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());
}

/// The settings name an agent that cannot start, and the person takes that back.
#[tokio::test]
async fn a_start_that_fails_gives_up_no_conversation_with_another_agent() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    it.ends(&run).await;

    it.gets_agent(CODEX);
    it.has_version("codex-cli 0.179.0");
    for _ in 0..2 {
        let error = it.try_start().await.unwrap_err();
        assert!(error.ends_with("this is 0.179.0"), "{error}");
    }

    it.gets_agent(TOML);
    let (lead, again) = it.start().await;
    assert_eq!((&*lead.agent, lead.conversation), ("claude", 1));
    assert_eq!(again.option("--resume"), Some(run.session()));
    assert_eq!(lead.said, [""; 0]);
}

/// The program is not there, so that Nook has made everything for the conversation by then.
#[tokio::test]
async fn a_conversation_that_goes_on_after_a_failed_start_can_be_cleared_like_any_other() {
    let it = Talks::with(CODEX);
    let (_, run) = it.start().await;
    it.codex_answers(&run, CHOSEN).await;
    it.ends(&run).await;
    it.gets_agent(&TOML.replace("agent.sh", "not-there"));
    it.try_start().await.unwrap_err();
    it.gets_agent(CODEX);
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());

    it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    let (lead, _) = it.start().await;
    assert!(!lead.said.concat().contains("was gone"), "{:?}", lead.said);
}

/// It is recorded that the new program is about to run, but it has not.
#[tokio::test]
async fn a_daemon_that_is_killed_right_before_the_program_runs_gives_up_no_conversation() {
    let mut it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    it.ends(&run).await;
    it.gets_agent(CODEX);
    let begun = it.app.home.path().join("begun");
    // As `nook` does, it ends once the daemon is gone.
    let waits = "open(F, q(>), $ARGV[0]); close F; 1 while sysread(S, $x, 1);";
    let script = once_let_go(waits);
    it.replaces_nook(&format!("{script} '{}'", begun.display()));
    let (started, ()) = join!(it.try_start(), async {
        until("it is let go", || begun.exists()).await;
        assert_eq!(it.record().conversation(), 2);
        it.kill_daemon().await;
    });
    started.unwrap_err();

    it.start_daemon().await;
    let lead = it.show().await;
    assert_eq!((&*lead.agent, lead.conversation), ("claude", 1));
    assert_eq!(lead.said, [""; 0], "its program had ended long before");
}

/// The disk is full right then, for example. Nobody may think later that the old one still goes on.
#[tokio::test]
async fn a_program_does_not_go_on_if_nobody_can_record_that_the_earlier_conversation_is_over() {
    let mut it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    run.does("echo the-first-one").await;
    it.ends(&run).await;
    it.gets_agent(CODEX);
    let record = it.app.nook.lead_record(&it.lead);
    let dir = record.parent().unwrap().to_owned();
    let mode = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    let is_superuser = fs::write(dir.join("probe"), "").is_ok();
    mode(0o700);
    if is_superuser {
        // For whom that is no obstacle.
        return;
    }
    let says = format!("syswrite(S, chr({}));", crate::launch::wait::STARTS);
    let script = once_let_go(&format!("chmod(0500, $ARGV[0]); {says}"));
    it.replaces_nook(&format!("{script} '{}'", dir.display()));
    let error = it.try_start().await.unwrap_err();
    mode(0o700);

    assert!(error.contains("could not write"), "{error}");
    assert!(it.seat().program().is_none());
    // The failed start could not be taken back either, so whoever comes next does that.
    assert_eq!(it.record().conversation(), 2);
    let status = it.app.scheduler.leads().await.unwrap().remove(0);
    for lead in [it.show().await, status.lead.unwrap()] {
        assert_eq!((&*lead.agent, lead.conversation), ("claude", 1));
        assert_eq!(lead.said, [""; 0]);
    }
    assert!(it.log(None).await.unwrap().contains("the-first-one"));
    let clears = it.app.scheduler.clear_lead(it.lead.clone());
    assert_eq!(clears.await.unwrap().conversation, 1);
}

/// The conversation before that start has never known the project.
#[tokio::test]
async fn a_project_that_was_there_only_for_a_failed_start_ends_no_conversation() {
    let (it, _) = Talks::shop();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    it.ends(&run).await;

    it.adds("web");
    let LeadKey::Group(shop) = &it.lead else {
        unreachable!()
    };
    let moves = |to| group::arrange(&it.app.nook, &project("web"), None, Some(to)).unwrap();
    moves(ToGroup::Existing(GroupKey::Id(shop.clone())));
    let settings = it.app.nook.root().join("nook.toml");
    let claude = fs::read_to_string(&settings).unwrap();
    let script = it.app.home.path().join("agent.sh");
    let codex = CODEX.replace("../../../../../../agent.sh", script.to_str().unwrap());
    fs::write(&settings, codex).unwrap();
    it.has_version("codex-cli 0.179.0");
    it.try_start().await.unwrap_err();
    let kept = it.record().talk.unwrap();
    assert_eq!((kept.number, kept.projects.len()), (1, 2));

    moves(ToGroup::None);
    fs::write(&settings, claude).unwrap();
    let (lead, again) = it.start().await;
    assert_eq!((lead.conversation, lead.copies.len()), (1, 2));
    assert_eq!(again.option("--resume"), Some(run.session()));
    assert!(!it.copy_of("web").exists());
}

/// Somebody has made the directory of a later one, or deleted some between them.
#[tokio::test]
async fn what_is_left_in_the_copy_belongs_to_the_last_conversation_also_if_numbers_are_missing() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    it.ends(&run).await;
    fs::create_dir_all(it.app.nook.lead_conversation(&it.lead, 5)).unwrap();
    fs::write(it.copy().join("new"), "x\n").unwrap();

    it.gets_agent(CODEX);
    let (lead, _) = it.start().await;
    assert_eq!(lead.conversation, 6);
    assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
    let changes = it.app.nook.lead_changes(&it.lead, 1);
    let changes = changes.display().to_string();
    assert!(lead.said.concat().contains(&changes), "{:?}", lead.said);
}

/// Its hook says that it has started, and nothing of a message, and its screen has just moved.
#[tokio::test]
async fn no_answer_is_missed_if_codex_got_no_message() {
    let it = Talks::with(CODEX);
    let (_, run) = it.start().await;
    it.hears_in(&run, CHOSEN, Said::Started).await.unwrap();
    it.stop_daemon().await;
    let ended = "The program of the lead ended with the daemon of Nook.";
    assert_eq!(it.record().said, [ended]);
}

/// The program can be a script in the repository, and the copy still has it as it was.
#[tokio::test]
async fn codex_is_asked_for_its_version_as_it_would_start() {
    let toml = CODEX.replace("../../../../../../agent.sh", "./codex.sh");
    let env = "[env]\nSAYS = \"codex-cli 0.17\"\n";
    let it = Talks::with(&format!("{toml}{env}"));
    for last in ["8.0", "9.0"] {
        let script = format!("#!/bin/sh\necho \"${{SAYS}}{last}\"\n");
        write_executable(&it.app.repo.path().join("codex.sh"), &script);
        it.app.repo.commit("another script");
        let error = it.try_start().await.unwrap_err();
        assert!(error.ends_with(&format!("this is 0.17{last}")), "{error}");
    }
}

/// Above its copies there is no repository, so Codex reads the settings of none.
#[tokio::test]
async fn the_lead_of_a_group_works_above_the_copies_with_the_agent_for_all_projects() {
    let (it, _) = Talks::shop();
    let script = it.app.home.path().join("agent.sh");
    let toml = CODEX.replace("../../../../../../agent.sh", script.to_str().unwrap());
    fs::write(it.app.nook.root().join("nook.toml"), toml).unwrap();
    let (lead, run) = it.start().await;
    assert_eq!((&*lead.agent, lead.copies.len()), ("codex", 2));
    let copies = it.app.nook.lead_copies(&it.lead);
    assert_eq!(run.dir(), copies.canonicalize().unwrap());
    it.codex_answers(&run, CHOSEN).await;
    it.ends(&run).await;
    let (lead, run) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert!(has(&run, &["resume", CHOSEN]), "{:?}", run.args());
}
