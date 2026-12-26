//! Tests of `nook task prompt` and of `nook task resume --or-retry`, with a fake Claude Code that
//! remembers a conversation by its ID.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use common::{LONG, StopDaemon, bash, project, task_id};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, stderr_of, stdout_of, wait_until, wait_until_exists,
};
use serde_json::{Value, json};

/// The registered project `app` with one slot. Its gate `test` fails as long as there is a file
/// `bad` in the worktree. A retry of Nook comes after an hour, so never in a test.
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
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n\
             [[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [\"--print\", \"--\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"test ! -e bad\"\n\
             [pull_request]\nauto = false\n\
             [retry]\nmax = 1\nwait = \"1h\"\n",
            agent.path().display()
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
        // The last one can be a long text.
        let command = &args[..args.len().min(3)];
        assert_eq!(output.status.code(), Some(code), "{command:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let printed = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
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
        self.agent.will_call(&[bash("rm bad; echo x > added")]);
    }

    /// Removes the file in which the agent keeps the last conversation of the task `id`.
    fn forget(&self, id: u64) {
        fs::remove_file(self.record(id)).expect("there was a record");
    }

    /// That file.
    fn record(&self, id: u64) -> PathBuf {
        let nook = NookDir::new(self.home.nook_dir());
        let store = EventStore::open(&nook, &project()).expect("the store should open");
        let events = store.events(task_id(id)).expect("the events are read");
        let record = events.into_iter().rev().find_map(|it| match it.event {
            Event::SessionReported(reported) => reported.transcript,
            _ => None,
        });
        record.expect("the agent named a file")
    }

    /// Runs a task that keeps the only slot, and returns the file that ends it.
    fn take_the_slot(&self) -> PathBuf {
        let [taken, go] = ["taken", "go"].map(|name| self.home.path().join(name));
        let gate = wait_until_exists(&format!("'{}'", go.display()));
        let waits = format!("touch '{}'; {gate}; echo x > added", taken.display());
        self.agent.will_call(&[bash(&waits)]);
        self.nook(&["run", "hold the slot"], 0);
        wait_until(LONG, || taken.exists().then_some(()).ok_or("not there"));
        // Also a task that begins with the changes of another one has a change then.
        self.agent.will_call(&[bash("rm -f bad; echo x >> added")]);
        go
    }
}

/// One item of `asked` in the JSON.
fn asked(text: &str, run: Option<u32>) -> Value {
    json!({ "text": text, "by": "user", "run": run })
}

#[test]
fn a_task_that_waits_is_changed_and_its_agent_gets_only_the_new_text() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let go = fixture.take_the_slot();
    fixture.nook(&["run", "The word is quince."], 0);
    fixture.nook(&["run", "Later.", "--after", "2"], 0);
    let turn = fixture.details(2)["turn"].take();

    let text = "言葉は梨。\n\n- 二行目";
    let printed = fixture.nook(&["task", "prompt", "2", text], 0);
    assert_eq!(printed, "changed what task 2 is asked, which is queued\n");
    let printed = fixture.nook(&["task", "prompt", "3", "Even later."], 0);
    let says = "changed what task 3 is asked, which waits for task 2 (queued)\n";
    assert_eq!(printed, says);

    let queued = fixture.details(2);
    assert_eq!(queued["asked"], json!([asked(text, Some(1))]));
    assert_eq!(
        (&queued["prompt"], &queued["turn"]),
        (&json!(text), &turn),
        "it keeps its place"
    );
    fs::write(go, "").expect("the task should end");
    fixture.wait_for_state(2, "passed");
    fixture.wait_for_state(3, "passed");

    let nook = NookDir::new(fixture.home.nook_dir());
    let store = EventStore::open(&nook, &project()).expect("the store should open");
    let events = store.events(task_id(2)).expect("the events are read");
    let told = events.iter().find_map(|it| match &it.event {
        Event::AgentPrompted(prompted) => Some(&prompted.prompt),
        _ => None,
    });
    let told = told.expect("the agent was told something");
    assert!(told.contains(text) && !told.contains("quince"), "{told}");
    let refused = fixture.nook(&["task", "prompt", "2", "too late"], 1);
    let says = "`nook task resume --or-retry 2 PROMPT` starts its agent with your text";
    assert!(refused.contains(says), "{refused}");
}

#[test]
fn what_is_added_for_the_next_retry_goes_with_the_run_that_comes_first() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let planned = fixture.details(1)["next_start"].take();
    assert_eq!(planned["why"], "auto_retry");

    let printed = fixture.nook(&["task", "prompt", "1", "Keep the name."], 0);

    let says = "added to what the next automatic retry of task 1 is told\n";
    assert_eq!(printed, says);
    let failed = fixture.details(1);
    let first = asked("The word is quince.", Some(1));
    let parts = json!([first, asked("Keep the name.", None)]);
    assert_eq!(failed["asked"], parts);
    assert_eq!(failed["next_start"], planned);
    assert_eq!(failed["runs"], 1);
    let status = fixture.nook(&["status", "1"], 0);
    let shown = "\nasked by the user, for run 1\n  The word is quince.\n\
                 \nasked by the user, for the next run\n  Keep the name.\n";
    assert!(status.contains(shown), "{status}");
    let long = "x".repeat(121 * 1024);
    let refused = fixture.nook(&["task", "prompt", "1", &long], 1);
    assert!(refused.contains("the text is too long"), "{refused}");
    let refused = fixture.nook(&["task", "prompt", "1", " "], 1);
    assert!(refused.contains("the prompt is empty"), "{refused}");
    // The agent would get both texts.
    let fits_alone = "x".repeat(120 * 1024);
    let refused = fixture.nook(&["task", "resume", "1", &fits_alone], 1);
    assert!(refused.contains("the text is too long"), "{refused}");
    assert_eq!(fixture.details(1)["asked"], parts);

    fixture.nook(&["task", "resume", "1"], 0);
    // Its gate ran after the agent.
    let passed = fixture.wait_for_state(1, "passed");
    let parts = json!([first, asked("Keep the name.", Some(2))]);
    assert_eq!(passed["asked"], parts);
    let said = fixture.agent.remembered();
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[1].matches("Keep the name.").count(), 1, "{said:?}");
}

