//! Tests of `nook task resume` with a fake Codex, which chooses the IDs of its conversations
//! itself.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{LONG, StopDaemon, bash, is_alive, pid_in_lock, project, task_id};
use nook_client::Attempt;
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::protocol::Request;
use nook_core::scheduler::{NewTask, Work};
use nook_core::store::EventStore;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, run_until_stopped, stderr_of, stdout_of, wait_until,
    wait_until_exists,
};
use rustix::process::{Signal, kill_process};
use serde_json::Value;

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

/// The registered project `app`. Its gate `test` fails as long as there is a file `bad` in the
/// worktree.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    /// The user trusts the hooks of Nook if `is_trusted`, and Codex prints JSON if `is_json`.
    fn new(is_trusted: bool, is_json: bool) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::Codex);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let options = agent.configure(home.path(), "true", Path::new(NOOK), is_trusted);
        let options = format!("'{}', ", options.join("', '"));
        let json = if is_json { "'--json', " } else { "" };
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"codex\"\ncommand = \"{}\"\n\
             args = ['exec', {json}{options}'--', '{{prompt}}']\n\
             interactive_args = [{options}'--', '{{prompt}}']\n\
             [[gate]]\nname = \"test\"\ncommand = \"test ! -e bad\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    /// Runs `nook` with `args`, which must exit with `code`, and returns what it printed.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> String {
        let mut command = self.home.command(NOOK);
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    /// The `task` of `nook status 1 --json`.
    #[track_caller]
    fn details(&self) -> Value {
        let printed = self.nook(&["status", "1", "--json"], 0);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    }

    /// Waits until the run `number` of task 1 has ended in `state`.
    #[track_caller]
    fn wait_for(&self, number: usize, state: &str) -> Value {
        wait_until(LONG, || {
            let details = self.details();
            let runs = details["agent_runs"].as_array().map(Vec::len);
            let is_there = details["state"] == state && runs == Some(number);
            if is_there { Ok(details) } else { Err(details) }
        })
    }

    /// Runs task 1, whose agent makes a change that its gate does not let pass.
    fn run_one_that_fails(&self) {
        self.agent.will_call(&[bash("echo x >> bad")]);
        self.nook(&["run", "The word is quince.", "--wait"], 4);
    }

    /// The same for a task that is a conversation. Nobody is at its terminal.
    fn talk_until_it_fails(&self) {
        self.talk("echo x >> bad", "failed");
    }

    /// Runs task 1, a conversation whose agent runs `command`, until it ends in `state`.
    fn talk(&self, command: &str, state: &str) {
        self.agent.will_call(&[bash(command)]);
        // Starts the daemon.
        self.nook(&["status"], 0);
        let work = Work::Conversation(Some("The word is quince.".to_owned()));
        let run = Request::Run(NewTask::new(project(), work));
        match nook_client::attempt(NookDir::new(self.home.nook_dir())) {
            Ok(Attempt::Ready(mut connection)) => connection.request(&run).expect("it is taken"),
            _ => panic!("the daemon should answer"),
        };
        self.wait_for(1, state);
    }

    /// The files in which Nook recorded that the agent keeps the conversations of task 1.
    fn records(&self) -> Vec<Option<PathBuf>> {
        let nook = NookDir::new(self.home.nook_dir());
        let store = EventStore::open(&nook, &project()).expect("the store should open");
        let events = store.events(task_id(1)).expect("the events are read");
        let records = events
            .into_iter()
            .filter_map(|recorded| match recorded.event {
                Event::SessionReported(reported) => Some(reported.transcript),
                _ => None,
            });
        records.collect()
    }
}

/// The ID of the conversation of each run in `details`.
fn sessions(details: &Value) -> Vec<Option<String>> {
    let runs = details["agent_runs"].as_array().expect("it is an array");
    let session = |run: &Value| run["session"].as_str().map(str::to_owned);
    runs.iter().map(session).collect()
}

#[test]
fn codex_goes_on_in_the_conversation_that_its_hook_or_its_output_named() {
    for (is_trusted, is_json) in [(true, false), (false, true), (true, true)] {
        let fixture = Fixture::new(is_trusted, is_json);
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails();
        if is_trusted {
            assert_eq!(fixture.records().len(), 1, "what the hook said is enough");
        }
        let first = fixture.agent.remembered();
        assert_eq!(first.len(), 1);
        assert_eq!(fixture.details()["cannot_resume"], Value::Null);
        let record = { fixture.records().pop().flatten() }.expect("the file is known");
        assert!(record.exists(), "{}", record.display());

        fixture.nook(&["task", "resume", "1", "Which word?"], 0);

        let resumed = fixture.wait_for(2, "failed");
        let remembered = fixture.agent.remembered();
        assert_eq!(remembered[..1], first[..]);
        assert_eq!(remembered.len(), 2);
        assert!(remembered[1].contains("Which word?"), "{remembered:?}");
        let ids = sessions(&resumed);
        assert!(ids[0].is_some());
        assert_eq!(ids[0], ids[1]);

        fixture.nook(&["task", "retry", "1", "--prompt", "Another way."], 0);

        let retried = fixture.wait_for(3, "failed");
        assert_eq!(fixture.agent.remembered().len(), 1);
        assert_ne!(sessions(&retried)[2], ids[0]);
    }
}

