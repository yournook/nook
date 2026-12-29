use std::fs;
use std::future::ready;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::pin::pin;

use nook_test_support::TestRepo;
use tokio::time::timeout;

use super::super::fixture::{CODEX, Run, Talks, lead_of_app, project};
use super::*;
use crate::event::to_millis;
use crate::lead::protocol::LeadState;
use crate::protocol::Response;
use crate::reach::Reached;
use crate::scheduler::fixture::{DEADLINE, until};

impl Talks {
    pub(in crate::scheduler::lead) async fn status(&self) -> LeadStatus {
        let leads = self.app.scheduler.leads();
        let mut leads = timeout(DEADLINE, leads).await.expect("it answers").unwrap();
        assert_eq!(leads.len(), 1);
        leads.remove(0)
    }

    async fn state(&self) -> Option<LeadState> {
        self.status().await.state
    }

    async fn clear(&self) -> Result<ClearedLead, String> {
        let clears = self.app.scheduler.clear_lead(self.lead.clone());
        let done = timeout(DEADLINE, clears).await.expect("it answers");
        done.map_err(|error| describe(&error))
    }

    /// The whole log of the `conversation`.
    pub(in crate::scheduler::lead) async fn log(
        &self,
        conversation: Option<u32>,
    ) -> Result<String, String> {
        let scheduler = &self.app.scheduler;
        let reads = scheduler.read_lead_log(self.lead.clone(), conversation);
        let mut text = reads.await.map_err(|error| describe(&error))?;
        let mut log = Vec::new();
        loop {
            let (Response::TaskText(piece), is_last) = text.next() else {
                panic!("the log cannot be read");
            };
            log.extend(piece.bytes);
            if is_last {
                return Ok(String::from_utf8(log).unwrap());
            }
        }
    }

    /// Lets the lead print `text`, and waits until Nook has it in the log.
    async fn prints(&self, run: &Run, text: &str) {
        run.does(&format!("echo {text}")).await;
        let conversation = self.record().talk.unwrap().number;
        let logs = self.app.nook.lead_conversation(&self.lead, conversation);
        let log = task_log::agent_stdout(&logs);
        until("it is in the log", || {
            fs::read_to_string(&log).unwrap().contains(text)
        })
        .await;
    }
}

#[tokio::test]
async fn an_answer_is_new_until_somebody_comes_also_for_the_next_daemon() {
    let mut it = Talks::new();
    assert_eq!(it.state().await, Some(LeadState::Waiting));
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    let here = it.attach().await;
    it.prompts(&run).await;
    assert_eq!(it.state().await, Some(LeadState::Working));
    it.ends_turn(&run).await;
    assert_eq!(
        it.state().await,
        Some(LeadState::Waiting),
        "the person saw it"
    );
    drop(here);

    it.has_a_turn(&run).await;
    assert_eq!(it.state().await, Some(LeadState::Answered));
    it.stop_daemon().await;
    it.start_daemon().await;
    let status = it.status().await;
    assert!(!status.lead.unwrap().is_running);
    assert_eq!(status.state, Some(LeadState::Answered));

    it.start_heard().await;
    assert_eq!(
        it.state().await,
        Some(LeadState::Answered),
        "nobody looked yet"
    );
    let _here = it.attach().await;
    assert_eq!(it.state().await, Some(LeadState::Waiting));
    until("that is recorded", || {
        !it.record().talk.unwrap().is_answered
    })
    .await;
}

#[tokio::test]
async fn all_projects_are_listed_also_with_one_that_cannot_be_read() {
    let it = Talks::new();
    for name in ["aaa", "broken"] {
        let repo = TestRepo::init(it.app.home.path().join(name));
        it.app.home.register_project(name, repo.path());
    }
    let broken = LeadKey::Project(project("broken"));
    let broken = it.app.nook.lead_record(&broken);
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::write(&broken, "{").unwrap();
    let (lead, _run) = it.start_heard().await;

    let leads = it.app.scheduler.leads().await.unwrap();

    let names: Vec<_> = leads.iter().map(|lead| lead.of.name().as_str()).collect();
    assert_eq!(names, ["aaa", "app", "broken"]);
    let [nobody, app, broken] = leads.try_into().unwrap();
    let none = LeadStatus {
        of: LeadKey::Project(project("aaa")),
        label: "aaa".to_owned(),
        reads: vec![Reached {
            name: project("aaa"),
            label: "aaa".to_owned(),
        }],
        state: Some(LeadState::Waiting),
        lead: None,
        plans: Vec::new(),
        cleared: Vec::new(),
        ends: Vec::new(),
        error: None,
    };
    assert_eq!(nobody, none);
    assert_eq!((app.lead, app.error), (Some(lead), None));
    assert_eq!((broken.state, broken.lead), (None, None));
    let error = broken.error.unwrap();
    assert!(
        error.contains("which says what Nook has to know"),
        "{error}"
    );
}

