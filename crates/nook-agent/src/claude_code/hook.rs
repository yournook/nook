//! How Claude Code asks Nook before each operation, see sections 1.1 to 1.4 of
//! `docs/agent-behavior.md`.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::chat::{Subagent, asking};
use super::{ClaudeCode, resume, sandbox};
use crate::operation::{context_of, hook_command, path_in, tell_by_code, text_of, unknown};
use crate::options::{WithValue, take};
use crate::sandbox::check_programs;
use crate::{Arg, Hook, Message, Operation, OperationEnd, Said, Start, StartContext, Told};

/// `"permissionDecision": "allow"` would also let through what the user's `--allowedTools` does
/// not, so nook never answers it. Only a person can allow more, see [`super::chat`].
pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
    inform,
    is_often_silent: false,
    tells_ends: true,
};

pub(super) const SETTINGS: WithValue = WithValue {
    short: None,
    long: "--settings",
};

pub(super) const FILE: &str = "settings.json";

/// In seconds. `nook hook` gives up earlier by itself.
const TIMEOUT: u32 = 10;

/// The events that only tell Nook something. The agent goes on if their hook fails.
const REPORTS: [&str; 3] = ["SessionStart", "PostToolUse", "PostToolUseFailure"];

/// Those that only a conversation has.
const IN_CONVERSATION: [&str; 3] = ["UserPromptSubmit", "Stop", "Interrupt"];

/// Claude Code asks the person at the same time, so the one for this waits with them. In seconds,
/// a week.
const WAITS: u32 = 7 * 24 * 60 * 60;

/// The settings are in a file, because the arguments are recorded and other users can list them,
/// and the settings of the user can have secrets in them.
pub(super) fn start(context: &StartContext<'_>) -> Result<Start, String> {
    let mut user = context.args.to_vec();
    // Claude Code uses only the last one.
    let mut settings = match take(&mut user, &SETTINGS)?.pop() {
        Some(own) => read_settings(&own, context.worktree)?,
        None => Map::new(),
    };
    add_hooks(&mut settings, context)?;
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
    let file = context.files.join(FILE);
    let file = file
        .to_str()
        .ok_or("the path of its settings is not UTF-8")?;
    let (conversation, session) = resume::arguments(context.conversation, &user)?;
    let added = [SETTINGS.long.to_owned(), file.to_owned()];
    Ok(Start {
        args: { added.into_iter().chain(conversation).map(Arg::Nook) }
            .chain(user.into_iter().map(Arg::User))
            .collect(),
        files: vec![(FILE.to_owned(), Value::Object(settings).to_string())],
        session,
        ..Start::default()
    })
}

/// `own` is JSON or the path of a file with it. Claude Code ignores settings that it cannot read,
/// with every hook in them, so those are an error.
pub(super) fn read_settings(own: &str, worktree: &Path) -> Result<Map<String, Value>, String> {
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

fn add_hooks(settings: &mut Map<String, Value>, context: &StartContext<'_>) -> Result<(), String> {
    let report = json!({
        "type": "command",
        "command": hook_command(context.nook, &ClaudeCode)?,
        "timeout": TIMEOUT,
    });
    let mut ask = report.clone();
    // Otherwise the operation goes on if nook is missing, crashes, or hangs.
    ask["onFailure"] = "block".into();
    add_hook(
        settings,
        "PreToolUse",
        json!({ "matcher": "*", "hooks": [ask] }),
    )?;
    for event in REPORTS {
        add_hook(settings, event, json!({ "hooks": [report] }))?;
    }
    if context.talks {
        add_conversation(settings, context.nook, IN_CONVERSATION)?;
    }
    Ok(())
}

/// None of these may hold up the agent or its person if nook is not there.
fn add_conversation(
    settings: &mut Map<String, Value>,
    nook: &Path,
    reports: impl IntoIterator<Item = &'static str>,
) -> Result<(), String> {
    let command = format!("{} --in-conversation", hook_command(nook, &ClaudeCode)?);
    let hook = |command: &str, timeout: u32| json!({ "hooks": [{ "type": "command", "command": command, "timeout": timeout }] });
    for event in reports {
        add_hook(settings, event, hook(&command, TIMEOUT))?;
    }
    let waits = format!("{command} --limit-ms {}", u64::from(WAITS) * 1000);
    add_hook(settings, "PermissionRequest", hook(&waits, WAITS))
}

/// A lead tells nook only what it and its person say. Nothing limits what it does.
pub(super) fn add_to_lead(settings: &mut Map<String, Value>, nook: &Path) -> Result<(), String> {
    let reports = ["SessionStart"].into_iter().chain(IN_CONVERSATION);
    add_conversation(settings, nook, reports)
}

fn add_hook(settings: &mut Map<String, Value>, event: &str, hook: Value) -> Result<(), String> {
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    hooks
        .as_object_mut()
        .ok_or("`hooks` in its settings is not an object")?
        .entry(event)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("`hooks.{event}` in its settings is not a list"))?
        .push(hook);
    Ok(())
}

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
    PostToolUse(Ended),
    PostToolUseFailure(Ended),
    PermissionRequest(Value),
    UserPromptSubmit { prompt: String },
    Stop,
    Interrupt,
}

