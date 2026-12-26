//! How Claude Code asks Nook before each operation, and how it says that it has started and
//! how an operation ended, see sections 1.1 to 1.4 of `docs/agent-behavior.md`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{ClaudeCode, reads, resume, sandbox};
use crate::operation::{end_hook_command, hook_command, path_in, tell_by_code, text_of, unknown};
use crate::options::{WithValue, take};
use crate::sandbox::check_programs;
use crate::text::last_bytes;
use crate::{
    Arg, Hook, Message, Operation, OperationEnd, Refusal, Said, Start, StartContext, Told,
};

/// `"permissionDecision": "allow"` would also let through what the user's `--allowedTools` does
/// not, so it is never an answer.
pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
    is_often_silent: false,
    send_back: Some(send_back),
};

const SETTINGS: WithValue = WithValue {
    short: None,
    long: "--settings",
};

/// The name of the file with the settings of the run.
const FILE: &str = "settings.json";

/// How many seconds Claude Code waits for `nook hook`, which gives up earlier by itself.
const TIMEOUT: u32 = 10;

/// How many seconds longer it waits than `nook hook` does when it is about to end.
const END_MARGIN: u64 = 5;

/// How many bytes of its last message Nook gets. That is far more than Nook looks at, and still
/// fits into one request if each of them has to be escaped.
const MESSAGE_LIMIT: usize = 128 * 1024;

/// The events that only tell Nook something. The agent goes on if their hook fails.
const REPORTS: [&str; 3] = ["SessionStart", "PostToolUse", "PostToolUseFailure"];

/// Starts Claude Code with the hook in its settings, and with the sandbox if there is one.
/// They are in a file, because the arguments are recorded and other users can list them, and
/// the settings of the user can have secrets in them.
pub(super) fn start(context: &StartContext<'_>) -> Result<Start, String> {
    let mut user = context.args.to_vec();
    // Claude Code uses only the last one.
    let mut settings = match take(&mut user, &SETTINGS)?.pop() {
        Some(own) => read_settings(&own, context.worktree)?,
        None => Map::new(),
    };
    add_hooks(&mut settings, context.nook, context.before_end)?;
    if let Some(wanted) = context.sandbox {
        check_programs(
            std::env::consts::OS,
            context.environment,
            &sandbox::PROGRAMS,
        )?;
        sandbox::turn_on(&mut settings, wanted, context.environment)?;
        if let Some(temporary) = &context.temporary {
            sandbox::open_temporary(&mut settings, temporary)?;
        }
    }
    reads::open(&mut settings, context)?;
    let file = context.files.join(FILE);
    let file = file
        .to_str()
        .ok_or("the path of its settings is not UTF-8")?;
    let (conversation, session) = resume::arguments(context.conversation, &user)?;
    let mut added = reads::arguments(&user, context.reads);
    added.extend([SETTINGS.long, file].map(str::to_owned));
    Ok(Start {
        args: { added.into_iter().chain(conversation).map(Arg::Nook) }
            .chain(user.into_iter().map(Arg::User))
            .collect(),
        files: vec![(FILE.to_owned(), Value::Object(settings).to_string())],
        session,
        ..Start::default()
    })
}

/// The settings `own`, which are JSON or the path of a file with it. Claude Code ignores
/// settings that it cannot read, with every hook in them, so those are an error.
fn read_settings(own: &str, worktree: &Path) -> Result<Map<String, Value>, String> {
    let is_json = own.trim_start().starts_with('{');
    let (name, text) = if is_json {
        ("in its args".to_owned(), own.to_owned())
    } else {
        let path = worktree.join(own);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("could not read its settings {}: {error}", path.display()))?;
        (path.display().to_string(), text)
    };
    serde_json::from_str(&text)
        .map_err(|error| format!("the settings {name} are not a JSON object: {error}"))
}