/// Nook has begun a new conversation for another agent by then, which has not started.
#[tokio::test]
async fn after_a_start_that_failed_everybody_finds_the_conversation_before_it() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.prints(&run, "the-first-one").await;
    it.has_a_turn(&run).await;
    run.begins("exit");
    it.until_over().await;
    fs::write(it.copy().join("new"), "x\n").unwrap();
    it.app.repo.write_nook_toml(CODEX).commit("another agent");
    it.has_version("codex-cli 0.179.0");
    it.try_start().await.unwrap_err();

    let status = it.status().await;
    let lead = status.lead.unwrap();
    assert_eq!((&*lead.agent, lead.conversation), ("claude", 1));
    // Neither why another one began nor where the changes of this one are is news anymore.
    assert_eq!(lead.said, [""; 0]);
    assert_eq!(lead.changes[0].paths, ["new"]);
    assert_eq!(status.cleared, [0; 0]);
    assert!(!it.app.nook.lead_conversation(&it.lead, 2).exists());
    // Something of it can be left, such as a change.
    fs::create_dir_all(it.app.nook.lead_conversation(&it.lead, 2)).unwrap();
    assert!(it.log(None).await.unwrap().contains("the-first-one"));
    assert_eq!(it.clear().await.unwrap().conversation, 1);
}

/// An update of a large copy takes long, and the end of a program can too.
#[tokio::test]
async fn a_lead_that_nook_is_busy_with_holds_up_no_other_for_long() {
    let it = Talks::new();
    let repo = TestRepo::init(it.app.home.path().join("zzz"));
    it.app.home.register_project("zzz", repo.path());
    let alone = it.seat().alone().await;
    let leads = it.app.scheduler.leads();
    let leads = timeout(DEADLINE, leads).await.expect("it answers").unwrap();
    let [busy, free] = leads.try_into().unwrap();
    let error = "Nook has something to do with this lead now; try it again in a moment";
    assert_eq!((busy.state, busy.error.as_deref()), (None, Some(error)));
    assert_eq!((free.state, free.error), (Some(LeadState::Waiting), None));

    // It waits for one that is soon done.
    let soon = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(alone);
    };
    let (status, ()) = tokio::join!(it.app.scheduler.leads(), soon);
    assert_eq!(status.unwrap()[0].state, Some(LeadState::Waiting));
}

/// The person clears it while the lead works.
#[tokio::test]
async fn a_cleared_conversation_ends_the_program_and_can_be_read_again() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    it.has_a_turn(&run).await;
    it.prompts(&run).await;
    it.prints(&run, "first").await;
    run.does("echo mine > new").await;

    let cleared = it.clear().await.unwrap();

    assert_eq!(cleared.conversation, 1);
    assert!(it.seat().program().is_none());
    let [change] = &cleared.changes[..] else {
        panic!("one change: {cleared:?}");
    };
    assert_eq!(change.paths, ["new"]);
    assert_eq!(
        fs::read_to_string(change.files.join("new")).unwrap(),
        "mine\n"
    );
    assert!(!it.copy().join("new").exists());
    // It worked, but whoever clears that wants no more of it.
    assert_eq!(cleared.said, [""; 0]);
    let status = it.status().await;
    assert_eq!(status.cleared, [1]);
    let [end] = &status.ends[..] else {
        panic!("one has ended: {status:?}");
    };
    assert_eq!(
        (end.conversation, to_millis(end.ended_at)),
        (1, it.record().ended[&1])
    );
    assert_eq!(
        (status.state, status.lead),
        (Some(LeadState::Waiting), None)
    );

    // The next talk knows nothing of the last one.
    let (lead, next) = it.start_heard().await;
    assert_eq!(lead.conversation, 2);
    assert!(lead.changes.is_empty() && lead.said.is_empty(), "{lead:?}");
    assert_eq!(next.option("--resume"), None);
    assert_ne!(next.session(), run.session());
    it.prints(&next, "second").await;
    assert!(it.log(Some(1)).await.unwrap().contains("first"));
    for last in [None, Some(2)] {
        let log = it.log(last).await.unwrap();
        assert!(log.contains("second") && !log.contains("first"), "{log}");
    }
    assert_eq!(it.status().await.cleared, [1]);
    let error = it.log(Some(3)).await.unwrap_err();
    let unknown = "there is no conversation 3 with the lead of this project, only 1, 2";
    assert_eq!(error, unknown);
    let logs = it.app.nook.lead_conversation(&it.lead, 1);
    fs::remove_file(task_log::agent_stdout(&logs)).unwrap();
    let error = it.log(Some(1)).await.unwrap_err();
    let deleted = "there is no log of the conversation 1; ";
    assert!(error.starts_with(deleted), "{error}");
}

#[tokio::test]
async fn a_conversation_whose_program_has_ended_is_cleared_with_what_nobody_was_told() {
    let it = Talks::new();
    it.start_heard().await;
    it.program().stop("Why.");
    it.until_over().await;
    let cleared = it.clear().await.unwrap();
    assert_eq!(
        (cleared.conversation, &cleared.said[..]),
        (1, &["Why.".to_owned()][..])
    );
    let (lead, _run) = it.start().await;
    assert!(lead.said.is_empty(), "{:?}", lead.said);
}

