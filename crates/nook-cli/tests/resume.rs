//! Tests of `nook task resume`, with a fake Claude Code that remembers a conversation by its ID.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{LONG, StopDaemon, bash, project, task_id};
use nook_client::Attempt;
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::status::IfResumed;
use nook_core::store::EventStore;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, run_until_stopped, stderr_of, stdout_of, wait_until,
    wait_until_exists,
};
use serde_json::Value;

/// What Claude Code wrote at a limit into the file of its conversation.
const LIMIT: &str = include_str!("../../nook-core/tests/fixtures/claude-limit.jsonl");

/// The registered project `app` with one slot. Its gate `test` fails as long as there is a file
/// `bad` in the worktree. The agent `plain` is the same program without its kind.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let program = format!(
            "command = \"{}\"\nargs = [\"--print\", \"--\", \"{{prompt}}\"]\n\
             interactive_args = [\"--\", \"{{prompt}}\"]\n",
            agent.path().display()
        );
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n\
             [[agent]]\nname = \"fake\"\nkind = \"claude-code\"\nprompt = \"/skill {{task}}\"\n\
             {program}\
             [[agent]]\nname = \"plain\"\n{program}\
             [[gate]]\nname = \"test\"\ncommand = \"test ! -e bad\"\n\
             [worktree]\nsetup = \"echo run >> '{}'\"\n",
            home.path().join("setups").display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    /// Runs `nook` with `args`, which must exit with `code`, and returns what it printed.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> String {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let printed = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    }

    /// What the daemon says that a resume of task 1 without a text does.
    fn if_resumed(&self) -> Option<IfResumed> {
        let nook = NookDir::new(self.home.nook_dir());
        let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(nook) else {
            panic!("the daemon should answer");
        };
        let details = connection.task_details(project(), task_id(1));
        details.expect("the daemon should answer").if_resumed
    }

    fn wait_for_state(&self, id: u64, state: &str) -> Value {
        wait_until(LONG, || {
            let details = self.details(id);
            let is_there = details["state"] == state;
            if is_there { Ok(details) } else { Err(details) }
        })
    }

    /// Runs task 1, whose agent makes a change that its gate does not let pass.
    fn run_one_that_fails(&self) {
        self.agent.will_call(&[bash("echo x >> bad")]);
        self.nook(&["run", "The word is quince.", "--wait"], 4);
    }

    /// The IDs of the conversations of the runs of task 1.
    fn sessions(&self) -> Vec<String> {
        let details = self.details(1);
        let runs = details["agent_runs"].as_array().expect("it is an array");
        let session = |run: &Value| run["session"].as_str().map(str::to_owned);
        { runs.iter().map(session) }
            .collect::<Option<_>>()
            .expect("each run has an ID")
    }

    /// The file in which the agent keeps the last conversation of task 1.
    fn record(&self) -> PathBuf {
        let events = self
            .store()
            .events(task_id(1))
            .expect("the events are read");
        let mut events = events.into_iter().rev();
        let record = events.find_map(|recorded| match recorded.event {
            Event::SessionReported(reported) => reported.transcript,
            _ => None,
        });
        record.expect("the agent named a file")
    }

    fn store(&self) -> EventStore {
        let nook = NookDir::new(self.home.nook_dir());
        EventStore::open(&nook, &project()).expect("the store should open")
    }

    /// Runs a task that keeps the only slot, and returns the file that ends it.
    fn take_the_slot(&self) -> PathBuf {
        let [taken, go] = ["taken", "go"].map(|name| self.home.path().join(name));
        let gate = wait_until_exists(&format!("'{}'", go.display()));
        let waits = format!("touch '{}'; {gate}; echo x > added", taken.display());
        self.agent.will_call(&[bash(&waits)]);
        self.nook(&["run", "wait"], 0);
        wait_until(LONG, || taken.exists().then_some(()).ok_or("not there"));
        go
    }
}