#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    tool_name: String,
    tool_input: Value,
    tool_use_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Ended {
    #[serde(rename = "tool_use_id")]
    call: String,
    /// Only a subagent has one.
    agent_id: Option<Value>,
}

fn read(input: &[u8]) -> Result<Message, String> {
    let input: Input = serde_json::from_slice(input)
        .map_err(|error| format!("what Claude Code sent has an unknown form: {error}"))?;
    let ended = |ended: Ended, end| Said::Ended {
        call: ended.call,
        end,
    };
    let can_be_told = match &input.event {
        HookEvent::PostToolUse(ended) | HookEvent::PostToolUseFailure(ended) => {
            ended.agent_id.is_none()
        }
        _ => false,
    };
    let mut transcript = input.transcript_path;
    let said = match input.event {
        HookEvent::SessionStart => Said::Started,
        HookEvent::PreToolUse(call) => Said::Asks {
            call: call.tool_use_id.clone(),
            operation: operation_of(&call.cwd, &call.tool_name, &call.tool_input)?,
        },
        HookEvent::PostToolUse(call) => ended(call, OperationEnd::Succeeded),
        HookEvent::PostToolUseFailure(call) => ended(call, OperationEnd::Failed),
        HookEvent::PermissionRequest(asked) => {
            if let Ok(subagent) = Subagent::deserialize(&asked) {
                transcript = transcript.map(|it| subagent.record(&it));
            }
            Said::AsksPerson(asking(&asked))
        }
        HookEvent::UserPromptSubmit { prompt } => Said::Prompted { text: prompt },
        HookEvent::Stop => Said::TurnEnded {
            is_broken_off: false,
        },
        HookEvent::Interrupt => Said::TurnEnded {
            is_broken_off: true,
        },
    };
    Ok(Message {
        session: input.session_id,
        transcript,
        can_be_told,
        said,
    })
}

/// The model also reads what comes before an operation only with its result, when it can be out of
/// date, and the hook there can block. So Nook tells something only after an operation.
fn inform(said: &Said, news: &str) -> Told {
    let event = match said {
        Said::Ended { end, .. } => match end {
            OperationEnd::Succeeded => "PostToolUse",
            OperationEnd::Failed => "PostToolUseFailure",
        },
        Said::Started
        | Said::Asks { .. }
        | Said::AsksPerson(_)
        | Said::Prompted { .. }
        | Said::TurnEnded { .. } => return Told::default(),
    };
    context_of(event, news)
}

pub(super) fn operation_of(cwd: &str, tool: &str, input: &Value) -> Result<Operation, String> {
    let text = |field: &str| text_of(input, field, &ClaudeCode, tool);
    let edit = |field: &str| {
        let paths = vec![path_in(cwd, &text(field)?)];
        Ok::<_, String>(Operation::Edit { paths })
    };
    Ok(match tool {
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
            path: match input.get("path") {
                None => cwd.to_owned(),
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
        _ => unknown(tool.to_owned(), input.clone()),
    })
}

#[cfg(test)]
mod tests;
