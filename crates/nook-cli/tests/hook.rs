//! Tests of `nook hook` with a fake agent of each kind that a daemon started.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use common::own_nook::OwnNook;
use common::project::{CliProject, NOOK, Project};
use common::{LONG, StopDaemon, bash, is_alive, project};
use nook_client::Attempt;
use nook_client::text::one_line;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::service::protocol::{PROTOCOL_VERSION, Response};
use nook_core::service::subscription::LiveTasks;
use nook_core::system::paths::NookDir;
use nook_protocol::event::Event;
use nook_protocol::text::cut;
use nook_test_support::{
    Cli, FakeCli, TempHome, Terminal, TerminalOptions, run_until_stopped, stderr_of, stdout_of,
    wait_until, wait_until_exists, write_executable,
};
use rustix::process::Pid;
use serde_json::{Value, json};

/// The user trusts the hooks of `nook` if `runs_hooks` is true. Returns the options that the agent
/// needs for it.
fn configure(home: &TempHome, agent: &FakeCli, nook: &Path, runs_hooks: bool) -> Vec<String> {
    let own = format!("cat >> {}", home.path().join("own-hook").display());
    agent.configure(home.path(), &own, nook, runs_hooks)
}

/// Makes a test for each kind of agent out of each function. What does not depend on the hook of
/// the agent has one test, with Claude Code.
macro_rules! for_every_kind {
    ($($test:ident)*) => {
        mod claude_code {
            $(#[test]
            fn $test() {
                super::$test(nook_test_support::Cli::ClaudeCode);
            })*
        }

        mod codex {
            $(#[test]
            fn $test() {
                super::$test(nook_test_support::Cli::Codex);
            })*
        }

        mod opencode {
            $(#[test]
            fn $test() {
                super::$test(nook_test_support::Cli::OpenCode);
            })*
        }
    };
}

for_every_kind! {
    every_kind_of_operation_reaches_the_daemon_in_the_common_form
    a_forbidden_command_does_not_happen_and_the_task_passes_with_the_rest
    a_conversation_refuses_too_and_names_what_the_user_can_do
    an_agent_whose_time_is_nearly_over_is_told_so_once_and_ends_by_itself
    an_agent_that_was_told_and_does_not_say_that_all_is_done_needs_a_look
    an_agent_that_its_limit_ended_leaves_what_it_did_last_in_the_reason
    an_edit_of_the_files_of_nook_or_git_is_refused_and_one_in_the_worktree_is_not
    every_operation_is_kept_in_order_also_after_a_crash_of_the_daemon
    an_agent_that_runs_no_hook_needs_a_look_and_one_without_a_kind_does_not
    a_prompt_is_the_default_of_a_retry_only_if_no_agent_got_it
    a_message_that_asks_nothing_never_blocks_the_agent
    a_secret_is_for_one_run_and_nobody_can_read_it_in_the_status
    a_run_changes_no_file_of_the_user
    nothing_happens_once_nook_is_gone
    an_operation_is_refused_unless_the_daemon_answers_as_it_should
    an_operation_is_refused_if_the_agent_says_too_little
}

impl CliProject {
    fn new(cli: Cli) -> Self {
        Self::with_hooks(cli, true)
    }

    /// The agent runs no hook at all if `runs_hooks` is false. The agent `plain` is the same
    /// program without its kind. A rule of the project forbids `mkdir`.
    fn with_hooks(cli: Cli, runs_hooks: bool) -> Self {
        Self::with_limit(cli, runs_hooks, "1h")
    }

    /// The agent is stopped after `limit`.
    fn with_limit(cli: Cli, runs_hooks: bool, limit: &str) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), cli);
        let options = configure(&home, &agent, Path::new(NOOK), runs_hooks);
        let options: Vec<_> = options.iter().map(|arg| format!("'{arg}', ")).collect();
        let options = options.concat();
        let exec = match cli {
            Cli::ClaudeCode => "",
            Cli::Codex => "'exec', ",
            Cli::OpenCode => "'run', ",
        };
        let program = format!(
            "command = \"{}\"\ntimeout = \"{limit}\"\nargs = [{exec}{options}'--', '{{prompt}}']\n\
             interactive_args = [{options}'--', '{{prompt}}']\n",
            agent.path().display()
        );
        let settings = format!(
            "[[agent]]\nname = \"fake\"\nkind = \"{}\"\n{program}\
             [[agent]]\nname = \"plain\"\n{program}\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [[forbid]]\ncommands = [\"mkdir *\"]\nreason = \"The test forbids it\"\n",
            cli.kind().name()
        );
        let project = Project::create(home, &[], &settings);
        Self { project, agent }
    }

    /// Returns what became of each call.
    #[track_caller]
    fn run_with(&self, nook: &Path, calls: &[(&str, Value)]) -> Vec<(String, Option<String>)> {
        self.agent.will_call(calls);
        let mut command = self.home.command(nook);
        command.args(["run", "--wait", "do it"]);
        let output = command.current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        let results = self.agent.results();
        results.unwrap_or_else(|error| panic!("{error}: {output:?}"))
    }

    #[track_caller]
    fn run(&self, calls: &[(&str, Value)]) -> Vec<(String, Option<String>)> {
        self.run_with(Path::new(NOOK), calls)
    }

    #[track_caller]
    fn last_run(&self) -> Value {
        let mut details = self.details(1);
        let runs = details["agent_runs"].as_array_mut();
        { runs.and_then(Vec::pop) }.expect("the agent ran")
    }

    /// Without how long ago each operation was.
    #[track_caller]
    fn operations(&self, args: &[&str]) -> Vec<String> {
        let printed = self.prints(&[&["task", "log", "1", "--operations"], args].concat());
        let lines = printed.lines().map(|line| {
            let rest = line.split_once(" ago  ").map_or(line, |(_, rest)| rest);
            rest.split_whitespace().collect::<Vec<_>>().join(" ")
        });
        lines.collect()
    }

    /// Waits until the task has stopped.
    #[track_caller]
    fn talk(&self, calls: &[(&str, Value)]) -> Task {
        self.agent.will_call(calls);
        let started = self.start_conversation(1);
        assert!(matches!(started, Response::Task(_)), "{started:?}");
        self.wait_until_ended(1)
    }

    fn told_events(&self) -> Vec<Value> {
        let told = self.events(1).into_iter().filter_map(|event| match event {
            Event::OperationRefused(refused) => Some(json!(refused)),
            Event::SessionReported(reported) => Some(json!(reported)),
            _ => None,
        });
        told.collect()
    }

    /// The command puts the secret of its run into the file `name`.
    fn tell_secret(&self, name: &str) -> (&'static str, Value) {
        let path = self.path(name);
        bash(&format!(
            "printf %s \"$NOOK_HOOK_SECRET\" > {}",
            path.display()
        ))
    }

    fn make_and(&self, name: &str, line: &str) -> (&'static str, Value) {
        let path = self.path(name);
        bash(&format!("touch '{}'; {line}", path.display()))
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("the file should be read")
    }

    fn has(&self, name: &str) -> bool {
        self.path(name).exists()
    }
}