/// Adds the hooks to those that `settings` has already. There is one for the end only if Nook
/// wants to be asked then, and answers within `before_end`.
fn add_hooks(
    settings: &mut Map<String, Value>,
    nook: &Path,
    before_end: Option<Duration>,
) -> Result<(), String> {
    let report = json!({
        "type": "command",
        "command": hook_command(nook, &ClaudeCode)?,
        "timeout": TIMEOUT,
    });
    let mut ask = report.clone();
    // Otherwise the operation goes on if nook is missing, crashes, or hangs.
    ask["onFailure"] = "block".into();
    let ask = json!({ "matcher": "*", "hooks": [ask] });
    let reports = REPORTS.map(|event| (event, json!({ "hooks": [report] })));
    let mut end = None;
    if let Some(limit) = before_end {
        let hook = json!({
            "type": "command",
            "command": end_hook_command(nook, &ClaudeCode, limit)?,
            "timeout": limit.as_secs() + END_MARGIN,
        });
        end = Some(("Stop", json!({ "hooks": [hook] })));
    }
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or("`hooks` in its settings is not an object")?;
    let asks = [("PreToolUse", ask)].into_iter().chain(end);
    for (event, hook) in asks.chain(reports) {
        hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("`hooks.{event}` in its settings is not a list"))?
            .push(hook);
    }
    Ok(())
}

/// What Claude Code sends to a hook, as far as Nook needs it.
#[derive(Debug, Deserialize)]
struct Input {
    session_id: Option<String>,
    transcript_path: Option<PathBuf>,
    #[serde(flatten)]
    event: HookEvent,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "hook_event_name")]
enum HookEvent {
    SessionStart,
    PreToolUse(Call),
    PostToolUse {
        tool_use_id: String,
    },
    PostToolUseFailure {
        tool_use_id: String,
    },
    /// The agent itself is about to end. A subagent has another event.
    Stop {
        /// What is no text counts as missing, so that the agent is still sent back.
        #[serde(default)]
        last_assistant_message: Value,
    },
}

#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    tool_name: String,
    tool_input: Value,
    tool_use_id: Option<String>,
}

fn read(input: &[u8]) -> Result<Message, String> {
    let input: Input = serde_json::from_slice(input)
        .map_err(|error| format!("what Claude Code sent has an unknown form: {error}"))?;
    let ended = |call, end| Said::Ended { call, end };
    let said = match input.event {
        HookEvent::SessionStart => Said::Started,
        HookEvent::PreToolUse(call) => Said::Asks {
            call: call.tool_use_id.clone(),
            operation: operation(call)?,
        },
        HookEvent::PostToolUse { tool_use_id } => ended(tool_use_id, OperationEnd::Succeeded),
        HookEvent::PostToolUseFailure { tool_use_id } => ended(tool_use_id, OperationEnd::Failed),
        HookEvent::Stop {
            last_assistant_message: message,
        } => Said::Ends {
            last_message: { message.as_str() }
                .map(|message| last_bytes(message, MESSAGE_LIMIT).0.to_owned()),
        },
    };
    Ok(Message {
        session: input.session_id,
        transcript: input.transcript_path,
        said,
    })
}

/// Claude Code does not end, and goes on with the reason.
fn send_back(refusal: &Refusal) -> Told {
    // The reason has lines of its own, among them what the gates printed.
    let reason = format!("{}\n\n{}", refusal.reason.trim_end(), refusal.instead);
    Told {
        stdout: json!({ "decision": "block", "reason": reason }).to_string(),
        ..Told::default()
    }
}

