//! Stands in for Claude Code, see `Cli::ClaudeCode` in `nook-test-support`. What it does with hooks is
//! what docs/agent-behavior.md describes in 1.1 to 1.4, and with its conversations in 1.6.

use std::env::{current_dir, var};
use std::fs::{self, metadata};
use std::path::Path;
use std::process::{Command, exit};

use serde_json::{Value, json};

use crate::files::{append, code, decode, matches, open, read, said_in, shell, write};
use crate::{fail, say};

/// What it was started with.
#[derive(Default)]
struct Options {
    settings: Option<String>,
    session: Option<String>,
    resumed: Option<String>,
    said: Option<String>,
}

impl Options {
    /// Only the last `--settings` counts, and what is no option is the prompt.
    fn of(args: &[String]) -> Self {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--" => {
                    options.said = args.next_back().or(options.said.as_ref()).cloned();
                    break;
                }
                "--settings" => options.settings = args.next().cloned(),
                "--session-id" => options.session = args.next().cloned(),
                "--resume" => options.resumed = args.next().cloned(),
                _ if arg.starts_with('-') => {}
                _ => options.said = Some(arg.clone()),
            }
        }
        options
    }
}

struct Claude {
    /// Where the test says what it is to do, and it says what it did.
    dir: String,
    session: String,
    /// The hooks in its settings, by their event.
    hooks: Value,
}

pub(crate) fn run(args: &[String]) {
    let Some((dir, args)) = args.split_first() else {
        fail("claude needs a directory");
    };
    // The home that keeps its login. Without the variable, it uses the one that it finds by itself.
    let home = var("CLAUDE_CONFIG_DIR").unwrap_or_else(|_| "default".to_owned());
    if args.first().is_some_and(|arg| arg == "auth") {
        sign_in_or_out(dir, &home, args.get(1).is_some_and(|arg| arg == "logout"));
    }
    let asks_usage = args.iter().any(|arg| arg == "/usage");
    let homes = if asks_usage { "asked-homes" } else { "homes" };
    append(format!("{dir}/{homes}"), format!("{home}\n"));
    // The board asks it for the usage while it also runs for a task. It knows none, and must not make
    // the calls of the task a second time.
    if asks_usage {
        exit(1);
    }
    let options = Options::of(args);
    let resumed = options.resumed.is_some();
    let session = begin(dir, &home, &options);
    let settings = options.settings.unwrap_or_else(|| "{}".to_owned());
    let is_text = settings.trim_start().starts_with('{');
    let settings = decode(&if is_text { settings } else { read(settings) });
    let has_none = settings["disableAllHooks"] == true;
    let claude = Claude {
        dir: dir.clone(),
        session,
        hooks: if has_none {
            Value::Null
        } else {
            settings["hooks"].clone()
        },
    };
    claude.work(resumed, options.said.as_deref());
}

fn sign_in_or_out(dir: &str, home: &str, is_out: bool) -> ! {
    if home == "default" {
        fail("it would change the login of the user");
    }
    let login = format!("{home}/.credentials.json");
    if is_out {
        append(format!("{dir}/signed-out"), format!("{home}\n"));
        if Path::new(&format!("{dir}/cannot-sign-out")).exists() {
            exit(1);
        }
        let _ = fs::remove_file(login);
        exit(0);
    }
    say("Visit https://example.com/login?code=secret-code\nPaste code here > ");
    let mut code = String::new();
    let _ = std::io::stdin().read_line(&mut code);
    say("secret-answer\n");
    // It can have stored something before it fails.
    fs::write(&login, "secret-login").unwrap_or_else(|error| fail(format!("{login}: {error}")));
    exit(i32::from(!code.starts_with("yes")))
}

/// The ID of its conversation, which it remembers as 1.6 describes. It ends here if it cannot go on in
/// that.
fn begin(dir: &str, home: &str, options: &Options) -> String {
    let refuse = |why: &str| -> ! {
        eprintln!("{why}");
        exit(1)
    };
    let is_there = |name: &str| Path::new(&format!("{dir}/{name}")).exists();
    let given = options.resumed.as_ref().or(options.session.as_ref());
    let session = given.map_or("fake", String::as_str);
    let transcript = format!("conversation-{session}.jsonl");
    // A conversation belongs to the account in which it began.
    let account = format!("account-{session}");
    if options.resumed.is_some() {
        let is_empty = metadata(format!("{dir}/{transcript}")).map_or(true, |it| it.len() == 0);
        if is_empty || is_there("forgets") {
            refuse(&format!("No conversation found with session ID: {session}"));
        }
        if is_there(&account) && read(format!("{dir}/{account}")) != format!("{home}\n") {
            refuse("Failed to resume session: This session was started with another account");
        }
    } else if options.session.is_some() && is_there(&transcript) {
        refuse(&format!("Error: Session ID {session} is already in use."));
    }
    if !is_there(&account) {
        append(format!("{dir}/{account}"), format!("{home}\n"));
    }
    if fs::remove_file(format!("{dir}/refuses")).is_ok() {
        refuse("Not logged in");
    }
    session.to_owned()
}