#[test]
fn a_resumed_agent_remembers_the_conversation_and_a_retried_one_does_not() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let first = fixture.agent.remembered();
    assert_eq!(first.len(), 1);
    assert!(first[0].starts_with("/skill The word is quince."));
    assert_eq!(fixture.details(1)["cannot_resume"], Value::Null);
    let status = fixture.nook(&["status", "1"], 0);
    assert!(status.contains("\n  resume    yes\n"), "{status}");

    // What the hook refuses shows that the agent gets the settings of Nook again.
    fixture
        .agent
        .will_call(&[bash("git push"), bash("echo y >> bad")]);
    let printed = fixture.nook(&["task", "resume", "1", "Which word?"], 0);

    assert_eq!(printed, "resuming task 1\n");
    fixture.wait_for_state(1, "failed");
    let resumed = fixture.agent.remembered();
    assert_eq!(resumed[..1], first[..]);
    assert_eq!(resumed.len(), 2);
    let said = &resumed[1];
    assert!(said.starts_with("You go on with task 1, "), "{said}");
    assert!(said.contains("\n## Where the task stands\n\nfailed: checks failed: \"test\""));
    assert!(said.contains("\n## Gates that did not pass\n\n"), "{said}");
    assert!(said.contains("check-1"), "{said}");
    assert!(said.contains("Which word?"), "{said}");
    assert!(
        !said.contains("quince") && !said.contains("/skill"),
        "{said}"
    );
    let results = fixture.agent.results().expect("the agent got to its end");
    assert!(results[0].1.is_some(), "{results:?}");
    let sessions = fixture.sessions();
    assert_eq!(sessions[0], sessions[1]);

    fixture.nook(&["task", "retry", "1", "--prompt", "Another way."], 0);

    fixture.wait_for_state(1, "failed");
    let retried = fixture.agent.remembered();
    assert_eq!(retried.len(), 1);
    // It is told what was asked before, also in the resume.
    for asked in ["quince", "Which word?", "Another way."] {
        assert!(retried[0].contains(asked), "{retried:?}");
    }
    let sessions = fixture.sessions();
    assert_ne!(sessions[1], sessions[2]);
}

#[test]
fn an_agent_that_was_interrupted_goes_on_without_another_word() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let started = fixture.home.path().join("started");
    let waits = format!("touch '{}'; {}", started.display(), run_until_stopped());
    fixture.agent.will_call(&[bash(&waits)]);
    fixture.nook(&["run", "The word is quince."], 0);
    wait_until(LONG, || started.exists().then_some(()).ok_or("not there"));
    let running = fixture.details(1);
    assert_eq!(running["cannot_resume"], "it has not stopped");
    let status = fixture.nook(&["status", "1"], 0);
    assert!(!status.contains("\n  resume "), "{status}");
    let error = fixture.nook(&["task", "resume", "1"], 1);
    let says = "task 1 cannot be resumed: it has not stopped\n";
    assert!(error.ends_with(says), "{error}");
    fixture.nook(&["task", "stop", "1"], 0);

    fixture.agent.will_call(&[bash("echo x > added")]);
    fixture.nook(&["task", "resume", "1"], 0);

    fixture.wait_for_state(1, "passed");
    let remembered = fixture.agent.remembered();
    assert_eq!(remembered.len(), 2);
    assert!(remembered[0].contains("quince"));
    assert!(remembered[1].contains("Go on from where you stopped."));
    assert!(!remembered[1].contains("## Gates"), "{remembered:?}");
}

#[test]
fn a_rejected_task_is_resumed_with_the_reason() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    // A task that changed nothing needs review.
    fixture.agent.will_call(&[]);
    fixture.nook(&["run", "do it", "--wait"], 6);
    fixture.nook(&["task", "reject", "1", "--reason", "nothing is there"], 0);

    fixture.agent.will_call(&[bash("echo x > added")]);
    fixture.nook(&["task", "resume", "1"], 0);

    fixture.wait_for_state(1, "passed");
    let said = fixture.agent.remembered().remove(1);
    let why = "\n## Why the user rejected it\n\nnothing is there\n";
    assert!(said.contains(why), "{said}");
}

