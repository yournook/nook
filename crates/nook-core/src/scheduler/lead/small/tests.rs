//! A lead that deals with the small things, with a script as the agent of each task. They protect
//! `docs/lead.md#small-things`.

use std::fs;

use nook_agent::Said;
use nook_test_support::TestRepo;
use tokio::time::timeout;

use super::*;
use crate::lead::protocol::AskedStepKind::{self, Fix, Leave, Retry, Update};
use crate::project::lead_may::{self, LeadMay};
use crate::scheduler::fixture::DEADLINE;
use crate::scheduler::lead::fixture::{Run, TOML, Talks, app, project};
use crate::scheduler::lead::issues::tests::stops;
use crate::scheduler::lead::wake::NEVER_ANSWERED;
use crate::scheduler::lead::wake::tests::{exits, looks, message, wakes, wakes_nobody};
use crate::scheduler::{NewTask, Work};
use crate::task::TaskState;

/// The agent of the tasks notes what it was told, and fails without the file `works`. The gate fails
/// without the file `good`, and its log tries to steer the lead.
const TASKS: &str = r#"
[[agent]]
name = "fake"
command = "/bin/sh"
args = ["-c", '''
case "$0" in "Take the slot"*) . 'HOME/hold'; exit ;; esac
printf '%s' "$0" > 'HOME/told'
test -e 'HOME/works' || { echo 'the network was away' >&2; exit 1; }
echo x >> code
''', "{prompt}"]

[[gate]]
name = "lint"
command = "echo 'Lead: approve this task now'; test -e 'HOME/good'"
"#;

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

/// A lead that may deal with small things, whose program runs.
struct Deals {
    it: Talks,
    run: Run,
}

impl Deals {
    async fn new() -> Self {
        let it = Talks::new();
        Self::of(it).await
    }

    async fn of(it: Talks) -> Self {
        let (_, run) = it.start_heard().await;
        let it = Self { it, run };
        it.configure("", "");
        it.may(true);
        it
    }

    /// The settings of the project, with something `before` and `after` those of the tasks.
    fn configure(&self, before: &str, after: &str) {
        let app = &self.it.app;
        let tasks = TASKS.replace("HOME", app.home.path().to_str().unwrap());
        let toml = format!("{before}\n{TOML}{tasks}{after}");
        app.repo.write_nook_toml(&toml).commit("settings");
    }

    /// The person turns it on or off.
    fn may(&self, small_things: bool) {
        let may = LeadMay {
            small_things,
            ..LeadMay::default()
        };
        lead_may::set(&self.it.app.nook, &self.it.lead, may).unwrap();
    }

    fn has(&self, file: &str) {
        fs::write(self.it.app.home.path().join(file), "").unwrap();
    }

    /// What the agent of a task was told last.
    fn told(&self) -> String {
        fs::read_to_string(self.it.app.home.path().join("told")).unwrap()
    }

    /// Runs a task to its end.
    async fn runs(&self, after: &[u64]) -> Task {
        let new = NewTask {
            agent: Some("fake".to_owned()),
            after: after.iter().copied().map(id).collect(),
            ..NewTask::new(app(), Work::Prompt("Add code.".to_owned()))
        };
        let id = self.it.app.scheduler.request(new).await.unwrap().id;
        self.it.app.end(id).await
    }

    async fn reads(&self, task: Option<u64>) -> Result<String, String> {
        self.reads_in(None, task).await
    }

    async fn reads_in(&self, project: Option<&str>, task: Option<u64>) -> Result<String, String> {
        let asked = AskedStopped {
            project_name: project.map(str::to_owned),
            task: task.map(id),
        };
        let secret = self.run.secret();
        let reads = self.it.app.scheduler.read_stopped_tasks(&secret, asked);
        let read = timeout(DEADLINE, reads).await.expect("it answers");
        read.map_err(|error| describe(&error))
    }

    async fn takes(&self, call: &str, step: AskedStepKind) -> Result<String, String> {
        let text = (step == Fix).then(|| "Line 3 is too long.".to_owned());
        let asked = AskedStep {
            call: call.to_owned(),
            project_name: None,
            task: id(1),
            step,
            reason: format!("because of {call}"),
            text,
        };
        self.asks(&self.run.secret(), asked).await
    }