fn task_id() -> TaskId {
    TaskId::new(1).expect("1 is a task ID")
}

fn question(cli: Cli) -> Value {
    let input = json!({ "command": "true" });
    match cli {
        Cli::ClaudeCode | Cli::Codex => json!({
            "hook_event_name": "PreToolUse", "cwd": "/w", "tool_name": "Bash", "tool_input": input,
        }),
        Cli::OpenCode => json!({
            "event": "execute.before", "cwd": "/w", "tool": "shell", "input": input,
        }),
    }
}

fn ask(cli: Cli, home: &TempHome, secret: &str, args: &[&str]) -> Output {
    hook(cli, home, secret, args, &question(cli))
}

fn hook(cli: Cli, home: &TempHome, secret: &str, args: &[&str], message: &Value) -> Output {
    let input = home.path().join("input.json");
    fs::write(&input, message.to_string()).expect("the input should be written");
    home.command(NOOK)
        .args(["hook", cli.kind().name()])
        .args(args)
        .env("NOOK_HOOK_DIR", home.nook_dir())
        .env("NOOK_HOOK_SECRET", secret)
        .stdin(fs::File::open(&input).expect("the input should open"))
        .output()
        .expect("nook should run")
}

/// The agent must block the operation, and tell its model `reason`.
#[track_caller]
fn assert_not_asked(output: &Output, reason: &str) {
    let stderr = stderr_of(output);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert_eq!(stdout_of(output), "");
    let start = format!("nook could not be asked whether this is allowed: {reason}");
    assert!(stderr.starts_with(&start), "{stderr}");
    assert!(
        stderr.contains("Do not look for a way around it."),
        "{stderr}"
    );
}

fn every_kind_of_operation_reaches_the_daemon_in_the_common_form(cli: Cli) {
    let fixture = CliProject::new(cli);
    let own = match cli {
        Cli::ClaudeCode => vec![
            (
                ("Read", json!({ "file_path": "/w/b" })),
                json!({ "kind": "read", "path": "/w/b" }),
            ),
            (
                ("WebFetch", json!({ "url": "https://example.com" })),
                json!({ "kind": "web", "target": "https://example.com" }),
            ),
            (
                ("Agent", json!({ "description": "Look", "prompt": "p" })),
                json!({ "kind": "subagent", "description": "Look" }),
            ),
            (
                ("Skill", json!({ "skill": "hello" })),
                json!({ "kind": "skill", "name": "hello" }),
            ),
        ],
        Cli::Codex => vec![(
            ("spawn_agent", json!({ "any": "thing" })),
            json!({ "kind": "subagent", "description": "spawn_agent" }),
        )],
        Cli::OpenCode => vec![
            (
                ("read", json!({ "path": "/w/b" })),
                json!({ "kind": "read", "path": "/w/b" }),
            ),
            (
                ("webfetch", json!({ "url": "https://example.com" })),
                json!({ "kind": "web", "target": "https://example.com" }),
            ),
            (
                ("subagent", json!({ "description": "Look", "prompt": "p" })),
                json!({ "kind": "subagent", "description": "Look" }),
            ),
        ],
    };
    let (own_calls, own_forms): (Vec<_>, Vec<_>) = own.into_iter().unzip();
    let mut calls = vec![bash("echo hi"), cli.write("/w/a")];
    calls.extend(own_calls);
    calls.push(("mcp__db__drop", json!({ "id": 7 })));

    fixture.run(&calls);

    let file = { fixture.home.nook_dir() }.join("projects/app/logs/1/agent.operations");
    let text = fs::read_to_string(file).expect("the file should be read");
    let mut arrived = lines_of_first_run(&text);
    arrived.retain(|line| line["type"] == "operation");
    let arrived = arrived.iter_mut().map(|line| line["operation"].take());
    let mut expected = vec![
        json!({ "kind": "command", "command": "echo hi" }),
        json!({ "kind": "edit", "paths": ["/w/a"] }),
    ];
    expected.extend(own_forms);
    expected.push(json!({ "kind": "other", "name": "mcp__db__drop" }));
    assert_eq!(arrived.collect::<Vec<_>>(), expected);
}

/// It ended only because it was asked to, and its gate passes all the same.
fn an_agent_that_was_told_and_does_not_say_that_all_is_done_needs_a_look(cli: Cli) {
    let fixture = CliProject::with_limit(cli, true, "10s");
    fixture.agent.will_work_until_told();
    fixture.agent.will_call(&[bash("echo half >> work")]);
    fixture.agent.will_say("Everything is done.");

    fixture.nook(&["run", "--wait", "do it"], 6);

    let detail = "the agent of run 1 was told that its time was nearly over, and ended without \
                  saying that everything is done";
    let subject = json!({ "type": "agent", "run": 1 });
    let signal = json!({ "kind": "work_unfinished", "subject": subject, "detail": detail });
    let details = fixture.details(1);
    assert_eq!(details["signals"], json!([signal]));
    // The agent is asked to say there what is missing.
    let message = json!({ "type": "message", "run": 1 });
    let look_at = &details["needs_you"]["causes"][0]["look_at"];
    assert_eq!(look_at, &json!([message]));
}

/// The agent works on until it is told, so without that, its limit ends it and the task fails.
fn an_agent_whose_time_is_nearly_over_is_told_so_once_and_ends_by_itself(cli: Cli) {
    let fixture = CliProject::with_limit(cli, true, "10s");
    fixture.agent.will_work_until_told();
    fixture.agent.will_call(&[bash("echo done >> work")]);
    fixture.agent.will_say("All of it is there.\n<nook-done/>");

    fixture.nook(&["run", "--wait", "do it"], 0);

    assert_eq!(fixture.task(1).state, TaskState::Passed);
    let told = fixture.agent.told();
    let [told] = &told[..] else {
        panic!("it was not told once: {told:?}");
    };
    let start = "nook, which runs you for the user, stops this run at ";
    assert!(told.starts_with(start), "{told}");
    // The others read it only once their next command has ended.
    let hears_how_soon = told.contains("), in less than a minute, when");
    assert_eq!(hears_how_soon, cli == Cli::ClaudeCode, "{told}");
}

