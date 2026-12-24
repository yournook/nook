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
    /// The sandbox that Nook turned on, with what it opens. Events older than
    /// this field have none, because there was none.
    #[serde(default)]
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
    use nook_agent::Sandbox;

    use super::{AgentExtended, AgentPrompted};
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

    #[test]
    fn a_sandbox_from_before_it_could_open_more_reached_only_its_hosts() {
        let mut recorded = serde_json::to_value(sample_extended()).unwrap();
        recorded["sandbox"] = serde_json::json!({ "hosts": ["crates.io"] });
        let old: AgentExtended = serde_json::from_value(recorded).unwrap();
        let expected = "a sandbox for its commands, which reach only crates.io";
        assert_eq!(old.describe()[0], expected);
    }

    #[test]
    fn an_agent_from_before_there_was_a_sandbox_ran_without_one() {
        let mut recorded = serde_json::to_value(sample_extended()).unwrap();
        recorded.as_object_mut().unwrap().remove("sandbox").unwrap();
        let old: AgentExtended = serde_json::from_value(recorded).unwrap();
        assert_eq!(old.describe()[0], "no sandbox");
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
