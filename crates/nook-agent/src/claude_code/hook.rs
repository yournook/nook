//! How Claude Code asks Nook before each operation, and how it says that it has started and
//! how an operation ended, see sections 1.1 to 1.4 of `docs/agent-behavior.md`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{ClaudeCode, lead, reads, resume, sandbox};
use crate::operation::{
    end_hook_command, hook_command, path_in, prompt_hook_command, tell_by_code, text_of, unknown,
};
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
    tell_more: Some(tell_more),
};

const SETTINGS: WithValue = WithValue {
    short: None,
    long: "--settings",
};

/// The name of the file with the settings of the run.
const FILE: &str = "settings.json";

/// The name of the file with the MCP server of a lead.
const SERVERS: &str = "servers.json";

/// How many seconds Claude Code waits for `nook hook`, which gives up earlier by itself.
const TIMEOUT: u32 = 10;

/// How many seconds longer it waits than a `nook hook` that has a limit of its own.
const MARGIN: u64 = 5;

/// How long Nook takes at most to answer a lead that got a message. It can bring the copy up to
/// date meanwhile.
const PROMPT_LIMIT: Duration = Duration::from_secs(60);

/// What a lead gets with a message if there was no answer.
const NOT_TOLD: &str = "Nook did not answer, so the copy of the repository that you read may be \
                        old. Tell the person.";

/// How many bytes of its last message Nook gets. That is far more than Nook looks at, and still
/// fits into one request if each of them has to be escaped.
const MESSAGE_LIMIT: usize = 128 * 1024;

/// The events that only tell Nook something. The agent goes on if their hook fails.
const REPORTS: [&str; 3] = ["SessionStart", "PostToolUse", "PostToolUseFailure"];

/// Others, which only a lead has. The last two come in place of `Stop`. A version that does not know
/// one of them says so when it starts, and the rest of the settings holds.
const REPORTS_OF_LEAD: [&str; 3] = ["Notification", "StopFailure", "Interrupt"];

