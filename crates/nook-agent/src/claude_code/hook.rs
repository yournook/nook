//! How Claude Code asks Nook before each operation, see sections 1.1 to 1.4 of
//! `docs/agent-behavior.md`.

use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::text::shell_word;
use crate::{Answer, Arg, Hook, Operation, Start, StartContext, Told};

pub(super) const HOOK: Hook = Hook { read, tell };

const SETTINGS: &str = "--settings";

/// The name of the file with the settings of the run.
const FILE: &str = "settings.json";

/// How many seconds Claude Code waits for `nook hook`, which gives up earlier by itself.
const TIMEOUT: u32 = 10;

/// Starts Claude Code with the hook in its settings. They are in a file, because the
/// arguments are recorded and other users can list them, and the settings of the user can
/// have secrets in them.
pub(super) fn start(context: &StartContext<'_>) -> Result<Start, String> {
    let (own, mut args) = take_settings(context.args)?;
    let mut settings = match own {
        Some(own) => read_settings(&own, context.worktree)?,
        None => Map::new(),
    };
    add_hook(&mut settings, context.nook)?;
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

/// Adds the hook to those that `settings` has already.
fn add_hook(settings: &mut Map<String, Value>, nook: &Path) -> Result<(), String> {
    let nook = nook.to_str().ok_or("the path of nook is not UTF-8")?;
    let hook = json!({
        "matcher": "*",
        "hooks": [{
            "type": "command",
            "command": format!("{} hook claude-code", shell_word(nook)),
            "timeout": TIMEOUT,
            // Otherwise the operation goes on if nook is missing, crashes, or hangs.
            "onFailure": "block",
        }],
    });
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or("`hooks` in its settings is not an object")?;
    hooks
        .entry("PreToolUse")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("`hooks.PreToolUse` in its settings is not a list")?
        .push(hook);
    Ok(())
}

/// What Claude Code sends to a hook, as far as Nook needs it.
#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    tool_name: String,
    tool_input: Value,
}

fn read(input: &[u8]) -> Result<Operation, String> {
    let input: Call = serde_json::from_slice(input)
        .map_err(|error| format!("what Claude Code sent has an unknown form: {error}"))?;
    let tool = input.tool_name;
    let text = |field: &str| {
        let value = input.tool_input.get(field).and_then(Value::as_str);
        value
            .map(str::to_owned)
            .ok_or_else(|| format!("Claude Code sent a {tool} without `{field}`"))
    };
    Ok(match tool.as_str() {
        "Bash" => Operation::Command {
            command: text("command")?,
        },
        "Edit" | "Write" => Operation::Edit {
            paths: vec![text("file_path")?],
        },
        "NotebookEdit" => Operation::Edit {
            paths: vec![text("notebook_path")?],
        },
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
        _ => Operation::Other {
            name: tool,
            input: input.tool_input,
        },
    })
}

/// Code 2 blocks the operation, and the agent gets what is on the standard error. An
/// operation that Nook allows gets no answer at all: `"permissionDecision": "allow"` would
/// also let through what the user's `--allowedTools` does not.
fn tell(answer: &Answer) -> Told {
    match answer {
        Answer::Allow => Told::default(),
        Answer::Refuse(refusal) => Told {
            code: 2,
            stderr: format!("{} {}\n", refusal.reason, refusal.instead),
            ..Told::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{HOOK, start};
    use crate::{Answer, Arg, Operation, Refusal, Start, StartContext, Told};

    fn started(args: &[&str], worktree: &Path) -> Result<Start, String> {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        start(&StartContext {
            args: &args,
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

    #[test]
    fn the_hook_is_all_that_is_added_to_an_agent_without_settings() {
        let args = ["--print", "--", "{prompt}", "--settings", "x"];
        let expected = json!({ "hooks": { "PreToolUse": [hook()] } });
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
        (HOOK.read)(input.to_string().as_bytes())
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
        for input in ["", "{", "{}", r#"{"cwd":"/w","tool_input":{}}"#] {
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