#[test]
fn codex_that_never_said_its_id_is_not_resumed_and_the_error_offers_a_retry() {
    let fixture = Fixture::new(false, false);
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    // Codex has conversations of others too, and would take the last one.
    assert_eq!(fixture.agent.remembered().len(), 1);

    let error = fixture.nook(&["task", "resume", "1"], 1);

    let why = "the ID of its last conversation is not known";
    let says = format!(
        "task 1 cannot be resumed: {why}; `nook task retry 1` runs its agent in a new conversation"
    );
    assert!(error.contains(&says), "{error}");
    let details = fixture.details();
    assert_eq!(details["cannot_resume"], why);
    assert_eq!(sessions(&details), [None]);
}

#[test]
fn a_conversation_that_codex_lost_is_not_replaced_by_another_one() {
    let fixture = Fixture::new(true, false);
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    fixture.agent.will_forget();
    fixture.nook(&["task", "resume", "1"], 0);

    let lost = wait_until(LONG, || {
        let reason = fixture.details()["reason"].take();
        let reason = reason.as_str().unwrap_or_default().to_owned();
        let is_lost = reason.starts_with("Codex does not know its last conversation anymore");
        if is_lost { Ok(reason) } else { Err(reason) }
    });
    assert!(lost.ends_with("; retry the task in a new conversation?"));

    fixture.agent.will_remember();
    let record = { fixture.records().pop().flatten() }.expect("the file is known");
    fs::remove_file(record).expect("there was a record");
    let error = fixture.nook(&["task", "resume", "1"], 1);
    assert!(error.contains("the record of its last conversation is gone"));
}

#[test]
fn the_id_that_codex_printed_is_known_while_it_works_and_after_a_crash_of_the_daemon() {
    let fixture = Fixture::new(false, true);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash(&run_until_stopped())]);
    fixture.nook(&["run", "The word is quince."], 0);
    wait_until(LONG, || {
        let records = fixture.records();
        let is_known = records.last().is_some_and(Option::is_some);
        is_known.then_some(()).ok_or(records)
    });

    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || (!is_alive(daemon)).then_some(()).ok_or("alive"));

    let details = fixture.wait_for(1, "error");
    assert_eq!(details["cannot_resume"], Value::Null);
    fixture.agent.will_call(&[bash("echo x > added")]);
    fixture.nook(&["task", "resume", "1"], 0);
    let resumed = wait_until(LONG, || {
        let said = fixture.agent.remembered();
        if said.len() == 2 { Ok(said) } else { Err(said) }
    });
    assert!(resumed[0].contains("quince"), "{resumed:?}");
}

#[test]
fn a_note_of_codex_keeps_its_task_from_passing_also_if_it_prints_json() {
    for is_json in [false, true] {
        let fixture = Fixture::new(true, is_json);
        let _stop = StopDaemon(&fixture.home);
        fixture.agent.will_call(&[bash("echo x > added")]);
        let note = "Done.\n<nook-note>\nThe key has expired.\n</nook-note>";
        fixture.agent.will_say(note);

        fixture.nook(&["run", "Add it."], 0);

        let details = fixture.wait_for(1, "needs_review");
        let says = details.to_string();
        assert!(says.contains("left a note: The key has expired."), "{says}");
    }
}

#[test]
fn codex_works_also_if_nook_cannot_keep_the_files_from_before() {
    let fixture = Fixture::new(true, false);
    let _stop = StopDaemon(&fixture.home);
    let index = fixture.home.nook_dir().join("projects/app/changes-1");
    fs::create_dir_all(index.join("in-the-way")).expect("it should be created");

    fixture.run_one_that_fails();

    assert_eq!(fixture.agent.remembered().len(), 1);
    // Nobody knows then whether an agent that failed at once changed something.
    fixture.agent.will_refuse();
    fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
    fixture.wait_for(2, "error");
    fixture.nook(&["task", "resume", "1"], 0);
    fixture.wait_for(3, "failed");
    let remembered = fixture.agent.remembered();
    assert_eq!(remembered.len(), 2);
    assert!(remembered[1].contains("Keep the old name."));
}

#[test]
fn what_codex_did_not_get_because_it_failed_at_once_is_for_the_next_one() {
    for talks in [false, true] {
        let fixture = Fixture::new(true, false);
        let _stop = StopDaemon(&fixture.home);
        if talks {
            fixture.talk_until_it_fails();
        } else {
            fixture.run_one_that_fails();
        }
        fixture.agent.will_refuse();
        fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
        // A conversation in which nothing happened leaves the task as it was.
        let failed = fixture.wait_for(2, if talks { "failed" } else { "error" });
        let is_agent = failed["reason"] == "the agent exited with code 1";
        assert_eq!(is_agent, !talks, "{failed}");

        fixture.nook(&["task", "resume", "1"], 0);

        fixture.wait_for(3, "failed");
        let remembered = fixture.agent.remembered();
        assert_eq!(remembered.len(), 2);
        assert!(
            remembered[1].contains("Keep the old name."),
            "{remembered:?}"
        );
    }
}