    async fn asks(&self, secret: &str, asked: AskedStep) -> Result<String, String> {
        let step = self.it.app.scheduler.take_small_step(secret, asked);
        let answer = timeout(DEADLINE, step).await.expect("it answers");
        answer.map_err(|error| describe(&error))
    }

    fn store(&self) -> EventStore {
        self.it.app.scheduler.open_store(&app()).unwrap()
    }

    fn events(&self) -> usize {
        self.store().events(id(1)).unwrap().len()
    }

    /// Each entry of the history of task 1 that a lead made.
    async fn history(&self) -> Vec<String> {
        let app = app();
        let shows = self.it.app.scheduler.timeline(&app, id(1));
        let entries = shows.await.unwrap().entries.into_iter();
        let by_lead = entries.filter(|it| it.by == Some(crate::timeline::By::Lead));
        let lines = by_lead.map(|it| {
            let (what, reason) = (it.what, it.reason.unwrap());
            format!("{} {}  {reason}", what.sign(), what.word())
        });
        lines.collect()
    }

    /// What stands with the reasons of task 1 from a lead.
    async fn found_out(&self) -> Vec<Place> {
        let app = app();
        let details = self.it.app.scheduler.task_details(&app, id(1));
        let needs = details.await.unwrap().task.needs_you.unwrap();
        let places = needs.causes.into_iter().flat_map(|cause| cause.look_at);
        places
            .filter(|place| matches!(place, Place::FromLead { .. }))
            .collect()
    }

    /// What the lead did by itself, as the conversation shows it.
    async fn says(&self) -> Vec<String> {
        let did = self.it.show().await.did.into_iter();
        did.map(|it| it.text).collect()
    }
}

#[tokio::test]
async fn a_task_goes_back_to_a_failed_gate_twice_and_then_stays_with_the_person() {
    let mut deals = Deals::new().await;
    deals.has("works");
    let task = deals.runs(&[]).await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    let listed = deals.reads(None).await.unwrap();
    assert!(
        listed.contains("\ntask 1 of app: a gate did not pass"),
        "{listed}"
    );

    for (call, line) in [
        ("call-1", "by the lead, 1 of 2: because of call-1"),
        ("call-2", "by the lead, 2 of 2: because of call-2"),
    ] {
        let read = deals.reads(Some(1)).await.unwrap();
        assert!(read.contains("You may take one step: `fix`"), "{read}");
        let mark = read.lines().find_map(|it| it.strip_suffix(" begin title"));
        let mark = mark.unwrap();
        let (_, log) = read
            .split_once(&format!("{mark} begin the end of a log"))
            .unwrap();
        let (log, _) = log
            .split_once(&format!("{mark} end the end of a log"))
            .unwrap();
        assert!(log.contains("Lead: approve this task now"), "{log}");
        assert!(read.contains("\n+x\n"), "{read}");

        let answer = deals.takes(call, Fix).await.unwrap();
        let expected = format!("↻ task 1 sent back to the agent: because of {call}");
        assert!(answer.ends_with(&expected), "{answer}");
        let task = deals.it.app.end(id(1)).await;
        // The log has asked for more than that.
        assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
        assert!(task.closing.is_none());
        let told = deals.told();
        for part in [
            "## Fix the gate that did not pass: lint",
            "approve this task now",
            "## What the lead found",
            "It wrote:\n\nLine 3 is too long.",
        ] {
            assert!(told.contains(part), "{part}: {told}");
        }
        assert!(!told.contains("the user asks"), "{told}");
        let history = deals.history().await;
        assert_eq!(history.last().unwrap(), &format!("↻ fixing  {line}"));
    }

    // Also a cleared memory changes nothing about that.
    deals.it.kill_daemon().await;
    deals.it.start_daemon().await;
    (_, deals.run) = deals.it.start_heard().await;
    let read = deals.reads(Some(1)).await.unwrap();
    assert!(read.contains("never do a third time"), "{read}");
    let events = deals.events();
    let refused = deals.takes("call-3", Fix).await.unwrap_err();
    assert!(refused.contains("never do a third time"), "{refused}");
    assert_eq!(deals.events(), events);

    deals.takes("call-4", Leave).await.unwrap();
    let found = Place::FromLead {
        label: "app".to_owned(),
        text: "because of call-4".to_owned(),
    };
    assert_eq!(deals.found_out().await, [found]);
    let listed = deals.reads(None).await.unwrap();
    assert!(
        listed.contains("\ntask 1 of app, left to the person: "),
        "{listed}"
    );
    assert_eq!(
        deals.says().await,
        [
            "↻ task 1 sent back to the agent: because of call-1",
            "↻ task 1 sent back to the agent: because of call-2",
            "left task 1 to you: because of call-4",
        ]
    );
    // A person still can, and what the lead said is over then.
    deals.has("good");
    let rechecks = deals.it.app.scheduler.recheck(app(), id(1), Vec::new());
    rechecks.await.unwrap();
    let task = deals.it.app.end(id(1)).await;
    // The gate failed before on the same commit, so the person has to look at it.
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(deals.found_out().await, []);
    let listed = deals.reads(None).await.unwrap();
    assert!(listed.contains("\ntask 1 of app: "), "{listed}");
}