#[test]
fn a_stopped_task_is_resumed_or_retried_in_one_step_and_it_says_which() {
    for (is_gone, says) in [
        (false, "resuming task 1\n"),
        (
            true,
            "task 1 cannot be resumed; retrying it in a new conversation\n",
        ),
    ] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails();
        if is_gone {
            fixture.forget(1);
        }

        let resume = ["task", "resume", "1", "Remove the file.", "--or-retry"];
        assert_eq!(fixture.nook(&resume, 0), says);

        // Its gate ran after the agent.
        let passed = fixture.wait_for_state(1, "passed");
        let first = asked("The word is quince.", Some(1));
        let parts = json!([first, asked("Remove the file.", Some(2))]);
        assert_eq!(passed["asked"], parts);
        let said = fixture.agent.remembered();
        assert_eq!(said.len(), if is_gone { 1 } else { 2 }, "{said:?}");
        let last = said.last().expect("it was told something");
        assert!(last.contains("Remove the file."), "{last}");
        // Only a new conversation has to be told the first text again.
        assert!(!is_gone || last.contains("quince"), "{last}");
    }
}

/// The user is not there anymore to answer whether to retry it.
#[test]
fn a_conversation_that_is_gone_only_at_the_start_leads_to_a_new_one_with_the_text() {
    for is_dropped in [false, true] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails();
        if is_dropped {
            // Its worktree is made again, before the agent starts.
            fixture.nook(&["task", "drop", "1"], 0);
        }
        let go = fixture.take_the_slot();
        let resume = ["task", "resume", "1", "Remove the file.", "--or-retry"];
        let says = "queued task 1, which then goes on\n";
        assert_eq!(fixture.nook(&resume, 0), says);

        fixture.forget(1);
        fs::write(go, "").expect("the task should end");

        let passed = fixture.wait_for_state(1, "passed");
        let first = asked("The word is quince.", Some(1));
        let parts = json!([first, asked("Remove the file.", Some(2))]);
        assert_eq!(passed["asked"], parts);
        assert_eq!(passed["runs"], 2);
        let said = fixture.agent.remembered();
        let last = { said.iter() }.find(|said| said.contains("Remove the file."));
        let last = last.expect("the agent got the text");
        assert!(last.contains("quince"), "{last}");
    }
}

