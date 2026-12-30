//! Stands in for Codex, see `Cli::Codex` in `nook-test-support`. What it does with hooks is what
//! docs/agent-behavior.md describes in 2.1 to 2.5, and with its conversations in 2.6. It works out the
//! hash of a hook by itself, so that a hook with a wrong one is skipped as Codex would do.
//!
//! `codex <dir> trust` trusts the hooks in the configuration of the user, as they can do on the first
//! screen of Codex.

use std::collections::BTreeMap;
use std::env::{current_dir, var};
use std::fs::{self, File, create_dir_all};
use std::hash::{BuildHasher as _, RandomState};
use std::io::{IsTerminal as _, copy, sink, stdin};
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::files::{append, code, matches, open, read, said_in, shell, write};
use crate::{fail, say};

/// What Codex calls the hooks that are in its arguments.
const FLAGS: &str = "/<session-flags>/config.toml";

const EVENTS: [(&str, &str); 3] = [
    ("PostToolUse", "post_tool_use"),
    ("PreToolUse", "pre_tool_use"),
    ("SessionStart", "session_start"),
];

/// A hook in a configuration for an event.
struct Hook {
    key: String,
    hash: String,
    matcher: String,
    itself: Value,
}

/// What it was started with.
#[derive(Default)]
struct Options {
    /// The configuration of its `-c`.
    given: Value,
    is_exec: bool,
    is_alone: bool,
    is_json: bool,
    resumed: Option<String>,
    said: Option<String>,
}

impl Options {
    fn of(args: &[String]) -> Self {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--" => {
                    options.said = args.next_back().or(options.said.as_ref()).cloned();
                    break;
                }
                "--sandbox" => {
                    args.next();
                }
                "--json" => options.is_json = true,
                "--no-daemon" => options.is_alone = true,
                "exec" => options.is_exec = true,
                "resume" => options.resumed = args.next().cloned(),
                "-c" | "--config" => {
                    let setting = args.next().and_then(|it| it.split_once('='));
                    let (key, value) = setting.unwrap_or_else(|| fail("-c needs a value"));
                    // It splits the key at every dot, also inside quotes.
                    let mut place = &mut options.given;
                    for part in key.split('.') {
                        place = &mut place[part];
                    }
                    *place = toml(&format!("value = {value}"))["value"].take();
                }
                _ if arg.starts_with('-') => {}
                _ => options.said = Some(arg.clone()),
            }
        }
        options
    }
}

struct Codex {
    /// Where the test says what it is to do, and it says what it did.
    dir: String,
    session: String,
    transcript: String,
    /// The hooks of the user and those of its arguments, as far as they are trusted.
    hooks: BTreeMap<&'static str, Vec<Hook>>,
}

pub(crate) fn run(args: &[String]) {
    let Some((dir, args)) = args.split_first() else {
        fail("codex needs a directory");
    };
    let first = args.first().map(String::as_str);
    // The board asks it for the usage while it also runs for a task. It knows none, and must not make
    // the calls of the task a second time.
    if first == Some("app-server") {
        exit(1);
    }
    let set = |name| var(name).ok().filter(|it| !it.is_empty());
    let home = set("CODEX_HOME");
    let home = home.unwrap_or_else(|| format!("{}/.codex", set("HOME").unwrap_or_default()));
    let file = format!("{home}/config.toml");
    let is_there = Path::new(&file).exists();
    let user = if is_there {
        toml(&read(&file))
    } else {
        Value::Null
    };
    if first == Some("trust") {
        for hook in EVENTS.iter().flat_map(|it| hooks_in(&user, &file, *it)) {
            let (key, hash) = (json!(hook.key), hook.hash);
            append(
                &file,
                format!("[hooks.state.{key}]\ntrusted_hash = \"{hash}\"\n"),
            );
        }
        return;
    }
    let mut options = Options::of(args);
    // It waits for the end of the input before it starts.
    if options.is_exec && !stdin().is_terminal() {
        let _ = copy(&mut stdin(), &mut sink());
    }
    let refuses = format!("{dir}/refuses");
    if Path::new(&refuses).exists() {
        let first = read(&refuses);
        if !first.is_empty() {
            shell(&first);
        }
        fs::remove_file(&refuses).unwrap_or_else(|error| fail(error));
        eprintln!("Not logged in");
        exit(1);
    }
    // It takes what is no UUID for a name. If there is none of this name, it starts a new one.
    options.resumed = options.resumed.filter(|it| is_uuid(it));
    let (session, transcript) = conversation(dir, &home, options.resumed.as_deref());
    if options.is_json {
        let started = json!({ "type": "thread.started", "thread_id": session });
        say(format!("{started}\n"));
    }
    // Nobody knows whether the hooks of a run reach a server that is already there.
    if !options.is_exec && !options.is_alone {
        options.given = Value::Null;
    }
    let is_trusted = |hook: &Hook| {
        // Those of its arguments win.
        let state = |config: &Value| config["hooks"]["state"].get(&hook.key).cloned();
        let state = state(&options.given).or_else(|| state(&user));
        state.is_some_and(|it| it["trusted_hash"] == hook.hash.as_str())
    };
    let hooks = EVENTS.map(|event| {
        let of_user = hooks_in(&user, &file, event).into_iter();
        let all = of_user.chain(hooks_in(&options.given, FLAGS, event));
        (event.0, all.filter(is_trusted).collect())
    });
    let codex = Codex {
        dir: dir.clone(),
        session,
        transcript,
        hooks: hooks.into(),
    };
    codex.work(&options);
}

