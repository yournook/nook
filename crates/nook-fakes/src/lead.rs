//! A fake Claude Code for the tests of `nook lead`, of conversations, and scripts/e2e.sh. For each
//! line that a person types, it does what follows `run ` in a shell, and answers. What follows
//! `ask ` it does only after a yes. With a prompt, it is the agent of a task, and changes a file,
//! unless it has `--talks`.
//!
//! It knows nothing of rules that ask, so what follows `run ` happens at once, as after a yes of
//! the person. Its hooks and its record are in section 1.14 of docs/agent-behavior.md.

use std::cell::Cell;
use std::env::var;
use std::fs::create_dir_all;
use std::io::{BufRead as _, Write as _, stdin};
use std::process::{self, Command, Stdio};

use serde_json::{Value, json};

use crate::files::{append, code, decode, read, shell, write};
use crate::{fail, say};

/// The title while it works and while it rests, and the field for a text. A dialog has none.
const WORKS: &str = "\x1b]0;◐ fake\x07";
const RESTS: &str = "\x1b]0;✳ fake\x07────\n❯ \n────\n";
const DIALOG: &str = "\x1b]0;✳ fake\x07────\n ❯ 1. Yes\n";

#[derive(Default)]
struct Claude {
    hooks: Value,
    session: String,
    asked: Cell<u32>,
}

pub(crate) fn run(args: &[String]) {
    let mut args = args.iter();
    let (mut goes_on, mut talks) = (false, false);
    let mut claude = Claude::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" => break,
            "--settings" => {
                let settings = args.next().map(|settings| decode(&read(settings)));
                claude.hooks = settings.unwrap_or_default()["hooks"].take();
            }
            "--append-system-prompt" => drop(args.next()),
            "--session-id" => claude.session = args.next().cloned().unwrap_or_default(),
            "--resume" => {
                claude.session = args.next().cloned().unwrap_or_default();
                goes_on = true;
            }
            "--talks" => talks = true,
            _ => {}
        }
    }
    let prompt = args.next();
    if prompt.is_some() && !talks {
        write("work", "done\n");
        return;
    }
    claude.hook("SessionStart", json!({ "source": "startup" }));
    say(if goes_on { "goes on\n" } else { "is new\n" });
    say(RESTS);
    if let Some(prompt) = prompt {
        claude.does(prompt);
    }
    for line in stdin().lock().split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        claude.does(&line.replace("\u{1b}[200~", "").replace("\u{1b}[201~", ""));
    }
}

impl Claude {
    fn does(&self, line: &str) {
        say(WORKS);
        self.hook("UserPromptSubmit", json!({ "prompt": line }));
        self.record(
            "user",
            &json!(line),
            &json!({ "origin": { "kind": "human" } }),
        );
        if let Some(command) = line.strip_prefix("run ") {
            code(Command::new("sh").args(["-c", command]).status());
        }
        if let Some(command) = line.strip_prefix("ask ") {
            self.asks(command);
        }
        let answer = format!("answer to <{line}>");
        self.record(
            "assistant",
            &json!([{ "type": "text", "text": answer }]),
            &json!({}),
        );
        say(format!("{answer}\n{RESTS}"));
        self.hook("Stop", json!({}));
    }

    /// Nobody can answer in its terminal.
    fn asks(&self, command: &str) {
        self.asked.set(self.asked.get() + 1);
        // No other call of the record has it, also after the conversation went on.
        let id = format!("call-{}-{}", process::id(), self.asked.get());
        let input = json!({ "command": command });
        let call = json!([{ "type": "tool_use", "id": id, "name": "Bash", "input": input }]);
        self.record("assistant", &call, &json!({}));
        say(format!("{DIALOG}may I run <{command}>?\n"));
        let answer = self.hook(
            "PermissionRequest",
            json!({ "tool_name": "Bash", "tool_input": input }),
        );
        say(WORKS);
        let may = !answer.is_empty()
            && decode(&answer)["hookSpecificOutput"]["decision"]["behavior"] == "allow";
        if may {
            let begins = json!({ "toolUseId": id, "name": "Bash", "input": input });
            self.record("call-started", &Value::Null, &begins);
            shell(command);
        }
        let result = json!([{ "type": "tool_result", "tool_use_id": id, "is_error": !may }]);
        let decision = if may { "accept" } else { "reject" };
        let more = json!({ "permissionDecision": { "decision": decision, "source": "hook" } });
        self.record("user", &result, &more);
    }

    fn transcript(&self) -> String {
        let home = var("CLAUDE_CONFIG_DIR");
        let home = home.or_else(|_| var("HOME").map(|home| format!("{home}/.claude")));
        let dir = format!("{}/projects/fake", home.unwrap_or_else(|error| fail(error)));
        create_dir_all(&dir).unwrap_or_else(|error| fail(error));
        format!("{dir}/{}.jsonl", self.session)
    }

    fn record(&self, kind: &str, content: &Value, more: &Value) {
        let mut line = more.clone();
        line["type"] = kind.into();
        line["timestamp"] = "2027-01-02T09:17:22.576Z".into();
        if !content.is_null() {
            line["message"] = json!({ "content": content });
        }
        append(self.transcript(), format!("{line}\n"));
    }

    /// Returns what the hooks print.
    fn hook(&self, event: &str, mut input: Value) -> String {
        input["hook_event_name"] = event.into();
        input["session_id"] = self.session.as_str().into();
        input["cwd"] = "/".into();
        input["transcript_path"] = self.transcript().into();
        let groups = self.hooks[event].as_array().into_iter().flatten();
        let hooks = groups.flat_map(|group| group["hooks"].as_array().into_iter().flatten());
        let mut printed = String::new();
        for hook in hooks {
            let command = hook["command"].as_str().unwrap_or_default();
            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", command]).stdin(Stdio::piped());
            shell.stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = shell.spawn().unwrap_or_else(|error| fail(error));
            if let Some(mut stdin) = child.stdin.take() {
                // A hook may end without reading it.
                let _ = stdin.write_all(input.to_string().as_bytes());
            }
            let output = child.wait_with_output();
            let output = output.unwrap_or_else(|error| fail(error));
            printed.push_str(&String::from_utf8_lossy(&output.stdout));
        }
        printed
    }
}