#[test]
fn a_task_whose_record_is_gone_is_not_resumed_and_the_error_offers_a_retry() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let record = fixture.record();
    fs::remove_file(&record).expect("there was a record");
    let before = fixture.store().events(task_id(1)).expect("they are read");

    let error = fixture.nook(&["task", "resume", "1"], 1);

    let why = format!(
        "the record of its last conversation is gone: {}",
        record.display()
    );
    let start = format!("task 1 cannot be resumed: {why}");
    assert!(error.contains(&start), "{error}");
    let offer = "; `nook task retry 1` runs its agent in a new conversation\n";
    assert!(error.ends_with(offer), "{error}");
    let after = fixture.store().events(task_id(1)).expect("they are read");
    assert_eq!(after.len(), before.len());
    let cannot = fixture.details(1)["cannot_resume"].take();
    let cannot = cannot.as_str().expect("it says why");
    assert!(cannot.starts_with(&why), "{cannot}");
    let status = fixture.nook(&["status", "1"], 0);
    let row = format!("\n  resume    no, {why}");
    assert!(status.contains(&row), "{status}");
}

#[test]
fn whether_a_task_can_be_resumed_is_said_with_the_present_settings() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let path = fixture.repo.path().join("nook.toml");
    let good = fs::read_to_string(&path).expect("there are settings");
    let is_refused = |settings: &str, why: &str| {
        fs::write(&path, settings).expect("they can be written");
        fixture.repo.commit("change the settings");
        let cannot = fixture.details(1)["cannot_resume"].take();
        let cannot = cannot.as_str().expect("it says why");
        assert!(cannot.contains(why), "{cannot}");
        assert_eq!(fixture.if_resumed(), None);
        let error = fixture.nook(&["task", "resume", "1"], 1);
        assert!(error.contains(why), "{error}");
    };

    let renamed = good.replacen("name = \"fake\"", "name = \"other\"", 1);
    is_refused(&renamed, "no agent named \"fake\"");
    let goes_on = good.replacen("[\"--print\"", "[\"--continue\", \"--print\"", 1);
    is_refused(&goes_on, "--continue");
    is_refused("max_parallel = 0", "max_parallel");

    fs::write(&path, &good).expect("they can be written");
    fixture.repo.commit("correct the settings");
    assert_eq!(fixture.details(1)["cannot_resume"], Value::Null);
    fixture.nook(&["task", "resume", "1"], 0);
}

#[test]
fn an_agent_without_a_kind_cannot_be_resumed() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > added")]);
    fixture.nook(&["run", "do it", "--agent", "plain", "--wait"], 0);

    let error = fixture.nook(&["task", "resume", "1"], 1);

    let why = "the agent plain has no `kind`, so Nook does not know how to resume it";
    assert!(error.contains(why), "{error}");
    assert_eq!(fixture.details(1)["cannot_resume"], why);
    let blank = fixture.nook(&["task", "resume", "1", ""], 2);
    assert!(blank.contains("a value is required"), "{blank}");
    let blank = fixture.nook(&["task", "resume", "1", " "], 1);
    assert!(blank.contains("the prompt is empty"), "{blank}");
}

#[test]
fn a_task_whose_conversation_is_lost_asks_and_the_retry_gets_what_no_agent_heard() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    fixture.agent.will_forget();
    fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);

    let lost = wait_until(LONG, || {
        let details = fixture.details(1);
        let reason = details["reason"].as_str().unwrap_or_default().to_owned();
        let asks = reason.ends_with("; retry the task in a new conversation?");
        if asks { Ok(details) } else { Err(reason) }
    });
    assert_eq!(lost["state"], "failed");
    // The first prompt again does not hide what was written before it.
    fixture.nook(&["task", "resume", "1", "The word is quince."], 0);
    fixture.wait_for_state(1, "failed");

    fixture.agent.will_call(&[bash("rm bad; echo x > added")]);
    fixture.nook(&["task", "retry", "1"], 0);

    fixture.wait_for_state(1, "passed");
    let remembered = fixture.agent.remembered();
    assert_eq!(remembered.len(), 1);
    assert!(remembered[0].contains("quince"));
    assert!(remembered[0].contains("Keep the old name."));
}