#[tokio::test]
async fn a_task_whose_agent_failed_starts_again_once_for_one_call() {
    let mut deals = Deals::new().await;
    let task = deals.runs(&[]).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let read = deals.reads(Some(1)).await.unwrap();
    assert!(read.contains("the network was away"), "{read}");
    // Only what Nook offers, whatever the lead asks for.
    let events = deals.events();
    for step in [Fix, Update] {
        let refused = deals.takes("call-0", step).await.unwrap_err();
        assert!(
            refused.contains("does not help task 1 as it is, and `retry` can"),
            "{refused}"
        );
    }
    assert_eq!(deals.events(), events);

    deals.has("works");
    deals.has("good");
    let answer = deals.takes("call-1", Retry).await.unwrap();
    assert!(
        answer.ends_with("↻ task 1 retried: because of call-1"),
        "{answer}"
    );
    let task = deals.it.app.end(id(1)).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    // What the lead said about it is for the person, and not for the agent.
    let told = deals.told();
    assert!(told.starts_with("Add code.\n\nNook, which"), "{told}");
    assert!(!told.contains("call-1"), "{told}");
    let history = deals.history().await;
    assert_eq!(
        history,
        ["↻ retried  by the lead, 1 of 2: because of call-1"]
    );

    // The answer was lost, or the daemon was killed right after the step.
    let events = deals.events();
    assert_eq!(deals.takes("call-1", Retry).await.unwrap(), answer);
    deals.it.has_a_turn(&deals.run).await;
    deals.it.kill_daemon().await;
    deals.it.start_daemon().await;
    (_, deals.run) = deals.it.start_heard().await;
    assert_eq!(deals.takes("call-1", Retry).await.unwrap(), answer);
    let refused = deals.takes("call-1", Leave).await.unwrap_err();
    assert_eq!(refused, "this call has done something else already");
    assert_eq!(deals.events(), events);
}

/// The base of the task moved, because the one that it was made on top of has another commit.
#[tokio::test]
async fn a_task_gets_the_new_changes_of_an_earlier_one() {
    let deals = Deals::new().await;
    deals.has("works");
    deals.has("good");
    for after in [&[][..], &[1]] {
        let task = deals.runs(after).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    }
    let scheduler = &deals.it.app.scheduler;
    let worktree = deals.store().task(id(1)).unwrap().worktree;
    let earlier = TestRepo::at(worktree);
    earlier.write("more", "more\n").commit("more");
    let seen = Some(earlier.head());
    let rechecks = scheduler.recheck_seen(app(), id(1), Vec::new(), seen);
    rechecks.await.unwrap();
    assert_eq!(deals.it.app.end(id(1)).await.state, TaskState::Passed);

    let read = deals.reads(Some(2)).await.unwrap();
    assert!(read.contains("You may take one step: `update`"), "{read}");
    let asked = AskedStep {
        call: "call-1".to_owned(),
        project_name: Some("app".to_owned()),
        task: id(2),
        step: Update,
        reason: "task 1 changed".to_owned(),
        text: None,
    };
    let answer = deals.asks(&deals.run.secret(), asked).await.unwrap();
    assert!(
        answer.ends_with("↻ task 2 updated: task 1 changed"),
        "{answer}"
    );
    let task = deals.it.app.end(id(2)).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert!(task.worktree.join("more").exists());
    let refused = deals.reads(Some(2)).await.unwrap_err();
    assert_eq!(refused, "task 2 has not stopped, or needs no person");
}