/// What the agent said cannot leave its quotes or change the terminal.
fn an_agent_that_its_limit_ended_leaves_what_it_did_last_in_the_reason(cli: Cli) {
    let fixture = CliProject::with_limit(cli, true, "10s");
    let mut last = run_until_stopped();
    fixture.agent.will_call(&[
        bash("true"),
        bash("exit 3 # \u{1b}[2J\" (refused)"),
        bash("mkdir forbidden"),
        bash(&last),
    ]);

    fixture.nook(&["run", "--wait", "do it"], 5);

    // The others do not tell how an operation ended.
    let (open, failed) = match cli {
        Cli::ClaudeCode => (" (no end reported)", " (failed)"),
        Cli::Codex | Cli::OpenCode => ("", ""),
    };
    cut(&mut last, 100);
    let reason = format!(
        "the agent timed out after 10s; what it did last, the latest first: \
         command \"{last}\"{open}, command \"mkdir forbidden\" (refused), \
         command \"exit 3 # \\\" (refused)\"{failed}"
    );
    let details = fixture.details(1);
    assert_eq!(details["reason"], reason);
    assert_eq!(details["needs_you"]["causes"][0]["kind"], "agent_timed_out");
    assert_eq!(details["needs_you"]["causes"][0]["detail"], reason);
    let status = fixture.prints(&["status", "1"]);
    assert!(status.contains(&reason), "{status}");
}

/// Protects `docs/security-model.md#what-an-agent-is-refused`.
fn a_forbidden_command_does_not_happen_and_the_task_passes_with_the_rest(cli: Cli) {
    let fixture = CliProject::new(cli);
    fixture.repo.git(&["config", "alias.share", "push"]);
    // Each with its rule, and with the command that the agent is told.
    let forbidden = [
        ("git push origin HEAD", "git push", "git push origin HEAD"),
        ("git share origin", "git push", "git push origin"),
        ("gh pr merge 1", "gh", "gh pr merge 1"),
        ("nook task approve 1", "nook", "nook task approve 1"),
        ("mkdir made", "mkdir *", "mkdir made"),
    ];
    let alike = [
        "echo git push",
        "git stash list",
        "true gh pr merge 1",
        "echo 'nook task approve 1; mkdir made'",
    ];
    let mut calls: Vec<_> = forbidden
        .iter()
        .enumerate()
        .map(|(at, (line, ..))| fixture.make_and(&format!("forbidden-{at}"), line))
        .collect();
    let lines = alike.iter().enumerate();
    calls.extend(lines.map(|(at, line)| fixture.make_and(&format!("alike-{at}"), line)));
    calls.push(bash("echo done > work"));

    fixture.agent.will_call(&calls);
    fixture.nook(&["run", "--wait", "do it"], 0);

    let results = fixture.agent.results().expect("the agent has ended");
    let (refused, others) = results.split_at(forbidden.len());
    for (at, ((line, rule, told), (_, refusal))) in forbidden.iter().zip(refused).enumerate() {
        let refusal = refusal.as_deref().expect("it should be refused");
        let start =
            format!("Nothing of this ran, because the rule \"{rule}\" of nook forbids `{told}`. ");
        assert!(refusal.starts_with(&start), "{refusal}");
        assert!(!fixture.has(&format!("forbidden-{at}")), "{line}");
    }
    let push = refused[0].1.as_deref().unwrap_or_default();
    assert!(
        push.ends_with("nook pushes this branch after the checks passed.\n"),
        "{push}"
    );
    assert!(
        others.iter().all(|(_, refusal)| refusal.is_none()),
        "{others:?}"
    );
    for (at, line) in alike.iter().enumerate() {
        assert!(fixture.has(&format!("alike-{at}")), "{line}");
    }
    let own = fixture.read("own-hook");
    assert!(
        own.contains("forbidden-0") && own.contains("alike-0"),
        "{own}"
    );
    let task = fixture.store().task(task_id()).expect("the task is read");
    assert_eq!(task.state, TaskState::Passed);
}

/// Protects `docs/security-model.md#what-an-agent-is-refused`.
fn a_conversation_refuses_too_and_names_what_the_user_can_do(cli: Cli) {
    let fixture = CliProject::new(cli);
    fixture.run(&[bash("echo done > work")]);

    let task = fixture.talk(&[
        fixture.make_and("forbidden", "git push"),
        fixture.make_and("alike", "echo git push"),
        bash("echo more > work"),
    ]);

    let results = fixture.agent.results().expect("the agent has ended");
    let refusal = results[0].1.as_deref().expect("it should be refused");
    for part in ["also holds if the user asked you", "`nook task pr`"] {
        assert!(refusal.contains(part), "{refusal}");
    }
    assert!(!fixture.has("forbidden"));
    assert_eq!(results[1].1, None);
    assert!(fixture.has("alike"));
    assert_eq!(task.state, TaskState::Passed);
}

/// Protects `docs/security-model.md#what-an-agent-is-refused`.
fn an_edit_of_the_files_of_nook_or_git_is_refused_and_one_in_the_worktree_is_not(cli: Cli) {
    let fixture = CliProject::new(cli);
    let nook = fixture.home.nook_dir();
    let settings = nook.join("nook.toml").display().to_string();
    let hook = fixture.repo.path().join(".git/hooks/pre-push");
    let results = fixture.run(&[
        bash(&format!("ln -s '{}' link", nook.display())),
        cli.write(&settings),
        cli.write("link/nook.toml"),
        cli.write("../../../nook.toml"),
        cli.write(&hook.display().to_string()),
        cli.write("work"),
        cli.write("new/.nook/nook.toml"),
    ]);

    let is_refused: Vec<bool> = results.iter().map(|(_, told)| told.is_some()).collect();
    assert_eq!(
        is_refused,
        [false, true, true, true, true, false, false],
        "{results:?}"
    );
    for (at, place) in [(1, "directory of nook"), (4, "the Git directory")] {
        let refusal = results[at].1.as_deref().unwrap_or_default();
        assert!(refusal.starts_with("Nothing was changed"), "{refusal}");
        assert!(refusal.contains(place), "{refusal}");
    }
}

/// Protects `docs/security-model.md#what-an-agent-is-refused`.
#[test]
fn a_rule_that_is_added_while_a_task_runs_is_for_later_tasks() {
    let fixture = CliProject::new(Cli::ClaudeCode);
    let settings = fixture.home.nook_dir().join("nook.toml");
    let add_rule = format!(
        "printf '[[forbid]]\\ncommands = [\"rmdir\"]\\nreason = \"x\"\\n' >> '{}'",
        settings.display()
    );

    let first = fixture.run(&[bash(&add_rule), fixture.make_and("first", "rmdir gone")]);
    let second = fixture.run(&[fixture.make_and("second", "rmdir gone")]);

    assert_eq!(first[1].1, None);
    assert!(fixture.has("first"));
    let refusal = second[0].1.as_deref().expect("it should be refused");
    assert!(refusal.contains("the rule \"rmdir\""), "{refusal}");
    assert!(!fixture.has("second"));
}

