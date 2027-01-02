//! One form for what all agents say about their operations, and for what Nook answers.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Adapter;
use crate::chat::{CallKey, Question};
use crate::text::{cut, shell_word};

/// In characters, for a text of an operation.
const MOST_KEPT: usize = 4096;

/// A tool of an MCP server. Nobody knows what such a tool does, so it could also change a branch.
pub const MCP: &str = "mcp__";

pub const SECRET: &str = "NOOK_HOOK_SECRET";

/// The data directory of the daemon to ask. The `[env]` of a project can change `HOME`, so `nook
/// hook` must not look there.
pub const DIR: &str = "NOOK_HOOK_DIR";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub session: Option<String>,
    /// The file with that conversation, if its adapter can read it. For what a subagent asks, the
    /// file of the subagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
    /// Whether the agent of the task itself reads the [news](Answered::news) that come with the
    /// answer to this message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_be_told: bool,
    #[serde(flatten)]
    pub said: Said,
}

/// What a [`Message`] says. Only [`Said::Asks`] waits for an [`Answer`], and
/// [`Said::AsksPerson`] for the [`Reply`](crate::chat::Reply) of a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "said", rename_all = "snake_case")]
pub enum Said {
    Started,
    Asks {
        /// `None` if the agent gives the operation no ID.
        call: Option<String>,
        operation: Operation,
    },
    Ended {
        /// The ID that the operation had when the agent asked.
        call: String,
        end: OperationEnd,
    },
    /// The agent shows its person a question in the terminal, and waits for the first answer, from
    /// there or from nook. Only in a conversation.
    AsksPerson(Asking),
    /// The agent got this prompt, which can wait until the agent has ended what it does.
    Prompted {
        text: String,
    },
    /// The agent waits for its person.
    TurnEnded {
        is_broken_off: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asking {
    pub question: Question,
    pub key: CallKey,
    /// The kind of the subagent that asks. The terminal shows its question only once nook answers
    /// nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationEnd {
    Succeeded,
    Failed,
}

/// Before it happens. The texts are as the agent gave them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Operation {
    Command {
        command: String,
    },
    /// Files are created, changed, or deleted.
    Edit {
        paths: Vec<String>,
    },
    /// A file is read, or a directory is searched.
    Read {
        path: String,
    },
    /// The URL, or what is searched for.
    Web {
        target: String,
    },
    Subagent {
        description: String,
    },
    Skill {
        name: String,
    },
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
    /// The input of an operation that Nook does not know is left out, because the content of a file
    /// can be in it. Long texts are cut off.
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

    /// With what it is about, in the words of the agent.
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

/// It is no `Option`, because a message in which the answer is missing must not allow anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// Nook has nothing against it. The permissions of the agent still decide.
    Allow,
    Refuse(Refusal),
}

/// What Nook answers to a [`Message`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    #[serde(flatten)]
    pub answer: Answer,
    /// Whole sentences for the agent that have nothing to do with the operation. They come only
    /// with [`Answer::Allow`], and only if the agent [can be told](Message::can_be_told).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub news: Option<String>,
}

/// Both texts are whole sentences for the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: String,
    pub instead: String,
}

/// An agent runs `nook hook <kind>`, which reads a message from its input and tells the agent the
/// answer. The agent does so when it starts, before each operation, and, if it can, after it. So
/// one that ends without a message ran no hook.
#[derive(Debug, Clone, Copy)]
pub struct Hook {
    /// Why it cannot be read is a sentence. That is then refused like an operation, so this never
    /// guesses.
    pub read: fn(&[u8]) -> Result<Message, String>,
    /// This must never give the agent a permission that it does not have.
    pub tell: fn(&Answer) -> Told,
    /// Gives the agent the [news](Answered::news) that came with the answer to what it said. Like
    /// [`Hook::tell`], this must not give a permission, and it must not block anything either.
    pub inform: fn(&Said, &str) -> Told,
    /// Whether an agent that works can still never run it, for a usual reason such as something
    /// that the user has to do first. [`Start::if_unheard`](crate::Start::if_unheard) says which.
    pub is_often_silent: bool,
    /// Whether the agent says how an operation [ended](Said::Ended). Without that, nobody knows
    /// whether one still runs.
    pub tells_ends: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

/// `nook` is the path of this program.
pub(crate) fn hook_command(nook: &Path, adapter: &dyn Adapter) -> Result<String, String> {
    let nook = nook.to_str().ok_or("the path of nook is not UTF-8")?;
    Ok(format!("{} hook {}", shell_word(nook), adapter.name()))
}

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

/// If its `input` has a command, it is taken for one of the shell, so that a new tool is not
/// missed. What a tool of an MCP server calls a command can be anything.
pub(crate) fn unknown(tool: String, input: Value) -> Operation {
    match input.get("command") {
        Some(Value::String(command)) if !tool.starts_with(MCP) => Operation::Command {
            command: command.clone(),
        },
        _ => Operation::Other { name: tool, input },
    }
}

/// The agent may have gone to another directory, which only its message says. A `~` is for Nook to
/// replace.
pub(crate) fn path_in(cwd: &str, path: &str) -> String {
    if path.starts_with('~') {
        path.to_owned()
    } else {
        Path::new(cwd).join(path).display().to_string()
    }
}

/// Claude Code and Codex put it next to the result of the operation. Without a decision about a
/// permission in it, it decides nothing.
pub(crate) fn context_of(event: &str, news: &str) -> Told {
    let output = json!({ "hookEventName": event, "additionalContext": news });
    Told {
        stdout: json!({ "hookSpecificOutput": output }).to_string(),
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