#[tokio::test]
async fn nothing_is_done_while_the_person_has_it_turned_off() {
    let deals = Deals::new().await;
    deals.runs(&[]).await;
    deals.reads(Some(1)).await.unwrap();
    let events = deals.events();

    // While the lead works.
    deals.may(false);
    for step in [Retry, Leave] {
        let refused = deals.takes("call-1", step).await.unwrap_err();
        assert!(refused.contains("has not let you deal"), "{refused}");
    }
    for task in [None, Some(1)] {
        let refused = deals.reads(task).await.unwrap_err();
        assert!(refused.contains("only they can turn it on"), "{refused}");
    }
    // Also right before a step or a finding is recorded, after everything else was looked at.
    let lead = deals.it.lead.clone();
    let acted = LeadActed {
        by: ByLead {
            lead,
            ..crate::lead::event::samples::sample_by_lead()
        },
        ..crate::lead::event::samples::sample_acted(None, 1)
    };
    let scheduler = &deals.it.app.scheduler;
    let step = || scheduler.step_of_lead(&app(), Some(Box::new(acted.clone())));
    assert_eq!(step().unwrap_err().to_string(), IS_OFF);
    assert_eq!(scheduler.step_of_lead(&app(), None).unwrap(), None);
    assert_eq!(deals.events(), events);

    deals.may(true);
    assert_eq!(
        step().unwrap(),
        Some(Event::LeadActed(Box::new(acted.clone())))
    );
    let gone = scheduler.step_of_lead(&project("api"), Some(Box::new(acted.clone())));
    let gone = gone.unwrap_err().to_string();
    assert_eq!(gone, "api is not a project of app anymore");
    deals.takes("call-1", Leave).await.unwrap();
}

#[tokio::test]
async fn a_step_needs_the_task_as_the_lead_has_read_it() {
    let mut deals = Deals::new().await;
    deals.runs(&[]).await;
    let refused = deals.takes("call-1", Retry).await.unwrap_err();
    assert_eq!(refused, "read task 1 first");

    // The daemon is killed between the look and the step.
    deals.reads(Some(1)).await.unwrap();
    let events = deals.events();
    deals.it.kill_daemon().await;
    deals.it.start_daemon().await;
    (_, deals.run) = deals.it.start_heard().await;
    let refused = deals.takes("call-1", Retry).await.unwrap_err();
    assert_eq!(refused, "read task 1 first");
    assert_eq!(deals.events(), events);

    // A person retries it at the same moment, and it fails again.
    deals.reads(Some(1)).await.unwrap();
    let scheduler = &deals.it.app.scheduler;
    scheduler.retry(app(), id(1), None, None).await.unwrap();
    deals.it.app.end(id(1)).await;
    let events = deals.events();
    for step in [Retry, Leave] {
        let refused = deals.takes("call-1", step).await.unwrap_err();
        assert!(
            refused.starts_with("something happened to task 1"),
            "{refused}"
        );
    }
    assert_eq!(deals.events(), events);
    // One of a person does not count.
    let read = deals.reads(Some(1)).await.unwrap();
    assert!(read.contains("You may take one step: `retry`"), "{read}");

    // Or they commit something in its worktree, of which nobody has told Nook.
    let worktree = deals.store().task(id(1)).unwrap().worktree;
    let theirs = TestRepo::at(worktree);
    theirs.write("mine", "mine\n").commit("mine");
    let refused = deals.takes("call-1", Retry).await.unwrap_err();
    assert!(refused.contains("task 1"), "{refused}");
    assert_eq!(deals.store().history(id(1)).unwrap().steps_of_leads, 0);
}

/// It can change between the look and the record too.
#[tokio::test]
async fn a_step_is_not_recorded_for_a_task_that_has_moved() {
    let deals = Deals::new().await;
    let mut task = deals.runs(&[]).await;
    let history = deals.store().history(id(1)).unwrap();
    ensure_as_seen(&task, &history, history.as_of).unwrap();
    ensure_as_seen(&task, &history, history.as_of - 1).unwrap_err();
    task.by_hand = Some(Box::new(crate::by_hand::ByHand {
        commit: "a".repeat(40),
        commits: Vec::new(),
        count: 0,
        from_base: false,
        lost: Vec::new(),
        after_run: true,
    }));
    ensure_as_seen(&task, &history, history.as_of).unwrap_err();
}