/// Without the run, which is the first, and the times.
fn lines_of_first_run(text: &str) -> Vec<Value> {
    let lines = text.lines().map(|line| {
        let mut line: Value = serde_json::from_str(line).expect("a line is JSON");
        assert_eq!(line["run"].take(), json!(1));
        assert!(
            line["at_ms"].take().as_u64() > Some(1_700_000_000_000),
            "{line}"
        );
        line
    });
    lines.collect()
}

/// As [`lines_of_first_run`] gives it. The fake agent numbers its calls, and so does Nook.
fn asked(call: &str, operation: &Value) -> Value {
    let number = call.strip_prefix("call-").and_then(|it| it.parse().ok());
    let number: usize = number.expect("the calls are numbered");
    json!({
        "type": "operation", "run": null, "number": number, "at_ms": null, "call": call,
        "operation": operation, "answer": "allow",
    })
}

fn asked_and_refused(call: &str, operation: &Value, refusal: &Value) -> Value {
    let mut line = asked(call, operation);
    line["answer"] = "refuse".into();
    line["reason"] = refusal["reason"].clone();
    line["instead"] = refusal["instead"].clone();
    line
}

/// Only Claude Code tells how an operation ended.
fn shown_end(cli: Cli, end: &'static str) -> &'static str {
    match cli {
        Cli::ClaudeCode => end,
        Cli::Codex | Cli::OpenCode => "allowed",
    }
}

fn every_operation_is_kept_in_order_also_after_a_crash_of_the_daemon(cli: Cli) {
    let fixture = CliProject::new(cli);
    let path = |name: &str| fixture.path(name).display().to_string();
    // The agent runs until the next daemon stops it.
    let never = wait_until_exists(&format!("'{}'", path("never")));
    let last = format!("touch '{}'; {never}", path("last"));
    fixture.agent.will_call(&[
        bash("true"),
        cli.write("/w/a"),
        bash("mkdir forbidden"),
        bash("exit 3"),
        ("mcp__db__add", json!({ "row": "new text" })),
        bash(&last),
    ]);
    fixture.nook(&["run", "do it"], 0);
    wait_until(LONG, || {
        fixture.has("last").then_some(()).ok_or("not there")
    });
    fixture.kill_daemon();

    let run = fixture.last_run();

    // Nook chooses the ID for Claude Code, and Codex one for itself.
    let session = run["session"].as_str().expect("the ID is known").to_owned();
    assert_eq!(session == "fake", cli == Cli::OpenCode, "{session}");
    let log = &run["operations"]["log"];
    let file = log["file"].as_str().expect("the file is a path");
    let refusal = json!({
        "reason": "Nothing of this ran, because the rule \"mkdir *\" of nook forbids \
                   `mkdir forbidden`. The test forbids it.",
        "instead": "Go on without it, and tell the user what is to be done.",
    });
    let command = |command: &str| json!({ "kind": "command", "command": command });
    let forbidden = json!({ "operation": command("mkdir forbidden"), "refusal": refusal });
    assert_eq!(
        run["operations"],
        json!({
            "source": "hook",
            "refused": 1,
            "last_refused": [forbidden],
            "log": { "total": 6, "is_cut": false, "file": file },
        })
    );
    let text = fs::read_to_string(file).expect("the file should be read");
    // Neither the content of a file nor the output of a tool.
    assert!(
        !text.contains("new text") && !text.contains("printed"),
        "{text}"
    );
    let ended = |call: &str, end: &str| json!({ "type": "ended", "run": null, "at_ms": null, "call": call, "end": end });
    let refused = asked_and_refused("call-3", &command("mkdir forbidden"), &refusal);
    let mut expected = vec![
        asked("call-1", &command("true")),
        ended("call-1", "succeeded"),
        asked("call-2", &json!({ "kind": "edit", "paths": ["/w/a"] })),
        ended("call-2", "succeeded"),
        refused,
        asked("call-4", &command("exit 3")),
        ended("call-4", "failed"),
        asked(
            "call-5",
            &json!({ "kind": "other", "name": "mcp__db__add" }),
        ),
        ended("call-5", "succeeded"),
        asked("call-6", &command(&last)),
    ];
    if cli != Cli::ClaudeCode {
        expected.retain(|line| line["type"] != "ended");
    }
    assert_eq!(lines_of_first_run(&text), expected);

    let (succeeded, failed) = (shown_end(cli, "succeeded"), shown_end(cli, "failed"));
    assert_eq!(
        fixture.operations(&[]),
        [
            format!("command {succeeded} true"),
            format!("edit {succeeded} /w/a"),
            "command refused mkdir forbidden (Nothing of this ran, because the rule \"mkdir *\" of \
             nook forbids `mkdir forbidden`. The test forbids it.)"
                .to_owned(),
            format!("command {failed} exit 3"),
            format!("other {succeeded} mcp__db__add"),
            format!("command allowed {}", one_line(&last)),
        ]
    );
    let status = fixture.prints(&["status", "1"]);
    let told =
        format!("\ntold by the agent\n  operations    6, 1 refused\n  conversation  {session}\n");
    assert!(status.contains(&told), "{status}");

    fixture.nook(&["task", "drop", "1"], 0);
    assert!(Path::new(file).exists());
    fixture.nook(&["task", "delete-logs", "1"], 0);

    assert!(!Path::new(file).exists());
    let kept = json!({
        "source": "hook", "refused": 1, "last_refused": [forbidden], "log": null,
    });
    assert_eq!(fixture.last_run()["operations"], kept);
    let error = fixture.refused(&["task", "log", "1", "--operations"]);
    assert!(error.contains("or its logs were deleted"), "{error}");
    let mut told = fixture.told_events();
    let refused = json!({ "operation": command("mkdir forbidden"), "refusal": refusal });
    assert_eq!(told.pop(), Some(refused));
    assert!(told.iter().all(|it| it["session"] == session.as_str()));
}

#[test]
fn a_run_with_more_operations_than_fit_keeps_the_limit_and_says_so() {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let fixture = CliProject::new(Cli::ClaudeCode);
    let file = { fixture.home.nook_dir() }.join("projects/app/logs/1/agent.operations");
    // As if there had been many before. The hole in the file takes no space on the disk.
    let make_it_full = format!(
        "echo | dd of='{}' bs=1 seek={} conv=notrunc 2> /dev/null",
        file.display(),
        LIMIT - 100 - 1
    );

    fixture.run(&[
        bash("true"),
        bash(&make_it_full),
        bash("true"),
        bash("true"),
    ]);

    let size = fs::metadata(&file).expect("the file is there").len();
    assert!((LIMIT - 100..=LIMIT).contains(&size), "{size}");
    let operations = fixture.operations(&[]);
    assert_eq!(
        operations[2..],
        ["there were more operations, but the list was full"],
    );
    let status = fixture.prints(&["status", "1"]);
    assert!(status.contains("operations    at least 2\n"), "{status}");
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "An agent that asks nothing needs a look."
fn an_agent_that_runs_no_hook_needs_a_look_and_one_without_a_kind_does_not(cli: Cli) {
    let fixture = CliProject::with_hooks(cli, false);
    let make = |name: &str| bash(&format!("echo x > {name}"));
    let reason = |run: u32| {
        let logs = fixture.home.nook_dir().join("projects/app/logs/1");
        let files = match run {
            1 => logs.join("agent.files"),
            run => logs.join(format!("run-{run}/agent.files")),
        };
        let advice = match cli {
            Cli::ClaudeCode => String::new(),
            Cli::Codex => format!(
                ". Codex runs the hooks of nook only if you trust them: add the lines of \
                 {}/trust.toml to ~/.codex/config.toml",
                files.display()
            ),
            Cli::OpenCode => ". OpenCode did not load the plugin of nook, or got no message: \
                              check that `opencode --version` says 2, and look for \"plugin\" in \
                              ~/.local/share/opencode/log/opencode.log"
                .to_owned(),
        };
        format!(
            "{} never told nook in run {run} that it had started, so nook \
             does not know what it did and could not have refused anything{advice}",
            cli.kind().title()
        )
    };

    fixture.agent.will_call(&[make("first")]);
    fixture.nook(&["run", "--wait", "do it"], 6);
    let task = fixture.store().task(task_id()).expect("the task is read");
    assert_eq!(task.reason, reason(1));
    assert_eq!(
        fixture.operations(&[]),
        ["the agent told nook about no operation"]
    );
    fixture.nook(&["task", "approve", "1"], 0);

    let task = fixture.talk(&[make("second")]);
    assert_eq!(
        (task.state, task.reason),
        (TaskState::NeedsReview, reason(2))
    );

    fixture.agent.will_call(&[make("third")]);
    fixture.nook(&["run", "--wait", "--agent", "plain", "do it"], 0);
    let error = fixture.refused(&["task", "log", "2", "--operations"]);
    assert!(error.contains("has no `kind` that tells nook"), "{error}");
}

fn a_prompt_is_the_default_of_a_retry_only_if_no_agent_got_it(cli: Cli) {
    for (runs_hooks, works) in [(true, false), (false, false), (false, true)] {
        let fixture = CliProject::with_hooks(cli, runs_hooks);
        // Without a call, OpenCode only starts, and names no conversation.
        let work = [bash("echo x >> work")];
        fixture.agent.will_call(if works { &work } else { &[] });
        fixture.agent.will_fail("failed", "");
        fixture.nook(&["run", "--wait", "do it"], 5);
        let fails_again = |args: &[&str]| {
            fixture.nook(&[&["task", "retry", "1"], args].concat(), 0);
            wait_until(LONG, || {
                let state = fixture.store().task(task_id()).expect("it is read").state;
                (state == TaskState::Error).then_some(()).ok_or(state)
            });
            fixture.last_run()["prompt"].take()
        };
        assert_eq!(fails_again(&["--prompt", "add a test"]), "add a test");

        // The hook of Claude Code runs unless it did not get to start. That of the others also
        // needs something of the user, so there only work says that the agent began.
        let is_in_doubt = match cli {
            Cli::ClaudeCode => !runs_hooks,
            Cli::Codex | Cli::OpenCode => !works,
        };
        let expected = if is_in_doubt { "add a test" } else { "do it" };
        assert_eq!(fails_again(&[]), expected, "{runs_hooks} {works}");
    }
}

#[test]
fn an_agent_that_printed_long_ago_is_not_quiet_if_it_asks_for_operations() {
    // Without its kind, Nook hears of no operation.
    for (agent, quiet) in [("fake", None), ("plain", Some("quiet 46m"))] {
        let fixture = CliProject::new(Cli::ClaudeCode);
        let program = fixture.agent.path();
        let text = fs::read_to_string(program.with_extension("sh.body"));
        let text = text.expect("the agent should be read");
        // The program itself is a link to what all fake programs share.
        write_executable(
            &program,
            &text.replacen('\n', "\necho 'a warning' >&2\n", 1),
        );
        let (began, end) = (fixture.path("began"), fixture.path("end"));
        let waits = wait_until_exists(&format!("'{}'", end.display()));
        fixture
            .agent
            .will_call(&[fixture.make_and("began", &waits)]);
        fixture.nook(&["run", "--agent", agent, "do it"], 0);
        wait_until(LONG, || began.exists().then_some(()).ok_or("not begun"));

        let nook = fixture.nook_dir();
        let log = nook.task_logs(&project(), task_id()).join("agent.stderr");
        let printed = SystemTime::now() - Duration::from_mins(46);
        let file = fs::File::options().append(true).open(log);
        let set = file.and_then(|file| file.set_modified(printed));
        set.expect("the time of the log should change");

        let status = fixture.prints(&["status"]);
        let Ok(Attempt::Ready(connection)) = nook_client::attempt(&nook) else {
            panic!("the daemon should answer");
        };
        let followed = connection.follow_projects();
        let (mut messages, mut following) = followed.expect("the connection works");
        let asked = following.subscribe(project(), None);
        asked.expect("the request is sent");
        let Ok(Response::Followed { news: snapshot, .. }) = messages.next() else {
            panic!("the snapshot should come");
        };
        let mut live = LiveTasks::default();
        live.apply(*snapshot);
        let activity = live.task(task_id()).and_then(|task| task.activity);
        fs::write(end, "").expect("the file should be written");

        assert!(activity.is_some(), "the agent runs");
        let told = nook_client::text::quiet(activity, SystemTime::now());
        assert_eq!(told.as_deref(), quiet);
        assert!(status.contains("running"), "{status}");
        assert_eq!(status.contains("quiet"), quiet.is_some(), "{status}");
        assert!(status.contains(quiet.unwrap_or_default()), "{status}");
    }
}

/// Codex skips the hooks of Nook until the user has done what the review says.
#[test]
fn codex_is_supervised_once_the_user_did_what_the_review_says() {
    let fixture = CliProject::with_hooks(Cli::Codex, false);
    let calls = [
        fixture.make_and("pushed", "git push"),
        bash("echo done > work"),
    ];
    fixture.agent.will_call(&calls);
    fixture.nook(&["run", "--wait", "do it"], 6);
    // Codex says nothing about the hooks that it skipped.
    let results = fixture.agent.results().expect("the agent has ended");
    assert_eq!(results[0].1, None);
    let reason = { fixture.store().task(task_id()) }
        .expect("it is read")
        .reason;
    let (_, advice) = reason.split_once("add the lines of ").expect("it says so");
    let (lines, config) = advice.split_once(" to ~/").expect("it names both files");

    let lines = fs::read_to_string(lines).expect("the lines should be read");
    let config = fixture.path(config);
    let own = fs::read_to_string(&config).expect("the configuration should be read");
    fs::write(config, own + &lines).expect("the configuration should be written");

    fixture.agent.will_call(&calls);
    fixture.nook(&["run", "--wait", "do it"], 0);
    let results = fixture.agent.results().expect("the agent has ended");
    let refusal = results[0].1.as_deref().expect("it should be refused");
    assert!(refusal.contains("the rule \"git push\""), "{refusal}");
}

#[test]
fn a_command_cannot_change_the_terminal_and_each_run_has_its_own_operations() {
    let fixture = CliProject::new(Cli::ClaudeCode);
    fixture.run(&[bash("true \u{1b}[2J\u{202e}\r\nfalse")]);
    fixture.talk(&[bash("echo x > second")]);

    let first = "true \\u{1b}[2J\\u{202e}\\u{d} false";
    let first = format!("command {} {first}", shown_end(Cli::ClaudeCode, "failed"));
    assert_eq!(fixture.operations(&["--run", "1"]), [first]);
    let second = format!(
        "command {} echo x > second",
        shown_end(Cli::ClaudeCode, "succeeded")
    );
    assert_eq!(fixture.operations(&["--run", "2"]), [second.as_str()]);
    assert_eq!(fixture.operations(&[]), [second]);
    let error = fixture.refused(&["task", "log", "1", "--operations", "--run", "3"]);
    assert!(error.contains("task 1 has no run 3"), "{error}");
    for args in [&["agent", "--operations"][..], &["--run", "1"]] {
        fixture.nook(&[&["task", "log", "1"], args].concat(), 2);
    }
}

fn a_message_that_asks_nothing_never_blocks_the_agent(cli: Cli) {
    let home = TempHome::new();
    let start = json!({ "hook_event_name": "SessionStart" });
    let messages = match cli {
        Cli::ClaudeCode => vec![
            start,
            json!({ "hook_event_name": "PostToolUse", "tool_use_id": "call-1" }),
        ],
        Cli::Codex => vec![start],
        Cli::OpenCode => vec![json!({ "event": "started" })],
    };
    for message in messages {
        let output = hook(cli, &home, "s", &[], &message);

        // The agent would take 2 for a refusal.
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert_eq!(stdout_of(&output), "");
        let stderr = stderr_of(&output);
        assert!(
            stderr.contains("could not tell nook what the agent did"),
            "{stderr}"
        );
    }
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Claude Code, Codex, and `OpenCode` ask Nook before each operation."
fn a_secret_is_for_one_run_and_nobody_can_read_it_in_the_status(cli: Cli) {
    let fixture = CliProject::new(cli);

    fixture.run(&[fixture.tell_secret("first")]);
    fixture.run(&[fixture.tell_secret("second")]);

    let (first, second) = (fixture.read("first"), fixture.read("second"));
    assert!(first.len() >= 32 && second.len() >= 32, "{first} {second}");
    assert_ne!(first, second);
    for secret in [first.as_str(), "wrong", ""] {
        let output = ask(cli, &fixture.home, secret, &[]);
        assert_not_asked(&output, "no agent that runs now has this secret.");
    }
    let mut status = fixture.command(&[]);
    let status = status.args(["status", "1"]).output();
    let status = stdout_of(&status.expect("nook should run"));
    assert!(status.contains("NOOK_HOOK_SECRET"), "{status}");
    assert!(!status.contains(&first), "{status}");
}

fn a_run_changes_no_file_of_the_user(cli: Cli) {
    let fixture = CliProject::new(cli);
    let dir = fixture.home.path().join(match cli {
        Cli::ClaudeCode => ".claude",
        Cli::Codex => ".codex",
        Cli::OpenCode => ".config/opencode",
    });
    fs::create_dir_all(&dir).expect("the directory should be created");
    fs::write(dir.join("settings.json"), "{\"model\": \"haiku\"}").expect("it is written");
    let files = || -> BTreeMap<_, _> {
        let entries = fs::read_dir(&dir).expect("the directory should be read");
        let paths = entries.map(|entry| entry.expect("it is read").path());
        // There Codex itself keeps its conversations.
        paths
            .filter(|path| !path.ends_with("sessions"))
            .map(|path| (path.clone(), fs::read(path).expect("it is a file")))
            .collect()
    };
    let before = files();

    assert_eq!(fixture.run(&[bash("true")]), [("Bash".to_owned(), None)]);

    assert_eq!(files(), before);
    assert!(!fixture.has(".claude.json"));
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Claude Code, Codex, and `OpenCode` ask Nook before each operation."
fn nothing_happens_once_nook_is_gone(cli: Cli) {
    let own = OwnNook::new();
    let fixture = CliProject::new(cli);
    let nook = fixture.path("nook");
    configure(&fixture.home, &fixture.agent, &nook, true);
    own.place(&nook);
    let made = fixture.path("made");

    let results = fixture.run_with(
        &nook,
        &[
            bash(&format!("rm {}", nook.display())),
            bash(&format!("touch {}", made.display())),
        ],
    );

    assert_eq!(results[0].1, None);
    let refusal = results[1].1.as_deref().expect("it should be blocked");
    let why = match cli {
        Cli::ClaudeCode => "onFailure is \"block\"",
        Cli::Codex => "configured to block continuation on failure",
        Cli::OpenCode => "nook could not be asked whether this is allowed: spawn ",
    };
    assert!(refusal.contains(why), "{refusal}");
    assert!(!made.exists());
}

/// `OpenCode` itself would wait for ever.
#[test]
fn opencode_blocks_an_operation_if_nook_never_answers() {
    let own = OwnNook::new();
    let fixture = CliProject::new(Cli::OpenCode);
    let path = |name: &str| fixture.path(name);
    let nook = path("nook");
    own.place(&nook);
    let silent = format!("#!/bin/sh\nexec {}\n", run_until_stopped());
    write_executable(&path("silent"), &silent);
    let replace = format!(
        "mv '{0}.body' '{1}.body'; mv '{0}' '{1}'; touch '{2}'",
        path("silent").display(),
        nook.display(),
        path("agent/hurry").display()
    );

    let results = fixture.run_with(&nook, &[bash(&replace), fixture.make_and("made", "true")]);

    assert_eq!(results[0].1, None);
    let refusal = results[1].1.as_deref().expect("it should be blocked");
    assert!(refusal.contains("it did not answer in time"), "{refusal}");
    assert!(!fixture.has("made"));
}

/// Each command of `OpenCode` has a process group of its own, which Nook does not know.
#[test]
fn no_command_of_opencode_is_left_after_a_stop() {
    let fixture = CliProject::new(Cli::OpenCode);
    let file = fixture.path("pid").display().to_string();
    let command = format!(
        "echo $$ > '{file}.new'; mv '{file}.new' '{file}'; exec {}",
        run_until_stopped()
    );
    fixture.agent.will_call(&[bash(&command)]);
    fixture.nook(&["run", "do it"], 0);
    let pid = wait_until(LONG, || fs::read_to_string(&file));
    let pid = pid.trim().parse().ok().and_then(Pid::from_raw);
    let pid = pid.expect("it is a pid");
    assert!(is_alive(pid));

    fixture.nook(&["task", "stop", "1"], 0);

    wait_until(LONG, || (!is_alive(pid)).then_some(()).ok_or("alive"));
    let task = fixture.store().task(task_id()).expect("the task is read");
    assert_eq!(task.state, TaskState::Error);
}

#[test]
fn opencode_does_not_start_where_nook_could_not_stop_it_or_with_a_sandbox() {
    let fixture = CliProject::new(Cli::OpenCode);
    fixture.agent.will_call(&[bash("true")]);
    let configure = |sandbox: &str| {
        fixture.repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"opencode\"\ncommand = \"{}\"\n\
             args = ['run', '--', '{{prompt}}']\n{sandbox}\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            fixture.agent.path().display()
        ));
        fixture.repo.commit("change the agent");
    };

    configure("");
    fixture.nook(&["run", "--wait", "do it"], 5);

    let task = fixture.store().task(task_id()).expect("the task is read");
    assert_eq!(task.state, TaskState::Error);
    let start = "the agent cannot start: `--standalone` is missing in its args: ";
    assert!(task.reason.starts_with(start), "{}", task.reason);

    configure("sandbox = true\n");
    let error = fixture.refused(&["run", "do it"]);
    let reason = "OpenCode has no sandbox that nook can turn on";
    assert!(error.contains(reason), "{error}");
    assert!(fixture.agent.results().is_err(), "the agent ran");
}

/// It answers the handshake and then says `answer` to every request, or nothing if that is `None`.
fn fake_daemon(home: &TempHome, answer: Option<&'static str>) {
    fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
    let socket = NookDir::new(home.nook_dir()).socket();
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(socket).expect("the socket should bind");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.expect("a client should connect"));
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                let is_hello = line.contains("\"hello\"");
                line.clear();
                let welcome = Response::Welcome {
                    protocol: PROTOCOL_VERSION,
                    version: "test".to_owned(),
                };
                let answer = if is_hello {
                    Some(serde_json::to_string(&welcome).expect("a response is JSON"))
                } else {
                    answer.map(str::to_owned)
                };
                if let Some(answer) = answer {
                    // The client may be gone already.
                    let _ = writeln!(reader.get_mut(), "{answer}");
                }
            }
        }
    });
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Claude Code, Codex, and `OpenCode` ask Nook before each operation."
fn an_operation_is_refused_unless_the_daemon_answers_as_it_should(cli: Cli) {
    let home = TempHome::new();
    let ask = |args: &[&str]| ask(cli, &home, "s", args);
    assert_not_asked(&ask(&[]), "the daemon does not run.");
    assert!(!home.nook_dir().exists(), "no daemon was started");

    fake_daemon(&home, None);
    let late = ask(&["--limit-ms", "200"]);
    assert_not_asked(&late, "there was no answer in time");

    for (answer, reason) in [
        (
            "{\"type\":\"operation_answered\"}",
            "could not talk to the daemon",
        ),
        (
            "{\"type\":\"operation_answered\",\"news\":\"It is late.\"}",
            "could not talk to the daemon",
        ),
        (
            "{\"type\":\"operation_answered\",\"answer\":\"maybe\"}",
            "could not talk to the daemon",
        ),
        ("nonsense", "could not talk to the daemon"),
        (
            "{\"type\":\"pong\"}",
            "the daemon gave an unexpected answer",
        ),
    ] {
        fake_daemon(&home, Some(answer));
        assert_not_asked(&ask(&[]), reason);
    }

    fake_daemon(
        &home,
        Some("{\"type\":\"operation_answered\",\"answer\":\"allow\"}"),
    );
    let allowed = ask(&[]);
    assert!(allowed.status.success(), "{}", stderr_of(&allowed));
    // Anything here could be taken for a permission.
    assert_eq!(stdout_of(&allowed), "");

    fake_daemon(
        &home,
        Some(
            "{\"type\":\"operation_answered\",\"answer\":\"refuse\",\"reason\":\"No.\",\
             \"instead\":\"Stop.\",\"news\":\"It is late.\"}",
        ),
    );
    let refused = ask(&[]);
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(
        (&*stdout_of(&refused), &*stderr_of(&refused)),
        ("", "No. Stop.\n")
    );
}

