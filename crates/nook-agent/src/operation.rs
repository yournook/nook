//! What an agent says about its operations, in one form for all agents, and what Nook says to
//! it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Adapter;
use crate::text::{cut, shell_word};

/// The most characters that Nook keeps of a text of an operation.
const MOST_KEPT: usize = 4096;

/// The most characters of a message that Nook gets. The numbers of a list need far fewer.
const MOST_OF_PROMPT: usize = 200;

/// How the name of an [`Operation::Other`] starts if it is a tool of an MCP server. Nobody knows
/// what such a tool does, so it could also change a branch.
pub const MCP: &str = "mcp__";

/// The command of `nook` that is an MCP server for a lead. It proves which lead asks as the hook does.
pub const LEAD_TOOLS: &str = "lead-tools";

/// The tool of that server that makes a task.
pub const ADD_TASK: &str = "add_task";

/// The one that drafts a plan of several tasks. None of them is made before the person agrees.
pub const DRAFT_PLAN: &str = "draft_plan";

/// The one that gives a lead the issues from which it can suggest tasks.
pub const READ_ISSUES: &str = "read_issues";

/// The one that suggests tasks from them. None of them is made before the person chooses it.
pub const SUGGEST_TASKS: &str = "suggest_tasks";

/// The one that gives a lead the tasks that stopped, if the person has turned that on.
pub const READ_STOPPED: &str = "read_stopped_tasks";

/// The one with which a lead takes a small step for such a task, or leaves it to the person.
pub const TAKE_STEP: &str = "take_small_step";

/// All tools of that server. Nook decides about each call, so a lead is allowed all of them.
pub(crate) const TOOLS_OF_LEAD: [&str; 6] = [
    ADD_TASK,
    DRAFT_PLAN,
    READ_ISSUES,
    SUGGEST_TASKS,
    READ_STOPPED,
    TAKE_STEP,
];

/// The variable with the secret of the run.
pub const SECRET: &str = "NOOK_HOOK_SECRET";

/// The variable with the data directory of the daemon to ask. The `[env]` of a project can
/// change `HOME`, so `nook hook` must not look there.
pub const DIR: &str = "NOOK_HOOK_DIR";

/// How many seconds longer an agent waits than a `nook hook` that has a limit of its own.
pub(crate) const MARGIN: u64 = 5;

/// How long Nook takes at most to answer a lead that got a message. It can bring the copy up to
/// date meanwhile.
pub(crate) const PROMPT_LIMIT: Duration = Duration::from_secs(60);

/// What a lead gets with a message if there was no answer.
const NOT_TOLD: &str = "Nook did not answer, so the copy of the repository that you read may be \
                        old. Tell the person.";

/// What an agent tells Nook through its hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// The ID that the agent gives its conversation, if it says one.
    pub session: Option<String>,
    /// The file in which the agent keeps that conversation, if its adapter can read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
    /// With [`Said::Prompted`], the beginning of what the agent got. `None` if the agent does not say it.
    /// A command of the agent can start the hook with any text, so this alone proves nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(flatten)]
    pub said: Said,
}

/// The beginning of `prompt`, the field of an agent for the message that it got, for
/// [`Message::text`].
pub(crate) fn beginning_of(prompt: &Value) -> Option<String> {
    prompt.as_str().map(beginning)
}

/// What [`Message::text`] is for a message with this `prompt`.
#[must_use]
pub fn beginning(prompt: &str) -> String {
    let mut text = prompt.to_owned();
    cut(&mut text, MOST_OF_PROMPT);
    text
}

/// What a [`Message`] says. Only [`Said::Asks`] and [`Said::Ends`] wait for an [`Answer`], and
/// [`Said::Prompted`] waits for a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "said", rename_all = "snake_case")]
pub enum Said {
    /// The agent has started.
    Started,
    /// A person has sent it a message, which it reads next. Only a lead says this.
    Prompted,
    /// It notifies the person. Only a lead says this.
    Notifies {
        /// Whether it needs their answer to go on, such as for a permission.
        needs_answer: bool,
    },
    /// It is about to do this.
    Asks {
        /// The ID that the agent gives the operation, if it says one.
        call: Option<String>,
        operation: Operation,
    },
    /// An operation is over.
    Ended {
        /// The ID that the operation had when the agent asked.
        call: String,
        end: OperationEnd,
        /// Whether something that it started can go on, such as a command in the background. Nothing
        /// tells of the end of that.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        leaves_running: bool,
    },
    /// Somebody has ended what it did, with a key or by saying no to a question. It can go on with a
    /// message that was waiting, and says nothing of that. Only a lead says this.
    Interrupted,
    /// The agent is about to end. A refusal sends it back to its work.
    Ends {
        /// The end of the message that would be its last one, if the agent says that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_message: Option<String>,
    },
}