#[test]
fn a_resumed_agent_that_fails_after_it_started_ends_in_an_error() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    fixture
        .agent
        .will_fail("No conversation found with session ID", "");
    // The agent goes on without the record, as it can once it has read it.
    let removes = format!("rm '{}'", fixture.record().display());
    fixture.agent.will_call(&[bash(&removes)]);

    fixture.nook(&["task", "resume", "1"], 0);

    let ended = fixture.wait_for_state(1, "error");
    assert_eq!(ended["reason"], "the agent exited with code 1");
}

#[test]
fn an_agent_gets_what_was_asked_while_its_command_was_missing() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let away = fixture.home.path().join("away");
    fs::rename(fixture.agent.path(), &away).expect("the agent should move");
    fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
    let ended = fixture.wait_for_state(1, "error");
    let reason = ended["reason"].as_str().expect("it has a reason");
    assert!(reason.contains("could not start"), "{reason}");
    fs::rename(&away, fixture.agent.path()).expect("the agent should move back");

    fixture.agent.will_call(&[bash("rm bad; echo x > added")]);
    fixture.nook(&["task", "resume", "1"], 0);

    fixture.wait_for_state(1, "passed");
    let said = fixture.agent.remembered().pop();
    let said = said.expect("something was said");
    assert!(said.contains("Keep the old name."), "{said}");
}

#[test]
fn a_resumed_agent_did_not_stop_at_the_limit_of_the_run_before() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[]);
    // Nook would resume the task by itself if the limit were over.
    let limit = LIMIT.replace("1793595600", "4102488000");
    assert_ne!(limit, LIMIT);
    fixture.agent.will_fail("You've hit your limit", &limit);
    fixture.nook(&["run", "do it"], 0);
    let reason = || fixture.wait_for_state(1, "error")["reason"].take();
    assert_eq!(reason(), "usage limit");

    // The record still ends with the limit.
    fixture.agent.will_refuse();
    fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
    assert_eq!(reason(), "the agent exited with code 1");

    fixture.nook(&["task", "resume", "1"], 0);
    assert_eq!(reason(), "usage limit");
    // The agent before had not read it.
    let said = fixture.agent.remembered().pop();
    let said = said.expect("something was said");
    assert!(said.contains("Keep the old name."), "{said}");
}

#[test]
fn a_dropped_task_whose_record_goes_while_it_waits_is_not_prepared_and_can_be_retried() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let setups = || {
        let runs = fs::read_to_string(fixture.home.path().join("setups"));
        runs.expect("setup ran").lines().count()
    };
    fixture.run_one_that_fails();
    let record = fixture.record();
    fixture.nook(&["task", "drop", "1"], 0);
    let go = fixture.take_the_slot();
    fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
    fs::remove_file(record).expect("there was a record");

    fs::write(go, "").expect("the gate should open");

    let lost = fixture.wait_for_state(1, "failed");
    let reason = lost["reason"].as_str().expect("it has a reason");
    assert!(reason.ends_with("in a new conversation?"), "{reason}");
    fixture.wait_for_state(2, "passed");
    assert_eq!(setups(), 2);

    fixture.agent.will_call(&[bash("rm bad; echo x > added")]);
    fixture.nook(&["task", "retry", "1"], 0);
    fixture.wait_for_state(1, "passed");
    assert_eq!(setups(), 3);
    let remembered = fixture.agent.remembered();
    assert!(
        remembered[0].contains("Keep the old name."),
        "{remembered:?}"
    );
}