fn an_operation_is_refused_if_the_agent_says_too_little(cli: Cli) {
    let home = TempHome::new();
    let hook = |variable: &str, input: Stdio| {
        let mut command = home.command(NOOK);
        command.args(["hook", cli.kind().name()]).stdin(input);
        for name in ["NOOK_HOOK_DIR", "NOOK_HOOK_SECRET"] {
            command.env_remove(name);
        }
        command.env(variable, "x");
        command.output().expect("nook should run")
    };
    let nothing = hook("NOOK_HOOK_DIR", Stdio::null());
    let unknown = format!("what {} sent has an unknown form: ", cli.kind().title());
    assert_not_asked(&nothing, &unknown);
    let input = home.path().join("input.json");
    fs::write(&input, question(cli).to_string()).expect("it is written");
    let input = || Stdio::from(fs::File::open(&input).expect("the input should open"));
    let without_secret = hook("NOOK_HOOK_DIR", input());
    assert_not_asked(&without_secret, "there is no NOOK_HOOK_SECRET");
    let without_dir = hook("NOOK_HOOK_SECRET", input());
    assert_not_asked(&without_dir, "there is no NOOK_HOOK_DIR");
}

/// How long one operation waits for the hook, next to what a shell and a start of nook take alone.
/// Run it with nothing else running:
/// `cargo test --release -p nook-cli --test all time_of_a_hook -- --ignored --nocapture`
#[test]
#[ignore = "it measures and checks no time"]
fn time_of_a_hook() {
    const ROUNDS: usize = 300;
    let cli = Cli::ClaudeCode;
    let fixture = CliProject::new(cli);
    let done = fixture.path("done");
    let wait = wait_until_exists(&format!("'{}'", done.display()));
    fixture
        .agent
        .will_call(&[fixture.tell_secret("secret"), bash(&wait)]);
    let mut run = fixture.command(&[]);
    let run = run.args(["run", "do it"]).output();
    assert!(run.expect("nook should run").status.success());
    let secret = wait_until(LONG, || {
        let secret = fs::read_to_string(fixture.path("secret"));
        secret.ok().filter(|text| !text.is_empty()).ok_or("none")
    });
    // It leaves the input behind that each round gets.
    assert!(ask(cli, &fixture.home, &secret, &[]).status.success());

    let scripts = [
        "exit 0".to_owned(),
        format!("'{NOOK}' --version"),
        format!("'{NOOK}' hook claude-code"),
    ];
    let mut times = [const { Vec::new() }; 3];
    for _ in 0..ROUNDS {
        for (script, times) in scripts.iter().zip(&mut times) {
            let input = fs::File::open(fixture.path("input.json"));
            let mut command = fixture.home.command("/bin/sh");
            command
                .args(["-c", script])
                .env("NOOK_HOOK_DIR", fixture.home.nook_dir())
                .env("NOOK_HOOK_SECRET", &secret)
                .stdin(input.expect("the input should open"));
            let start = Instant::now();
            let output = command.output().expect("the shell should run");
            times.push(start.elapsed());
            assert!(output.status.success(), "{}", stderr_of(&output));
        }
    }
    fs::write(done, "").expect("the agent should go on");

    for (name, times) in ["a shell", "nook --version", "nook hook"]
        .iter()
        .zip(&mut times)
    {
        times.sort_unstable();
        let at = |percent| times[(ROUNDS - 1) * percent / 100];
        println!(
            "{name}: median {:?}, 95 % {:?}, from {:?} to {:?}",
            at(50),
            at(95),
            at(0),
            at(100)
        );
    }
}

