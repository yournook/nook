//! Tests of the tokens that nook records for each run, with fake agents that tell them as the real
//! ones do.

mod common;

use common::bash;
use common::project::{CliProject, NOOK, Project};
use nook_test_support::{Cli, FakeCli, TempHome, wait_until_exists};
use serde_json::{Value, json};
use std::fs::File;
use std::path::Path;

/// An answer of Claude Code with this `input`, 10 tokens read from the cache, and 5 of output. It
/// is in two lines.
fn answer(id: &str, input: u64) -> String {
    let usage = json!({
        "input_tokens": input,
        "cache_read_input_tokens": 10,
        "cache_creation_input_tokens": 0,
        "output_tokens": 5,
    });
    let message = json!({ "id": id, "model": "m", "stop_reason": "end_turn", "usage": usage });
    let line = json!({ "type": "assistant", "timestamp": "{now}", "message": message });
    format!("{line}\n{line}\n")
}

/// What Claude Code adds at the end: the sums over so many `answers` of the conversation.
fn sums(answers: u64, input: u64, cost: f64) -> String {
    let of_model = json!({
        "inputTokens": input,
        "cacheReadInputTokens": 10 * answers,
        "cacheCreationInputTokens": 0,
        "outputTokens": 5 * answers,
    });
    let line =
        json!({ "type": "cost-state", "totalCostUSD": cost, "modelUsage": { "m": of_model } });
    format!("{line}\n")
}

fn fixture(cli: Cli, args: &str) -> CliProject {
    let home = TempHome::new();
    let agent = FakeCli::write_to(&home.path().join("agent"), cli);
    agent.will_call(&[bash("echo x >> bad")]);
    agent.configure(home.path(), "true", Path::new(NOOK), true);
    let settings = format!(
        "[[agent]]\nname = \"fake\"\nkind = \"{}\"\ncommand = \"{{home}}/agent/agent.sh\"\n\
         args = [{args}\"--\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"test ! -e bad\"\n",
        cli.kind().name()
    );
    let project = Project::create(home, &[], &settings);
    CliProject { project, agent }
}

fn exactly(count: u64) -> Value {
    json!({ "count": count, "is_exact": true })
}

fn at_least(count: u64) -> Value {
    json!({ "count": count, "is_exact": false })
}

impl CliProject {
    /// Ends once the checks of this `run` have failed too.
    fn again(&self, how: &str, run: u32) {
        self.nook(&["task", how, "1"], 0);
        self.wait_for(1, |task| task["runs"] == run && task["state"] == "failed");
    }

    /// Of each run, with what it was started for.
    fn totals(&self) -> Vec<(String, Value)> {
        let details = self.details(1);
        let runs = details["agent_runs"].as_array().unwrap().iter();
        runs.map(|run| {
            let purpose = run["purpose"].as_str().unwrap().to_owned();
            (purpose, run["tokens"]["total"].clone())
        })
        .collect()
    }

    fn sum(&self) -> Value {
        self.details(1)["tokens"]["total"].clone()
    }
}

/// #607: "Resumed conversations must not be counted twice", and what a run was started for stands
/// next to its tokens.
#[test]
fn each_run_has_its_own_tokens_and_the_task_has_the_sum() {
    let fixture = fixture(Cli::ClaudeCode, "\"--print\", ");
    fixture
        .agent
        .will_use(&(answer("msg_1", 100) + &sums(1, 100, 0.25)));
    fixture.nook(&["run", "do it", "--wait"], 4);
    fixture
        .agent
        .will_use(&(answer("msg_2", 1) + &sums(2, 101, 1.0)));
    fixture.again("resume", 2);

    let totals = [("first", 115), ("resume", 16)];
    let totals = totals.map(|(purpose, total)| (purpose.to_owned(), exactly(total)));
    assert_eq!(fixture.totals(), totals);
    let task = fixture.details(1);
    assert_eq!(
        task["tokens"],
        json!({
            "total": exactly(131),
            "input": exactly(101),
            "input_has_cache": false,
            "cache_read": exactly(20),
            "cache_written": exactly(0),
            "output": exactly(10),
            // The agent said nothing about it.
            "reasoning": null,
            "cost_micro_usd": exactly(1_000_000),
        })
    );

    // A new conversation of an agent that tells nothing.
    fixture.agent.will_use("");
    fixture.again("retry", 3);
    let totals = fixture.totals();
    assert_eq!(totals[2], ("retry".to_owned(), Value::Null));
    assert_eq!(fixture.sum(), at_least(131));
}

/// #607: "Also for runs that fail, are stopped, or hit the usage limit, as far as told".
#[test]
fn an_agent_that_did_not_end_by_itself_has_used_at_least_what_it_told() {
    let fixture = fixture(Cli::ClaudeCode, "\"--print\", ");
    let go = wait_until_exists(&format!("'{}'", fixture.path("go").display()));
    let waits = format!("touch '{}'; {go}", fixture.path("taken").display());
    fixture.agent.will_call(&[bash(&waits)]);
    fixture
        .agent
        .will_use(&(answer("msg_1", 100) + &sums(1, 100, 0.25)));
    fixture.nook(&["run", "do it"], 0);
    fixture.wait_for_file("taken");
    // It still runs, so nobody knows.
    assert_eq!(fixture.totals(), [("first".to_owned(), Value::Null)]);
    fixture.nook(&["task", "stop", "1"], 0);
    fixture.wait_for(1, |task| task["state"] == "error");
    assert_eq!(fixture.totals(), [("first".to_owned(), at_least(115))]);
}