fn toml(text: &str) -> Value {
    toml::from_str(text).unwrap_or_else(|error| fail(format!("{error}: {text}")))
}

/// Every hook in `config`, which is from `source`, for an event with the name in the configuration and
/// the one in a key.
fn hooks_in(config: &Value, source: &str, (event, name): (&str, &str)) -> Vec<Hook> {
    let mut found = Vec::new();
    let groups = config["hooks"][event].as_array().into_iter().flatten();
    for (at, group) in groups.enumerate() {
        let matcher = &group["matcher"];
        let hooks = group["hooks"].as_array().into_iter().flatten();
        found.extend(hooks.enumerate().map(|(number, hook)| Hook {
            key: format!("{source}:{name}:{at}:{number}"),
            hash: hash(name, matcher, hook),
            matcher: matcher.as_str().unwrap_or_default().to_owned(),
            itself: hook.clone(),
        }));
    }
    found
}

fn hash(event: &str, matcher: &Value, hook: &Value) -> String {
    let mut normal = json!({ "async": false, "timeout": 600 });
    for (key, value) in hook.as_object().into_iter().flatten() {
        normal[key] = value.clone();
    }
    let mut form = json!({ "event_name": event, "hooks": [normal] });
    if !matcher.is_null() {
        form["matcher"] = matcher.clone();
    }
    format!("sha256:{:x}", Sha256::digest(sorted(form).to_string()))
}

/// The same with the keys of each object in order, which `serde_json` keeps as they came if any
/// program that is built with this one wants that.
fn sorted(value: Value) -> Value {
    match value {
        Value::Array(items) => items.into_iter().map(sorted).collect(),
        Value::Object(items) => {
            let items: BTreeMap<_, _> = items.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            Value::Object(items.into_iter().collect::<Map<_, _>>())
        }
        other => other,
    }
}

fn is_uuid(text: &str) -> bool {
    let is_hex = |part: &str| part.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let parts: Vec<&str> = text.split('-').collect();
    parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|it| is_hex(it))
}

/// The ID and the record of the conversation `resumed`, or of a new one, whose ID it chooses itself.
fn conversation(dir: &str, home: &str, resumed: Option<&str>) -> (String, String) {
    let sessions = format!("{home}/sessions");
    if let Some(session) = resumed {
        let end = format!("-{session}.jsonl");
        let found = record_with(Path::new(&sessions), &end, 3);
        if let Some(found) = found.filter(|_| !Path::new(&format!("{dir}/forgets")).exists()) {
            return (session.to_owned(), found.to_string_lossy().into_owned());
        }
        eprintln!(
            "Error: thread/resume: thread/resume failed: no rollout found for thread id {session} \
             (code -32600)"
        );
        exit(1);
    }
    let random = RandomState::new();
    let [one, two] = [1, 2].map(|it| random.hash_one(it));
    let session = format!(
        "{:08x}-{:04x}-7{:03x}-8{:03x}-{:012x}",
        one >> 32,
        one >> 16 & 0xffff,
        one & 0xfff,
        two >> 48 & 0xfff,
        two & 0xffff_ffff_ffff
    );
    // The standard library does not know the time zone of the user.
    let date = Command::new("/bin/date")
        .arg("+%Y/%m/%d %Y-%m-%dT%H-%M-%S")
        .output();
    let date = date.unwrap_or_else(|error| fail(error)).stdout;
    let date = String::from_utf8_lossy(&date);
    let (day, time) = { date.trim().split_once(' ') }.unwrap_or_else(|| fail("no date"));
    let day = format!("{sessions}/{day}");
    create_dir_all(&day).unwrap_or_else(|error| fail(format!("{day}: {error}")));
    let transcript = format!("{day}/rollout-{time}-{session}.jsonl");
    let meta = json!({ "type": "session_meta", "payload": { "id": session } });
    append(&transcript, format!("{meta}\n"));
    (session, transcript)
}

