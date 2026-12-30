use std::fs;
use std::future::ready;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::pin::pin;
use std::process::Command;
use std::thread::{self, JoinHandle};

use nook_test_support::{TestRepo, run_until_stopped};
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};
use serde_json::{Value, json};
use tokio::join;
use tokio::time::timeout;

use super::super::fixture::{TOML, Talks, app, lead_of_app, project};
use super::*;
use crate::event::ProcessGroupStarted;
use crate::lead::decide::InTurn;
use crate::lead::did::Did;
use crate::left::group;
use crate::logging::logged;
use crate::operation::Said;
use crate::project::{Registration, register, unregister};
use crate::recovery::boot_id;
use crate::recovery::event::Leader;
use crate::scheduler::fixture::{DEADLINE, until};
use crate::spawn::spawn_blocking;

/// What a person is told after a crash.
const CRASHED: &str = "The daemon of Nook ended unexpectedly, and the program of the lead with it.";

impl Talks {
    async fn remove(&self) -> Result<(), String> {
        let removes = self.app.scheduler.remove_project(app());
        let answer = timeout(DEADLINE, removes).await.expect("it answers");
        answer.map(drop).map_err(|error| describe(&error))
    }

    fn is_registered(&self) -> bool {
        let registry = Registry::load(&self.app.nook).unwrap();
        registry.find_by_name(&app()).is_ok()
    }

    /// Adds the project again, which gets its earlier name.
    fn add_again(&self) {
        let added = register(&self.app.nook, self.app.repo.path(), None).unwrap();
        assert!(matches!(added, Registration::Restored(_)), "{added:?}");
        assert!(self.is_registered());
    }

    /// Nothing is left of the lead but what Nook keeps of its conversations.
    fn is_cleared(&self) -> bool {
        let dirs = [self.copy(), self.app.nook.lead_git(&self.lead, &app())];
        let record = self.record();
        dirs.iter().all(|dir| !dir.exists()) && record.is_empty() && !record.is_unfinished()
    }

    /// Changes the record, as if a daemon was killed after it had written that.
    fn rewrite_record(&self, change: impl FnOnce(&mut Value)) {
        let file = self.app.nook.lead_record(&self.lead);
        let mut record = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        change(&mut record);
        fs::write(&file, record.to_string()).unwrap();
    }

    /// Waits until the daemon that has just started is done with the lead.
    async fn is_looked_after(&self) {
        drop(self.seat().alone().await);
    }
}

fn is_gone(pid: Pid) -> bool {
    test_kill_process(pid).is_err()
}

#[tokio::test]
async fn a_daemon_that_is_killed_leaves_the_program_and_its_changes_to_the_next_one() {
    let mut it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    // It gets a hangup when the daemon is gone, and goes on.
    run.does("trap '' HUP; echo x > new").await;
    it.kill_daemon().await;
    run.does("echo it goes on").await;

    it.start_daemon().await;
    // A talk that comes right then waits until that is done.
    let lead = it.show().await;
    assert!(is_gone(run.pid()));
    assert_eq!(
        (lead.is_running, &lead.said[..]),
        (false, &[CRASHED.to_owned()][..])
    );
    assert_eq!(lead.changes[0].paths, ["new"]);
    assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
    assert!(!it.copy().join("new").exists());
    assert_eq!(it.record().talk.unwrap().process, None);
    assert_eq!(it.runs(), 1, "nobody has asked for it yet");

    let (lead, next) = it.start().await;
    assert_eq!(
        (lead.conversation, &lead.said[..]),
        (1, &[CRASHED.to_owned()][..])
    );
    assert_eq!(next.option("--resume"), Some(run.session()));
}

/// The terminal hangs up when the daemon is gone, which ends the program but not all of its jobs.
#[tokio::test]
async fn a_job_whose_program_has_ended_with_the_daemon_is_stopped() {
    let mut it = Talks::new();
    let (_, run) = it.start().await;
    let job = run_until_stopped();
    run.does(&format!(
        "trap '' HUP; {job} & echo $! > \"$at/job\"; trap - HUP"
    ))
    .await;
    let job = fs::read_to_string(run.0.join("job")).unwrap();
    let job = Pid::from_raw(job.trim().parse().unwrap()).unwrap();
    it.kill_daemon().await;
    until("the program ends", || is_gone(run.pid())).await;
    assert!(!is_gone(job));

    it.start_daemon().await;
    until("the job ends", || is_gone(job)).await;
    assert_eq!(it.show().await.said, [CRASHED]);
}