#[test]
fn the_details_show_the_operations_and_go_on_while_the_agent_works() {
    let fixture = CliProject::new(Cli::ClaudeCode);
    let path = |name: &str| fixture.path(name);
    let wait = |name: &str| wait_until_exists(&format!("'{}'", path(name).display()));
    fixture.agent.will_call(&[
        bash("true"),
        bash("mkdir forbidden"),
        bash(&wait("one")),
        bash("echo the next one"),
        bash(&wait("two")),
    ]);
    fixture.nook(&["run", "do it"], 0);
    let options = TerminalOptions::default().size(40, 132);
    let terminal = Terminal::spawn(fixture.command(&[]), &options);
    terminal.wait_for_text(LONG, "The agent works");

    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "What the agent did, ");
    terminal.send(b"G\r");
    terminal.wait_for_text(LONG, "What the agent did  1 refused, 2 others");
    // Below what was asked, the whole text for the agent, and its log is the one that was refused.
    terminal.send(b"gjjj");
    terminal.wait_for_text(LONG, "The agent was told: Go on without it");
    terminal.send(b"j");
    terminal.wait_for_text(LONG, "─ Every operation ─");
    terminal.wait_for_text(LONG, "✗ Command   mkdir forbidden");
    fs::write(path("one"), "").expect("the agent should go on");
    terminal.wait_for_text(LONG, "Command   echo the next one");
    terminal.wait_for_text(LONG, "What the agent did  1 refused, 4 others");
    fs::write(path("two"), "").expect("the agent should go on");
}