/// The record whose name has this `end`, so many directories below `dir`.
fn record_with(dir: &Path, end: &str, below: usize) -> Option<PathBuf> {
    let mut paths = fs::read_dir(dir).ok()?.flatten().map(|entry| entry.path());
    if below > 0 {
        return paths.find_map(|path| record_with(&path, end, below - 1));
    }
    paths.find(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("rollout-") && name.ends_with(end)
    })
}

impl Codex {
    fn file(&self, name: &str) -> String {
        format!("{}/{name}", self.dir)
    }

    fn work(&self, options: &Options) {
        let is_new = options.resumed.is_none();
        let source = if is_new { "startup" } else { "resume" };
        self.run_hooks("SessionStart", json!({ "source": source }));
        if let Some(said) = &options.said {
            let line = json!({ "type": "user", "message": said });
            append(&self.transcript, format!("{line}\n"));
        }
        let remembered = said_in(&read(&self.transcript), |line| &line["message"]);
        write(self.file("remembered.json"), remembered.to_string());
        let mut results = Vec::new();
        let calls = crate::files::decode(&read(self.file("calls.json")));
        for call in calls.as_array().into_iter().flatten() {
            let (tool, input) = (&call[0], &call[1]);
            let call = json!({
                "turn_id": "turn-1",
                "tool_name": tool,
                "tool_input": input,
                "tool_use_id": format!("call-{}", results.len() + 1),
            });
            let refusal = self.run_hooks("PreToolUse", call.clone());
            if refusal.is_none() {
                if tool == "Bash" {
                    shell(input["command"].as_str().unwrap_or_default());
                }
                self.run_hooks("PostToolUse", call);
            }
            results.push(json!([tool, refusal]));
        }
        if Path::new(&self.file("says")).exists() {
            let mut says = read(self.file("says"));
            if options.is_json {
                let item = json!({ "id": "item_1", "type": "agent_message", "text": says });
                says = json!({ "type": "item.completed", "item": item }).to_string();
            }
            say(format!("{says}\n"));
        }
        write(self.file("results.json"), Value::from(results).to_string());
        if Path::new(&self.file("failure")).exists() {
            append(&self.transcript, read(self.file("transcript.jsonl")));
            say(read(self.file("failure")));
            exit(1);
        }
    }

    /// Runs the trusted hooks of the event with this input, and returns why the first one blocks, if
    /// one does. It says nothing about the others.
    fn run_hooks(&self, event: &str, mut input: Value) -> Option<String> {
        input["session_id"] = self.session.as_str().into();
        input["transcript_path"] = self.transcript.as_str().into();
        input["hook_event_name"] = event.into();
        input["cwd"] = current_dir().unwrap_or_default().to_string_lossy().into();
        input["model"] = "mock-model".into();
        input["permission_mode"] = "default".into();
        write(self.file("input.json"), input.to_string());
        let tool = input["tool_name"].as_str().unwrap_or_default();
        let hooks = self.hooks[event].iter().filter(|hook| {
            ["", "*"].contains(&hook.matcher.as_str()) || matches(&hook.matcher, tool, false)
        });
        let refusals: Vec<String> = hooks.filter_map(|it| self.refusal(&it.itself)).collect();
        refusals.into_iter().next()
    }

    /// Why the hook blocks the operation, or nothing. Codex puts "Command blocked by `PreToolUse` hook: "
    /// in front of it for the agent.
    fn refusal(&self, hook: &Value) -> Option<String> {
        let shell = var("SHELL").ok().filter(|it| !it.is_empty());
        let mut command = Command::new(shell.as_deref().unwrap_or("/bin/sh"));
        command
            .arg("-lc")
            .arg(hook["command"].as_str().unwrap_or_default());
        command.stdin(open(self.file("input.json")));
        let [said, told] = ["stdout", "stderr"].map(|name| self.file(name));
        let output = |path| File::create(path).unwrap_or_else(|error| fail(error));
        command.stdout(output(&said)).stderr(output(&told));
        let code = code(command.status());
        let (said, told) = (read(said), read(told));
        // Without a reason, a code of 2 blocks nothing.
        if code == Some(2) {
            return Some(told).filter(|told| !told.trim().is_empty());
        }
        let is_object = |text: &str| serde_json::from_str::<Map<String, Value>>(text).is_ok();
        if code == Some(0) && (said.trim().is_empty() || is_object(&said)) {
            return None;
        }
        let blocks = hook["onFailure"] == "block";
        let failed =
            "PreToolUse hook failed. This hook is configured to block continuation on failure.";
        blocks.then(|| failed.to_owned())
    }
}
