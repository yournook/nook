//! Tests of an agent that stops at a usage limit, against a real daemon and a fake Claude Code
//! or Codex that ends as the real one does.

mod common;

use std::path::Path;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_test_support::{
    Cli, FakeCli, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of, wait_until,
};
use serde_json::{Value, json};

/// What Claude Code wrote at a limit into the file of its conversation. The limit is over, so
/// a test moves its end.
const RECORDED: &str = include_str!("../../nook-core/tests/fixtures/claude-limit.jsonl");

/// What it printed.
const SAID: &str = "You've hit your 5-hour limit · resets 4:40pm (Asia/Tokyo)\n";

/// What Nook says about any agent that exits with code 1.
const FAILED: &str = "the agent exited with code 1";

/// What Codex wrote at a limit into the file of its conversation, without what Nook does not
/// read. The week ends on 2100-01-01 at 12:00 UTC.
const OF_CODEX: &str = r#"{"type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"limit_id":"codex","primary":{"used_percent":12.0,"window_minutes":300,"resets_at":1797960000},"secondary":{"used_percent":100.0,"window_minutes":10080,"resets_at":4102488000}}}}
{"type":"event_msg","payload":{"type":"task_complete","error":{"message":"You’ve hit your usage limit.","codex_error_info":"usage_limit_exceeded"}}}
"#;

/// The registered project `app`. Its agent `fake` is of the kind of the program, and `plain` is
/// the same program without a kind.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    fn new(cli: Cli) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), cli);
        agent.will_call(&[]);
        let repo = TestRepo::init(home.path().join("repo"));
        let nook = Path::new(env!("CARGO_BIN_EXE_nook"));
        let options = agent.configure(home.path(), "true", nook, true);
        let args = match cli {
            Cli::ClaudeCode => options,
            Cli::Codex => [vec!["exec".to_owned()], options].concat(),
            Cli::OpenCode => unreachable!("Nook does not know its limits"),
        };
        let args = { args.iter() }.map(|arg| format!("'{arg}', "));
        let program = format!(
            "command = \"{}\"\nargs = [{}\"--\", \"{{prompt}}\"]\n",
            agent.path().display(),
            args.collect::<String>()
        );
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"{}\"\n{program}\
             [[agent]]\nname = \"plain\"\n{program}\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            cli.kind().name()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    /// Runs a task with `agent` to its end, and returns what `nook status` says of all tasks.
    #[track_caller]
    fn run(&self, agent: &str) -> String {
        let args = ["run", "--wait", "--agent", agent, "do it"];
        let output = self.command(&args).output().expect("nook should run");
        assert!(!output.status.success(), "{output:?}");
        self.status(&[])
    }

    #[track_caller]
    fn status(&self, args: &[&str]) -> String {
        let output = self.command(&[&["status"], args].concat()).output();
        let output = output.expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    /// The `task` of `nook status 1 --json`.
    #[track_caller]
    fn task(&self) -> Value {
        let printed = self.status(&["1", "--json"]);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    }

    fn open(&self) -> Terminal {
        let size = TerminalOptions::default().size(40, 140);
        Terminal::spawn(self.command(&[]), &size)
    }
}

#[test]
fn an_agent_that_stops_at_a_limit_says_so_and_the_board_says_when_it_ends() {
    let fixture = Fixture::new(Cli::ClaudeCode);
    let _stop = StopDaemon(&fixture.home);
    // 2100-01-01 12:00 UTC, so it is this day in every time zone but the outermost.
    let transcript = RECORDED.replace("1793595600", "4102488000");
    assert_ne!(transcript, RECORDED);
    fixture.agent.will_fail(SAID, &transcript);

    let listed = fixture.run("fake");
    assert!(listed.contains("usage limit"), "{listed}");
    assert!(!listed.contains(FAILED), "{listed}");
    let one = fixture.status(&["1"]);
    assert!(
        one.contains("usage limit") && !one.contains(FAILED),
        "{one}"
    );

    // The fake agent does not answer the question for the usage.
    let terminal = fixture.open();
    terminal.wait_for_text(LONG, "limit reached, no agent can work until Jan 1");
    // The details below the board say both, and the card has room for the time only. The last row
    // has the third one.
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let is_told = text.contains("usage limit · resumes Jan 1")
            && text.matches("Jan 1").count() == 3
            && !text.contains(FAILED);
        is_told.then_some(())
    });
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "The usage limit ends Jan 1");
}

/// Claude Code stops at a limit that ends then, in Unix seconds, each time it runs.
fn at_a_limit_until(end: &str) -> Fixture {
    let fixture = Fixture::new(Cli::ClaudeCode);
    let transcript = RECORDED.replace("1793595600", end);
    fixture.agent.will_fail(SAID, &transcript);
    fixture
}