/// The agent that is gone got both texts, so neither is left for the next run by itself.
#[test]
fn a_new_conversation_gets_what_was_asked_later_also_without_a_new_text() {
    for is_gone_at_once in [true, false] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails();
        fixture.agent.will_call(&[bash("echo x >> bad")]);
        fixture.nook(&["task", "resume", "1", "Keep the name."], 0);
        wait_until(LONG, || {
            let task = fixture.details(1);
            let has_ended = task["runs"] == 2 && task["state"] == "failed";
            if has_ended { Ok(()) } else { Err(task) }
        });

        let resume = ["task", "resume", "1", "--or-retry"];
        if is_gone_at_once {
            fixture.agent.will_call(&[bash("rm bad; echo x > added")]);
            fixture.forget(1);
            let says = "task 1 cannot be resumed; retrying it in a new conversation\n";
            assert_eq!(fixture.nook(&resume, 0), says);
        } else {
            let go = fixture.take_the_slot();
            let says = "queued task 1, which then goes on\n";
            assert_eq!(fixture.nook(&resume, 0), says);
            fixture.forget(1);
            fs::write(go, "").expect("the task should end");
        }

        let passed = fixture.wait_for_state(1, "passed");
        assert_eq!(passed["runs"], 3);
        let said = fixture.agent.remembered();
        let last = said.last().expect("it was told something");
        let at = ["quince", "Keep the name."].map(|text| last.find(text));
        assert!(at[0].is_some() && at[0] < at[1], "{last}");
    }
}

/// How long the logs are is nothing that the user can do anything about.
#[test]
fn a_fix_with_a_long_text_starts_also_if_the_log_is_long() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
         args = [\"--print\", \"--\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\n\
         command = \"test ! -e bad || {{ yes broken | head -n 9000; exit 1; }}\"\n\
         [pull_request]\nauto = false\n",
        fixture.agent.path().display()
    ));
    fixture.repo.commit("a gate that prints much");
    fixture.run_one_that_fails();

    let long = format!("{} is the end", "x".repeat(110 * 1024));
    let says = "fixing task 1: gate did not pass: test\n";
    assert_eq!(
        fixture.nook(&["task", "fix", "1", "--prompt", &long], 0),
        says
    );

    fixture.wait_for_state(1, "passed");
    let said = fixture.agent.remembered();
    let last = said.last().expect("it was told something");
    assert!(last.contains("x is the end"), "{}", last.len());
    assert!(last.contains("There is no room for its standard output here."));
}

#[test]
fn a_conversation_that_cannot_be_read_now_is_not_given_up() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run_one_that_fails();
    let record = fixture.record(1);
    fs::remove_file(&record).expect("there was a record");
    // A link to itself is an error for everyone, also for root.
    symlink(&record, &record).expect("the link is made");

    let resume = ["task", "resume", "1", "Remove the file.", "--or-retry"];
    let refused = fixture.nook(&resume, 1);

    assert!(refused.contains("cannot be read"), "{refused}");
    assert_eq!(fixture.details(1)["runs"], 1);
}

#[test]
fn a_task_that_waits_before_it_goes_on_also_says_whether_it_was_resumed() {
    for (is_gone, queued, waits) in [
        (
            false,
            "queued task 1, which then goes on\n",
            "task 3 waits for task 1 (queued), and then goes on\n",
        ),
        (
            true,
            "task 1 cannot be resumed; queued it for a retry in a new conversation\n",
            "task 3 cannot be resumed; it waits for task 1 (queued), and then runs again in a new \
             conversation\n",
        ),
    ] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        fixture.agent.will_call(&[bash("echo x >> added")]);
        fixture.nook(&["run", "the first", "--wait"], 0);
        fixture.nook(&["run", "beside it", "--wait"], 0);
        fixture.nook(&["run", "the second", "--after", "1", "--wait"], 0);
        for id in [1, 3] {
            if is_gone {
                fixture.forget(id);
            }
            fixture.nook(&["task", "drop", &id.to_string()], 0);
        }
        let go = fixture.take_the_slot();

        let again = |id| fixture.nook(&["task", "resume", id, "--or-retry"], 0);
        assert_eq!(again("1"), queued);
        assert_eq!(again("3"), waits);

        fs::write(go, "").expect("the task should end");
        // Its gate ran, and the task that it is built on has another commit now.
        let ended = fixture.wait_for_state(3, "needs_review");
        assert_eq!(ended["signals"][0]["kind"], "earlier_task_changed");
    }
}
