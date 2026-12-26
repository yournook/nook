//! How Codex asks Nook before each operation, and how it says that it has started, see
//! sections 2.1 to 2.4 of `docs/agent-behavior.md`.
//!
//! Codex skips a hook that the user does not trust, and says nothing about it. Nook could pass
//! that trust itself, but the question is for the user. So it only says how to answer it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::{Codex, args};
use crate::operation::{hook_command, path_in, tell_by_code, text_of, unknown};
use crate::{Hook, Message, Operation, Said, StartContext};

pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
    is_often_silent: true,
    // It has a hook at the end of a turn, but what an answer to that does was never tried.
    send_back: None,
};

/// How many seconds Codex waits for `nook hook`, which gives up earlier by itself. Codex starts
/// it through the login shell of the user, which can take a part of that.
const TIMEOUT: u32 = 10;

/// The file with the lines that make Codex trust the hooks.
const TRUST_FILE: &str = "trust.toml";

/// What Codex takes for the file of the hooks that are in its arguments.
const SOURCE: &str = "/<session-flags>/config.toml";

/// An event that Nook has a hook for.
struct Event {
    name: &'static str,
    /// What the trust calls it.
    key: &'static str,
    /// Whether the operation must not happen if the hook fails or takes too long.
    blocks: bool,
}

/// Codex also has an event after an operation, but nobody has seen that it says how the
/// operation ended.
const EVENTS: [Event; 2] = [
    Event {
        name: "PreToolUse",
        key: "pre_tool_use",
        blocks: true,
    },
    Event {
        name: "SessionStart",
        key: "session_start",
        blocks: false,
    },
];

/// `text` as a string in TOML, which reads every escape sequence that JSON has.
pub(super) fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// The arguments that give Codex the hooks. It adds them to those in the configuration of the
/// user.
pub(super) fn args(context: &StartContext<'_>) -> Result<Vec<String>, String> {
    let keys = args::overridden(context.args)?;
    let is_hook = |key: &&String| {
        let mut parts = key.split('.');
        parts.next() == Some("hooks") && parts.next() != Some("state")
    };
    if let Some(key) = keys.iter().find(is_hook) {
        return Err(format!(
            "`{key}` in its args would replace the hooks of Nook: put your hooks into {} instead",
            args::home(context.environment)
                .join("config.toml")
                .display()
        ));
    }
    let command = quoted(&hook_command(context.nook, &Codex)?);
    let hooks = EVENTS.iter().flat_map(|event| {
        let on_failure = if event.blocks {
            r#",onFailure="block""#
        } else {
            ""
        };
        let hook = format!(r#"type="command",command={command},timeout={TIMEOUT}{on_failure}"#);
        args::config(
            &format!("hooks.{}", event.name),
            &format!("[{{hooks=[{{{hook}}}]}}]"),
        )
    });
    Ok(hooks.collect())
}

/// The file with the lines that make Codex trust the hooks, and a sentence for the user about
/// it. `home` is the directory with their configuration.
pub(super) fn trust(
    context: &StartContext<'_>,
    home: &Path,
) -> Result<((String, String), String), String> {
    let command = hook_command(context.nook, &Codex)?;
    let config = home.join("config.toml");
    let config = config.display();
    let mut lines = format!(
        "# Codex runs the hooks of Nook only if you trust them. They run\n\
         #   {command}\n\
         # when Codex starts and before each operation. To trust them, add all of these lines\n\
         # to the end of {config}, in place of older ones with the same names.\n"
    );
    lines.extend(EVENTS.iter().map(|event| {
        let hash = trusted_hash(event, &command);
        format!(
            "\n[hooks.state.\"{SOURCE}:{}:0:0\"]\ntrusted_hash = \"{hash}\"\n",
            event.key
        )
    }));
    let advice = format!(
        "Codex runs the hooks of Nook only if you trust them: add the lines of {} to {config}",
        context.files.join(TRUST_FILE).display()
    );
    Ok(((TRUST_FILE.to_owned(), lines), advice))
}

/// The hash by which Codex knows a hook again: that of its JSON with sorted keys, no spaces,
/// and only the optional fields that are set.
fn trusted_hash(event: &Event, command: &str) -> String {
    let mut hook = BTreeMap::from([
        ("async", Value::from(false)),
        ("command", command.into()),
        ("timeout", TIMEOUT.into()),
        ("type", "command".into()),
    ]);
    if event.blocks {
        hook.insert("onFailure", "block".into());
    }
    let hook = serde_json::to_string(&hook).expect("a map with texts as keys is JSON");
    let form = format!(r#"{{"event_name":"{}","hooks":[{hook}]}}"#, event.key);
    format!("sha256:{:x}", Sha256::digest(form))
}

/// What Codex sends to a hook, as far as Nook needs it.
#[derive(Debug, Deserialize)]
struct Input {
    session_id: Option<String>,
    transcript_path: Option<PathBuf>,
    /// Only an agent that Codex started has one.
    agent_id: Option<Value>,
    #[serde(flatten)]
    event: HookEvent,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "hook_event_name")]
enum HookEvent {
    SessionStart,
    PreToolUse(Call),
}

#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    /// It comes with a patch that a command applies.
    workspace_cwd: Option<String>,
    tool_name: String,
    tool_input: Value,
    tool_use_id: Option<String>,
}