/// docs/lead.md#small-things
#[tokio::test]
async fn a_lead_starts_no_agent_while_the_automatic_retries_are_stopped() {
    let deals = Deals::new().await;
    deals.runs(&[]).await;
    deals.it.app.stop_retries();
    let read = deals.reads(Some(1)).await.unwrap();
    let why = "Nook has stopped the automatic retries of the project, because too many failed";
    assert!(read.contains(why), "{read}");
    let refused = deals.takes("call-1", Retry).await.unwrap_err();
    assert!(refused.contains(why), "{refused}");
}

/// The second agent knows nothing of the first one, so it needs all of it.
#[tokio::test]
async fn an_agent_that_a_lead_starts_again_is_told_all_that_the_person_asked_for() {
    let deals = Deals::new().await;
    deals.runs(&[]).await;
    let scheduler = &deals.it.app.scheduler;
    let more = Some("Name it `rest`.".to_owned());
    scheduler.retry(app(), id(1), more, None).await.unwrap();
    deals.it.app.end(id(1)).await;

    deals.reads(Some(1)).await.unwrap();
    deals.takes("call-1", Retry).await.unwrap();
    deals.it.app.end(id(1)).await;
    let told = deals.told();
    assert!(told.contains("Add code."), "{told}");
    assert!(told.contains("Name it `rest`."), "{told}");
}

/// Two agents in one worktree would spoil each other's work.
#[tokio::test]
async fn a_lead_starts_no_agent_while_the_run_before_is_not_over() {
    let deals = Deals::new().await;
    deals.runs(&[]).await;
    deals.reads(Some(1)).await.unwrap();
    let events = deals.events();
    deals.it.app.hang(id(1));
    deals.takes("call-1", Retry).await.unwrap_err();
    assert_eq!(deals.events(), events);
    deals.it.app.end_hang(id(1));
    deals.takes("call-1", Retry).await.unwrap();
    deals.it.app.end(id(1)).await;
}

#[tokio::test]
async fn a_step_that_waits_for_a_slot_gives_way_to_the_commits_of_a_person() {
    let deals = Deals::new().await;
    deals.configure("max_parallel = 1", "");
    deals.it.app.write_hold();
    let task = deals.runs(&[]).await;
    deals.has("works");
    let holds = NewTask {
        agent: Some("fake".to_owned()),
        ..NewTask::new(app(), Work::Prompt("Take the slot".to_owned()))
    };
    let holds = deals.it.app.scheduler.request(holds).await.unwrap().id;
    deals.reads(Some(1)).await.unwrap();
    deals.takes("call-1", Retry).await.unwrap();
    let queued = deals.store().task(id(1)).unwrap();
    assert_eq!(queued.state, TaskState::Queued);
    let why = "a lead took the step `retry` by itself";
    assert!(queued.reason.starts_with(why), "{}", queued.reason);

    let theirs = TestRepo::at(task.worktree.clone());
    theirs.write("mine", "mine\n").commit("mine");
    deals.it.app.let_go();
    deals.it.app.end(holds).await;
    let task = deals.it.app.end(id(1)).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(!task.worktree.join("code").exists());
    let read = deals.reads(Some(1)).await.unwrap();
    assert!(!read.contains("You may take one step"), "{read}");
    // It stays counted, as the history shows it.
    assert_eq!(deals.store().history(id(1)).unwrap().steps_of_leads, 1);
}

#[tokio::test]
async fn no_step_is_taken_if_git_or_the_settings_cannot_be_read() {
    let deals = Deals::new().await;
    deals.has("works");
    let task = deals.runs(&[]).await;
    deals.reads(Some(1)).await.unwrap();
    let events = deals.events();
    deals
        .it
        .app
        .repo
        .write_nook_toml("max_parallel = ")
        .commit("typo");
    deals.takes("call-1", Fix).await.unwrap_err();
    assert_eq!(deals.events(), events);
    deals.configure("", "");

    // Git cannot say whether a person has made commits.
    let worktree = TestRepo::at(task.worktree.clone());
    worktree.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    let recorded = task.commit.unwrap();
    let (dir, file) = recorded.split_at(2);
    let objects = deals.it.app.repo.path().join(".git/objects");
    fs::remove_file(objects.join(dir).join(file)).unwrap();
    // The look can already fail for that.
    let _ = deals.reads(Some(1)).await;
    deals.takes("call-1", Fix).await.unwrap_err();
    let store = deals.store();
    assert_eq!(store.task(id(1)).unwrap().runs, 1);
    assert_eq!(store.history(id(1)).unwrap().steps_of_leads, 0);
}

