//! What is recorded about the start of an agent.

use nook_agent::{Arg, Sandbox, Start};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::AgentPrompted`]. There is no such event for an
/// interactive agent that was started without a prompt.
///
/// The whole text for the agent was put together, right before its start.
///
/// The settings can change while a task is queued, so the text is known only
/// once the task has left the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPrompted {
    /// The name of the agent.
    pub agent: String,
    /// The whole text: the `prompt` of the agent with what the user wrote in
    /// place of `{task}`, and after it [`FORM`](crate::note::FORM) if nobody talks to the
    /// agent.
    pub prompt: String,
    /// Why the agent starts a new conversation although it was to go on in the one that it had, if
    /// that is so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anew_because: Option<String>,
}

/// The data of [`Event::AgentExtended`]: what Nook added to what `nook.toml` says about the
/// start of an agent, because of its `kind`.
///
/// It is recorded right before the start, and only if there is something.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentExtended {
    /// The arguments, in order.
    pub args: Vec<String>,
    /// The names of the variables, in order. Their values are left out, because they can
    /// have settings of the user in them.
    pub variables: Vec<String>,
    /// The sandbox that Nook turned on, with what it opens, or `None` if it turned none on.
    pub sandbox: Option<Sandbox>,
}

impl AgentExtended {
    /// What Nook added to `start`, which has `sandbox` turned on.
    pub(crate) fn of(start: &Start, sandbox: Option<Sandbox>) -> Self {
        let added = start.args.iter().filter_map(|arg| match arg {
            Arg::Nook(arg) => Some(arg.clone()),
            Arg::User(_) => None,
        });
        Self {
            args: added.collect(),
            variables: start.env.keys().cloned().collect(),
            sandbox,
        }
    }

    /// Whether Nook added nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether there is a sandbox, and then one text for each argument and each variable, for
    /// people.
    #[must_use]
    pub fn describe(&self) -> Vec<String> {
        let sandbox = self.sandbox.as_ref();
        let sandbox = sandbox.map_or_else(|| "no sandbox".to_owned(), Sandbox::describe);
        let variables = self.variables.iter();
        let variables = variables.map(|name| format!("the variable {name}"));
        let args = self.args.iter().cloned();
        [sandbox].into_iter().chain(args).chain(variables).collect()
    }
}

/// The data of [`Event::AgentStarted`]: the command of the agent runs.
///
/// Its process group is recorded before that ([`Event::ProcessGroupStarted`]), while the command can
/// still turn out to be missing. So only this event says that there was an agent, which could get
/// what it was told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStarted {
    /// The ID of its process group.
    pub pgid: u32,
}

impl EventStore {
    /// Records that the command of the agent of a task runs.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_agent_started(&mut self, id: TaskId, started: AgentStarted) -> Result<(), Error> {
        self.record(id, Event::AgentStarted(started))
    }
}

/// The data of [`Event::ConversationLeft`]: the agent cannot go on in its conversation, and Nook
/// starts one in a new conversation in the same run. The task stays Running.
///
/// It is recorded as soon as that is known. So whatever ends the run before the next start, what
/// the agent was told counts as not delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationLeft {
    /// Why it cannot go on there.
    pub reason: String,
}

impl EventStore {
    /// Records that the agent of a Running task is to start in a new conversation.
    pub(crate) fn record_conversation_left(
        &mut self,
        id: TaskId,
        reason: String,
    ) -> Result<(), Error> {
        self.record(id, Event::ConversationLeft(ConversationLeft { reason }))
    }

    /// Records the whole text that the agent of a task gets.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_agent_prompt(
        &mut self,
        id: TaskId,
        prompted: AgentPrompted,
    ) -> Result<(), Error> {
        self.record(id, Event::AgentPrompted(prompted))
    }

    /// Records what Nook adds to the start of the agent of a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_agent_extended(
        &mut self,
        id: TaskId,
        extended: AgentExtended,
    ) -> Result<(), Error> {
        self.record(id, Event::AgentExtended(extended))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use nook_agent::Sandbox;

    use super::{AgentExtended, AgentPrompted, AgentStarted, ConversationLeft};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_extended() -> AgentExtended {
        AgentExtended {
            args: vec!["--settings".to_owned(), "{\"hooks\":{}}".to_owned()],
            variables: vec!["AGENT_CONFIG".to_owned()],
            sandbox: Some(Sandbox {
                hosts: vec!["crates.io".to_owned()],
                write: vec!["~/.cache/tool".to_owned()],
                localhost: true,
            }),
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                14,
                Event::AgentPrompted(AgentPrompted {
                    agent: "plain".to_owned(),
                    prompt: "/skill fix \"it\"".to_owned(),
                    anew_because: None,
                }),
            ),
            sample_recorded(
                42,
                Event::AgentPrompted(AgentPrompted {
                    agent: "plain".to_owned(),
                    prompt: "go on".to_owned(),
                    anew_because: Some("its conversation is gone".to_owned()),
                }),
            ),
            sample_recorded(25, Event::AgentExtended(sample_extended())),
            sample_recorded(26, Event::AgentStarted(AgentStarted { pgid: 4242 })),
            sample_recorded(
                71,
                Event::ConversationLeft(ConversationLeft {
                    reason: "the record of its last conversation is gone".to_owned(),
                }),
            ),
        ]
    }
}