#[test]
fn a_person_keeps_a_task_from_resuming_and_can_still_resume_it() {
    let fixture = at_a_limit_until("4102488000");
    let _stop = StopDaemon(&fixture.home);
    let listed = fixture.run("fake");
    assert!(listed.contains("resumes Jan 1"), "{listed}");
    let one = fixture.status(&["1"]);
    let how = "`nook task no-resume 1` prevents that";
    assert!(one.contains(how), "{one}");
    let task = fixture.task();
    assert_eq!(task["next_start"]["why"], "limit_over");
    // One minute after the end of the limit.
    assert_eq!(task["next_start"]["at_ms"], 4_102_488_060_000_u64);
    assert_eq!(task["no_resume"], Value::Null);

    let args = ["task", "prompt", "1", "Keep the old name."];
    let added = fixture.command(&args).output().expect("nook should run");
    let said = "added to what the next resume after the limit of task 1 is told\n";
    assert_eq!(stdout_of(&added), said, "{}", stderr_of(&added));

    let no_resume = || {
        let output = fixture.command(&["task", "no-resume", "1"]).output();
        output.expect("nook should run")
    };
    let done = no_resume();
    assert!(done.status.success(), "{}", stderr_of(&done));
    let said = "task 1 waits for you now, and Nook does not resume it by itself\n";
    assert_eq!(stdout_of(&done), said);
    let task = fixture.task();
    assert_eq!(task["next_start"], Value::Null);
    assert_eq!(task["no_resume"], "declined");
    let listed = fixture.status(&[]);
    let why = "no resume by itself: you turned that off";
    assert!(listed.contains(why), "{listed}");

    let again = no_resume();
    assert_eq!(again.status.code(), Some(1), "{again:?}");
    let refused = "does not wait for the end of a usage limit";
    assert!(stderr_of(&again).contains(refused), "{again:?}");

    // It stops at the limit again, and that is a new one to wait for.
    let resumed = fixture.command(&["task", "resume", "1"]).output();
    let resumed = resumed.expect("nook should run");
    assert!(resumed.status.success(), "{}", stderr_of(&resumed));
    wait_until(LONG, || {
        let task = fixture.task();
        let waits = task["runs"] == 2 && task["next_start"]["why"] == "limit_over";
        if waits { Ok(()) } else { Err(task) }
    });
}

#[test]
fn a_limit_that_is_over_resumes_the_task_once_and_not_in_circles() {
    // The recorded end is over.
    let fixture = at_a_limit_until("1793595600");
    let _stop = StopDaemon(&fixture.home);
    fixture.run("fake");
    let task = wait_until(LONG, || {
        let task = fixture.task();
        let is_told = task["no_resume"] == "same_limit";
        if is_told { Ok(task) } else { Err(task) }
    });
    assert_eq!(task["runs"], 2);
    assert_eq!(task["state"], "error");
    assert_eq!(task["next_start"], Value::Null);
    // It is no automatic retry, and there is no `[retry]`.
    assert_eq!(task["auto_retries"], Value::Null);
    let why = "nook resumed the task by itself after: usage limit";
    assert_eq!(task["began_again"], json!([why]));
    let one = fixture.status(&["1"]);
    let said = "no resume by itself: it stopped at the same limit again";
    assert!(one.contains(said), "{one}");
}

#[test]
fn codex_that_stops_at_a_limit_says_so_too() {
    let fixture = Fixture::new(Cli::Codex);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_fail("", OF_CODEX);

    let listed = fixture.run("fake");
    assert!(listed.contains("usage limit"), "{listed}");
    assert!(!listed.contains(FAILED), "{listed}");

    // The fake agent does not answer the question for the usage.
    let terminal = fixture.open();
    let expected = "codex  ! limit reached, no agent can work until Jan 1";
    terminal.wait_for_text(LONG, expected);
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "The usage limit ends Jan 1");
}

#[test]
fn another_failure_and_another_agent_say_what_they_said_before() {
    let fixture = Fixture::new(Cli::ClaudeCode);
    let _stop = StopDaemon(&fixture.home);
    let limit = RECORDED.replace("1793595600", "4102488000");
    // The text for people alone proves nothing.
    let other = r#"{"type":"assistant","message":{"content":[]}}"#;
    for (agent, transcript) in [("fake", other), ("plain", &limit)] {
        fixture.agent.will_fail(SAID, transcript);
        let listed = fixture.run(agent);
        assert!(listed.contains(FAILED), "{agent}: {listed}");
        assert!(!listed.contains("usage limit"), "{agent}: {listed}");
    }

    let terminal = fixture.open();
    let shown = terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        text.contains(FAILED).then_some(text)
    });
    assert!(!shown.contains("limit"), "{shown}");
}