#[tokio::test]
async fn a_daemon_that_is_killed_forgets_neither_silence_nor_that_it_is_over() {
    let mut it = Talks::new();
    let (_, run) = it.start().await;
    run.begins("exit");
    it.until_over().await;
    it.rewrite_record(|record| {
        record["is_silent"] = true.into();
        record["said"] = vec!["One."].into();
    });
    let (_, run) = it.start().await;
    // Whoever attaches is told that, which is recorded. The hook has not said anything yet.
    assert_eq!(it.record().said, ["One."]);
    let attached = it.attach().await;
    until("it is recorded", || it.record().said.is_empty()).await;
    it.kill_daemon().await;
    drop(attached);
    until("the program ends", || is_gone(run.pid())).await;
    it.start_daemon().await;
    assert!(!it.show().await.can_make_tasks);

    let (_, run) = it.start_heard().await;
    it.prompts(&run).await;
    it.kill_daemon().await;
    until("the program ends", || is_gone(run.pid())).await;
    it.start_daemon().await;
    assert!(it.show().await.can_make_tasks);
}

/// The new conversation is recorded before its program starts, and the old one is still good.
#[tokio::test]
async fn a_daemon_that_is_killed_while_a_lead_starts_gives_up_no_conversation_and_no_change() {
    let mut it = Talks::new();
    let (_, run) = it.start().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let made = it.app.nook.lead_conversation(&it.lead, 2);
    for has_change in [false, true] {
        it.kill_daemon().await;
        let mut record = it.record();
        record.say("Before.");
        record.begin_anew(2, vec!["Because.".to_owned()]);
        record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
        fs::create_dir_all(&made).unwrap();
        if has_change {
            // Something that was still in the copy, and is kept only here.
            fs::create_dir_all(it.change(2, 1)).unwrap();
            fs::write(it.change(2, 1).join("new"), "x\n").unwrap();
        }
        it.start_daemon().await;
        it.is_looked_after().await;
        let record = it.record();
        assert_eq!((record.last, record.conversation()), (1, 1));
        assert_eq!(record.said, ["Before."]);
        assert_eq!(made.exists(), has_change);
    }
    assert_eq!(fs::read(it.change(2, 1).join("new")).unwrap(), b"x\n");

    let (lead, next) = it.start().await;
    assert_eq!(lead.conversation, 1);
    assert_eq!(next.option("--resume"), Some(run.session()));
}

/// The next start or daemon stops it before it does anything else.
#[tokio::test]
async fn a_process_of_a_failed_start_that_may_still_run_stays_known() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.begins("exit");
    it.until_over().await;
    let leader = Leader {
        pgid: 7,
        started: None,
        mark: None,
    };
    let process = ProcessGroupStarted::new(leader, "b007".to_owned(), None);
    let mut record = it.record();
    record.begin_anew(2, vec![]);
    record.talk.as_mut().unwrap().process = Some(process.clone());
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    it.app.scheduler.take_back_start(&it.lead);
    let talk = it.record().talk.unwrap();
    assert_eq!((talk.number, talk.process), (1, Some(process)));
}

/// Nobody can tell yet whether it works, but there is no answer that could be missing.
#[tokio::test]
async fn a_lead_whose_project_is_there_and_whose_program_has_ended_is_not_unfinished() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    run.begins("exit");
    it.until_over().await;
    let scheduler = &it.app.scheduler;
    assert!(scheduler.is_to_clear(&it.lead, &it.record()));
    assert_eq!(scheduler.unfinished_leads(), []);
    unregister(&it.app.nook, &app()).unwrap();
    assert_eq!(scheduler.unfinished_leads(), [lead_of_app()]);
}

#[tokio::test]
async fn nothing_is_said_of_an_answer_if_there_was_no_message() {
    let it = Talks::new();
    it.start().await;
    assert_eq!(it.program().in_turn(), InTurn::Yes);
    it.stop_daemon().await;
    let ended = "The program of the lead ended with the daemon of Nook.";
    assert_eq!(it.record().said, [ended]);

    // It got one, of which its hook has said nothing.
    let it = Talks::new();
    it.start().await;
    it.types_message();
    it.stop_daemon().await;
    let said = &it.record().said[0];
    assert!(said.contains("its last answer is not complete"), "{said}");
}

