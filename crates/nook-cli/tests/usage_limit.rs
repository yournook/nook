//! Tests of an agent that stops at a usage limit, against a real daemon and a fake Claude Code
//! or Codex that ends as the real one does.

mod common;

use std::path::Path;

use common::LONG;
use common::project::{CliProject, NOOK, Project};
use nook_test_support::{Cli, FakeCli, TempHome};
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

impl CliProject {
    fn new(cli: Cli) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), cli);
        agent.will_call(&[]);
        let options = agent.configure(home.path(), "true", Path::new(NOOK), true);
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
        let settings = format!(
            "[[agent]]\nname = \"fake\"\nkind = \"{}\"\n{program}\
             [[agent]]\nname = \"plain\"\n{program}\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            cli.kind().name()
        );
        let project = Project::create(home, &[], &settings);
        Self { project, agent }
    }

    /// Runs a task with `agent`, which ends in an error, and returns what `nook status` says of all
    /// tasks.
    #[track_caller]
    fn run(&self, agent: &str) -> String {
        self.nook(&["run", "--wait", "--agent", agent, "do it"], 5);
        self.prints(&["status"])
    }
}

#[test]
fn an_agent_that_stops_at_a_limit_says_so_and_the_board_says_when_it_ends() {
    let fixture = CliProject::new(Cli::ClaudeCode);
    // 2100-01-01 12:00 UTC, so it is this day in every time zone but the outermost.
    let transcript = RECORDED.replace("1793595600", "4102488000");
    assert_ne!(transcript, RECORDED);
    fixture.agent.will_fail(SAID, &transcript);

    let listed = fixture.run("fake");
    assert!(listed.contains("usage limit"), "{listed}");
    assert!(!listed.contains(FAILED), "{listed}");
    let one = fixture.prints(&["status", "1"]);
    assert!(
        one.contains("usage limit") && !one.contains(FAILED),
        "{one}"
    );

    // The fake agent does not answer the question for the usage.
    let terminal = fixture.open(&[], 40, 140);
    terminal.wait_for_text(LONG, "limit reached, no agent can work until Jan 1");
    // The card has room for the time only, and the last row has it too.
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let is_told = text.matches("Jan 1").count() == 2 && !text.contains(FAILED);
        is_told.then_some(())
    });
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "The usage limit ends Jan 1");
}

/// Claude Code stops at a limit that ends then, in Unix seconds, each time it runs.
fn at_a_limit_until(end: &str) -> CliProject {
    let fixture = CliProject::new(Cli::ClaudeCode);
    let transcript = RECORDED.replace("1793595600", end);
    fixture.agent.will_fail(SAID, &transcript);
    fixture
}

#[test]
fn a_person_keeps_a_task_from_resuming_and_can_still_resume_it() {
    let fixture = at_a_limit_until("4102488000");
    let listed = fixture.run("fake");
    assert!(listed.contains("resumes Jan 1"), "{listed}");
    let one = fixture.prints(&["status", "1"]);
    let how = "`nook task no-resume 1` prevents that";
    assert!(one.contains(how), "{one}");
    let task = fixture.details(1);
    assert_eq!(task["next_start"]["why"], "limit_over");
    // One minute after the end of the limit.
    assert_eq!(task["next_start"]["at_ms"], 4_102_488_060_000_u64);
    assert_eq!(task["no_resume"], Value::Null);

    let args = ["task", "prompt", "1", "Keep the old name."];
    let said = "added to what the next resume after the limit of task 1 is told\n";
    assert_eq!(fixture.prints(&args), said);

    let no_resume = ["task", "no-resume", "1"];
    let said = "task 1 waits for you now, and Nook does not resume it by itself\n";
    assert_eq!(fixture.prints(&no_resume), said);
    let task = fixture.details(1);
    assert_eq!(task["next_start"], Value::Null);
    assert_eq!(task["no_resume"], "declined");
    let listed = fixture.prints(&["status"]);
    let why = "no resume by itself: you turned that off";
    assert!(listed.contains(why), "{listed}");

    let again = fixture.refused(&no_resume);
    let refused = "does not wait for the end of a usage limit";
    assert!(again.contains(refused), "{again}");

    // It stops at the limit again, and that is a new one to wait for.
    fixture.nook(&["task", "resume", "1"], 0);
    fixture.wait_for(1, |task| {
        task["runs"] == 2 && task["next_start"]["why"] == "limit_over"
    });
}

#[test]
fn a_limit_that_is_over_resumes_the_task_once_and_not_in_circles() {
    // The recorded end is over.
    let fixture = at_a_limit_until("1793595600");
    fixture.run("fake");
    let task = fixture.wait_for(1, |task| task["no_resume"] == "same_limit");
    assert_eq!(task["runs"], 2);
    assert_eq!(task["state"], "error");
    assert_eq!(task["next_start"], Value::Null);
    // It is no automatic retry, and there is no `[retry]`.
    assert_eq!(task["auto_retries"], Value::Null);
    let why = "nook resumed the task by itself after: usage limit";
    assert_eq!(task["began_again"], json!([why]));
    let one = fixture.prints(&["status", "1"]);
    let said = "no resume by itself: it stopped at the same limit again";
    assert!(one.contains(said), "{one}");
}

#[test]
fn codex_that_stops_at_a_limit_says_so_too() {
    let fixture = CliProject::new(Cli::Codex);
    fixture.agent.will_fail("", OF_CODEX);

    let listed = fixture.run("fake");
    assert!(listed.contains("usage limit"), "{listed}");
    assert!(!listed.contains(FAILED), "{listed}");

    // The fake agent does not answer the question for the usage.
    let terminal = fixture.open(&[], 40, 140);
    let expected = "codex  ! limit reached, no agent can work until Jan 1";
    terminal.wait_for_text(LONG, expected);
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "The usage limit ends Jan 1");
}

#[test]
fn another_failure_and_another_agent_say_what_they_said_before() {
    let fixture = CliProject::new(Cli::ClaudeCode);
    let limit = RECORDED.replace("1793595600", "4102488000");
    // The text for people alone proves nothing.
    let other = r#"{"type":"assistant","message":{"content":[]}}"#;
    for (agent, transcript) in [("fake", other), ("plain", &limit)] {
        fixture.agent.will_fail(SAID, transcript);
        let listed = fixture.run(agent);
        assert!(listed.contains(FAILED), "{agent}: {listed}");
        assert!(!listed.contains("usage limit"), "{agent}: {listed}");
    }

    let terminal = fixture.open(&[], 40, 140);
    let shown = terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        text.contains(FAILED).then_some(text)
    });
    assert!(!shown.contains("limit"), "{shown}");
}