/// The type of the notification that Claude Code waits for a permission in the middle of a turn. It
/// comes some seconds after the question. Of no other type it is proven that it means that.
const NEEDS_ANSWER: &str = "permission_prompt";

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
    add_hooks(&mut settings, context)?;
    let (mut env, mut of_lead) = (BTreeMap::new(), None);
    if context.is_lead {
        env = lead::restrict(&mut settings)?;
        let (nook, conversation) = (context.nook, context.conversation);
        let servers = lead::add_task_tool(&mut settings, nook, conversation)?;
        of_lead = Some((lead::tools(&mut user), servers));
    }
    if let Some(wanted) = context.sandbox {
        check_programs(
            std::env::consts::OS,
            context.environment,
            &sandbox::PROGRAMS,
            context.is_lead,
        )?;
        sandbox::turn_on(&mut settings, wanted, context.environment)?;
        if let Some(temporary) = &context.temporary {
            sandbox::open_temporary(&mut settings, temporary)?;
        }
    }
    reads::open(&mut settings, context)?;
    let path_of = |file| {
        let path = context.files.join(file);
        let path = path.to_str().map(str::to_owned);
        path.ok_or("the path of its settings is not UTF-8")
    };
    let (conversation, session) = resume::arguments(context.conversation, &user)?;
    let mut added = reads::arguments(&user, context.reads);
    let mut files = vec![(FILE.to_owned(), Value::Object(settings).to_string())];
    if let Some((tools, servers)) = of_lead {
        added.extend(tools);
        // It takes all words up to the next option, so it cannot be the last one.
        added.extend(["--mcp-config".to_owned(), path_of(SERVERS)?]);
        files.push((SERVERS.to_owned(), servers));
    }
    added.extend([SETTINGS.long.to_owned(), path_of(FILE)?]);
    Ok(Start {
        args: { added.into_iter().chain(conversation).map(Arg::Nook) }
            .chain(user.into_iter().map(Arg::User))
            .collect(),
        env,
        files,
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
/// wants to be asked then, and those for messages and notifications of a person only for a lead.
fn add_hooks(settings: &mut Map<String, Value>, context: &StartContext<'_>) -> Result<(), String> {
    let nook = context.nook;
    let limited = |command: String, limit: Duration| {
        let timeout = limit.as_secs() + MARGIN;
        json!({ "hooks": [{ "type": "command", "command": command, "timeout": timeout }] })
    };
    let report = json!({
        "type": "command",
        "command": hook_command(nook, &ClaudeCode)?,
        "timeout": TIMEOUT,
    });
    let mut ask = report.clone();
    // Otherwise the operation goes on if nook is missing, crashes, or hangs.
    ask["onFailure"] = "block".into();
    let ask = json!({ "matcher": "*", "hooks": [ask] });
    let of_lead = REPORTS_OF_LEAD.into_iter().filter(|_| context.is_lead);
    let reports = REPORTS.into_iter().chain(of_lead);
    let reports = reports.map(|event| (event, json!({ "hooks": [report] })));
    let mut asks = vec![("PreToolUse", ask)];
    if let Some(limit) = context.before_end {
        let command = end_hook_command(nook, &ClaudeCode, limit)?;
        asks.push(("Stop", limited(command, limit)));
    }
    if context.is_lead {
        let command = prompt_hook_command(nook, &ClaudeCode, PROMPT_LIMIT, NOT_TOLD)?;
        asks.push(("UserPromptSubmit", limited(command, PROMPT_LIMIT)));
    }
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or("`hooks` in its settings is not an object")?;
    for (event, hook) in asks.into_iter().chain(reports) {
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
    /// The agent gets the message once the hook has ended.
    UserPromptSubmit,
    PreToolUse(Call),
    PostToolUse(Ended),
    PostToolUseFailure(Ended),
    Notification {
        /// What is no text counts as unknown.
        #[serde(default)]
        notification_type: Value,
    },
    /// The agent itself is about to end. A subagent has another event.
    Stop {
        /// What is no text counts as missing, so that the agent is still sent back.
        #[serde(default)]
        last_assistant_message: Value,
    },
    /// The turn has ended with an error, such as at a limit.
    StopFailure {
        /// Only in a subagent. Nobody knows whether this event comes there too.
        #[serde(default)]
        agent_id: Value,
    },
    /// The turn is over because somebody broke it off, or said no to a question for a permission. It
    /// comes only for the agent itself.
    Interrupt,
}

#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    tool_name: String,
    tool_input: Value,
    tool_use_id: Option<String>,
}

/// A call that is over. What is missing in it says nothing.
#[derive(Debug, Deserialize)]
struct Ended {
    #[serde(rename = "tool_use_id")]
    call: String,
    #[serde(default, rename = "tool_name")]
    tool: String,
    #[serde(default, rename = "tool_input")]
    input: Value,
    #[serde(default, rename = "tool_response")]
    response: Value,
}

impl Ended {
    /// Whether something that it started can go on. The call of such a command is over at once.
    fn leaves_running(&self) -> bool {
        let command = self.input["command"].as_str();
        self.input["run_in_background"] == true
            // Claude Code can also move a command there that takes long.
            || !self.response["backgroundTaskId"].is_null()
            || self.tool == "Monitor"
            || command.is_some_and(has_background)
    }
}

/// Whether the shell may leave a part of `command` in the background: if there is an `&` that is not
/// one of `&&` or of where the output goes. One in a text counts too.
fn has_background(command: &str) -> bool {
    let bytes = command.as_bytes();
    let is_one_of = |at: Option<usize>, others: &[u8]| {
        let byte = at.and_then(|at| bytes.get(at));
        byte.is_some_and(|byte| others.contains(byte))
    };
    let mut found = { bytes.iter().enumerate() }.filter(|(_, byte)| **byte == b'&');
    found.any(|(at, _)| {
        !is_one_of(at.checked_sub(1), b"&<>|") && !is_one_of(at.checked_add(1), b"&>")
    })
}

fn read(input: &[u8]) -> Result<Message, String> {
    let input: Input = serde_json::from_slice(input)
        .map_err(|error| format!("what Claude Code sent has an unknown form: {error}"))?;
    let ended = |ended: Ended, end| Said::Ended {
        leaves_running: ended.leaves_running(),
        call: ended.call,
        end,
    };
    let said = match input.event {
        HookEvent::SessionStart => Said::Started,
        HookEvent::UserPromptSubmit => Said::Prompted,
        HookEvent::PreToolUse(call) => Said::Asks {
            call: call.tool_use_id.clone(),
            operation: operation(call)?,
        },
        HookEvent::PostToolUse(call) => ended(call, OperationEnd::Succeeded),
        HookEvent::PostToolUseFailure(call) => ended(call, OperationEnd::Failed),
        HookEvent::Notification { notification_type } => Said::Notifies {
            needs_answer: notification_type == NEEDS_ANSWER,
        },
        HookEvent::Stop {
            last_assistant_message: message,
        } => Said::Ends {
            last_message: { message.as_str() }
                .map(|message| last_bytes(message, MESSAGE_LIMIT).0.to_owned()),
        },
        HookEvent::Interrupt => Said::Interrupted,
        HookEvent::StopFailure { agent_id } if agent_id.is_null() => {
            Said::Ends { last_message: None }
        }
        // The agent itself goes on.
        HookEvent::StopFailure { .. } => Said::Notifies {
            needs_answer: false,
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

/// Claude Code reads `text` together with the message.
fn tell_more(text: &str) -> Told {
    let more = json!({ "hookEventName": "UserPromptSubmit", "additionalContext": text });
    Told {
        stdout: json!({ "hookSpecificOutput": more }).to_string(),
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
mod tests;