/// How an operation ended, as the agent says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationEnd {
    Succeeded,
    Failed,
}

/// One operation of an agent, before it happens. The texts are as the agent gave them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Operation {
    /// A command for the shell.
    Command { command: String },
    /// Files are created, changed, or deleted.
    Edit { paths: Vec<String> },
    /// A file is read, or a directory is searched.
    Read { path: String },
    /// Something comes from the web: the URL, or what is searched for.
    Web { target: String },
    /// Another agent gets a part of the work.
    Subagent { description: String },
    /// Instructions with a name are loaded.
    Skill { name: String },
    /// Anything that Nook does not know, such as a tool of an MCP server.
    Other {
        /// What the agent calls it. An adapter puts [`MCP`] in front if the agent does not.
        name: String,
        /// Everything that the agent said about it. Null in what Nook keeps.
        #[serde(default, skip_serializing_if = "Value::is_null")]
        input: Value,
    },
}

impl Operation {
    /// The operation as Nook keeps it. The input of one that Nook does not know is left out,
    /// because the content of a file can be in it. Long texts are cut off.
    #[must_use]
    pub fn to_keep(&self) -> Self {
        let mut kept = self.clone();
        match &mut kept {
            Self::Command { command: text }
            | Self::Read { path: text }
            | Self::Web { target: text }
            | Self::Subagent { description: text }
            | Self::Skill { name: text } => cut(text, MOST_KEPT),
            Self::Edit { paths } => paths.iter_mut().for_each(|path| cut(path, MOST_KEPT)),
            Self::Other { name, input } => {
                cut(name, MOST_KEPT);
                *input = Value::Null;
            }
        }
        kept
    }

    /// Whether the agent asks its user something with it and waits for the answer. Only the tool of
    /// Claude Code for that is known.
    #[must_use]
    pub fn asks_user(&self) -> bool {
        matches!(self, Self::Other { name, .. } if name == "AskUserQuestion")
    }

    /// What kind of operation it is, and what it is about in the words of the agent.
    #[must_use]
    pub fn describe(&self) -> (&'static str, String) {
        match self {
            Self::Command { command } => ("command", command.clone()),
            Self::Edit { paths } => ("edit", paths.join(", ")),
            Self::Read { path } => ("read", path.clone()),
            Self::Web { target } => ("web", target.clone()),
            Self::Subagent { description } => ("subagent", description.clone()),
            Self::Skill { name } => ("skill", name.clone()),
            Self::Other { name, .. } => ("other", name.clone()),
        }
    }
}

/// What Nook says to an operation.
///
/// It is no `Option`, because a message in which the answer is missing must not allow
/// anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// Nook has nothing against it. The permissions of the agent still decide.
    Allow,
    /// It must not happen.
    Refuse(Refusal),
}

/// Why an operation must not happen. Both texts are whole sentences for the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: String,
    /// What to do instead.
    pub instead: String,
}

/// How an agent talks to Nook: it runs `nook hook <kind>`, which reads a message from its
/// input and tells the agent the answer. The agent does so when it starts, before each
/// operation, and, if it can, after it. So one that ends without a message ran no hook.
#[derive(Debug, Clone, Copy)]
pub struct Hook {
    /// Reads what the agent sent, or says in a sentence why that is not possible. That is
    /// then refused like an operation, so this never guesses.
    pub read: fn(&[u8]) -> Result<Message, String>,
    /// How the agent is told the answer. It must never give the agent a permission that it
    /// does not have.
    pub tell: fn(&Answer) -> Told,
    /// Whether an agent that works can still never run it, for a usual reason such as something
    /// that the user has to do first. [`Start::if_unheard`](crate::Start::if_unheard) says which.
    pub is_often_silent: bool,
    /// How the agent is told that it has to go on when it is about to end. `None` if it cannot
    /// ask then, or if nobody has tried what an answer does. If there is one,
    /// [`Adapter::start`] makes the agent ask for a
    /// [`StartContext::before_end`](crate::StartContext::before_end).
    pub send_back: Option<fn(&Refusal) -> Told>,
    /// How the agent is told a text next to a message that a person has sent it. `None` if it
    /// cannot be told, or if nobody knows how. If there is one, [`Adapter::start`] makes a
    /// [lead](crate::StartContext::is_lead) ask for the text.
    pub tell_more: Option<fn(&str) -> Told>,
}