fn read(input: &[u8]) -> Result<Message, String> {
    let input: Input = serde_json::from_slice(input)
        .map_err(|error| format!("what Codex sent has an unknown form: {error}"))?;
    let said = match input.event {
        HookEvent::SessionStart => Said::Started,
        HookEvent::PreToolUse(call) => Said::Asks {
            call: call.tool_use_id.clone(),
            operation: operation(call)?,
        },
    };
    // Nobody has seen which conversation such an agent names, and it is not the one of the task.
    let is_main = input.agent_id.is_none();
    Ok(Message {
        session: input.session_id.filter(|_| is_main),
        transcript: input.transcript_path.filter(|_| is_main),
        said,
    })
}

/// The operation that `call` is about, in the common form. Codex reads files and the web with
/// commands.
fn operation(call: Call) -> Result<Operation, String> {
    let tool = call.tool_name;
    let command = || text_of(&call.tool_input, "command", &Codex, &tool);
    Ok(match tool.as_str() {
        "Bash" => Operation::Command {
            command: command()?,
        },
        "apply_patch" => {
            // It is not known which of the two a path in the patch starts from.
            let dirs = [Some(&call.cwd), call.workspace_cwd.as_ref()];
            Operation::Edit {
                paths: paths_in(&command()?, &dirs.into_iter().flatten().collect::<Vec<_>>())?,
            }
        }
        // What Codex says about it is not known, so this names only the tool.
        "spawn_agent" => Operation::Subagent { description: tool },
        _ => unknown(tool, call.tool_input),
    })
}

/// What stands in front of a path in a patch.
const PATHS: [&str; 4] = [
    "*** Add File:",
    "*** Update File:",
    "*** Delete File:",
    "*** Move to:",
];

/// The lines with stars in a patch that name no file.
const MARKS: [&str; 3] = ["*** Begin Patch", "*** End Patch", "*** End of File"];