#[test]
fn an_agent_that_failed_has_used_what_it_told() {
    let fixture = fixture(Cli::ClaudeCode, "\"--print\", ");
    fixture.agent.will_use(&answer("msg_1", 100));
    fixture.agent.will_fail("no\n", &sums(1, 100, 0.25));
    fixture.nook(&["run", "do it", "--wait"], 5);
    assert_eq!(fixture.totals(), [("first".to_owned(), exactly(115))]);
}

/// The gates and the retry do not depend on it either.
#[test]
fn a_transcript_without_an_end_does_not_hold_up_the_task() {
    let fixture = fixture(Cli::ClaudeCode, "\"--print\", ");
    fixture.agent.will_use(&answer("msg_1", 100));
    let go = wait_until_exists(&format!("'{}'", fixture.path("go").display()));
    let waits = format!(
        "touch '{}'; {go}; echo x > added",
        fixture.path("taken").display()
    );
    fixture.agent.will_call(&[bash(&waits)]);
    fixture.nook(&["run", "do it"], 0);
    fixture.wait_for_file("taken");
    let files = std::fs::read_dir(fixture.path("agent")).unwrap();
    let mut files = files.map(|entry| entry.unwrap().path());
    let transcript = files.find(|path| {
        path.extension().is_some_and(|it| it == "jsonl")
            && path.to_string_lossy().contains("conversation-")
    });
    let transcript = File::options()
        .write(true)
        .open(transcript.unwrap())
        .unwrap();
    // Without a byte on the disk.
    transcript.set_len(1 << 40).unwrap();
    fixture.put("go", "");
    fixture.wait_for(1, |task| task["state"] == "passed");
    assert_eq!(fixture.totals(), [("first".to_owned(), at_least(115))]);
}

#[test]
fn the_next_daemon_counts_the_tokens_of_an_agent_whose_daemon_was_killed() {
    let fixture = fixture(Cli::ClaudeCode, "\"--print\", ");
    let go = wait_until_exists(&format!("'{}'", fixture.path("go").display()));
    let waits = format!("touch '{}'; {go}", fixture.path("taken").display());
    fixture.agent.will_call(&[bash(&waits)]);
    fixture
        .agent
        .will_use(&(answer("msg_1", 100) + &sums(1, 100, 0.25)));
    fixture.nook(&["run", "do it"], 0);
    fixture.wait_for_file("taken");
    fixture.kill_daemon();
    // The daemon answers before it has read them.
    let task = fixture.wait_for(1, |task| {
        task["state"] == "error" && !task["tokens"]["total"].is_null()
    });
    assert_eq!(task["tokens"]["total"], at_least(115));
}

#[test]
fn codex_and_opencode_tell_their_tokens_too() {
    let usage = json!({
        "input_tokens": 100,
        "cached_input_tokens": 60,
        "cache_write_input_tokens": 10,
        "output_tokens": 5,
        "reasoning_output_tokens": 2,
    });
    let payload = json!({ "response_id": "resp_1", "usage": usage });
    let line = json!({ "type": "token_usage_record", "timestamp": "{now}", "payload": payload });
    let of_codex = fixture(
        Cli::Codex,
        "\"exec\", \"--json\", \"--sandbox\", \"workspace-write\", ",
    );
    of_codex.agent.will_use(&format!("{line}\n"));

    let tokens = json!({
        "input": 30, "output": 3, "reasoning": 2, "cache": { "read": 60, "write": 10 },
    });
    let of_title = json!({
        "input": 20, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 },
    });
    let of_step = json!({
        "input": 10, "output": 3, "reasoning": 2, "cache": { "read": 60, "write": 10 },
    });
    let lines = [
        ("session.usage.updated", 0.125, &of_title),
        ("session.renamed", 0.0, &Value::Null),
        ("session.step.ended", 0.375, &of_step),
        ("session.usage.updated", 0.5, &tokens),
    ];
    let lines = lines.map(|(kind, cost, tokens)| {
        let data = json!({
            "sessionID": "ses_1", "assistantMessageID": "msg_1", "cost": cost, "tokens": tokens,
        });
        format!("{}\n", json!({ "type": kind, "data": data }))
    });
    let of_opencode = fixture(Cli::OpenCode, "\"run\", \"--standalone\", ");
    of_opencode.agent.will_use(&lines.concat());

    for (fixture, cost) in [(of_codex, Value::Null), (of_opencode, exactly(500_000))] {
        fixture.nook(&["run", "do it", "--wait"], 4);
        let expected = json!({
            "total": exactly(105),
            "input": exactly(30),
            "input_has_cache": false,
            "cache_read": exactly(60),
            "cache_written": exactly(10),
            "output": exactly(5),
            "reasoning": exactly(2),
            "cost_micro_usd": cost,
        });
        assert_eq!(fixture.details(1)["tokens"], expected);
    }
}