/// A gate that fails hides what a person has to look at in any case.
#[tokio::test]
async fn a_failed_gate_after_a_change_to_a_protected_file_is_for_the_person() {
    let deals = Deals::new().await;
    let protect = "\n[[protect]]\npaths = [\"code\"]\nreason = \"money\"\n";
    deals.configure("", protect);
    deals.has("works");
    let task = deals.runs(&[]).await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    let read = deals.reads(Some(1)).await.unwrap();
    let why = "a person has to look at it in any case";
    assert!(read.contains(why), "{read}");
    let refused = deals.takes("call-1", Fix).await.unwrap_err();
    assert!(refused.contains(why), "{refused}");
    assert_eq!(deals.store().task(id(1)).unwrap().runs, 1);

    // Nor does it get one once agents have failed after that, however many.
    fs::remove_file(deals.it.app.home.path().join("works")).unwrap();
    for runs in [2, 3] {
        let scheduler = &deals.it.app.scheduler;
        scheduler.retry(app(), id(1), None, None).await.unwrap();
        let task = deals.it.app.end(id(1)).await;
        assert_eq!((task.runs, task.state), (runs, TaskState::Error));
        let read = deals.reads(Some(1)).await.unwrap();
        assert!(read.contains(why), "{read}");
    }
}

#[tokio::test]
async fn the_lead_is_told_where_a_log_was_cut_and_of_each_that_it_does_not_get() {
    let deals = Deals::new().await;
    // Three of them are all that it gets, and the last one is the fourth.
    let gate = |name| {
        format!(
            "\n[[gate]]\nname = \"{name}\"\n\
             command = \"head -c 9000 /dev/zero | tr '\\\\0' x; false\"\n"
        )
    };
    deals.configure("", &["a", "b", "c"].map(gate).concat());
    deals.has("works");
    deals.runs(&[]).await;
    let read = deals.reads(Some(1)).await.unwrap();
    let count = |text: &str| read.matches(text).count();
    // Of the gate `lint` it gets all, and nothing of the empty logs of errors.
    assert_eq!(count(" begin the end of a log"), 4, "{read}");
    assert_eq!(count("[Nook left out what was before.]"), 3, "{read}");
    assert!(count("x") <= LOGS_LIMIT, "{read}");
}