#[tokio::test]
async fn nothing_is_cleared_or_read_that_is_not_there() {
    let it = Talks::new();
    let none = "nobody has talked with the lead of this project yet; `nook lead` does";
    assert_eq!(it.clear().await.unwrap_err(), none);
    assert_eq!(it.log(None).await.unwrap_err(), none);
    let other = LeadKey::Project(project("other"));
    let scheduler = &it.app.scheduler;
    let error = scheduler.clear_lead(other.clone()).await.unwrap_err();
    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error}");
    let read = scheduler.read_lead_log(other, None).await;
    assert!(matches!(read.err(), Some(Error::ProjectNotFound { .. })));

    it.start().await;
    it.clear().await.unwrap();
    let cleared = "the last conversation with the lead of this project was cleared; `nook lead` \
                   begins a new one";
    assert_eq!(it.clear().await.unwrap_err(), cleared);
    let shown = scheduler.show_lead(lead_of_app()).await.unwrap_err();
    assert_eq!(shown.to_string(), cleared);
    assert!(it.log(None).await.is_ok());
}

/// Else a second client that asked at the same time would clear what the person has just begun.
#[tokio::test]
async fn only_the_conversation_is_cleared_that_was_there_when_the_person_asked() {
    let it = Talks::new();
    it.start().await;
    it.clear().await.unwrap();
    it.start().await;
    it.program().stop("Why.");
    it.until_over().await;
    let step = it.app.scheduler.clear_step(&it.lead, None, Some(1));
    let error = step.err().unwrap().to_string();
    assert!(
        error.starts_with("somebody else has just cleared"),
        "{error}"
    );
    assert_eq!(it.record().talk.unwrap().number, 2);
    let step = it.app.scheduler.clear_step(&it.lead, None, Some(2));
    assert!(matches!(step, Ok(Step::Cleared(_))));
}

#[tokio::test]
async fn a_conversation_is_not_cleared_while_its_changes_cannot_be_kept() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    run.does("echo mine > new").await;
    let mode = |dir: &Path, mode| {
        fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
    };
    let dir = it.app.nook.lead_conversation(&it.lead, 1);
    mode(&dir, 0o500);
    if fs::write(dir.join("probe"), "").is_ok() {
        // This is the superuser, for whom that is no obstacle.
        return;
    }
    let error = it.clear().await.unwrap_err();
    mode(&dir, 0o700);

    assert!(
        error.starts_with("the conversation was not cleared: "),
        "{error}"
    );
    assert_eq!(fs::read_to_string(it.copy().join("new")).unwrap(), "mine\n");
    let record = it.record();
    assert_eq!(record.talk.unwrap().number, 1);
    // It is not cleared, so nothing says that it is.
    let why = "Nook ended the program of the lead, because somebody wanted to clear its \
               conversation.";
    assert_eq!(record.said[0], why);
    let cleared = it.clear().await.unwrap();
    let kept = cleared.changes[0].files.join("new");
    assert_eq!(fs::read_to_string(kept).unwrap(), "mine\n");
}

/// The change is kept without the clone, and the next talk is what needs that again.
#[tokio::test]
async fn a_conversation_is_cleared_also_if_the_clone_is_gone() {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    run.does("echo mine > new").await;
    let away = it.app.home.path().join("away");
    fs::rename(it.app.repo.path(), &away).unwrap();

    let cleared = it.clear().await.unwrap();

    assert_eq!(cleared.changes[0].paths, ["new"]);
    assert_eq!(cleared.said, [""; 0]);
    it.try_start().await.unwrap_err();
    fs::rename(&away, it.app.repo.path()).unwrap();
    let (lead, _run) = it.start().await;
    assert_eq!((lead.conversation, &lead.said[..]), (2, &[][..]));
    assert!(it.copy().join("nook.toml").exists());
    assert!(!it.copy().join("new").exists());
}

#[tokio::test]
async fn a_conversation_is_cleared_also_if_the_client_is_gone() {
    let it = Talks::new();
    it.start().await;
    {
        let mut clears = pin!(it.clear());
        tokio::select! {
            biased;
            _ = &mut clears => panic!("it waits for the program"),
            () = ready(()) => {}
        }
    }
    until("it is cleared", || it.record().talk.is_none()).await;
}

#[tokio::test]
async fn an_end_that_was_not_recorded_is_that_of_the_log_and_one_without_a_log_is_not_known() {
    let it = Talks::new();
    for _ in 0..2 {
        it.start_heard().await;
        it.clear().await.unwrap();
    }
    let mut record = it.record();
    record.ended.clear();
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    let log = |number| task_log::agent_stdout(&it.app.nook.lead_conversation(&it.lead, number));
    let at = from_millis(1_700_000_000_000);
    let file = fs::File::options().write(true).open(log(1)).unwrap();
    file.set_modified(at).unwrap();
    fs::remove_file(log(2)).unwrap();

    let status = it.status().await;

    assert_eq!(status.cleared, [1, 2]);
    let end = LeadEnd {
        conversation: 1,
        ended_at: at,
    };
    assert_eq!(status.ends, [end]);
}