/// How `nook hook` ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

/// The command for a shell that runs [`Hook`] for the agent of `adapter`. `nook` is the path of
/// this program.
pub(crate) fn hook_command(nook: &Path, adapter: &dyn Adapter) -> Result<String, String> {
    let nook = nook.to_str().ok_or("the path of nook is not UTF-8")?;
    Ok(format!("{} hook {}", shell_word(nook), adapter.name()))
}

/// The same for an agent that is about to end, to which Nook answers within `limit`. Nothing that
/// goes wrong may keep it from ending. An agent can take code 2 for that, and a `nook` that does
/// not know these options ends with it, so every failure has code 1.
pub(crate) fn end_hook_command(
    nook: &Path,
    adapter: &dyn Adapter,
    limit: Duration,
) -> Result<String, String> {
    let (hook, limit) = (hook_command(nook, adapter)?, limit.as_millis());
    Ok(format!("{hook} --at-end --limit-ms {limit} || exit 1"))
}

/// The same for a message of a person, to which Nook adds a text within [`PROMPT_LIMIT`]. No failure
/// may keep the message from the agent, which is then told that there was no answer.
pub(crate) fn prompt_hook_command(nook: &Path, adapter: &dyn Adapter) -> Result<String, String> {
    let (hook, limit) = (hook_command(nook, adapter)?, PROMPT_LIMIT.as_millis());
    let otherwise = shell_word(NOT_TOLD);
    Ok(format!(
        "{hook} --at-prompt --limit-ms {limit} || echo {otherwise}"
    ))
}

/// The text `field` of the `input` that the agent of `adapter` gave its `tool`.
pub(crate) fn text_of(
    input: &Value,
    field: &str,
    adapter: &dyn Adapter,
    tool: &str,
) -> Result<String, String> {
    let text = input.get(field).and_then(Value::as_str);
    text.map(str::to_owned)
        .ok_or_else(|| format!("{} sent a {tool} without `{field}`", adapter.title()))
}

/// The operation of a `tool` that an adapter does not know. If its `input` has a command, it is
/// taken for one of the shell, so that a new tool is not missed. What a tool of an MCP server
/// calls a command can be anything.
pub(crate) fn unknown(tool: String, input: Value) -> Operation {
    match input.get("command") {
        Some(Value::String(command)) if !tool.starts_with(MCP) => Operation::Command {
            command: command.clone(),
        },
        _ => Operation::Other { name: tool, input },
    }
}

/// `path` seen from `cwd`. The agent may have gone to another directory, which only its message
/// says. A `~` is for Nook to replace.
pub(crate) fn path_in(cwd: &str, path: &str) -> String {
    if path.starts_with('~') {
        path.to_owned()
    } else {
        Path::new(cwd).join(path).display().to_string()
    }
}

/// The agent reads `text` together with the message of the person.
pub(crate) fn tell_with_message(text: &str) -> Told {
    let more = json!({ "hookEventName": "UserPromptSubmit", "additionalContext": text });
    Told {
        stdout: json!({ "hookSpecificOutput": more }).to_string(),
        ..Told::default()
    }
}

/// Code 2 blocks the operation, and the agent gets what is on the standard error. An operation
/// that Nook allows gets no answer at all, because an agent could take one for a permission
/// that the user did not give.
pub(crate) fn tell_by_code(answer: &Answer) -> Told {
    match answer {
        Answer::Allow => Told::default(),
        Answer::Refuse(refusal) => Told {
            code: 2,
            stderr: format!("{} {}\n", refusal.reason, refusal.instead),
            ..Told::default()
        },
    }
}