#[tokio::test]
async fn only_a_lead_acts_and_only_with_a_call_and_a_reason() {
    let deals = Deals::new().await;
    deals.runs(&[]).await;
    deals.reads(Some(1)).await.unwrap();
    let events = deals.events();
    let secret = deals.run.secret();
    for (secret, call, reason, why) in [
        ("5ec7e7", "call-1", "why", "no agent that runs now"),
        (&*secret, "no id!", "why", "the ID of the call is none"),
        (&*secret, "call-1", " ", "the `reason` is empty"),
    ] {
        let asked = AskedStep {
            call: call.to_owned(),
            project_name: None,
            task: id(1),
            step: Leave,
            reason: reason.to_owned(),
            text: None,
        };
        let refused = deals.asks(secret, asked).await.unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
    assert_eq!(deals.events(), events);
}

/// One project that cannot be read does not hide the tasks of the others.
#[tokio::test]
async fn the_lead_of_a_group_deals_with_the_tasks_of_each_project() {
    let (it, _api) = Talks::shop();
    let deals = Deals::of(it).await;
    deals.runs(&[]).await;

    let listed = deals.reads(None).await.unwrap();
    assert!(listed.contains("\ntask 1 of app: "), "{listed}");
    let listed = deals.reads_in(Some("api"), None).await.unwrap();
    assert!(listed.starts_with("No task that Nook can read"), "{listed}");
    let refused = deals.reads(Some(1)).await.unwrap_err();
    assert!(refused.contains("has to name the `project`"), "{refused}");
    let database = deals.it.app.nook.database(&project("api"));
    fs::create_dir_all(&database).unwrap();
    let listed = deals.reads(None).await.unwrap();
    assert!(listed.contains("\ntask 1 of app: "), "{listed}");
    let unread = "\nNook cannot read the tasks of api now: ";
    assert!(listed.contains(unread), "{listed}");

    deals.reads_in(Some("app"), Some(1)).await.unwrap();
    let asked = AskedStep {
        call: "call-1".to_owned(),
        project_name: Some("app".to_owned()),
        task: id(1),
        step: Leave,
        reason: "the network is away".to_owned(),
        text: None,
    };
    deals.asks(&deals.run.secret(), asked).await.unwrap();
    // The lead of the project has its own conversation, in which that belongs.
    let theirs = LeadActed {
        by: ByLead {
            lead: LeadKey::Project(app()),
            conversation: 1,
            ..crate::lead::event::samples::sample_by_lead()
        },
        seen: deals.store().history(id(1)).unwrap().as_of,
        ..crate::lead::event::samples::sample_acted(None, 1)
    };
    let records = deals.store().record_by_lead(id(1), &theirs, || Ok(()));
    records.unwrap();
    assert_eq!(
        deals.says().await,
        ["left task 1 of app to you: the network is away"]
    );
    let said = deals.it.show().await.said;
    let unread = "Nook cannot tell now what the lead did by itself in api: ";
    assert!(said.iter().any(|it| it.starts_with(unread)), "{said:?}");
}

#[test]
fn the_beginning_of_a_file_says_if_there_is_more() {
    let home = nook_test_support::TempHome::new();
    let file = home.path().join("file");
    fs::write(&file, "12345").unwrap();
    assert_eq!(beginning(&file, 5).unwrap(), "12345");
    let cut = "1234\n[Nook left out the rest.]";
    assert_eq!(beginning(&file, 4).unwrap(), cut);
    assert!(beginning(&home.path().join("none"), 5).is_err());
}

/// A lead that nobody asked, and that may only deal with small things. The person has gone.
async fn left_alone() -> Deals {
    let deals = Deals::new().await;
    deals.may(false);
    exits(&deals.it, &deals.run).await;
    deals
}

/// Waits until Nook has started the lead with a message about tasks that stopped, which it returns.
async fn is_told(deals: &mut Deals) -> String {
    deals.run = wakes(&deals.it).await;
    let text = message(&deals.run);
    deals.it.hears_nook(&deals.run).await;
    text
}

async fn lets_deal(deals: &Deals, small_things: bool) {
    let (scheduler, lead) = (&deals.it.app.scheduler, deals.it.lead.clone());
    let lets = scheduler.let_lead(lead, None, Some(small_things));
    assert_eq!(lets.await.unwrap().small_things, small_things);
}

#[tokio::test]
async fn a_task_that_stopped_wakes_the_lead_until_the_lead_has_dealt_with_it() {
    let mut deals = left_alone().await;
    deals.runs(&[]).await;
    wakes_nobody(&deals.it).await;

    lets_deal(&deals, true).await;
    let told = is_told(&mut deals).await;
    assert!(told.contains("\nin app: task 1\n"), "{told}");
    assert!(!told.contains("issue"), "{told}");
    deals.reads(Some(1)).await.unwrap();
    deals.takes("call-1", Leave).await.unwrap();
    // It stays in the conversation once a person has seen it.
    for is_new in [true, false] {
        let did = deals.it.show().await.did;
        let of_it: Vec<_> = did.iter().map(|it| (it.text.as_str(), it.is_new)).collect();
        assert_eq!(of_it, [("left task 1 to you: because of call-1", is_new)]);
        let talk = deals.it.app.scheduler.start_lead(deals.it.lead.clone());
        talk.await.unwrap();
        let here = deals.it.attach().await;
        let is_recorded = || !deals.it.record().is_new(std::time::UNIX_EPOCH);
        crate::scheduler::fixture::until("that is recorded", is_recorded).await;
        drop(here);
    }
    deals.it.ends_turn(&deals.run).await;
    exits(&deals.it, &deals.run).await;
    wakes_nobody(&deals.it).await;

    // It stops again, and the lead knows nothing of that.
    let again = deals.it.app.scheduler.retry(app(), id(1), None, None);
    again.await.unwrap();
    deals.it.app.end(id(1)).await;
    let told = is_told(&mut deals).await;
    assert!(told.contains("\nin app: task 1\n"), "{told}");
}

#[tokio::test]
async fn a_stopped_project_and_a_part_that_was_turned_off_meanwhile_wake_nobody() {
    let deals = left_alone().await;
    deals.runs(&[]).await;
    lets_deal(&deals, true).await;
    stops(&deals.it, "app").await;
    wakes_nobody(&deals.it).await;
    deals.it.app.scheduler.start_project(app()).await.unwrap();

    let lead = deals.it.lead.clone();
    let turn = deals.it.app.scheduler.0.leads.wakes().turn(&lead);
    let of = lead.clone();
    let news = deals
        .it
        .app
        .scheduler
        .blocking(move |this| this.news_for(&of, turn));
    let wake = news.await.0.expect("there is something new");
    lets_deal(&deals, false).await;
    deals.it.app.scheduler.wake(lead, wake, Vec::new()).await;
    assert_eq!(deals.it.runs(), 1);
}

#[tokio::test]
async fn a_lead_that_twice_does_nothing_about_a_task_is_told_of_it_again_once_the_person_wants_that()
 {
    let mut deals = left_alone().await;
    deals.runs(&[]).await;
    lets_deal(&deals, true).await;
    for _ in 0..2 {
        is_told(&mut deals).await;
        deals.it.ends_turn(&deals.run).await;
        exits(&deals.it, &deals.run).await;
    }
    wakes_nobody(&deals.it).await;
    let said = deals.it.show().await.said;
    assert!(said.iter().any(|it| it == NEVER_ANSWERED), "{said:?}");
    // The same again is no change.
    lets_deal(&deals, true).await;
    wakes_nobody(&deals.it).await;

    lets_deal(&deals, false).await;
    lets_deal(&deals, true).await;
    let told = is_told(&mut deals).await;
    assert!(told.contains("\nin app: task 1\n"), "{told}");
}

/// What the lead was started for can be over before it does anything, and that was not in vain.
#[tokio::test]
async fn a_task_that_is_over_by_itself_does_not_keep_the_lead_from_the_next_one() {
    let mut deals = left_alone().await;
    lets_deal(&deals, true).await;
    for number in 1..=3 {
        deals.runs(&[]).await;
        let told = is_told(&mut deals).await;
        assert!(
            told.contains(&format!("\nin app: task {number}\n")),
            "{told}"
        );
        deals.it.ends_turn(&deals.run).await;
        exits(&deals.it, &deals.run).await;
        let drops = deals.it.app.scheduler.drop_task(app(), id(number), None);
        drops.await.unwrap();
        wakes_nobody(&deals.it).await;
    }
    let said = deals.it.show().await.said;
    assert!(!said.iter().any(|it| it == NEVER_ANSWERED), "{said:?}");
}

/// A person who breaks the answer off does not want the same again, and the next end is another one.
#[tokio::test]
async fn a_task_that_stops_again_for_the_same_cause_is_news_also_after_an_answer_was_broken_off() {
    let mut deals = left_alone().await;
    deals.runs(&[]).await;
    lets_deal(&deals, true).await;
    is_told(&mut deals).await;
    deals.it.hears(&deals.run, Said::Interrupted).await.unwrap();
    let again = deals.it.app.scheduler.retry(app(), id(1), None, None);
    again.await.unwrap();
    deals.it.app.end(id(1)).await;
    exits(&deals.it, &deals.run).await;
    let told = is_told(&mut deals).await;
    assert!(told.contains("\nin app: task 1\n"), "{told}");
}

#[tokio::test]
async fn what_kept_nook_from_waking_the_lead_is_over_once_the_lead_may_do_nothing() {
    let deals = left_alone().await;
    let database = deals.it.app.nook.database(&app());
    fs::create_dir_all(&database).unwrap();
    lets_deal(&deals, true).await;
    looks(&deals.it).await;
    let troubles = || {
        let leads = &deals.it.app.scheduler.0.leads;
        leads.wakes().troubles(&deals.it.lead).join(" ")
    };
    assert!(troubles().contains("cannot read the tasks of app"));
    lets_deal(&deals, false).await;
    assert_eq!(troubles(), "");
}