#[test]
fn a_text_is_kept_if_the_agent_in_place_of_one_that_lost_its_conversation_never_starts() {
    for end in ["the task", "the daemon", "a crash"] {
        let fixture = Fixture::new(true, false);
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails();
        let record = { fixture.records().pop().flatten() }.expect("the file is known");
        let [held, go] = ["held", "go"].map(|name| fixture.home.path().join(name));
        fixture.agent.will_refuse_after(&format!(
            "touch '{}'; {}; rm '{}'",
            held.display(),
            wait_until_exists(&format!("'{}'", go.display())),
            record.display()
        ));
        let resume = ["task", "resume", "1", "Keep the old name.", "--or-retry"];
        fixture.nook(&resume, 0);
        wait_until(LONG, || held.exists().then_some(()).ok_or("not there"));

        // The next agent of the run waits for the start of the project.
        fixture.nook(&["project", "stop"], 0);
        fs::write(go, "").expect("the file is written");
        wait_until(LONG, || {
            let told = fixture.details()["agent_runs"][1]["agent_prompt"].take();
            let is_anew = told.as_str().is_some_and(|told| told.contains("quince"));
            is_anew.then_some(()).ok_or(told)
        });
        match end {
            "the task" => drop(fixture.nook(&["task", "stop", "1"], 0)),
            "the daemon" => drop(fixture.nook(&["daemon", "stop"], 0)),
            _ => {
                let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
                kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
                wait_until(LONG, || (!is_alive(daemon)).then_some(()).ok_or("alive"));
            }
        }
        fixture.wait_for(2, "error");
        assert_eq!(fixture.agent.remembered().len(), 1, "{end}: it started");

        fixture.nook(&["project", "start"], 0);
        fixture.nook(&["task", "retry", "1"], 0);

        fixture.wait_for(3, "failed");
        let remembered = fixture.agent.remembered();
        let last = remembered.last().expect("something was said");
        assert!(last.contains("Keep the old name."), "{end}: {last}");
    }
}

#[test]
fn a_passed_task_stays_passed_if_the_agent_of_its_resume_never_starts() {
    let changes = "echo x >> added";
    for (starts, is_known, state) in [
        (false, true, "passed"),
        // Nook does not look into a repository inside of the worktree.
        (false, false, "error"),
        // It needs a new verdict then.
        (true, true, "error"),
    ] {
        let fixture = Fixture::new(true, false);
        if !is_known {
            let nested = TestRepo::init(fixture.repo.path().join("nested"));
            nested.set_user();
            nested.write("file", "one\n").commit("nested");
            fixture.repo.commit("add a submodule");
        }
        let _stop = StopDaemon(&fixture.home);
        fixture.talk(changes, "passed");
        let passed = fixture.details()["reason"].take();
        let program = fixture.agent.path();
        let away = program.with_extension("away");
        if starts {
            fixture.agent.will_refuse();
        } else {
            fs::rename(&program, &away).expect("it is there");
        }

        fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);

        let ended = fixture.wait_for(2, state);
        let reason = ended["reason"].as_str().expect("it has a reason");
        let passed = passed.as_str().expect("it has a reason");
        let says = format!("{passed}; in the last run, its agent did not start: ");
        assert_eq!(reason.starts_with(&says), state == "passed", "{reason}");
        if state == "passed" {
            // The next agent gets the text.
            fs::rename(&away, &program).expect("it is there");
            fixture.nook(&["task", "resume", "1"], 0);
            fixture.wait_for(3, "passed");
            let remembered = fixture.agent.remembered();
            let last = remembered.last().expect("something was said");
            assert!(last.contains("Keep the old name."), "{last}");
        }
    }
}

#[test]
fn codex_that_failed_without_a_word_but_changed_something_got_its_text() {
    for change in ["echo x > left", "git tag left"] {
        for talks in [false, true] {
            let fixture = Fixture::new(true, false);
            let _stop = StopDaemon(&fixture.home);
            if talks {
                fixture.talk_until_it_fails();
            } else {
                fixture.run_one_that_fails();
            }
            fixture.agent.will_refuse_after(change);
            fixture.nook(&["task", "resume", "1", "Keep the old name."], 0);
            let failed = fixture.wait_for(2, "error");
            assert_eq!(failed["reason"], "the agent exited with code 1");

            fixture.nook(&["task", "resume", "1"], 0);

            fixture.wait_for(3, "failed");
            let remembered = fixture.agent.remembered();
            // A conversation without a text begins in silence.
            assert_eq!(remembered.len(), if talks { 1 } else { 2 }, "{change}");
            let last = remembered.last().expect("something was said");
            assert!(!last.contains("Keep the old name."), "{change}: {last}");
        }
    }
}
