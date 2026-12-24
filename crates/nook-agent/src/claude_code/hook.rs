//! How Claude Code asks Nook before each operation, and how it says that it has started and
//! how an operation ended, see sections 1.1 to 1.4 of `docs/agent-behavior.md`.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::sandbox;
use crate::operation::{path_in, tell_by_code};
use crate::sandbox::check_programs;
use crate::text::shell_word;
use crate::{Arg, Hook, Message, Operation, OperationEnd, Said, Start, StartContext};

/// `"permissionDecision": "allow"` would also let through what the user's `--allowedTools` does
/// not, so it is never an answer.
pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
};

const SETTINGS: &str = "--settings";

/// The name of the file with the settings of the run.
const FILE: &str = "settings.json";

/// How many seconds Claude Code waits for `nook hook`, which gives up earlier by itself.
const TIMEOUT: u32 = 10;

/// The events that only tell Nook something. The agent goes on if their hook fails.
const REPORTS: [&str; 3] = ["SessionStart", "PostToolUse", "PostToolUseFailure"];

/// Starts Claude Code with the hook in its settings, and with the sandbox if there is one.
/// They are in a file, because the arguments are recorded and other users can list them, and
/// the settings of the user can have secrets in them.
pub(super) fn start(context: &StartContext<'_>) -> Result<Start, String> {
    let (own, mut args) = take_settings(context.args)?;
    let mut settings = match own {
        Some(own) => read_settings(&own, context.worktree)?,
        None => Map::new(),
    };
    add_hooks(&mut settings, context.nook)?;
    if let Some(wanted) = context.sandbox {
        check_programs(
            std::env::consts::OS,
            context.environment,
            &sandbox::PROGRAMS,
        )?;
        sandbox::turn_on(&mut settings, wanted, context.environment)?;
    }
    let file = context.files.join(FILE);
    let file = file
        .to_str()
        .ok_or("the path of its settings is not UTF-8")?;
    args.splice(0..0, [SETTINGS, file].map(|arg| Arg::Nook(arg.to_owned())));
    Ok(Start {
        args,
        files: vec![(FILE.to_owned(), Value::Object(settings).to_string())],
        ..Start::default()
    })
}

/// The last `--settings` in `args`, which is the only one that Claude Code uses, and `args`
/// without any. What comes after `--` is no option.
fn take_settings(args: &[String]) -> Result<(Option<String>, Vec<Arg>), String> {
    let mut own = None;
    let mut others = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == SETTINGS {
            let value = rest.next().ok_or("--settings in its args has no value")?;
            own = Some(value.clone());
        } else if let Some(value) = arg.strip_prefix("--settings=") {
            own = Some(value.to_owned());
        } else {
            others.push(Arg::User(arg.clone()));
            if arg == "--" {
                others.extend(rest.by_ref().cloned().map(Arg::User));
            }
        }
    }
    Ok((own, others))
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

/// Adds the hooks to those that `settings` has already.
fn add_hooks(settings: &mut Map<String, Value>, nook: &Path) -> Result<(), String> {
    let nook = nook.to_str().ok_or("the path of nook is not UTF-8")?;
    let report = json!({
        "type": "command",
        "command": format!("{} hook claude-code", shell_word(nook)),
        "timeout": TIMEOUT,
    });
    let mut ask = report.clone();
    // Otherwise the operation goes on if nook is missing, crashes, or hangs.
    ask["onFailure"] = "block".into();
    let ask = json!({ "matcher": "*", "hooks": [ask] });
    let reports = REPORTS.map(|event| (event, json!({ "hooks": [report] })));
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or("`hooks` in its settings is not an object")?;
    for (event, hook) in [("PreToolUse", ask)].into_iter().chain(reports) {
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
    PostToolUse { tool_use_id: String },
    PostToolUseFailure { tool_use_id: String },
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
    };
    Ok(Message {
        session: input.session_id,
        transcript: input.transcript_path,
        said,
    })
}

/// The operation that `input` is about, in the common form.
fn operation(input: Call) -> Result<Operation, String> {
    let tool = input.tool_name;
    let text = |field: &str| {
        let value = input.tool_input.get(field).and_then(Value::as_str);
        value
            .map(str::to_owned)
            .ok_or_else(|| format!("Claude Code sent a {tool} without `{field}`"))
    };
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
        _ => match input.tool_input.get("command") {
            // Such as `Monitor`. What a tool of an MCP server calls a command can be anything.
            Some(Value::String(command)) if !tool.starts_with("mcp__") => Operation::Command {
                command: command.clone(),
            },
            _ => Operation::Other {
                name: tool,
                input: input.tool_input,
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{HOOK, start};
    use crate::{
        Answer, Arg, Message, Operation, OperationEnd, Refusal, Said, Start, StartContext, Told,
    };

    fn started(args: &[&str], worktree: &Path) -> Result<Start, String> {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        start(&StartContext {
            args: &args,
            sandbox: None,
            environment: &BTreeMap::new(),
            worktree,
            files: Path::new("/n/files"),
            nook: Path::new("/it's/nook"),
        })
    }

    /// The arguments of the user that are left, and the settings that Claude Code gets.
    #[track_caller]
    fn settings(args: &[&str], worktree: &Path) -> (Vec<String>, Value) {
        let start = started(args, worktree).unwrap();
        let (added, others) = start.args.split_at(2);
        let nook = |arg: &str| Arg::Nook(arg.to_owned());
        assert_eq!(added, [nook("--settings"), nook("/n/files/settings.json")]);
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
        for input in ["", "{", "{}", r#"{"hook_event_name":"Stop"}"#, nameless] {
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