/// The files that `patch` changes, seen from each of `dirs`. A line that could name one in a way
/// that Nook does not know is an error, so that no change gets by.
fn paths_in(patch: &str, dirs: &[&String]) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for line in patch.lines() {
        // With spaces in front, it can also be a line of a file, which then counts too.
        let text = line.trim();
        if let Some(path) = PATHS.iter().find_map(|start| text.strip_prefix(start)) {
            for dir in dirs {
                let seen = path_in(dir, path.trim());
                if !paths.contains(&seen) {
                    paths.push(seen);
                }
            }
        } else if line.starts_with("***") && !MARKS.contains(&text) {
            return Err(format!(
                "Codex sent a patch with a line that Nook does not know: {text}"
            ));
        }
    }
    if paths.is_empty() {
        return Err("Codex sent a patch that names no file".to_owned());
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use serde_json::{Value, json};

    use super::HOOK;
    use crate::codex::Codex;
    use crate::{Adapter as _, Arg, Conversation, Message, Operation, Said, Start, StartContext};

    fn started(args: &[&str], home: Option<&str>) -> Result<Start, String> {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        let home = home.map(|home| ("CODEX_HOME".into(), home.into()));
        Codex.start(&StartContext {
            args: &args,
            sandbox: None,
            environment: &BTreeMap::from_iter(home),
            temporary: None,
            worktree: Path::new("/w"),
            // It can read them already, and `--add-dir` would let it write there.
            reads: &["/src/api"],
            files: Path::new("/n/files"),
            nook: Path::new("/it's/nook"),
            conversation: Conversation::New("new"),
            before_end: None,
        })
    }

    #[test]
    fn the_hooks_are_all_that_is_added_and_only_the_question_blocks() {
        let start = started(&["exec", "--", "{prompt}"], None).unwrap();

        let hook = r#"type="command",command="'/it'\\''s/nook' hook codex",timeout=10"#;
        let nook = |arg: &str| Arg::Nook(arg.to_owned());
        let user = |arg: &str| Arg::User(arg.to_owned());
        assert_eq!(
            start.args,
            [
                user("exec"),
                nook("-c"),
                nook(&format!(
                    r#"hooks.PreToolUse=[{{hooks=[{{{hook},onFailure="block"}}]}}]"#
                )),
                nook("-c"),
                nook(&format!("hooks.SessionStart=[{{hooks=[{{{hook}}}]}}]")),
                user("--"),
                user("{prompt}"),
            ]
        );
        assert!(start.env.is_empty());
        for arg in [&start.args[2], &start.args[4]] {
            let Arg::Nook(arg) = arg else { panic!() };
            assert!(arg.parse::<toml::Table>().is_ok(), "{arg}");
        }
    }

    /// Codex skips a hook that is not trusted without a word, so nothing may trust it but the
    /// user.
    #[test]
    fn the_user_is_told_how_to_trust_the_hooks_and_nook_does_not_do_it() {
        for (home, config) in [
            (None, "~/.codex/config.toml"),
            (Some(""), "~/.codex/config.toml"),
            (Some("/c"), "/c/config.toml"),
        ] {
            let start = started(&["exec"], home).unwrap();
            let args = format!("{:?}", start.args);
            assert!(!args.contains("trust") && !args.contains("state"), "{args}");
            assert_eq!(
                start.if_unheard.unwrap(),
                format!(
                    "Codex runs the hooks of Nook only if you trust them: add the lines of \
                     /n/files/trust.toml to {config}"
                )
            );
            let [(name, text)] = start.files.as_slice() else {
                panic!("not one file: {:?}", start.files);
            };
            assert_eq!(name, "trust.toml");
            assert!(text.contains(config), "{text}");
            let lines: toml::Table = text.parse().unwrap();
            let state = lines["hooks"]["state"].as_table().unwrap();
            let keys: Vec<_> = state.keys().map(String::as_str).collect();
            assert_eq!(
                keys,
                [
                    "/<session-flags>/config.toml:pre_tool_use:0:0",
                    "/<session-flags>/config.toml:session_start:0:0",
                ]
            );
        }
    }

    #[test]
    fn hooks_in_the_args_that_would_replace_those_of_nook_are_an_error() {
        for args in [
            ["exec", "-c", "hooks.PreToolUse=[]"].as_slice(),
            &["exec", "--config=hooks={}"],
        ] {
            let error = started(args, None).unwrap_err();
            assert!(error.contains("would replace the hooks of Nook"), "{error}");
            assert!(error.contains("~/.codex/config.toml"), "{error}");
        }
        // The user can trust the hooks there too.
        assert!(started(&["exec", "-c", "hooks.state={}"], None).is_ok());
        assert!(started(&["exec", "-c", "model=\"x\""], None).is_ok());
    }

    fn read_with(change: &Value) -> Result<Message, String> {
        let mut input = json!({
            "session_id": "s", "transcript_path": "/t/s.jsonl", "turn_id": "t", "cwd": "/w",
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash", "tool_input": { "command": "ls" }, "tool_use_id": "call_0",
        });
        for (key, value) in change.as_object().unwrap() {
            input[key] = value.clone();
        }
        (HOOK.read)(input.to_string().as_bytes())
    }

    fn operation(change: &Value) -> Result<Operation, String> {
        match read_with(change)?.said {
            Said::Asks { operation, .. } => Ok(operation),
            said => panic!("it asks nothing: {said:?}"),
        }
    }

    #[test]
    fn each_event_says_which_conversation_and_which_operation_it_is_about() {
        let asks = Said::Asks {
            call: Some("call_0".to_owned()),
            operation: Operation::Command {
                command: "ls".to_owned(),
            },
        };
        for (event, said) in [("PreToolUse", asks), ("SessionStart", Said::Started)] {
            let message = Message {
                session: Some("s".to_owned()),
                transcript: Some("/t/s.jsonl".into()),
                said,
            };
            assert_eq!(read_with(&json!({ "hook_event_name": event })), Ok(message));
        }
    }

    #[test]
    fn an_agent_that_codex_started_does_not_name_the_conversation_of_the_task() {
        let message = read_with(&json!({ "agent_id": "a", "agent_type": "worker" })).unwrap();
        assert_eq!((message.session, message.transcript), (None, None));
        assert!(matches!(message.said, Said::Asks { .. }));
    }

    #[test]
    fn every_tool_gets_the_common_form() {
        for (tool, input, expected) in [
            (
                "Bash",
                json!({ "command": "cat a" }),
                json!({ "kind": "command", "command": "cat a" }),
            ),
            (
                "spawn_agent",
                json!({ "any": "thing" }),
                json!({ "kind": "subagent", "description": "spawn_agent" }),
            ),
            (
                "new_shell",
                json!({ "command": "cat a" }),
                json!({ "kind": "command", "command": "cat a" }),
            ),
            (
                "new_tool",
                json!({ "id": 7 }),
                json!({ "kind": "other", "name": "new_tool", "input": { "id": 7 } }),
            ),
            (
                "mcp__box__run",
                json!({ "command": "ls" }),
                json!({ "kind": "other", "name": "mcp__box__run", "input": { "command": "ls" } }),
            ),
            (
                "mcp__db__drop",
                json!({ "id": 7 }),
                json!({ "kind": "other", "name": "mcp__db__drop", "input": { "id": 7 } }),
            ),
        ] {
            let operation = operation(&json!({ "tool_name": tool, "tool_input": input })).unwrap();
            assert_eq!(serde_json::to_value(operation).unwrap(), expected, "{tool}");
        }
    }

    /// The paths of a patch with these lines, which a command applied if `workspace` is given.
    fn patched(lines: &str, workspace: Option<&str>) -> Result<Vec<String>, String> {
        let patch = format!("*** Begin Patch\n{lines}\n*** End Patch");
        let change = json!({
            "tool_name": "apply_patch", "tool_input": { "command": patch },
            "workspace_cwd": workspace,
        });
        match operation(&change)? {
            Operation::Edit { paths } => Ok(paths),
            other => panic!("no edit: {other:?}"),
        }
    }

    #[test]
    fn a_patch_names_every_file_that_it_changes() {
        let all = "*** Add File: new\n+*** Delete File: text\n*** Update File: /etc/old\n\
                   *** Move to: ../moved\n@@\n-a\n+b\n*** End of File\n*** Delete File: ~/gone";
        assert_eq!(
            patched(all, None).unwrap(),
            ["/w/new", "/etc/old", "/w/../moved", "~/gone"]
        );
        // Codex may take such a line for a file or for text.
        let indented = "*** Update File: a\n  *** Delete File: b\n *** other";
        assert_eq!(patched(indented, None).unwrap(), ["/w/a", "/w/b"]);
        let add = "*** Add File: a";
        assert_eq!(patched(add, Some("/w/sub")).unwrap(), ["/w/a", "/w/sub/a"]);
        assert_eq!(patched(add, Some("/w")).unwrap(), ["/w/a"]);
    }

    #[test]
    fn what_is_not_as_expected_is_an_error_and_no_guess() {
        let input = json!({ "tool_input": { "cmd": "ls" } });
        assert_eq!(
            operation(&input),
            Err("Codex sent a Bash without `command`".to_owned())
        );
        assert_eq!(
            patched("*** Add File: a\n*** Copy File: b", None),
            Err(
                "Codex sent a patch with a line that Nook does not know: *** Copy File: b"
                    .to_owned()
            )
        );
        assert_eq!(
            patched("+a", None),
            Err("Codex sent a patch that names no file".to_owned())
        );
        for input in ["", "{}", r#"{"hook_event_name":"PermissionRequest"}"#] {
            let error = (HOOK.read)(input.as_bytes()).unwrap_err();
            assert!(
                error.starts_with("what Codex sent has an unknown form: "),
                "{input}: {error}"
            );
        }
    }
}