#[tokio::test]
async fn a_copy_that_was_being_changed_is_made_again_with_the_next_talk() {
    let mut it = Talks::new();
    let (lead, run) = it.start().await;
    run.begins("exit");
    it.until_over().await;
    let commit = lead.copies[0].commit.clone().unwrap();
    it.rewrite_record(|record| {
        record["copies"]["app"]["state"] = json!({ "making": { "to": commit, "from": null } });
    });
    fs::remove_file(it.copy().join("nook.toml")).unwrap();
    fs::write(it.copy().join("new"), "x\n").unwrap();

    it.start_daemon().await;
    it.is_looked_after().await;
    let shown = it.show().await;
    assert_eq!((&shown.copies[0].commit, shown.is_running), (&None, false));
    assert_eq!(shown.changes[0].paths, ["new"]);
    assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
    let (next, _run) = it.start().await;
    assert_eq!(next.copies, lead.copies);
    assert_eq!(
        (next.said, next.changes),
        (Vec::<String>::new(), shown.changes)
    );
    assert_eq!(
        fs::read_to_string(it.copy().join("nook.toml")).unwrap(),
        TOML
    );
}

#[tokio::test]
async fn a_record_that_cannot_be_read_holds_up_nothing_but_its_lead() {
    let mut it = Talks::new();
    let (_, run) = it.start().await;
    run.does("echo x > new").await;
    it.kill_daemon().await;
    let first = LeadKey::Project(project("a-first"));
    let broken = it.app.nook.lead_record(&first);
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::write(&broken, "{").unwrap();
    it.start_daemon().await;
    assert_eq!(it.show().await.changes[0].paths, ["new"]);

    let other = TestRepo::init(it.app.home.path().join("other"));
    other.write_nook_toml(TOML).commit("a commit");
    it.app.home.register_project("a-first", other.path());
    let project = project("a-first");
    let scheduler = &it.app.scheduler;
    let named = format!("could not read {}", broken.display());
    let error = scheduler.start_lead(first).await.unwrap_err();
    let not_started = format!("the lead cannot start: {named}");
    assert!(describe(&error).starts_with(&not_started), "{error}");
    // Nobody could keep a later project from going on in its conversation.
    let error = scheduler.remove_project(project.clone()).await.unwrap_err();
    let error = describe(&error);
    assert!(
        error.starts_with(&format!("the project was not removed: {named}")),
        "{error}"
    );
    let registry = Registry::load(&it.app.nook).unwrap();
    assert!(registry.find_by_name(&project).is_ok());
    assert_eq!(fs::read_to_string(&broken).unwrap(), "{");
}

#[tokio::test]
async fn a_project_whose_lead_works_is_not_removed() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.prompts(&run).await;
    let error = it.remove().await.unwrap_err();
    let refused = "the project was not removed, because, as far as Nook can tell, its lead is in the \
                   middle of an answer; go to it with `nook lead`, or end its conversation with \
                   `nook lead clear`";
    assert_eq!(error, refused);
    assert!(it.is_registered() && !it.program().is_ending());

    // Its end is only the last step, so another reason leaves the program alone.
    it.ends_turn(&run).await;
    let trying = |tries: bool| {
        let mut running = it.app.scheduler.running();
        let trying = &mut running.as_mut().unwrap().trying;
        assert!(if tries {
            trying.insert(app())
        } else {
            trying.remove(&app())
        });
    };
    trying(true);
    let error = it.remove().await.unwrap_err();
    assert!(error.contains("its gates are being tried"), "{error}");
    assert!(!it.program().is_ending());
    trying(false);
    assert_eq!(it.remove().await, Ok(()));
}

