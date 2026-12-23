//! What is recorded about the start of an agent.

use nook_agent::{Arg, Start};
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
}

impl AgentExtended {
    /// What Nook added to `start`.
    pub(crate) fn of(start: &Start) -> Self {
        let added = start.args.iter().filter_map(|arg| match arg {
            Arg::Nook(arg) => Some(arg.clone()),
            Arg::User(_) => None,
        });
        Self {
            args: added.collect(),
            variables: start.env.keys().cloned().collect(),
        }
    }

    /// Whether Nook added nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// One text for each argument and each variable, for people.
    #[must_use]
    pub fn describe(&self) -> Vec<String> {
        let variables = self.variables.iter();
        let variables = variables.map(|name| format!("the variable {name}"));
        self.args.iter().cloned().chain(variables).collect()
    }
}

impl EventStore {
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
    use super::{AgentExtended, AgentPrompted};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_extended() -> AgentExtended {
        AgentExtended {
            args: vec!["--settings".to_owned(), "{\"hooks\":{}}".to_owned()],
            variables: vec!["AGENT_CONFIG".to_owned()],
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                14,
                Event::AgentPrompted(AgentPrompted {
                    agent: "plain".to_owned(),
                    prompt: "/skill fix \"it\"".to_owned(),
                }),
            ),
            sample_recorded(25, Event::AgentExtended(sample_extended())),
        ]
    }
}