/// The operation that `input` is about, in the common form.
fn operation(input: Call) -> Result<Operation, String> {
    let tool = input.tool_name;
    let text = |field: &str| text_of(&input.tool_input, field, &ClaudeCode, &tool);
    let edit = |field: &str| {
        let paths = vec![path_in(&input.cwd, &text(field)?)];
        Ok::<_, String>(Operation::Edit { paths })
    };
    Ok(match tool.as_str() {
        "Bash" => Operation::Command {
            command: text("command")?,
        },
        "Edit" | "Write" => edit("file_path")?,
        "NotebookEdit" => edit("notebook_path")?,
        "Read" => Operation::Read {
            path: text("file_path")?,
        },
        // Without a path, they search the working directory.
        "Glob" | "Grep" => Operation::Read {
            path: match input.tool_input.get("path") {
                None => input.cwd,
                Some(_) => text("path")?,
            },
        },
        "WebFetch" => Operation::Web {
            target: text("url")?,
        },
        "WebSearch" => Operation::Web {
            target: text("query")?,
        },
        "Agent" => Operation::Subagent {
            description: text("description")?,
        },
        "Skill" => Operation::Skill {
            name: text("skill")?,
        },
        // Such as `Monitor`, which has a command.
        _ => unknown(tool, input.tool_input),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{HOOK, start};
    use crate::{
        Answer, Arg, Conversation, Message, Operation, OperationEnd, Refusal, Said, Start,
        StartContext, Told,
    };

    const NEW: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

    fn started(args: &[&str], worktree: &Path) -> Result<Start, String> {
        started_and_asked(args, worktree, None)
    }

    /// Like [`started`], for an agent that asks before it ends if there is a limit for that.
    fn started_and_asked(
        args: &[&str],
        worktree: &Path,
        before_end: Option<Duration>,
    ) -> Result<Start, String> {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        start(&StartContext {
            args: &args,
            sandbox: None,
            environment: &BTreeMap::new(),
            temporary: None,
            worktree,
            reads: &[],
            files: Path::new("/n/files"),
            nook: Path::new("/it's/nook"),
            conversation: Conversation::New(NEW),
            before_end,
        })
    }

    #[test]
    fn it_asks_before_it_ends_only_if_nook_wants_that_and_no_failure_keeps_it() {
        let own = r#"{"hooks":{"Stop":[1]}}"#;
        let hooks_at_end = |limit| {
            let start = started_and_asked(&["--settings", own], Path::new("/w"), limit).unwrap();
            let mut settings: Value = serde_json::from_str(&start.files[0].1).unwrap();
            settings["hooks"]["Stop"].take()
        };
        assert_eq!(hooks_at_end(None), json!([1]));
        let command = r"'/it'\''s/nook' hook claude-code --at-end --limit-ms 330000 || exit 1";
        let hook = json!({ "type": "command", "command": command, "timeout": 335 });
        assert_eq!(
            hooks_at_end(Some(Duration::from_secs(330))),
            json!([1, { "hooks": [hook] }])
        );
    }

    #[test]
    fn an_agent_that_is_sent_back_gets_the_reason_as_json_with_code_0() {
        let refusal = Refusal {
            reason: "\"fmt\" failed.\n> a\n".to_owned(),
            instead: "Fix it.".to_owned(),
        };
        let told = HOOK.send_back.unwrap()(&refusal);
        assert_eq!((told.code, told.stderr.as_str()), (0, ""));
        let said: Value = serde_json::from_str(&told.stdout).unwrap();
        let reason = "\"fmt\" failed.\n> a\n\nFix it.";
        assert_eq!(said, json!({ "decision": "block", "reason": reason }));
    }

    /// The arguments of the user that are left, and the settings that Claude Code gets.
    #[track_caller]
    fn settings(args: &[&str], worktree: &Path) -> (Vec<String>, Value) {
        let start = started(args, worktree).unwrap();
        let (added, others) = start.args.split_at(4);
        let nook = |arg: &str| Arg::Nook(arg.to_owned());
        let expected = ["--settings", "/n/files/settings.json", "--session-id", NEW];
        assert_eq!(added, expected.map(nook));
        assert_eq!(start.session.as_deref(), Some(NEW));
        assert!(start.env.is_empty());
        let others = others.iter().map(|arg| match arg {
            Arg::User(arg) => arg.clone(),
            Arg::Nook(arg) => panic!("{arg} is not from the user"),
        });
        let [(name, text)] = start.files.as_slice() else {
            panic!("not one file: {:?}", start.files);
        };
        assert_eq!(name, "settings.json");
        (others.collect(), serde_json::from_str(text).unwrap())
    }

    /// The hook of Nook. It has to block if it fails, and to name nook by its path.
    fn hook() -> Value {
        json!({ "matcher": "*", "hooks": [{
            "type": "command",
            "command": r"'/it'\''s/nook' hook claude-code",
            "timeout": 10,
            "onFailure": "block",
        }] })
    }

    /// `hooks` with those that only tell Nook something. They must not block the agent.
    fn with_reports(mut hooks: Value) -> Value {
        let mut report = hook();
        report.as_object_mut().unwrap().remove("matcher");
        let command = report["hooks"][0].as_object_mut().unwrap();
        command.remove("onFailure");
        for event in ["SessionStart", "PostToolUse", "PostToolUseFailure"] {
            hooks[event] = json!([report]);
        }
        hooks
    }

    #[test]
    fn the_hooks_are_all_that_is_added_to_an_agent_without_settings() {
        let args = ["--print", "--", "{prompt}", "--settings", "x"];
        let expected = json!({ "hooks": with_reports(json!({ "PreToolUse": [hook()] })) });
        assert_eq!(
            settings(&args, Path::new("/w")),
            (args.map(str::to_owned).to_vec(), expected)
        );
    }

    #[test]
    fn the_hook_is_added_to_the_last_settings_of_the_user() {
        let own = json!({
            "model": "haiku",
            "hooks": { "Stop": [1], "PreToolUse": [{ "matcher": "Bash" }] },
        });
        let mut both = own.clone();
        both["hooks"]["PreToolUse"] = json!([{ "matcher": "Bash" }, hook()]);
        both["hooks"] = with_reports(both["hooks"].take());
        let worktree = std::env::temp_dir().join(format!("nook-settings-{}", std::process::id()));
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join("own.json"), own.to_string()).unwrap();
        let (inline, joined) = (format!(" {own}"), format!("--settings={own}"));
        for args in [
            ["--settings", "{}", "--settings", &inline, "--print"].as_slice(),
            &["--settings", "gone.json", &joined, "--print"],
            &["--print", "--settings", "own.json"],
        ] {
            let expected = (vec!["--print".to_owned()], both.clone());
            assert_eq!(settings(args, &worktree), expected, "{args:?}");
        }
        fs::remove_dir_all(&worktree).unwrap();
    }

    #[test]
    fn settings_that_would_turn_the_hook_off_are_an_error() {
        for (args, reason) in [
            (["--settings"].as_slice(), "has no value"),
            (
                &["--settings", "gone.json"],
                "could not read its settings /w/gone.json: ",
            ),
            (
                &["--settings", "{"],
                "the settings in its args are not a JSON object: ",
            ),
            (
                &["--settings", r#"{"hooks":[]}"#],
                "`hooks` in its settings is not an object",
            ),
            (
                &["--settings", r#"{"hooks":{"PreToolUse":{}}}"#],
                "`hooks.PreToolUse` in its settings is not a list",
            ),
            (
                &["--settings", r#"{"hooks":{"SessionStart":{}}}"#],
                "`hooks.SessionStart` in its settings is not a list",
            ),
        ] {
            let error = started(args, Path::new("/w")).unwrap_err();
            assert!(error.contains(reason), "{args:?}: {error}");
        }
    }

    fn read(tool: &str, input: &Value) -> Result<Operation, String> {
        let input = json!({
            "session_id": "s", "cwd": "/w", "hook_event_name": "PreToolUse",
            "tool_name": tool, "tool_input": input,
        });
        match (HOOK.read)(input.to_string().as_bytes())?.said {
            Said::Asks { operation, .. } => Ok(operation),
            said => panic!("it asks nothing: {said:?}"),
        }
    }

    #[test]
    fn every_event_says_which_conversation_and_which_operation_it_is_about() {
        let ended = |end| Said::Ended {
            call: "t1".to_owned(),
            end,
        };
        let asks = Said::Asks {
            call: Some("t1".to_owned()),
            operation: Operation::Read {
                path: "/w/a".to_owned(),
            },
        };
        for (event, said) in [
            ("SessionStart", Said::Started),
            ("PreToolUse", asks),
            ("PostToolUse", ended(OperationEnd::Succeeded)),
            ("PostToolUseFailure", ended(OperationEnd::Failed)),
            ("Stop", Said::Ends { last_message: None }),
        ] {
            let input = json!({
                "session_id": "s", "transcript_path": "/t/s.jsonl", "cwd": "/w",
                "hook_event_name": event, "tool_name": "Read",
                "tool_input": { "file_path": "/w/a" }, "tool_use_id": "t1",
                "tool_response": "the content",
            });
            let message = Message {
                session: Some("s".to_owned()),
                transcript: Some("/t/s.jsonl".into()),
                said,
            };
            assert_eq!(
                (HOOK.read)(input.to_string().as_bytes()),
                Ok(message),
                "{event}"
            );
        }
    }

    #[test]
    fn an_agent_that_is_about_to_end_says_the_end_of_its_last_message() {
        let said = |message: Value| {
            let input = json!({
                "session_id": "s", "hook_event_name": "Stop", "stop_hook_active": false,
                "last_assistant_message": message,
            });
            match (HOOK.read)(input.to_string().as_bytes()).unwrap().said {
                Said::Ends { last_message } => last_message,
                said => panic!("it does not end: {said:?}"),
            }
        };
        assert_eq!(said(json!("I am done.")).as_deref(), Some("I am done."));
        // It is still sent back then.
        for unknown in [json!(null), json!([{ "text": "a" }])] {
            assert_eq!(said(unknown), None);
        }
        // The daemon refuses a request of more than 1 MiB.
        let long = "\u{1}".repeat(128 * 1024);
        let message = said(json!(format!("a{long}")));
        assert_eq!(message.as_deref(), Some(&*long));
        let sent = serde_json::to_string(&Said::Ends {
            last_message: message,
        });
        assert!(sent.unwrap().len() < 1024 * 1024);
    }

    #[test]
    fn what_is_kept_of_an_operation_has_no_input_and_no_long_text() {
        let other = read("mcp__fs__write", &json!({ "content": "new" })).unwrap();
        assert_eq!(
            serde_json::to_value(other.to_keep()).unwrap(),
            json!({ "kind": "other", "name": "mcp__fs__write" })
        );
        let long = format!("/{}", "é".repeat(4096));
        let kept = format!("/{}…", "é".repeat(4095));
        for (tool, field, kind) in [
            ("Bash", "command", "command"),
            ("Write", "file_path", "edit"),
            ("Read", "file_path", "read"),
            ("WebFetch", "url", "web"),
            ("Agent", "description", "subagent"),
            ("Skill", "skill", "skill"),
            (&long, "any", "other"),
        ] {
            let operation = read(tool, &json!({ field: long })).unwrap();
            assert_eq!(operation.to_keep().describe(), (kind, kept.clone()));
        }
    }

    #[test]
    fn every_tool_gets_the_common_form() {
        let grep = json!({ "pattern": "hi", "path": "/w/src", "-n": true });
        let mcp = json!({ "id": 7 });
        for (tool, input, expected) in [
            (
                "Bash",
                json!({ "command": "echo hi", "description": "Print hi" }),
                json!({ "kind": "command", "command": "echo hi" }),
            ),
            (
                "Edit",
                json!({ "file_path": "/w/a", "old_string": "a", "new_string": "b" }),
                json!({ "kind": "edit", "paths": ["/w/a"] }),
            ),
            (
                "Write",
                json!({ "file_path": "/w/b", "content": "new" }),
                json!({ "kind": "edit", "paths": ["/w/b"] }),
            ),
            (
                "Write",
                json!({ "file_path": "../b", "content": "new" }),
                json!({ "kind": "edit", "paths": ["/w/../b"] }),
            ),
            (
                "Write",
                json!({ "file_path": "~/b", "content": "new" }),
                json!({ "kind": "edit", "paths": ["~/b"] }),
            ),
            (
                "NotebookEdit",
                json!({ "notebook_path": "/w/c.ipynb", "new_source": "1" }),
                json!({ "kind": "edit", "paths": ["/w/c.ipynb"] }),
            ),
            (
                "Read",
                json!({ "file_path": "/w/a" }),
                json!({ "kind": "read", "path": "/w/a" }),
            ),
            ("Grep", grep, json!({ "kind": "read", "path": "/w/src" })),
            (
                "Glob",
                json!({ "pattern": "*" }),
                json!({ "kind": "read", "path": "/w" }),
            ),
            (
                "WebFetch",
                json!({ "url": "https://example.com", "prompt": "p" }),
                json!({ "kind": "web", "target": "https://example.com" }),
            ),
            (
                "WebSearch",
                json!({ "query": "example" }),
                json!({ "kind": "web", "target": "example" }),
            ),
            (
                "Agent",
                json!({ "description": "Look", "prompt": "p", "subagent_type": "x" }),
                json!({ "kind": "subagent", "description": "Look" }),
            ),
            (
                "Skill",
                json!({ "skill": "hello" }),
                json!({ "kind": "skill", "name": "hello" }),
            ),
            (
                "Monitor",
                json!({ "description": "Wait", "timeout_ms": 1000, "command": "git push" }),
                json!({ "kind": "command", "command": "git push" }),
            ),
            (
                "NewShell",
                json!({ "command": "echo hi" }),
                json!({ "kind": "command", "command": "echo hi" }),
            ),
            (
                "NewShell",
                json!({ "command": ["ls"] }),
                json!({ "kind": "other", "name": "NewShell", "input": { "command": ["ls"] } }),
            ),
            (
                "TodoWrite",
                json!({ "todos": [] }),
                json!({ "kind": "other", "name": "TodoWrite", "input": { "todos": [] } }),
            ),
            (
                "mcp__box__run",
                json!({ "command": "ls" }),
                json!({ "kind": "other", "name": "mcp__box__run", "input": { "command": "ls" } }),
            ),
            (
                "mcp__db__drop",
                mcp.clone(),
                json!({ "kind": "other", "name": "mcp__db__drop", "input": mcp }),
            ),
        ] {
            let operation = read(tool, &input).unwrap();
            assert_eq!(serde_json::to_value(operation).unwrap(), expected, "{tool}");
        }
    }

    #[test]
    fn what_is_not_as_expected_is_an_error_and_no_guess() {
        assert_eq!(
            read("Bash", &json!({ "cmd": "ls" })),
            Err("Claude Code sent a Bash without `command`".to_owned())
        );
        assert_eq!(
            read("Grep", &json!({ "path": 7 })),
            Err("Claude Code sent a Grep without `path`".to_owned())
        );
        let nameless = r#"{"hook_event_name":"PreToolUse","cwd":"/w","tool_input":{}}"#;
        for input in ["", "{", "{}", r#"{"hook_event_name":"Setup"}"#, nameless] {
            let error = (HOOK.read)(input.as_bytes()).unwrap_err();
            assert!(
                error.starts_with("what Claude Code sent has an unknown form: "),
                "{input}: {error}"
            );
        }
    }

    #[test]
    fn a_refusal_blocks_with_its_reason_and_an_allowed_operation_gets_no_permission() {
        let refusal = Refusal {
            reason: "It leaves the machine.".to_owned(),
            instead: "Commit it.".to_owned(),
        };
        let refused = Told {
            code: 2,
            stdout: String::new(),
            stderr: "It leaves the machine. Commit it.\n".to_owned(),
        };
        assert_eq!((HOOK.tell)(&Answer::Refuse(refusal)), refused);
        assert_eq!((HOOK.tell)(&Answer::Allow), Told::default());
    }
}