#[tokio::test]
async fn the_lead_goes_with_its_project_and_what_it_said_and_changed_stays() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.does("echo x > new").await;
    // Nobody has seen it, so a new conversation of the same lead would show it.
    let mut record = it.record();
    let text = "added task 1 of app".to_owned();
    record.keep_did(Did::new(SystemTime::now(), 1, ("call-1", 3), text));
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    assert_eq!(it.show().await.did.len(), 1);
    assert_eq!(it.remove().await, Ok(()));
    assert!(is_gone(run.pid()));
    assert!(!it.is_registered() && it.is_cleared());
    assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
    let conversation = it.app.nook.lead_conversation(&it.lead, 1);
    assert!(conversation.join("agent.stdout").exists());

    // The next one does not go on where the last one was.
    it.add_again();
    let error = it
        .app
        .scheduler
        .show_lead(it.lead.clone())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("was cleared; `nook lead` begins a new"),
        "{error}"
    );
    let (lead, next) = it.start().await;
    assert_eq!((lead.conversation, lead.said.len()), (2, 0));
    assert!(lead.did.is_empty(), "{:?}", lead.did);
    assert_eq!(next.option("--resume"), None);
}

#[tokio::test]
async fn a_project_without_a_talk_leaves_nothing_of_a_lead() {
    let it = Talks::new();
    assert_eq!(it.remove().await, Ok(()));
    assert!(!it.is_registered());
    assert!(!it.leads().exists());
}

/// A process group that the record of a lead without a program names, as if Nook had not been able to
/// stop that.
struct Forgotten {
    pgid: Pid,
    /// Ends with it.
    reaps: JoinHandle<()>,
}

impl Forgotten {
    async fn of(it: &Talks, is_proven: bool) -> Self {
        let mut command = Command::new("sh");
        command.args(["-c", &run_until_stopped()]).process_group(0);
        let mut child = spawn_blocking(&mut command).unwrap();
        let pgid = child.id();
        let started = if is_proven {
            group::started(pgid).await
        } else {
            None
        };
        assert_eq!(started.is_some(), is_proven);
        let leader = Leader {
            pgid,
            started,
            mark: None,
        };
        let ran = ProcessGroupStarted::new(leader, boot_id().unwrap(), None);
        it.rewrite_record(|record| {
            record["talk"]["process"] = serde_json::to_value(ran).unwrap();
        });
        Self {
            pgid: Pid::from_raw(pgid.cast_signed()).unwrap(),
            reaps: thread::spawn(move || drop(child.wait())),
        }
    }

    fn runs(&self) -> bool {
        !self.reaps.is_finished()
    }

    async fn until_it_ends(&self) {
        until("the earlier program ends", || !self.runs()).await;
    }
}

impl Drop for Forgotten {
    fn drop(&mut self) {
        if self.runs() {
            let _ = kill_process_group(self.pgid, Signal::KILL);
        }
    }
}

/// It would go on in a copy that is another one, or gone.
#[tokio::test]
async fn nothing_goes_on_while_an_earlier_program_can_still_run() {
    let mut it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let left = Forgotten::of(&it, false).await;
    let named = format!("its process group {} may still run", left.pgid);
    let lead = it.show().await;
    assert!(!lead.is_running);
    assert_eq!(lead.still_runs.as_ref(), Some(&named));
    assert!(left.runs(), "whoever only looks stops nothing");

    let refused = |error: String, begins: &str| {
        assert!(error.starts_with(begins), "{error}");
        assert!(error.contains(&named), "{error}");
    };
    refused(it.try_start().await.unwrap_err(), "the lead cannot start: ");
    let error = it
        .app
        .scheduler
        .clear_lead(it.lead.clone())
        .await
        .unwrap_err();
    refused(describe(&error), "the conversation was not cleared: ");
    let error = it.remove().await.unwrap_err();
    refused(error, "the project was not removed: ");
    assert!(it.is_registered() && it.copy().join("nook.toml").exists());
    assert!(it.record().talk.unwrap().process.is_some());

    // The next daemon knows of it too, also if the project is gone by then.
    it.stop_daemon().await;
    unregister(&it.app.nook, &app()).unwrap();
    it.start_daemon().await;
    it.is_looked_after().await;
    assert!(left.runs());
    let said = it.record().said;
    assert_eq!(said, Vec::<String>::new(), "that daemon ended in order");
    assert!(it.copy().join("nook.toml").exists());
    assert!(it.record().talk.unwrap().process.is_some());

    kill_process_group(left.pgid, Signal::KILL).unwrap();
    left.until_it_ends().await;
    it.app.scheduler.look_after_leads().await;
    it.is_looked_after().await;
    assert!(it.is_cleared());
}