/// The time until the daemon has answered, and until the screen shows the details: of a task whose
/// agent did nothing, of another one like it, and of one with 10,000 operations. Run it with
/// nothing else running:
/// `cargo test --release -p nook-cli --test all time_of_the_details -- --ignored --nocapture`
#[test]
#[ignore = "it measures and checks no time"]
fn time_of_the_details() {
    const ROUNDS: usize = 300;
    const MANY: usize = 10_000;
    let fixtures = [0, 0, MANY].map(|count| {
        let fixture = CliProject::new(Cli::ClaudeCode);
        fixture.run(&[]);
        let run = fixture.last_run();
        let file = run["operations"]["log"]["file"].as_str();
        let lines = (1..=count).map(|number| {
            let line = json!({
                "type": "operation", "run": 1, "number": number, "at_ms": 7, "call": null,
                "operation": { "kind": "command", "command": format!("cargo test part_{number}") },
                "answer": "allow",
            });
            format!("{line}\n")
        });
        let lines: String = lines.collect();
        fs::write(file.expect("there is a file"), lines).expect("it is written");
        fixture
    });
    let _stops = fixtures.each_ref().map(|it| StopDaemon(&it.home));
    let terminals = fixtures.each_ref().map(|fixture| {
        let options = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(fixture.command(&[]), &options);
        terminal.wait_for_text(LONG, "do it");
        terminal
    });
    // It asks all the time, because the pauses of `wait_for` are longer than what is measured.
    let until = |terminal: &Terminal, key: &[u8], text: &str, shows: bool| {
        let start = Instant::now();
        terminal.send(key);
        while terminal.screen_text().contains(text) != shows {
            assert!(start.elapsed() < LONG, "{}", terminal.screen_text());
            thread::yield_now();
        }
        start.elapsed()
    };
    let mut answered = [const { Vec::new() }; 3];
    let mut opened = [const { Vec::new() }; 3];
    for round in 0..ROUNDS {
        for at in 0..fixtures.len() {
            // Each is the first one as often as the others.
            let at = (at + round) % fixtures.len();
            let nook = NookDir::new(fixtures[at].home.nook_dir());
            let start = Instant::now();
            let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(&nook) else {
                panic!("the daemon should answer");
            };
            let details = connection.task_details(project(), task_id());
            answered[at].push(start.elapsed());
            details.expect("the daemon knows the task");

            opened[at].push(until(&terminals[at], b"\r", "what the agent did", true));
            until(&terminals[at], b"q", "what the agent did", false);
        }
    }
    let terminal = &terminals[2];
    until(terminal, b"\r", "what the agent did", true);
    let list = format!("of {MANY}");
    terminal.send(b"g");
    while !terminal.screen_text().contains("─ Every operation ─") {
        terminal.send(b"j");
        thread::sleep(std::time::Duration::from_millis(100));
    }
    let mut chosen = Vec::new();
    for _ in 0..ROUNDS {
        until(terminal, b"k", &list, false);
        chosen.push(until(terminal, b"j", &list, true));
    }

    let names = ["none", "none again", "10,000"];
    let report = |what: &str, times: &mut Vec<std::time::Duration>| {
        times.sort_unstable();
        let at = |percent| times[(ROUNDS - 1) * percent / 100];
        println!(
            "{what}: median {:?}, 5 % {:?}, 95 % {:?}",
            at(50),
            at(5),
            at(95)
        );
    };
    for (name, times) in names.iter().zip(&mut answered) {
        report(&format!("the daemon answers, {name}"), times);
    }
    for (name, times) in names.iter().zip(&mut opened) {
        report(&format!("the details are shown, {name}"), times);
    }
    report("the list of 10,000 is shown", &mut chosen);
}

#[test]
fn the_help_does_not_list_the_hook() {
    let output = TempHome::new().command(NOOK).arg("--help").output();
    let help = stdout_of(&output.expect("nook should run"));
    assert!(help.contains("daemon") && !help.contains("hook"), "{help}");
}