impl Claude {
    fn file(&self, name: &str) -> String {
        format!("{}/{name}", self.dir)
    }

    fn transcript(&self) -> String {
        self.file(&format!("conversation-{}.jsonl", self.session))
    }

    fn work(&self, resumed: bool, said: Option<&str>) {
        let source = if resumed { "resume" } else { "startup" };
        self.run_hooks("SessionStart", json!({ "source": source }));
        if let Some(said) = said {
            let line = json!({ "type": "user", "message": { "content": said } });
            append(self.transcript(), format!("{line}\n"));
        }
        let record = fs::read(self.transcript()).unwrap_or_default();
        let record = String::from_utf8_lossy(&record);
        let remembered = said_in(&record, |line| &line["message"]["content"]);
        write(self.file("remembered.json"), remembered.to_string());
        let mut results = Vec::new();
        for call in decode(&read(self.file("calls.json")))
            .as_array()
            .into_iter()
            .flatten()
        {
            let (tool, input) = (&call[0], &call[1]);
            let with = |key: &str, value: &str| {
                let id = format!("call-{}", results.len() + 1);
                let mut call = json!({ "tool_name": tool, "tool_input": input, "tool_use_id": id });
                if !key.is_empty() {
                    call[key] = value.into();
                }
                call
            };
            let refusal = self.run_hooks("PreToolUse", with("", ""));
            if refusal.is_none() {
                let command = input["command"].as_str().unwrap_or_default();
                if tool != "Bash" || shell(command) == Some(0) {
                    let input = with("tool_response", "what the tool printed");
                    self.run_hooks("PostToolUse", input);
                } else {
                    let input = with("error", "what the tool printed");
                    self.run_hooks("PostToolUseFailure", input);
                }
            }
            results.push(json!([tool, refusal]));
        }
        write(self.file("results.json"), Value::from(results).to_string());
        if Path::new(&self.file("failure")).exists() {
            append(self.transcript(), read(self.file("transcript.jsonl")));
            say(read(self.file("failure")));
            exit(1);
        }
    }

    /// Runs the hooks of the event with this input, and returns why the first one blocks, if one does.
    fn run_hooks(&self, event: &str, mut input: Value) -> Option<String> {
        input["session_id"] = self.session.as_str().into();
        input["hook_event_name"] = event.into();
        input["cwd"] = current_dir().unwrap_or_default().to_string_lossy().into();
        input["transcript_path"] = self.transcript().into();
        write(self.file("input.json"), input.to_string());
        let tool = input["tool_name"].as_str().unwrap_or_default();
        let groups = self.hooks[event].as_array().into_iter().flatten();
        let groups = groups.filter(|group| {
            let matcher = group["matcher"].as_str().unwrap_or("*");
            matcher == "*" || matches(matcher, tool, true)
        });
        let hooks = groups.flat_map(|group| group["hooks"].as_array().into_iter().flatten());
        let refusals: Vec<String> = hooks.filter_map(|hook| self.refusal(hook)).collect();
        refusals.into_iter().next()
    }

    /// Why the hook blocks the operation, or nothing.
    fn refusal(&self, hook: &Value) -> Option<String> {
        let command = hook["command"].as_str().unwrap_or_default();
        let told = self.file("stderr");
        let errors = fs::File::create(&told).unwrap_or_else(|error| fail(error));
        let mut shell = Command::new("/bin/sh");
        shell
            .args(["-c", command])
            .stdin(open(self.file("input.json")));
        match code(shell.stderr(errors).status()) {
            Some(2) => Some(read(told)),
            Some(0) => None,
            _ if hook["onFailure"] == "block" => {
                Some("failed; blocking because onFailure is \"block\"".to_owned())
            }
            _ => None,
        }
    }
}