#[tokio::test]
async fn nobody_is_told_that_a_program_may_run_once_it_has_ended() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    assert_eq!(it.show().await.still_runs, None, "that one runs");
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    assert_eq!(it.show().await.still_runs, None);
    let left = Forgotten::of(&it, false).await;
    assert!(it.show().await.still_runs.is_some());
    // The person ends it, and the record still names it.
    kill_process_group(left.pgid, Signal::KILL).unwrap();
    left.until_it_ends().await;
    assert_eq!(it.show().await.still_runs, None);
    assert!(it.record().talk.unwrap().process.is_some());
}

/// Nook could not stop it at its end, so nobody has looked at the copy since.
#[tokio::test]
async fn a_change_of_a_program_that_is_stopped_late_is_of_its_own_conversation() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let left = Forgotten::of(&it, true).await;
    fs::write(it.copy().join("new"), "x\n").unwrap();
    // Its conversation cannot go on.
    fs::remove_file(it.transcript(&run.session())).unwrap();

    let (lead, next) = it.start_heard().await;

    left.until_it_ends().await;
    assert_eq!((lead.conversation, &*lead.changes), (2, &[][..]));
    let files = it.change(1, 1);
    assert_eq!(fs::read(files.join("new")).unwrap(), b"x\n");
    let kept = format!(
        "What the lead changed in the conversation 1 is kept in {}.",
        it.app.nook.lead_changes(&it.lead, 1).display()
    );
    assert!(lead.said.contains(&kept), "{:?}", lead.said);
    let told = it.prompts(&next).await;
    assert!(!told.contains("you changed"), "{told}");
}

/// A daemon that was killed can have kept it, and nobody was told.
#[tokio::test]
async fn a_new_conversation_says_where_the_changes_of_the_one_before_are() {
    let kept = |number: u32| format!("What the lead changed in the conversation {number} is ");
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    run.does("echo x > new").await;
    it.ends_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    assert!(it.change(1, 1).join("new").exists());
    fs::remove_file(it.transcript(&run.session())).unwrap();
    let (lead, run) = it.start_heard().await;
    assert_eq!(lead.conversation, 2);
    let says = |said: &[String], number| said.iter().any(|it| it.starts_with(&kept(number)));
    assert!(says(&lead.said, 1), "{:?}", lead.said);

    // Whoever clears one knows them.
    it.prompts(&run).await;
    run.does("echo x > new").await;
    it.ends_turn(&run).await;
    let cleared = it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    assert_eq!(cleared.changes.len(), 1);
    let (lead, _) = it.start().await;
    assert_eq!(lead.conversation, 3);
    assert!(!says(&lead.said, 2), "{:?}", lead.said);
}

#[tokio::test]
async fn an_earlier_program_that_nook_can_prove_is_stopped_before_the_next_step() {
    let it = Talks::new();
    for step in ["start", "clear", "remove"] {
        let (_, run) = it.start_heard().await;
        it.has_a_turn(&run).await;
        run.begins("exit");
        it.until_over().await;
        let left = Forgotten::of(&it, true).await;
        match step {
            "start" => {
                let (_, next) = it.start().await;
                next.begins("exit");
                it.until_over().await;
            }
            "clear" => drop(it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap()),
            _ => assert_eq!(it.remove().await, Ok(())),
        }
        left.until_it_ends().await;
    }
}

/// Between the steps of a removal, the daemon can be killed.
#[tokio::test]
async fn the_next_daemon_finishes_the_removal_of_a_project() {
    let begins: [fn(&Talks); 3] = [
        |it| drop(unregister(&it.app.nook, &app()).unwrap()),
        // The project is here again before the next daemon is.
        |it| it.rewrite_record(|record| record["is_removed"] = true.into()),
        |it| {
            unregister(&it.app.nook, &app()).unwrap();
            fs::remove_file(it.app.nook.lead_record(&it.lead)).unwrap();
        },
    ];
    for (number, begin) in begins.into_iter().enumerate() {
        let mut it = Talks::new();
        let (_, run) = it.start_heard().await;
        it.has_a_turn(&run).await;
        run.does("echo x > new").await;
        it.kill_daemon().await;
        until("the program ends", || is_gone(run.pid())).await;
        begin(&it);
        it.start_daemon().await;
        it.is_looked_after().await;
        assert!(it.is_cleared(), "{number}");
        let changes = it.app.nook.lead_conversation(&it.lead, 1).join("changes/1");
        assert_eq!(
            fs::read(changes.join("files/new")).unwrap(),
            b"x\n",
            "{number}"
        );
        if !it.is_registered() {
            it.add_again();
        }
        let (lead, next) = it.start().await;
        assert_eq!((lead.conversation, lead.changes.len()), (2, 0), "{number}");
        assert_eq!(next.option("--resume"), None, "{number}");
    }
}