#[test]
fn what_no_agent_got_stays_over_a_resume_and_a_drop_until_one_gets_it() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    fixture.agent.will_forget();
    for prompt in [&["Keep the old name."][..], &[]] {
        fixture.nook(&[&["task", "resume", "1"], prompt].concat(), 0);
        let reason = fixture.wait_for_state(1, "failed")["reason"].take();
        let reason = reason.as_str().expect("it has a reason");
        assert!(reason.ends_with("in a new conversation?"), "{reason}");
    }
    fixture.nook(&["task", "drop", "1"], 0);
    fixture.agent.will_remember();

    for asks in ["Keep the old name.", "Go on from where you stopped."] {
        fixture.nook(&["task", "resume", "1"], 0);
        fixture.wait_for_state(1, "failed");
        let remembered = fixture.agent.remembered();
        let said = remembered.last().expect("something was said");
        let now = format!("\n## What the user asks for now\n\n{asks}");
        assert!(said.contains(&now), "{said}");
    }
}

#[test]
fn the_daemon_says_who_goes_on_and_with_what_after_a_retry_that_never_began() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let does = |prompt: Option<&str>| IfResumed {
        agent: "fake".to_owned(),
        talks: false,
        prompt: prompt.map(str::to_owned),
    };
    assert_eq!(fixture.if_resumed(), Some(does(None)));

    let go = fixture.take_the_slot();
    let retry = ["task", "retry", "1", "--agent", "plain", "--prompt"];
    fixture.nook(&[&retry[..], &["Keep the old name."]].concat(), 0);
    assert_eq!(fixture.if_resumed(), None);
    fixture.nook(&["task", "drop", "1"], 0);

    // The last run was one of the agent `plain`, which does not know the conversation.
    let details = fixture.details(1);
    assert_eq!(details["agent"], "plain");
    assert_eq!(details.get("if_resumed"), None);
    assert_eq!(fixture.if_resumed(), Some(does(Some("Keep the old name."))));
    fs::write(go, "").expect("the gate should open");
    fixture.wait_for_state(2, "passed");

    fixture.nook(&["task", "resume", "1"], 0);
    let resumed = fixture.wait_for_state(1, "failed");
    assert_eq!(resumed["agent"], "fake");
    assert_eq!(resumed["prompt"], "Keep the old name.");

    // A retry does not go on in the conversation, so it can have any agent.
    fixture.nook(&["task", "retry", "1", "--agent", "plain"], 0);
    assert_eq!(fixture.details(1)["agent"], "plain");
}

#[test]
fn a_retry_with_the_words_of_the_first_prompt_leaves_the_rest_for_the_next_one() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    fixture.agent.will_forget();
    fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
    fixture.wait_for_state(1, "failed");

    let first = ["--prompt", "The word is quince."];
    for (args, has_the_rest) in [(&first[..], false), (&[], true), (&[], false)] {
        fixture.nook(&[&["task", "retry", "1"], args].concat(), 0);
        fixture.wait_for_state(1, "failed");
        let said = fixture.agent.remembered().remove(0);
        assert!(said.contains("quince"), "{said}");
        assert_eq!(said.contains("Keep the old name."), has_the_rest, "{said}");
    }
}

#[test]
fn a_resumed_task_says_what_it_waits_for() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x >> added")]);
    fixture.nook(&["run", "the first", "--wait"], 0);
    fixture.nook(&["run", "the second", "--after", "1", "--wait"], 0);
    for id in ["1", "2"] {
        fixture.nook(&["task", "drop", id], 0);
    }

    let printed = fixture.nook(&["task", "resume", "2"], 0);

    let says = "task 2 waits for task 1 (dropped), and then goes on\n";
    assert_eq!(printed, says);
    assert_eq!(fixture.details(2)["state"], "waiting");
}

#[test]
fn a_resumed_task_that_waits_keeps_its_agent() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let go = fixture.take_the_slot();

    let printed = fixture.nook(&["task", "resume", "1"], 0);

    assert_eq!(printed, "queued task 1, which then goes on\n");
    let error = fixture.nook(&["task", "change", "1", "--agent", "plain"], 1);
    let says = "was resumed in a conversation of the agent fake, which no other agent knows";
    assert!(error.contains(says), "{error}");
    fixture.nook(&["task", "change", "1", "--agent", "fake"], 0);
    fixture.nook(&["task", "change", "1", "--priority", "low"], 0);
    fs::write(go, "").expect("the gate should open");
    fixture.wait_for_state(2, "passed");
}
