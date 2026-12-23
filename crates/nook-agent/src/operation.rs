//! What an agent is about to do, in one form for all agents, and what Nook says to it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
        /// What the agent calls it.
        name: String,
        /// Everything that the agent said about it.
        input: Value,
    },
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

/// How an agent asks Nook before each operation: it runs `nook hook <kind>`, which reads the
/// operation from its input and tells the agent the answer.
#[derive(Debug, Clone, Copy)]
pub struct Hook {
    /// Reads what the agent sent, or says in a sentence why that is not possible. The
    /// operation is then refused, so this never guesses.
    pub read: fn(&[u8]) -> Result<Operation, String>,
    /// How the agent is told the answer. It must never give the agent a permission that it
    /// does not have.
    pub tell: fn(&Answer) -> Told,
}

/// How `nook hook` ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}