/// Somebody adds a project of the same name while the removal goes on, or after it has failed.
#[tokio::test]
async fn a_talk_finishes_a_removal_that_is_not_done() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.does("echo x > new").await;
    // The change cannot be kept, so the copy must not go.
    let changes = it.app.nook.lead_changes(&it.lead, 1);
    let elsewhere = it.app.home.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, &changes).unwrap();
    let error = it.remove().await.unwrap_err();
    let begins = "the project was removed, but not all that its lead has left in ";
    assert!(error.starts_with(begins), "{error}");
    assert!(!it.is_registered());
    assert_eq!(fs::read(it.copy().join("new")).unwrap(), b"x\n");

    it.add_again();
    let error = it
        .app
        .scheduler
        .show_lead(it.lead.clone())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("was cleared; `nook lead` begins a new"),
        "{error}"
    );
    let error = it.try_start().await.unwrap_err();
    assert!(error.contains("must be a directory of Nook"), "{error}");
    fs::remove_file(&changes).unwrap();
    it.rewrite_record(|record| record["is_silent"] = true.into());
    let (lead, next) = it.start().await;
    assert_eq!((lead.conversation, lead.changes.len()), (2, 0));
    assert!(lead.can_make_tasks, "the hooks were of the other project");
    assert_eq!(next.option("--resume"), None);
    assert_eq!(fs::read(it.change(1, 1).join("new")).unwrap(), b"x\n");
}

/// Without the registry, every project looks like one that is removed.
#[tokio::test]
async fn nothing_goes_if_nobody_can_tell_which_projects_there_are() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    let before = fs::read(it.app.nook.lead_record(&it.lead)).unwrap();
    fs::write(it.app.nook.root().join("projects.toml"), "no registry").unwrap();
    it.app.scheduler.look_after_leads().await;
    it.is_looked_after().await;
    let name = it.lead.clone();
    let looks = it
        .app
        .scheduler
        .blocking(move |this| this.look_after_lead(&name));
    assert!(looks.await.is_err());
    assert!(it.copy().join("nook.toml").exists());
    assert_eq!(fs::read(it.app.nook.lead_record(&it.lead)).unwrap(), before);
}

#[tokio::test]
async fn a_removal_that_meets_the_start_of_the_lead_comes_after_it() {
    let it = Talks::new();
    let removes = async {
        let record = it.app.nook.lead_record(&it.lead);
        until("the start has begun", || record.exists()).await;
        it.remove().await
    };
    let (started, answer) = join!(it.start(), removes);
    assert!(started.0.is_running);
    // It can have begun to work, as far as anybody can tell.
    let error = answer.unwrap_err();
    assert!(error.contains("in the middle of an answer"), "{error}");
}

#[tokio::test]
async fn a_removal_goes_on_without_the_client_that_asked_for_it() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.hears(&run, Said::Started).await.unwrap();
    {
        let mut removes = pin!(it.remove());
        tokio::select! {
            biased;
            answer = &mut removes => panic!("it waits for the program: {answer:?}"),
            () = ready(()) => {}
        }
    }
    until("the lead is gone", || {
        !it.is_registered() && it.is_cleared()
    })
    .await;
}

/// Nobody waits for that look, so nothing else says that it failed.
#[test]
fn the_log_names_the_lead_that_nobody_could_look_after() {
    let error = Error::other("the disk is full");
    let ((), log) = logged(|| not_looked_after(&lead_of_app(), &error));
    assert!(log.contains("lead=project app"), "{log}");
    assert!(log.contains("the disk is full"), "{log}");
}
